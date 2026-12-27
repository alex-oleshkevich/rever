use std::{path::Path, time::Instant};

use reqwest::Method;
use rever_model::{
    Anchor, DiffRefs, Draft, ForgeWrite, Hunk, LineRef, LineSide, Outcome, PostCall, PostReply,
    counterpart, outgoing,
};
use serde_json::{Map, Value, json};
use tokio::sync::oneshot;

use crate::{
    forge::{Http, Sent, host},
    git::{Cli, Git, argv},
    mr::{connect, is_sha, log_call, missing_mr},
    threads::{self, discussions_path},
    tokens::Tokens,
};

pub(crate) async fn run(
    call: PostCall,
    git: Git,
    tokens: Tokens,
    answered: oneshot::Sender<()>,
) -> PostReply {
    let action = match &call.write {
        ForgeWrite::Comment { draft, .. } => match draft.anchor {
            Anchor::Reply { .. } => "reply",
            Anchor::Edit { .. } => "edit",
            Anchor::Line { .. } | Anchor::File { .. } | Anchor::General => "comment",
        },
        ForgeWrite::Resolve { .. } => "resolve",
        ForgeWrite::Delete { .. } => "delete",
    };
    let number = call.number;
    let started = Instant::now();

    let (outcome, threads) = match connect(&call.from, tokens).await {
        Ok((_, http)) => {
            let sent = write(&http, &call, &git).await;
            // quitting waits for the write, not for the read behind it
            drop(answered);
            let outcome = match sent {
                Sent::Done(note_id) => Outcome::Done(note_id),
                Sent::Refused(text) => Outcome::Refused(text),
                Sent::Unknown(text) => Outcome::Unknown(match &call.write {
                    ForgeWrite::Comment { .. } => format!(
                        "{text}. The comment may have arrived: check !{number} before you post \
                         it again"
                    ),
                    ForgeWrite::Resolve { .. } | ForgeWrite::Delete { .. } => text,
                }),
            };
            let threads = match outcome {
                Outcome::Refused(_) => None,
                Outcome::Done(_) | Outcome::Unknown(_) => {
                    Some(threads::load(&http, &call.from.project, number, &call.diff_refs).await)
                }
            };
            (outcome, threads)
        }
        Err(text) => (Outcome::Refused(text), None),
    };

    let error = match (&outcome, &threads) {
        (Outcome::Refused(text) | Outcome::Unknown(text), _) | (_, Some(Err(text))) => {
            Some(text.as_str())
        }
        _ => None,
    };
    log_call(&call.from, action, Some(number), started, error);
    PostReply { outcome, threads }
}

async fn write(http: &Http, call: &PostCall, git: &Git) -> Sent {
    let discussions = discussions_path(&call.from.project, call.number);
    let thread_gone = format!("This thread is no longer on {}", host(http.url()));
    let note_gone = format!("This comment is no longer on {}", host(http.url()));
    match &call.write {
        ForgeWrite::Resolve { thread_id, on } => {
            let path = format!("{discussions}/{thread_id}?resolved={on}");
            let permission = "Merge Request: Update";
            http.send(Method::PUT, &path, None, permission, &thread_gone)
                .await
        }
        ForgeWrite::Delete { thread_id, note_id } => {
            let path = format!("{discussions}/{thread_id}/notes/{note_id}");
            let permission = "Merge Request: Delete";
            http.send(Method::DELETE, &path, None, permission, &note_gone)
                .await
        }
        ForgeWrite::Comment { draft, old_path } => {
            let body = match comment(git, call, draft, old_path.as_deref()).await {
                Ok(body) => body,
                Err(text) => return Sent::Refused(text),
            };
            let (method, path, permission, missing) = match &draft.anchor {
                Anchor::Edit { thread_id, note_id } => (
                    Method::PUT,
                    format!("{discussions}/{thread_id}/notes/{note_id}"),
                    "Merge Request: Update",
                    note_gone,
                ),
                Anchor::Reply { thread_id } => (
                    Method::POST,
                    format!("{discussions}/{thread_id}/notes"),
                    "Merge Request: Create",
                    thread_gone,
                ),
                Anchor::Line { .. } | Anchor::File { .. } | Anchor::General => (
                    Method::POST,
                    discussions,
                    "Merge Request: Create",
                    missing_mr(&call.from.project, call.number),
                ),
            };
            http.send(method, &path, Some(&body), permission, &missing)
                .await
        }
    }
}

async fn comment(
    git: &Git,
    call: &PostCall,
    draft: &Draft,
    old_path: Option<&str>,
) -> Result<Value, String> {
    let mut comment = json!({ "body": outgoing(draft) });
    match &draft.anchor {
        Anchor::Reply { .. } | Anchor::Edit { .. } | Anchor::General => {}
        Anchor::File { path } => {
            let old_path = old_path.unwrap_or(path);
            comment["position"] = position(&call.diff_refs, "file", old_path, path).into();
        }
        Anchor::Line { path, start, end } => {
            let old_path = old_path.unwrap_or(path);
            let cli = git.cli().ok_or("git not found")?;
            let refs = &call.diff_refs;
            let hunks = hunks(
                &cli,
                &call.repo,
                &refs.base_sha,
                &refs.head_sha,
                old_path,
                path,
            )
            .await?;
            let mut position = position(&call.diff_refs, "text", old_path, path);
            let last = line(&hunks, *end);
            if start != end {
                let range = json!({ "start": line(&hunks, *start), "end": &last });
                position.insert("line_range".into(), range);
            }
            position.extend(last.into_iter().filter(|(key, _)| key != "type"));
            comment["position"] = position.into();
        }
    }
    Ok(comment)
}

fn position(refs: &DiffRefs, kind: &str, old_path: &str, new_path: &str) -> Map<String, Value> {
    [
        ("position_type", kind),
        ("base_sha", &*refs.base_sha),
        ("start_sha", &*refs.start_sha),
        ("head_sha", &*refs.head_sha),
        ("old_path", old_path),
        ("new_path", new_path),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_owned(), value.into()))
    .collect()
}

// from git, not from the shown patch: with whitespace hidden that one pairs other lines
pub(crate) async fn hunks(
    cli: &Cli,
    repo: &Path,
    from: &str,
    to: &str,
    old_path: &str,
    new_path: &str,
) -> Result<Vec<Hunk>, String> {
    let options = [
        "--unified=0",
        // the user's diff.interHunkContext would count unchanged lines as changed
        "--inter-hunk-context=0",
        "-M50%",
        "--diff-algorithm=myers",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        // else a binary file, or one marked "-diff", has no hunks, as if nothing had changed
        "--text",
    ];
    // without the old path git doesn't see a rename
    let diff = diff(cli, repo, &options, from, to, &[old_path, new_path]).await?;
    Ok(diff.lines().filter_map(hunk).collect())
}

pub(crate) async fn diff(
    cli: &Cli,
    repo: &Path,
    options: &[&str],
    from: &str,
    to: &str,
    paths: &[&str],
) -> Result<String, String> {
    // they can come from the draft file, and git would read "--output=x" as an option
    if !(is_sha(from) && is_sha(to)) {
        return Err("git: not a commit id".into());
    }
    let mut args = argv(&["--literal-pathspecs", "diff"]);
    args.extend(argv(options));
    args.extend(argv(&[from, to, "--"]));
    args.extend(argv(paths));
    let output = cli.run(repo, args, &[]).await?;
    Ok(String::from_utf8_lossy(&output).into_owned())
}

// "@@ -a,b +c,d @@", a count of 1 is left out
fn hunk(header: &str) -> Option<Hunk> {
    let (old, rest) = header.strip_prefix("@@ -")?.split_once(" +")?;
    let (new, _) = rest.split_once(" @@")?;
    let range = |text: &str| -> Option<(u32, u32)> {
        let (start, count) = text.split_once(',').unwrap_or((text, "1"));
        Some((start.parse().ok()?, count.parse().ok()?))
    };
    Some([range(old)?, range(new)?])
}

// GitLab wants both numbers of an unchanged line, and one number and its side of a changed one
fn line(hunks: &[Hunk], at: LineRef) -> Map<String, Value> {
    let (side, own, other) = match at.side {
        LineSide::Old => ("old", "old_line", "new_line"),
        LineSide::New => ("new", "new_line", "old_line"),
    };
    let mut line = Map::from_iter([(own.to_owned(), at.line.into())]);
    match counterpart(hunks, at) {
        Some(number) => line.insert(other.into(), number.into()),
        None => line.insert("type".into(), side.into()),
    };
    line
}
