use std::{
    collections::{HashMap, hash_map::Entry},
    iter,
    path::Path,
    sync::Arc,
};

use rever_model::{Anchor, DiffRefs, Draft, Hunk, LineRef, LineSide, counterpart, move_anchor};

use crate::{
    git::Cli,
    post::{diff, hunks},
};

type Names = HashMap<(Arc<str>, Arc<str>), String>;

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
    match anchor {
        Some(Anchor::Line { path, start, end }) if old_side => {
            restored(cli, repo, to, path, [start, end], names).await
        }
        anchor => Ok(anchor),
    }
}

// a removed line that the push brought back is an unchanged one, which has its number on the new
// side. None: it came back into a range, maybe at another place, so the range has changed
async fn restored(
    cli: &Cli,
    repo: &Path,
    to: &DiffRefs,
    path: Arc<str>,
    ends: [LineRef; 2],
    names: &mut Names,
) -> Result<Option<Anchor>, String> {
    let listed = name_status(cli, repo, &to.base_sha, &to.head_sha, names).await?;
    let old_path = changes(listed)
        .find(|&(_, _, after)| after == &*path)
        .map_or(&*path, |(_, before, _)| before)
        .to_owned();
    let hunks = hunks(cli, repo, &to.base_sha, &to.head_sha, &old_path, &path).await?;
    let moved = ends.map(|at| match at.side {
        LineSide::New => at,
        LineSide::Old => counterpart(&hunks, at).map_or(at, |line| LineRef {
            side: LineSide::New,
            line,
        }),
    });
    let [start, end] = moved;
    let changed = moved != ends && ends[0] != ends[1];
    Ok((!changed).then_some(Anchor::Line { path, start, end }))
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
    let listed = name_status(cli, repo, &at.base_sha, &at.head_sha, names).await?;
    let old_path = changes(listed)
        .find(|&(_, _, after)| after == path)
        .map_or(path, |(_, before, _)| before)
        .to_owned();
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
