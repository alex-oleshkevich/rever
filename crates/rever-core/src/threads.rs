use std::sync::Arc;

use rever_model::{
    Anchor, DiffRefs, Forge, LineRef, LineSide, Note, Spot, Thread, ThreadList, ThreadSource,
};
use serde_json::Value;
use tokio::task::spawn_blocking;

use crate::{
    forge::{Http, account_url, cut, host, not_gitlab},
    github,
    markdown::shown,
    mr::{is_sha, mr_answer, text},
};

pub(crate) async fn load(
    http: &Http,
    project: &str,
    number: u64,
    refs: &DiffRefs,
) -> Result<ThreadList, String> {
    if http.forge() == Forge::GitHub {
        return github::threads(http, project, number, refs).await;
    }
    let (list, _) = load_with_verdict(http, project, number, refs).await?;
    Ok(list)
}

// and whether you asked for changes and haven't approved since
pub(crate) async fn load_with_verdict(
    http: &Http,
    project: &str,
    number: u64,
    refs: &DiffRefs,
) -> Result<(ThreadList, bool), String> {
    let path = discussions_path(project, number);
    let (user, discussions) =
        tokio::try_join!(http.get("/user"), http.get_all(&path)).map_err(text)?;

    let server = host(http.url());
    // without User: Read nothing is marked as the user's own
    let me = user
        .known(&server)
        .map_err(text)?
        .and_then(|user| user["id"].as_u64());
    let discussions = mr_answer(discussions, project, number)?;

    let project_url = format!("{}/{project}", account_url(http.url()));
    let refs = refs.clone();
    let read = move || {
        let threads = read_threads(&discussions, &refs, &project_url)?;
        Some((threads, asked_for_changes(&discussions, me)))
    };
    let (threads, asked) = spawn_blocking(read)
        .await
        .ok()
        .flatten()
        .ok_or_else(|| text(not_gitlab(&server)))?;
    let threads = threads.into();
    Ok((ThreadList { me, threads }, asked))
}

// your last verdict in GitLab's own notes; the reviewer state loses it with your first draft note
fn asked_for_changes(discussions: &Value, me: Option<u64>) -> bool {
    discussions
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|discussion| discussion["notes"].get(0))
        .filter(|note| note["system"] == true && note["author"]["id"].as_u64() == me)
        .fold(false, |asked, note| match note["body"].as_str() {
            Some("requested changes") => true,
            Some("approved this merge request") => false,
            _ => asked,
        })
}

pub(crate) fn discussions_path(project: &str, number: u64) -> String {
    let project = project.replace('/', "%2F");
    format!("/projects/{project}/merge_requests/{number}/discussions")
}

// None: not GitLab's discussions
fn read_threads(
    discussions: &Value,
    refs: &DiffRefs,
    project_url: &str,
) -> Option<Vec<Arc<Thread>>> {
    let mut threads = Vec::new();
    for discussion in discussions.as_array()? {
        let thread_id = discussion["id"].as_str()?;
        // it goes into a request path
        if !is_sha(thread_id) {
            return None;
        }

        let notes = discussion["notes"].as_array()?;
        let notes = notes.iter().filter(|note| note["system"] != true);
        let notes: Vec<&Value> = notes.collect();
        let Some(first) = notes.first() else {
            continue;
        };

        let mut resolvable = notes
            .iter()
            .filter(|note| note["resolvable"] == true)
            .peekable();
        let resolved = resolvable
            .peek()
            .is_some()
            .then(|| resolvable.all(|note| note["resolved"] == true));

        threads.push(Arc::new(Thread {
            thread_id: thread_id.into(),
            source: ThreadSource::Discussion,
            spot: spot(&first["position"], refs),
            resolved,
            can_resolve: resolved.is_some(),
            notes: notes
                .iter()
                .map(|note| read_note(note, project_url))
                .collect::<Option<_>>()?,
        }));
    }
    Some(threads)
}

fn read_note(note: &Value, project_url: &str) -> Option<Note> {
    let author = &note["author"];
    let name = author["name"]
        .as_str()
        .or_else(|| author["username"].as_str());
    let body = note["body"].as_str().unwrap_or_default();
    Some(Note {
        note_id: note["id"].as_u64()?,
        author_id: author["id"].as_u64()?,
        author: cut(name.unwrap_or_default()).into(),
        internal: note["internal"] == true || note["confidential"] == true,
        shown: shown(body, project_url, Forge::GitLab),
        body: body.into(),
    })
}

fn spot(position: &Value, refs: &DiffRefs) -> Spot {
    let path = position["new_path"]
        .as_str()
        .or_else(|| position["old_path"].as_str());
    let Some(path) = path else {
        return Spot::General;
    };

    // GitLab's own rule for outdated: all three, not only the head
    let same = |key: &str, sha: &str| position[key] == sha;
    let current = same("base_sha", &refs.base_sha)
        && same("start_sha", &refs.start_sha)
        && same("head_sha", &refs.head_sha);

    let anchor = anchor(position, path.into());
    if current {
        Spot::Diff(anchor)
    } else {
        Spot::Outdated(anchor)
    }
}

pub(crate) fn anchor(position: &Value, path: Arc<str>) -> Anchor {
    let end = line_ref(position, LineSide::New).or_else(|| line_ref(position, LineSide::Old));
    let Some(end) = end else {
        return Anchor::File { path };
    };

    let start = &position["line_range"]["start"];
    let old_start = (start["type"] == "old")
        .then(|| line_ref(start, LineSide::Old))
        .flatten();
    let start = old_start
        .or_else(|| line_ref(start, LineSide::New))
        .or_else(|| line_ref(start, LineSide::Old))
        .unwrap_or(end);
    Anchor::Line { path, start, end }
}

fn line_ref(value: &Value, side: LineSide) -> Option<LineRef> {
    let key = match side {
        LineSide::Old => "old_line",
        LineSide::New => "new_line",
    };
    let line = u32::try_from(value[key].as_u64()?).ok()?;
    Some(LineRef { side, line })
}
