use std::{
    cmp::Reverse,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use reqwest::{Method, StatusCode, Url, header::HeaderMap};
use rever_model::{
    AccountError, Anchor, DiffRefs, Forge, ForgeWrite, LACKS_PERMISSION, LineRef, LineSide, Mr,
    MrInfo, MrState, Note, PostCall, Push, Spot, Thread, ThreadList, ThreadSource, display_lines,
    is_project_of, outgoing, project_path,
};
use serde_json::{Value, json};
use tokio::task::{JoinSet, spawn_blocking};

use crate::{
    forge::{
        Answer, Http, PAGE_LIMIT, PAGES_LIMIT, Sent, account_url, cut, failed, forbidden,
        header_number, host, parse_version, rate_limited, unlike,
    },
    markdown::shown,
    mr::{is_sha, lacks, missing_mr, moved, mr_info, no_project, text, written_at},
};

const SHOWN_PUSHES: usize = 30;

// the branch that a pull request comes from
pub(crate) struct Head {
    // None: the fork is gone
    repository: Option<String>,
    branch: String,
    // `base.sha`, a commit of the target branch and not the merge base
    target_sha: String,
    opened_at: String,
}

pub(crate) struct Pull {
    pub(crate) diff_refs: DiffRefs,
    pub(crate) mr: MrInfo,
    pub(crate) head: Head,
}

pub(crate) async fn read_pull(http: &Http, project: &str, number: u64) -> Result<Pull, String> {
    let server = host(http.url());
    let strange = || text(unlike(Forge::GitHub, &server));

    let path = format!("/repos/{project}/pulls/{number}");
    let pull = read(http, &path, "Pull requests: Read", project, number).await?;
    let (Some(head_sha), Some(base_sha)) = (sha(&pull["head"]), sha(&pull["base"])) else {
        return Err(strange());
    };

    // `base.sha` is a commit of the target branch: the diff starts at the merge base.
    // Page 2, since the first one carries the files with their patches
    let path = format!("/repos/{project}/compare/{base_sha}...{head_sha}?per_page=1&page=2");
    let compared = read(http, &path, "Contents: Read", project, number).await?;
    let merge_base: Arc<str> = sha(&compared["merge_base_commit"])
        .ok_or_else(strange)?
        .into();

    let head = Head {
        repository: pull["head"]["repo"]["full_name"]
            .as_str()
            .map(str::to_owned),
        branch: pull["head"]["ref"].as_str().unwrap_or_default().to_owned(),
        target_sha: base_sha.to_owned(),
        opened_at: pull["created_at"].as_str().unwrap_or_default().to_owned(),
    };

    // a target branch that moves is no new push, so `base.sha` is in neither
    let diff_refs = DiffRefs {
        base_sha: merge_base.clone(),
        start_sha: merge_base,
        head_sha: head_sha.into(),
    };
    let state = if pull["merged"] == true {
        MrState::Merged
    } else if pull["state"] == "closed" {
        MrState::Closed
    } else if pull["draft"] == true {
        MrState::Draft
    } else {
        MrState::Open
    };
    let mr = mr_info(
        Forge::GitHub,
        pull["title"].as_str().unwrap_or_default(),
        state,
        login(&pull["user"]),
        pull["body"].as_str().unwrap_or_default(),
        format!("{}/{project}", account_url(http.url())).into(),
    )
    .await;
    Ok(Pull {
        diff_refs,
        mr,
        head,
    })
}

// newest first
pub(crate) async fn pushes(
    http: &Http,
    project: &str,
    head: &Head,
    refs: &DiffRefs,
) -> Result<Vec<Push>, String> {
    let server = host(http.url());
    let strange = || text(unlike(Forge::GitHub, &server));
    let Some(repository) = &head.repository else {
        return Ok(Vec::new());
    };
    // it goes into a request path
    let repository = project_path(repository)
        .filter(|path| is_project_of(Forge::GitHub, path))
        .ok_or_else(strange)?;

    let mut url = http.url().clone();
    url.query_pairs_mut()
        .append_pair("ref", &format!("refs/heads/{}", head.branch))
        .append_pair("per_page", "100");
    let query = url.query().unwrap_or_default();
    let path = format!("/repos/{repository}/activity?{query}");
    let activity = match http.get(&path).await.map_err(text)? {
        Answer::Found(Value::Array(entries)) => entries,
        Answer::Found(_) => return Err(strange()),
        Answer::NoPermission => return Err(lacks("Contents: Read")),
        Answer::NotFound => {
            return Err(format!("{server} doesn't list the pushes of {repository}"));
        }
        Answer::Moved => return Err(moved(repository)),
    };

    let mut pushed: Vec<(&str, &str)> = activity
        .iter()
        .filter_map(|entry| {
            let after = entry["after"].as_str().filter(|after| is_sha(after))?;
            let at = entry["timestamp"].as_str().unwrap_or_default();
            // all zeros is a deleted branch
            after
                .bytes()
                .any(|byte| byte != b'0')
                .then_some((after, at))
        })
        // newer ones came after a merge, or this very moment
        .skip_while(|&(after, _)| after != &*refs.head_sha)
        .collect();
    // a deleted branch that was restored lists its head again
    pushed.dedup_by(|older, kept| {
        let same = older.0 == kept.0;
        if same {
            *kept = *older;
        }
        same
    });
    // those since the opening, and the head that it was opened with; both times are UTC
    let since = pushed
        .iter()
        .take_while(|&&(_, at)| at > head.opened_at.as_str())
        .count();
    pushed.truncate(since + 1);

    let count = u32::try_from(pushed.len()).unwrap_or_default();
    let mut numbered = (1..=count).rev().zip(pushed).take(SHOWN_PUSHES);
    // the newest is the shown one, whose merge base is known
    let Some((number, (_, at))) = numbered.next() else {
        return Ok(Vec::new());
    };
    let newest = listed_push(number, at, refs.base_sha.clone(), refs.head_sha.clone());
    let mut pushes = vec![newest];

    let mut compared = JoinSet::new();
    for (number, (after, at)) in numbered {
        let base = &head.target_sha;
        let path = format!("/repos/{project}/compare/{base}...{after}?per_page=1&page=2");
        let (http, project) = (http.clone(), project.to_owned());
        let (at, head_sha) = (at.to_owned(), Arc::<str>::from(after));
        compared.spawn(async move {
            let merge_base = merge_base(&http, &path, &project).await?;
            Ok::<_, String>(
                merge_base.map(|merge_base| listed_push(number, &at, merge_base, head_sha)),
            )
        });
    }
    while let Some(done) = compared.join_next().await {
        let done = done.map_err(|_| format!("Couldn't reach {server}: internal error"))?;
        pushes.extend(done?);
    }
    pushes.sort_by_key(|push| Reverse(push.number));
    Ok(pushes)
}

// None: the commit is gone, so there is nothing to compare
async fn merge_base(http: &Http, path: &str, project: &str) -> Result<Option<Arc<str>>, String> {
    match http.get(path).await.map_err(text)? {
        Answer::Found(compared) => match sha(&compared["merge_base_commit"]) {
            Some(merge_base) => Ok(Some(merge_base.into())),
            None => Err(text(unlike(Forge::GitHub, &host(http.url())))),
        },
        Answer::NoPermission => Err(lacks("Contents: Read")),
        Answer::NotFound => Ok(None),
        Answer::Moved => Err(moved(project)),
    }
}

fn listed_push(number: u32, at: &str, merge_base: Arc<str>, head_sha: Arc<str>) -> Push {
    Push {
        number,
        at: written_at(at),
        diff_refs: DiffRefs {
            base_sha: merge_base.clone(),
            start_sha: merge_base,
            head_sha,
        },
    }
}

async fn read(
    http: &Http,
    path: &str,
    permission: &str,
    project: &str,
    number: u64,
) -> Result<Value, String> {
    match http.get(path).await.map_err(text)? {
        Answer::Found(value) => Ok(value),
        Answer::NoPermission => Err(lacks(permission)),
        Answer::NotFound => Err(missing_mr(Forge::GitHub, project, number)),
        Answer::Moved => Err(moved(project)),
    }
}

// it goes into a request path and to git
fn sha(commit: &Value) -> Option<&str> {
    commit["sha"].as_str().filter(|sha| is_sha(sha))
}

// `ghost` is GitHub's own name for a deleted account
fn login(user: &Value) -> &str {
    user["login"].as_str().unwrap_or("ghost")
}

// review requested, mine, all open
pub(crate) async fn list(http: &Http, project: &str) -> Result<[Vec<Mr>; 3], String> {
    let server = host(http.url());
    let (owner, name) = project.split_once('/').unwrap_or_default();
    let search =
        |filter: &str| format!("repo:{project} is:pr is:open {filter}:@me sort:updated-desc");
    let variables = json!({
        "requested": search("review-requested"),
        "mine": search("author"),
        "owner": owner,
        "name": name,
    });
    // a renamed repository must not answer: the searches for its old name may find nothing
    let query = "
        query($requested: String!, $mine: String!, $owner: String!, $name: String!) {
          requested: search(type: ISSUE, query: $requested, first: 100) { nodes { ...pr } }
          mine: search(type: ISSUE, query: $mine, first: 100) { nodes { ...pr } }
          repository(owner: $owner, name: $name, followRenames: false) {
            pullRequests(states: OPEN, first: 100, orderBy: {field: UPDATED_AT, direction: DESC}) {
              nodes { ...pr }
            }
          }
        }
        fragment pr on PullRequest { number title author { login } }";
    let (data, _) = http
        .graphql(query, variables, "Pull requests: Read")
        .await
        .map_err(text)?;
    if data["repository"].is_null() {
        return Err(no_project(project, &server));
    }

    let group = |found: &Value| {
        pull_requests(&found["nodes"]).ok_or_else(|| text(unlike(Forge::GitHub, &server)))
    };
    Ok([
        group(&data["requested"])?,
        group(&data["mine"])?,
        group(&data["repository"]["pullRequests"])?,
    ])
}

// None: not GitHub's list
fn pull_requests(nodes: &Value) -> Option<Vec<Mr>> {
    nodes
        .as_array()?
        .iter()
        // one that your account can't see
        .filter(|node| !node.is_null())
        .map(|node| {
            Some(Mr {
                number: node["number"].as_u64()?,
                title: cut(node["title"].as_str().unwrap_or_default()).into(),
                author: cut(login(&node["author"])).into(),
            })
        })
        .collect()
}

pub(crate) async fn threads(
    http: &Http,
    project: &str,
    number: u64,
    refs: &DiffRefs,
) -> Result<ThreadList, String> {
    let server = host(http.url());
    let strange = || text(unlike(Forge::GitHub, &server));
    let (owner, name) = project.split_once('/').unwrap_or_default();
    let permission = "Pull requests: Read";

    let fragments = "
        fragment notes on PullRequestReviewCommentConnection {
          pageInfo { hasNextPage endCursor }
          nodes { fullDatabaseId body state author { ...who } }
        }
        fragment who on Actor { login ... on User { databaseId } }";
    let query = "
        query($owner: String!, $name: String!, $number: Int!, $threads: String, $comments: String,
            $reviews: String) {
          viewer { databaseId }
          repository(owner: $owner, name: $name, followRenames: false) {
            pullRequest(number: $number) {
              headRefOid
              reviewThreads(first: 100, after: $threads) {
                pageInfo { hasNextPage endCursor }
                nodes {
                  id isResolved isOutdated viewerCanResolve viewerCanUnresolve
                  path subjectType diffSide startDiffSide line startLine originalLine
                  originalStartLine
                  comments(first: 100) { ...notes }
                }
              }
              comments(first: 100, after: $comments) {
                pageInfo { hasNextPage endCursor }
                nodes { fullDatabaseId body createdAt author { ...who } }
              }
              reviews(first: 100, after: $reviews,
                  states: [APPROVED, CHANGES_REQUESTED, COMMENTED, DISMISSED]) {
                pageInfo { hasNextPage endCursor }
                nodes { fullDatabaseId body submittedAt author { ...who } }
              }
            }
          }
        }";
    let query = [query, fragments].concat();
    let rest = "
        query($id: ID!, $after: String) {
          node(id: $id) {
            ... on PullRequestReviewThread { comments(first: 100, after: $after) { ...notes } }
          }
        }";
    let rest = [rest, fragments].concat();

    // both queries share one limit of requests and of bytes: what was read by then is shown
    let (mut requests, mut size) = (0, 0);
    let (mut review_threads, mut comments, mut reviews) = (Vec::new(), Vec::new(), Vec::new());
    let (mut threads_at, mut comments_at, mut reviews_at) = (Value::Null, Value::Null, Value::Null);
    let mut same_head = true;
    let me = loop {
        let variables = json!({
            "owner": owner,
            "name": name,
            "number": number,
            "threads": threads_at,
            "comments": comments_at,
            "reviews": reviews_at,
        });
        let (mut data, read) = http
            .graphql(&query, variables, permission)
            .await
            .map_err(text)?;
        requests += 1;
        size += read;
        if data["repository"]["pullRequest"].is_null() {
            return Err(missing_mr(Forge::GitHub, project, number));
        }
        let me = data["viewer"]["databaseId"].as_u64();
        let pull = &mut data["repository"]["pullRequest"];
        same_head &= pull["headRefOid"] == *refs.head_sha;

        let found = pull.get_mut("reviewThreads");
        let more_threads = page(found, &mut review_threads, &mut threads_at).ok_or_else(strange)?;
        let found = pull.get_mut("comments");
        let more_comments = page(found, &mut comments, &mut comments_at).ok_or_else(strange)?;
        // GitHub may answer no list of reviews at all
        let more_reviews = !pull["reviews"].is_null()
            && page(pull.get_mut("reviews"), &mut reviews, &mut reviews_at).ok_or_else(strange)?;

        let more = more_threads || more_comments || more_reviews;
        if !more || requests >= PAGE_LIMIT || size > PAGES_LIMIT {
            break me;
        }
    };

    let mut noted = Vec::with_capacity(review_threads.len());
    for mut thread in review_threads {
        let mut notes = Vec::new();
        let mut after = Value::Null;
        let found = thread.get_mut("comments");
        let mut more = page(found, &mut notes, &mut after).ok_or_else(strange)?;
        while more && requests < PAGE_LIMIT && size <= PAGES_LIMIT {
            let variables = json!({ "id": thread["id"], "after": after });
            let (mut data, read) = http
                .graphql(&rest, variables, permission)
                .await
                .map_err(text)?;
            requests += 1;
            size += read;
            // deleted in between
            if data["node"].is_null() {
                break;
            }
            let found = data
                .get_mut("node")
                .and_then(|node| node.get_mut("comments"));
            more = page(found, &mut notes, &mut after).ok_or_else(strange)?;
        }
        noted.push((thread, notes));
    }

    let project_url = format!("{}/{project}", account_url(http.url()));
    let read = move || read_threads(&noted, &comments, &reviews, same_head, &project_url);
    let threads = spawn_blocking(read)
        .await
        .ok()
        .flatten()
        .ok_or_else(strange)?;
    Ok(ThreadList {
        me,
        threads: threads.into(),
    })
}

// whether a page is left, or None for what isn't a list of GitHub's
pub(crate) fn page(
    list: Option<&mut Value>,
    nodes: &mut Vec<Value>,
    cursor: &mut Value,
) -> Option<bool> {
    let list = list?;
    let Value::Array(found) = list.get_mut("nodes")?.take() else {
        return None;
    };
    // a `null` is one that your account can't see
    nodes.extend(found.into_iter().filter(|node| !node.is_null()));

    let info = &list["pageInfo"];
    // a list that has ended keeps its last cursor, or it would start again
    if info["endCursor"].is_string() {
        *cursor = info["endCursor"].clone();
    }
    info["hasNextPage"].as_bool()
}

// None: not GitHub's answer
fn read_threads(
    review_threads: &[(Value, Vec<Value>)],
    comments: &[Value],
    reviews: &[Value],
    same_head: bool,
    project_url: &str,
) -> Option<Vec<Arc<Thread>>> {
    let comments = comments.iter().map(|entry| {
        let at = entry["createdAt"].as_str();
        (at, "comment", ThreadSource::Conversation, entry)
    });
    // an approval without a word has no summary
    let summaries = reviews
        .iter()
        .filter(|entry| !entry["body"].as_str().unwrap_or_default().trim().is_empty())
        .map(|entry| {
            let at = entry["submittedAt"].as_str();
            (at, "review", ThreadSource::Summary, entry)
        });
    let mut said: Vec<_> = comments.chain(summaries).collect();
    // both are UTC in one format, so the strings compare
    said.sort_by_key(|&(at, ..)| at);

    let mut threads = Vec::new();
    for (_, kind, source, entry) in said {
        let Some(note) = read_note(entry, project_url)? else {
            continue;
        };
        threads.push(Arc::new(Thread {
            thread_id: format!("{kind}-{}", note.note_id).into(),
            source,
            spot: Spot::General,
            resolved: None,
            can_resolve: false,
            notes: vec![note],
        }));
    }

    for (thread, entries) in review_threads {
        let mut notes = Vec::new();
        // a pending one is yours, in a review that you started in the browser
        for entry in entries.iter().filter(|entry| entry["state"] != "PENDING") {
            notes.extend(read_note(entry, project_url)?);
        }
        if notes.is_empty() {
            continue;
        }

        let resolved = thread["isResolved"] == true;
        let right = if resolved {
            "viewerCanUnresolve"
        } else {
            "viewerCanResolve"
        };
        threads.push(Arc::new(Thread {
            thread_id: thread["id"].as_str()?.into(),
            source: ThreadSource::Review,
            spot: spot(thread, same_head)?,
            resolved: Some(resolved),
            can_resolve: thread[right] == true,
            notes,
        }));
    }
    Some(threads)
}

// a `BigInt`, which GitHub sends as a string
pub(crate) fn database_id(entry: &Value) -> Option<u64> {
    entry["fullDatabaseId"].as_str()?.parse().ok()
}

// Some(None): an entry without an id, which is left out
fn read_note(entry: &Value, project_url: &str) -> Option<Option<Note>> {
    if entry["fullDatabaseId"].is_null() {
        return Some(None);
    }
    let body = entry["body"].as_str().unwrap_or_default();
    Some(Some(Note {
        note_id: database_id(entry)?,
        // a bot and a deleted account have none
        author_id: entry["author"]["databaseId"].as_u64().unwrap_or_default(),
        author: cut(login(&entry["author"])).into(),
        internal: false,
        shown: shown(body, project_url, Forge::GitHub),
        body: body.into(),
    }))
}

// `line` counts in the pull request's newest head, which isn't the shown one after a push
fn spot(thread: &Value, same_head: bool) -> Option<Spot> {
    let path: Arc<str> = thread["path"].as_str()?.into();
    let file = thread["subjectType"] == "FILE";
    let current = same_head && thread["isOutdated"] != true && (file || thread["line"].is_u64());
    let (end_key, start_key) = if current {
        ("line", "startLine")
    } else {
        ("originalLine", "originalStartLine")
    };

    let number = |key: &str| -> Option<u32> { thread[key].as_u64()?.try_into().ok() };
    let side = |key: &str| -> Option<LineSide> {
        match thread[key].as_str()? {
            "LEFT" => Some(LineSide::Old),
            "RIGHT" => Some(LineSide::New),
            _ => None,
        }
    };
    let anchor = match number(end_key).filter(|_| !file) {
        None => Anchor::File { path },
        Some(line) => {
            let end = LineRef {
                side: side("diffSide")?,
                line,
            };
            let start = number(start_key).map_or(end, |line| LineRef {
                side: side("startDiffSide").unwrap_or(end.side),
                line,
            });
            Anchor::Line { path, start, end }
        }
    };
    Some(if current {
        Spot::Diff(anchor)
    } else {
        Spot::Outdated(anchor)
    })
}

pub(crate) fn side_name(side: LineSide) -> &'static str {
    match side {
        LineSide::Old => "LEFT",
        LineSide::New => "RIGHT",
    }
}

pub(crate) async fn write(http: &Http, call: &PostCall) -> Sent {
    let server = host(http.url());
    let repository = format!("/repos/{}", call.from.project);
    let number = call.number;
    let thread_gone = format!("This thread is no longer on {server}");
    let note_gone = format!("This comment is no longer on {server}");
    let permission = "Pull requests: Read and write";
    // a comment of the conversation has its own path, and its thread id says that it is one
    let comment_path = |thread_id: &str, note_id: u64| {
        let kind = if thread_id.starts_with("comment-") {
            "issues"
        } else {
            "pulls"
        };
        format!("{repository}/{kind}/comments/{note_id}")
    };

    match &call.write {
        ForgeWrite::Resolve { thread_id, on } => {
            let mutation = if *on {
                "resolveReviewThread"
            } else {
                "unresolveReviewThread"
            };
            let query = format!(
                "mutation($id: ID!) {{ {mutation}(input: {{threadId: $id}}) {{ thread {{ id }} }} }}"
            );
            let variables = json!({ "id": &**thread_id });
            // every failure is a refusal: nothing is read then, so the loaded comments stay
            match http.graphql(&query, variables, permission).await {
                Ok((data, _)) if !data[mutation]["thread"].is_null() => Sent::Done(None),
                Ok(_) => Sent::Refused(thread_gone),
                Err(error) => Sent::Refused(text(error)),
            }
        }
        ForgeWrite::Delete { thread_id, note_id } => {
            let path = comment_path(thread_id, *note_id);
            http.send(Method::DELETE, &path, None, permission, &note_gone)
                .await
        }
        ForgeWrite::Comment {
            draft, reply_to, ..
        } => {
            let mut body = json!({ "body": outgoing(Forge::GitHub, draft) });
            let missing = || missing_mr(Forge::GitHub, &call.from.project, number);
            let comments = format!("{repository}/pulls/{number}/comments");
            let (method, path, missing) = match &draft.anchor {
                Anchor::Edit { thread_id, note_id } => {
                    (Method::PATCH, comment_path(thread_id, *note_id), note_gone)
                }
                Anchor::Reply { .. } => {
                    // the loaded list doesn't have the thread
                    let Some(first) = reply_to else {
                        return Sent::Refused(thread_gone);
                    };
                    let path = format!("{comments}/{first}/replies");
                    (Method::POST, path, thread_gone)
                }
                Anchor::General => {
                    let path = format!("{repository}/issues/{number}/comments");
                    (Method::POST, path, missing())
                }
                Anchor::File { path } => {
                    body["commit_id"] = (&*call.diff_refs.head_sha).into();
                    body["path"] = (&**path).into();
                    body["subject_type"] = "file".into();
                    (Method::POST, comments, missing())
                }
                Anchor::Line { path, start, end } => {
                    body["commit_id"] = (&*call.diff_refs.head_sha).into();
                    body["path"] = (&**path).into();
                    body["line"] = end.line.into();
                    body["side"] = side_name(end.side).into();
                    if start != end {
                        body["start_line"] = start.line.into();
                        body["start_side"] = side_name(start.side).into();
                    }
                    (Method::POST, comments, missing())
                }
            };
            http.send(method, &path, Some(&body), permission, &missing)
                .await
        }
        // `post::run` refuses a submit before it comes here
        ForgeWrite::Submit { .. } => Sent::Refused("A submit isn't a single write".into()),
    }
}

// the text of a 403 or a 429 to a write: nothing was stored
pub(crate) fn refused_write(
    server: &str,
    status: StatusCode,
    headers: &HeaderMap,
    answer: &Value,
    permission: &str,
) -> String {
    let error = match refused(server, status, headers, answer) {
        Ok(_) => return lacks(permission),
        Err(error) => error,
    };
    // a locked conversation or an archived repository: only the message says which
    match answer["message"].as_str() {
        Some(message) if error == forbidden(server) => {
            format!("{server} refused this: {}", one_line(message))
        }
        _ => text(error),
    }
}

pub(crate) fn invalid(server: &str, status: StatusCode, answer: &Value) -> String {
    // `Validation Failed` alone says nothing: the reason is in the first entry of `errors`
    let first = &answer["errors"][0];
    let reason = first
        .as_str()
        .or_else(|| first["message"].as_str())
        .map(str::to_owned)
        .or_else(|| {
            let (field, code) = (first["field"].as_str()?, first["code"].as_str()?);
            Some(format!("{field}: {code}"))
        })
        .or_else(|| answer["message"].as_str().map(str::to_owned));
    match reason {
        Some(reason)
            if status == StatusCode::UNPROCESSABLE_ENTITY && reason.contains("pending review") =>
        {
            format!(
                "{server} has a pending review of yours: submit it there, or send this with your \
                 review"
            )
        }
        Some(reason) => format!("{server} refused this: {}", one_line(&reason)),
        None => format!("{server} refused this ({})", status.as_u16()),
    }
}

fn one_line(message: &str) -> String {
    cut(&display_lines(message).replace('\n', " "))
}

pub(crate) async fn check(http: &Http) -> Result<Option<[u16; 3]>, AccountError> {
    let server = host(http.url());
    let (user, headers, _) = http.ask("/user").await?;
    match user {
        Answer::Found(user) if user["login"].is_string() && user["id"].is_u64() => {}
        // a CI job's own token stands for no user
        Answer::NoPermission => return Err(failed(lacks("a token of your user account"))),
        _ => return Err(unlike(Forge::GitHub, &server)),
    }

    // only a classic token lists its scopes: an empty header says nothing
    let scopes = headers
        .get("x-oauth-scopes")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .trim();
    let reads_repositories = scopes
        .split(',')
        .any(|scope| matches!(scope.trim(), "repo" | "public_repo"));
    if !scopes.is_empty() && !reads_repositories {
        return Err(failed(lacks("the scope repo")));
    }

    // only GitHub Enterprise Server has a version to tell
    let api = Url::parse(&http.api()).ok();
    let hosted = api
        .as_ref()
        .and_then(Url::host_str)
        .is_some_and(|name| name == "api.github.com" || name.ends_with(".ghe.com"));
    if hosted {
        return Ok(None);
    }
    Ok(match http.get("/meta").await {
        Ok(Answer::Found(meta)) => meta["installed_version"].as_str().and_then(parse_version),
        _ => None,
    })
}

// a 403 or a 429: the first match counts
pub(crate) fn refused(
    server: &str,
    status: StatusCode,
    headers: &HeaderMap,
    answer: &Value,
) -> Result<Answer, AccountError> {
    let message = answer["message"].as_str().unwrap_or_default();
    if status == StatusCode::TOO_MANY_REQUESTS
        || headers.contains_key("retry-after")
        || spent(headers)
        || message.contains("secondary rate limit")
    {
        return Err(rate_limited(server, wait_secs(headers)));
    }
    // the header's URL is the server's text: it is never shown
    if headers
        .get("x-github-sso")
        .is_some_and(|value| value.as_bytes().starts_with(b"required"))
    {
        return Err(failed(single_sign_on(server)));
    }
    if message.starts_with("Resource not accessible by") {
        return Ok(Answer::NoPermission);
    }
    Err(forbidden(server))
}

// GraphQL says 200 for almost every failure; the first match counts
pub(crate) fn data(
    server: &str,
    headers: &HeaderMap,
    mut answer: Value,
    permission: &str,
) -> Result<Value, AccountError> {
    let data = answer.get_mut("data").map(Value::take).unwrap_or_default();
    let errors = answer["errors"].as_array().map(Vec::as_slice);
    let Some(errors @ [first, ..]) = errors else {
        return if data.is_object() {
            Ok(data)
        } else {
            Err(unlike(Forge::GitHub, server))
        };
    };

    let any = |kind: &str| errors.iter().any(|error| error["type"] == kind);
    let says = |text: &str| {
        errors
            .iter()
            .filter_map(|error| error["message"].as_str())
            .any(|message| message.contains(text))
    };
    if any("RATE_LIMITED") || spent(headers) || says("secondary rate limit") {
        return Err(rate_limited(server, wait_secs(headers)));
    }
    if errors
        .iter()
        .any(|error| error["extensions"]["saml_failure"] == true)
    {
        return Err(failed(single_sign_on(server)));
    }
    if any("INSUFFICIENT_SCOPES") {
        return Err(failed(lacks("the scope repo")));
    }
    // an organization's own rules are FORBIDDEN too, and only their message says which
    if any("FORBIDDEN") && says("Resource not accessible by") {
        return Err(failed(lacks(permission)));
    }
    // the data is usable: what wasn't found is null in it
    if any("NOT_FOUND") {
        return Ok(data);
    }
    let message = first["message"].as_str().unwrap_or_default();
    let answered = answered_with_error(server);
    Err(failed(format!("{answered}{}", one_line(message))))
}

// also how a submit tells that GitHub has something against one draft
pub(crate) fn answered_with_error(server: &str) -> String {
    format!("{server} answered with an error: ")
}

pub(crate) fn single_sign_on(server: &str) -> String {
    format!("{LACKS_PERMISSION}authorize it for the organization's single sign-on on {server}")
}

fn spent(headers: &HeaderMap) -> bool {
    header_number::<u64>(headers, "x-ratelimit-remaining") == Some(0)
}

// the reset is a time of day, and counts only when nothing remains
fn wait_secs(headers: &HeaderMap) -> Option<u64> {
    header_number(headers, "retry-after").or_else(|| {
        let reset =
            header_number::<u64>(headers, "x-ratelimit-reset").filter(|_| spent(headers))?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        Some(reset.saturating_sub(now))
    })
}
