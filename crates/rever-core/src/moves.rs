use std::{
    collections::{HashMap, hash_map::Entry},
    iter,
    path::Path,
    sync::Arc,
};

use rever_model::{Anchor, DiffRefs, Draft, Hunk, LineRef, LineSide, counterpart, move_anchor};

use crate::{
    git::{Cli, FULL_CONTEXT_LINES},
    post::{diff, file_diff, hunks},
};

pub(crate) type Names = HashMap<(Arc<str>, Arc<str>), String>;

pub(crate) async fn moves(
    cli: &Cli,
    repo: &Path,
    to: &DiffRefs,
    drafts: Vec<Draft>,
) -> Vec<(Draft, Option<Anchor>)> {
    let mut names = Names::new();
    let mut moves = Vec::with_capacity(drafts.len());
    for draft in drafts {
        // a commit that is gone leaves this draft outdated, and no other one
        let anchor = moved(cli, repo, to, &draft, &mut names)
            .await
            .ok()
            .flatten();
        moves.push((draft, anchor));
    }
    moves
}

// None: the line has changed, or the file is gone
async fn moved(
    cli: &Cli,
    repo: &Path,
    to: &DiffRefs,
    draft: &Draft,
    names: &mut Names,
) -> Result<Option<Anchor>, String> {
    let (Some(at), Anchor::Line { path, .. } | Anchor::File { path }) = (&draft.at, &draft.anchor)
    else {
        return Ok(None);
    };

    let listed = name_status(cli, repo, &at.head_sha, &to.head_sha, names).await?;
    let change = changes(listed).find(|&(_, before, _)| before == &**path);
    let (new_path, head) = match change {
        Some(("D", ..)) => return Ok(None),
        // no line to move, and the hunks of an image can be megabytes
        Some((_, _, after)) if matches!(draft.anchor, Anchor::File { .. }) => {
            (Arc::from(after), Vec::new())
        }
        Some((_, before, after)) => {
            let head = hunks(cli, repo, &at.head_sha, &to.head_sha, before, after).await?;
            (Arc::from(after), head)
        }
        None => (path.clone(), Vec::new()),
    };

    let old_side = matches!(
        &draft.anchor,
        Anchor::Line { start, end, .. }
            if start.side == LineSide::Old || end.side == LineSide::Old
    );
    let base = if old_side && at.base_sha != to.base_sha {
        base_hunks(cli, repo, at, to, path, names).await?
    } else {
        Vec::new()
    };
    let anchor = move_anchor(&draft.anchor, &new_path, &head, &base);
    let Some(Anchor::Line {
        path: new,
        start,
        end,
    }) = anchor.as_ref().filter(|_| old_side)
    else {
        return Ok(anchor);
    };
    if start == end {
        return restored(cli, repo, to, new, *start, names).await.map(Some);
    }
    let Anchor::Line {
        start: first,
        end: last,
        ..
    } = &draft.anchor
    else {
        return Ok(None);
    };
    let before = rows(cli, repo, at, path, [*first, *last], names).await?;
    let after = rows(cli, repo, to, new, [*start, *end], names).await?;
    Ok(anchor.filter(|_| before.is_some() && before == after))
}

// a removed line that the push brought back is an unchanged one, which has its number on the new side
async fn restored(
    cli: &Cli,
    repo: &Path,
    to: &DiffRefs,
    path: &Arc<str>,
    at: LineRef,
    names: &mut Names,
) -> Result<Anchor, String> {
    let old_path = old_path(cli, repo, to, path, names).await?;
    let hunks = hunks(cli, repo, &to.base_sha, &to.head_sha, &old_path, path).await?;
    let at = counterpart(&hunks, at).map_or(at, |line| LineRef {
        side: LineSide::New,
        line,
    });
    Ok(Anchor::Line {
        path: path.clone(),
        start: at,
        end: at,
    })
}

// the lines of a range as the diff shows them, each with its sign. None: it isn't in the diff
async fn rows(
    cli: &Cli,
    repo: &Path,
    refs: &DiffRefs,
    path: &str,
    ends: [LineRef; 2],
    names: &mut Names,
) -> Result<Option<Vec<String>>, String> {
    let old_path = old_path(cli, repo, refs, path, names).await?;
    let (base, head) = (&refs.base_sha, &refs.head_sha);
    let context = FULL_CONTEXT_LINES;
    let diff = file_diff(cli, repo, base, head, &old_path, path, context).await?;

    let (mut old, mut new) = (0, 0);
    let mut found = [None; 2];
    let lines: Vec<&str> = diff
        .split('\n')
        .skip_while(|line| !line.starts_with("@@"))
        .skip(1)
        .collect();
    for (index, line) in lines.iter().enumerate() {
        let (in_old, in_new) = match line.as_bytes().first() {
            Some(b' ') => (true, true),
            Some(b'-') => (true, false),
            Some(b'+') => (false, true),
            _ => continue,
        };
        old += u32::from(in_old);
        new += u32::from(in_new);
        for (end, found) in ends.iter().zip(&mut found) {
            let here = match end.side {
                LineSide::Old => in_old && end.line == old,
                LineSide::New => in_new && end.line == new,
            };
            if here {
                *found = Some(index);
            }
        }
    }
    let [Some(first), Some(last)] = found else {
        return Ok(None);
    };
    // as in the window: a range of the old side leaves the new lines between out
    let old_only = ends.iter().all(|end| end.side == LineSide::Old);
    let range = lines.get(first..=last).map(|range| {
        range
            .iter()
            .filter(|line| !(old_only && line.starts_with('+')))
            .map(|line| line.to_string())
            .collect()
    });
    Ok(range)
}

// the name of a file before the changes of this version
pub(crate) async fn old_path(
    cli: &Cli,
    repo: &Path,
    refs: &DiffRefs,
    path: &str,
    names: &mut Names,
) -> Result<String, String> {
    let listed = name_status(cli, repo, &refs.base_sha, &refs.head_sha, names).await?;
    Ok(changes(listed)
        .find(|&(_, _, after)| after == path)
        .map_or(path, |(_, before, _)| before)
        .to_owned())
}

async fn base_hunks(
    cli: &Cli,
    repo: &Path,
    at: &DiffRefs,
    to: &DiffRefs,
    path: &str,
    names: &mut Names,
) -> Result<Vec<Hunk>, String> {
    // the MR itself can rename the file, and git shows no change for a name the base lacks
    let old_path = old_path(cli, repo, at, path, names).await?;
    let base = hunks(cli, repo, &at.base_sha, &to.base_sha, &old_path, &old_path).await?;
    Ok(base)
}

async fn name_status<'a>(
    cli: &Cli,
    repo: &Path,
    from: &Arc<str>,
    to: &Arc<str>,
    names: &'a mut Names,
) -> Result<&'a str, String> {
    Ok(match names.entry((from.clone(), to.clone())) {
        Entry::Occupied(known) => known.into_mut(),
        Entry::Vacant(slot) => {
            let options = [
                "--name-status",
                "-z",
                "-M50%",
                "--no-ext-diff",
                "--no-color",
            ];
            slot.insert(diff(cli, repo, &options, from, to, &[]).await?)
        }
    })
}

// (status, name before, name after): "M\0path\0", and "R095\0old\0new\0" for a rename
fn changes(listed: &str) -> impl Iterator<Item = (&str, &str, &str)> {
    let mut fields = listed.split('\0');
    iter::from_fn(move || {
        let status = fields.next().filter(|status| !status.is_empty())?;
        let before = fields.next()?;
        let after = if status.starts_with('R') {
            fields.next()?
        } else {
            before
        };
        Some((status, before, after))
    })
}
