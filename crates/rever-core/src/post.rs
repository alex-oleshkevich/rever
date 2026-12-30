use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use reqwest::Method;
use rever_model::{
    Anchor, DiffRefs, Draft, Forge, ForgeWrite, Hunk, LineRef, LineSide, Outcome, PostCall,
    PostReply, ThreadList, counterpart, outgoing,
};
use serde_json::{Map, Value, json};
use tokio::{sync::oneshot, time::sleep};

use crate::{
    forge::{Http, Sent, host},
    git::{Cli, Git, argv},
    github,
    moves::{Names, old_path},
    mr::{connect, is_sha, log_call, missing_mr},
    submit,
    threads::{self, discussions_path},
    tokens::Tokens,
};

// GitHub's list is read this long after an answer that was lost
pub(crate) const LOST_PAUSE: Duration = Duration::from_secs(2);
const LISTED_TRIES: u32 = 3;
const LISTED_PAUSE: Duration = Duration::from_secs(1);

pub(crate) async fn run(
    call: PostCall,
    // all of the review as saved, the one that goes included
    drafts: &[Draft],
    git: Git,
    tokens: Tokens,
    uploads: PathBuf,
    answered: oneshot::Sender<()>,
) -> PostReply {
    let forge = call.from.account.forge;
    let action = match &call.write {
        ForgeWrite::Comment { draft, .. } => match draft.anchor {
            Anchor::Reply { .. } => "reply",
            Anchor::Edit { .. } => "edit",
            Anchor::Line { .. } | Anchor::File { .. } | Anchor::General => "comment",
        },
        ForgeWrite::Resolve { .. } => "resolve",
        ForgeWrite::Delete { .. } => "delete",
        ForgeWrite::Submit {
            drafts,
            browser,
            verdict,
        } => {
            let carried = submit::Carried {
                drafts,
                browser,
                verdict: *verdict,
            };
            let (outcome, threads) =
                submit::run(&call, carried, &git, tokens, &uploads, answered).await;
            return PostReply { outcome, threads };
        }
    };
    let number = call.number;
    let started = Instant::now();

    let (outcome, threads) = match connect(&call.from, tokens).await {
        Ok((_, http)) => {
            let checked = if let ForgeWrite::Comment { draft, .. } = &call.write
                && !matches!(draft.anchor, Anchor::Edit { .. })
            {
                submit::before_comment(&http, &call, draft, drafts, &uploads).await
            } else {
                Ok(())
            };
            match checked {
                Err(end) => end,
                Ok(()) => {
                    let sent = match forge {
                        Forge::GitLab => write(&http, &call, &git).await,
                        Forge::GitHub => github::write(&http, &call).await,
                    };
                    // quitting waits for the write, not for the read behind it
                    drop(answered);
                    let outcome = match sent {
                        Sent::Done(note_id) => Outcome::Done(note_id),
                        Sent::Refused(text) | Sent::Invalid(text) => Outcome::Refused(text),
                        Sent::Unknown(text) | Sent::Failed(text) => {
                            Outcome::Unknown(match &call.write {
                                ForgeWrite::Comment { .. } => format!(
                                    "{text}. The comment may have arrived: check {} before you post \
                                     it again",
                                    forge.mr_name(number)
                                ),
                                ForgeWrite::Resolve { .. }
                                | ForgeWrite::Delete { .. }
                                | ForgeWrite::Submit { .. } => text,
                            })
                        }
                    };
                    let threads = match outcome {
                        Outcome::Refused(_) => None,
                        Outcome::Done(_)
                        | Outcome::Unknown(_)
                        | Outcome::Moved
                        | Outcome::Changed
                        | Outcome::Missing(..)
                        | Outcome::Partly(_) => Some(listed(&http, &call, &outcome).await),
                    };
                    (outcome, threads)
                }
            }
        }
        Err(text) => (Outcome::Refused(text), None),
    };

    let error = failure_of(&outcome, &threads);
    log_call(&call.from, action, Some(number), started, error);
    PostReply { outcome, threads }
}

async fn listed(http: &Http, call: &PostCall, outcome: &Outcome) -> Result<ThreadList, String> {
    let read = || threads::load(http, &call.from.project, call.number, &call.diff_refs);
    // a comment that GitHub's list doesn't have yet would be posted a second time by you
    let comment = call.from.account.forge == Forge::GitHub
        && matches!(call.write, ForgeWrite::Comment { .. });
    if comment && matches!(outcome, Outcome::Unknown(_)) {
        sleep(LOST_PAUSE).await;
    }
    let mut list = read().await?;
    if comment && let Outcome::Done(Some(note_id)) = *outcome {
        for _ in 0..LISTED_TRIES {
            let mut notes = list.threads.iter().flat_map(|thread| &thread.notes);
            if notes.any(|note| note.note_id == note_id) {
                break;
            }
            sleep(LISTED_PAUSE).await;
            list = read().await?;
        }
    }
    Ok(list)
}

pub(crate) fn failure_of<'a>(
    outcome: &'a Outcome,
    threads: &'a Option<Result<ThreadList, String>>,
) -> Option<&'a str> {
    match (outcome, threads) {
        (Outcome::Refused(text) | Outcome::Unknown(text) | Outcome::Partly(text), _)
        | (_, Some(Err(text))) => Some(text.as_str()),
        _ => None,
    }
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
        ForgeWrite::Comment { draft, .. } => {
            let refs = &call.diff_refs;
            let body = match comment(git, &call.repo, refs, draft, "body").await {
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
                    missing_mr(call.from.account.forge, &call.from.project, call.number),
                ),
            };
            http.send(method, &path, Some(&body), permission, &missing)
                .await
        }
        // `run` hands a submit over before it comes here
        ForgeWrite::Submit { .. } => Sent::Refused("A submit isn't a single write".into()),
    }
}

// key: "body" for a comment, "note" for a draft note
pub(crate) async fn comment(
    git: &Git,
    repo: &Path,
    refs: &DiffRefs,
    draft: &Draft,
    key: &str,
) -> Result<Value, String> {
    let mut comment = json!({});
    comment[key] = outgoing(Forge::GitLab, draft).into();
    match &draft.anchor {
        Anchor::Reply { .. } | Anchor::Edit { .. } | Anchor::General => {}
        Anchor::File { path } => {
            let cli = git.cli(repo).ok_or("git not found")?;
            // the version can be gone from here, and few files were renamed
            let old_path = old_path(&cli, repo, refs, path, &mut Names::new())
                .await
                .unwrap_or_else(|_| path.to_string());
            comment["position"] = position(refs, "file", &old_path, path).into();
        }
        Anchor::Line { path, start, end } => {
            let cli = git.cli(repo).ok_or("git not found")?;
            // of the draft's own version: a later push can undo the rename
            let old_path = old_path(&cli, repo, refs, path, &mut Names::new()).await?;
            let hunks = hunks(&cli, repo, &refs.base_sha, &refs.head_sha, &old_path, path).await?;
            let mut position = position(refs, "text", &old_path, path);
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

pub(crate) async fn hunks(
    cli: &Cli,
    repo: &Path,
    from: &str,
    to: &str,
    old_path: &str,
    new_path: &str,
) -> Result<Vec<Hunk>, String> {
    let diff = file_diff(cli, repo, from, to, old_path, new_path, 0).await?;
    Ok(diff.lines().filter_map(hunk).collect())
}

// from git, not from the shown patch: with whitespace hidden that one pairs other lines
pub(crate) async fn file_diff(
    cli: &Cli,
    repo: &Path,
    from: &str,
    to: &str,
    old_path: &str,
    new_path: &str,
    context: u32,
) -> Result<String, String> {
    let context = format!("--unified={context}");
    let options = [
        &*context,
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
    diff(cli, repo, &options, from, to, &[old_path, new_path]).await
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
    // git can be set to print an empty context line without its sign
    let mut args = argv(&[
        "--literal-pathspecs",
        "-c",
        "diff.suppressBlankEmpty=false",
        "diff",
    ]);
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
