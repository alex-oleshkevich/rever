#![cfg(unix)]

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use rever_core::{
    Anchor, Core, CoreConfig, Draft, DraftInput, ForgeWrite, LineRef, LineSide, Load, PostState,
    ProjectId, Review, ReviewId, Source, Spot, State, Stored, Target, Thread, ThreadSource, UiMsg,
};
use rever_testkit::{Answer, FakeGitLab, MrOrigin, Request, build_mr_origin, own_git};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::time::{sleep, timeout};
use tracing::Level;

// past the 20 s a request may take
const WAIT_SECS: u64 = 30;
const POLL_MILLIS: u64 = 10;
const STALE_SECS: u64 = 1;
const QUIT_MILLIS: u64 = 1800;
const BIG_BODY: usize = 300 * 1024;
const BIG_ANSWER: usize = 14 * 1024 * 1024;
const PAGES_ASKED: usize = 50;
const BIG_PAGES_ASKED: usize = 5;
const LISTED_READS: usize = 4;
const SHOWN_MESSAGE: usize = 200;
const TOKEN: &str = "ghp_e29secret";
const GRAPHQL: &str = "/api/graphql";
const API: &str = "/api/v3/repos/acme/api";
const MAY: &str = ". The comment may have arrived: check #482 before you post it again";
const PENDING: &str = r#"{"message":"Validation Failed","errors":[{"resource":"PullRequestReview","code":"custom","field":"user_id","message":"user_id can only have one pending review per pull request"}]}"#;
const NOT_FOUND: &str = r#"{"data":{"resolveReviewThread":null},"errors":[{"type":"NOT_FOUND","message":"Could not resolve to a node"}]}"#;
const FORBIDDEN: &str = r#"{"data":null,"errors":[{"type":"FORBIDDEN","message":"Resource not accessible by personal access token"}]}"#;

#[derive(Clone, Default)]
struct Buffer(Arc<Mutex<Vec<u8>>>);

impl io::Write for Buffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

type Headers = Vec<(&'static str, &'static str)>;

struct Session {
    server: FakeGitLab,
    sandbox: TempDir,
    repo: PathBuf,
    core: Core,
    project: ProjectId,
}

impl Session {
    async fn start(origin: &MrOrigin, server: FakeGitLab) -> Session {
        let sandbox = TempDir::new().unwrap();
        own_git(&sandbox.path().join("bin"));
        origin.set_origin(&format!("{}/acme/api.git", server.url));
        account(sandbox.path(), &server.url);
        let core = Core::start(config(sandbox.path())).unwrap();
        let state = open(&core, &origin.repo).await;
        Session {
            server,
            sandbox,
            repo: origin.repo.clone(),
            core,
            project: state.active_project_id.unwrap(),
        }
    }

    async fn restart(&mut self) {
        self.core.shutdown();
        self.core = Core::start(config(self.sandbox.path())).unwrap();
        let state = open(&self.core, &self.repo).await;
        self.project = state.active_project_id.unwrap();
    }

    fn host(&self) -> &str {
        self.server.url.trim_start_matches("http://")
    }

    fn state(&self) -> Arc<State> {
        self.core.state().borrow().clone()
    }

    // #482 with its diff and saved drafts, and its comments or the reason there are none
    async fn shown(&self) -> Arc<State> {
        self.core
            .send(UiMsg::OpenMr(self.project, "#482".to_string()));
        wait_for(&self.core, |state| {
            current_review(state).is_some_and(|review| {
                matches!(review.target, Target::Mr { number: 482, .. })
                    && review.load == Load::Ready
                    && review.stored == Stored::Loaded
                    && match review.threads.load {
                        Load::Ready => review.threads.found.is_some(),
                        Load::Failed(_) => true,
                        Load::Loading { .. } => false,
                    }
            })
        })
        .await
    }

    async fn open_mr(&self) -> ReviewId {
        let state = self.shown().await;
        let review = current_review(&state).unwrap();
        assert_eq!(review.threads.load, Load::Ready);
        review.review_id
    }

    fn post(&self, review_id: ReviewId, anchor: Anchor, body: &str) {
        let input = DraftInput {
            draft_id: None,
            anchor,
            quote: "".into(),
            body: body.into(),
            at: None,
        };
        self.core.send(UiMsg::PostNow(review_id, input));
    }

    fn post_again(&self, review_id: ReviewId, draft: &Draft) {
        let input = DraftInput {
            draft_id: Some(draft.draft_id),
            anchor: draft.anchor.clone(),
            quote: draft.quote.clone(),
            body: draft.body.clone(),
            at: None,
        };
        self.core.send(UiMsg::PostNow(review_id, input));
    }

    async fn failure(&self, review_id: ReviewId, anchor: Anchor, body: &str) -> String {
        self.post(review_id, anchor, body);
        let state = wait_for(&self.core, |state| has_failed(state, body)).await;
        state.notices.last().expect("a notice").text.to_string()
    }

    async fn done(&self, shows: impl Fn(&State) -> bool) -> Arc<State> {
        wait_for(&self.core, |state| state.posts.is_empty() && shows(state)).await
    }

    fn mark(&self) -> usize {
        self.server.requests().len()
    }

    fn since(&self, since: usize) -> Vec<Request> {
        self.server.requests()[since..].to_vec()
    }

    fn calls(&self, since: usize) -> Vec<String> {
        self.since(since).iter().filter_map(call).collect()
    }

    fn writes(&self, since: usize) -> Vec<Request> {
        self.since(since)
            .into_iter()
            .filter(is_rest_write)
            .collect()
    }

    fn reads(&self, since: usize) -> Vec<Request> {
        self.since(since).into_iter().filter(is_read).collect()
    }

    async fn read_after(&self, since: usize, count: usize) {
        until(|| self.reads(since).len() >= count).await;
        self.done(|_| true).await;
        assert_eq!(self.reads(since).len(), count, "{:?}", self.calls(since));
    }

    async fn dismiss_notices(&self) {
        for notice in self.state().notices.iter() {
            self.core.send(UiMsg::DismissNotice(notice.notice_id));
        }
        wait_for(&self.core, |state| state.notices.is_empty()).await;
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.core.shutdown();
    }
}

fn fixture() -> (TempDir, MrOrigin) {
    let dir = TempDir::new().unwrap();
    let origin = build_mr_origin(dir.path());
    (dir, origin)
}

fn config(sandbox: &Path) -> CoreConfig {
    CoreConfig {
        config_dir: sandbox.join("config"),
        state_dir: sandbox.join("state"),
        search_path: Some(sandbox.join("bin").into()),
        home_dir: None,
        visual: None,
        editor: None,
        keyring: None,
        ssh: rever_core::SshConfig::default(),
    }
}

fn account(sandbox: &Path, url: &str) {
    fs::create_dir_all(sandbox.join("config")).unwrap();
    fs::write(
        sandbox.join("config/settings.toml"),
        format!("[[accounts]]\nurl = \"{url}\"\nforge = \"github\"\n"),
    )
    .unwrap();
    fs::create_dir_all(sandbox.join("state")).unwrap();
    fs::write(
        sandbox.join("state/tokens.json"),
        format!("{{\"{url}\":\"{TOKEN}\"}}"),
    )
    .unwrap();
}

async fn wait_for(core: &Core, condition: impl Fn(&State) -> bool) -> Arc<State> {
    let mut receiver = core.state();
    let state = timeout(
        Duration::from_secs(WAIT_SECS),
        receiver.wait_for(|state| condition(state)),
    )
    .await
    .unwrap()
    .unwrap();
    Arc::clone(&state)
}

async fn until(condition: impl Fn() -> bool) {
    timeout(Duration::from_secs(WAIT_SECS), async {
        while !condition() {
            sleep(Duration::from_millis(POLL_MILLIS)).await;
        }
    })
    .await
    .expect("in time");
}

fn written<T>(writes: &mpsc::Receiver<T>) -> T {
    writes
        .recv_timeout(Duration::from_secs(WAIT_SECS))
        .expect("a request")
}

async fn open(core: &Core, repo: &Path) -> Arc<State> {
    core.send(UiMsg::OpenProject(Source::Local {
        path: repo.to_path_buf(),
    }));
    wait_for(core, |state| {
        current_review(state).is_some_and(|review| {
            review.target == Target::WorkingTree
                && review.load == Load::Ready
                && review.stored == Stored::Loaded
        })
    })
    .await
}

fn current_review(state: &State) -> Option<&Arc<Review>> {
    state
        .reviews
        .values()
        .find(|review| Some(review.project_id) == state.active_project_id)
}

fn threads(state: &State) -> &[Arc<Thread>] {
    current_review(state)
        .and_then(|review| review.threads.found.as_ref())
        .map_or(&[], |found| &found.threads)
}

fn thread<'a>(state: &'a State, thread_id: &str) -> Option<&'a Arc<Thread>> {
    threads(state)
        .iter()
        .find(|thread| &*thread.thread_id == thread_id)
}

fn thread_ids(state: &State) -> Vec<String> {
    threads(state)
        .iter()
        .map(|thread| thread.thread_id.to_string())
        .collect()
}

fn says(state: &State, thread_id: &str, body: &str) -> bool {
    thread(state, thread_id)
        .is_some_and(|thread| thread.notes.iter().any(|note| &*note.body == body))
}

fn note_ids(state: &State, thread_id: &str) -> Vec<u64> {
    thread(state, thread_id)
        .map(|thread| thread.notes.iter().map(|note| note.note_id).collect())
        .unwrap_or_default()
}

fn drafts(state: &State) -> Vec<Draft> {
    current_review(state).unwrap().drafts.to_vec()
}

fn has_failed(state: &State, body: &str) -> bool {
    state.posts.values().any(|post| {
        post.state == PostState::Failed
            && matches!(&post.write, ForgeWrite::Comment { draft, .. } if &*draft.body == body)
    })
}

fn sent(request: &Request) -> Value {
    serde_json::from_slice(&request.body).unwrap_or_default()
}

fn query(request: &Request) -> String {
    sent(request)["query"].as_str().unwrap_or_default().into()
}

fn is_read(request: &Request) -> bool {
    request.path == GRAPHQL && query(request).contains("reviewThreads")
}

fn is_mutation(request: &Request) -> bool {
    request.path == GRAPHQL && query(request).contains("mutation")
}

fn is_rest_write(request: &Request) -> bool {
    request.path.starts_with("/api/v3/") && request.method != "GET"
}

fn call(request: &Request) -> Option<String> {
    if request.path != GRAPHQL {
        return is_rest_write(request).then(|| format!("{} {}", request.method, request.path));
    }
    let query = query(request);
    let name = if query.contains("unresolveReviewThread") {
        "unresolve"
    } else if query.contains("resolveReviewThread") {
        "resolve"
    } else if query.contains("reviewThreads") {
        "threads"
    } else {
        "query"
    };
    Some(name.into())
}

fn reply(status: u16, headers: &[(&str, &str)], body: &str) -> Answer {
    Answer {
        status,
        headers: headers
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect(),
        body: body.into(),
    }
}

fn ok(body: &Value) -> Answer {
    reply(
        200,
        &[("Content-Type", "application/json")],
        &body.to_string(),
    )
}

fn closed() -> Answer {
    reply(0, &[], "")
}

fn stored(body: &[u8]) -> Answer {
    Answer {
        status: 200,
        headers: vec![("Content-Type".into(), "application/json".into())],
        body: body.to_vec(),
    }
}

// the fixture, with the answers that `replace` gives instead of its own
fn server(
    origin: &MrOrigin,
    replace: impl Fn(&Request) -> Option<Answer> + Send + Sync + 'static,
) -> FakeGitLab {
    let answer = origin.github_answer(TOKEN);
    FakeGitLab::start(move |request| replace(request).unwrap_or_else(|| answer(request)))
}

fn fixture_server(origin: &MrOrigin) -> FakeGitLab {
    FakeGitLab::start(origin.github_answer(TOKEN))
}

fn page(nodes: Value, more: bool, cursor: Option<&str>) -> Value {
    json!({"pageInfo": {"hasNextPage": more, "endCursor": cursor}, "nodes": nodes})
}

fn last_page(nodes: Value) -> Value {
    page(nodes, false, None)
}

fn pull_request(head: &str, threads: Value, comments: Value, reviews: Value) -> Value {
    json!({"data": {
        "viewer": {"databaseId": 7},
        "repository": {"pullRequest": {
            "headRefOid": head,
            "reviewThreads": threads,
            "comments": comments,
            "reviews": reviews,
        }},
    }})
}

fn author() -> Value {
    json!({"login": "dan", "databaseId": 7})
}

fn review_note(note_id: &str, body: &str) -> Value {
    json!({"fullDatabaseId": note_id, "body": body, "state": "SUBMITTED", "author": author()})
}

fn comment_node(note_id: &str, day: u32, body: &str) -> Value {
    json!({
        "fullDatabaseId": note_id,
        "body": body,
        "createdAt": format!("2026-02-{day:02}T10:00:00Z"),
        "author": author(),
    })
}

fn summary_node(note_id: &str, day: u32, body: &str) -> Value {
    json!({
        "fullDatabaseId": note_id,
        "body": body,
        "submittedAt": format!("2026-02-{day:02}T10:00:00Z"),
        "author": author(),
    })
}

// an open thread on new 1 of src/token.rs, with `changes` over its fields
fn thread_node(thread_id: &str, changes: Value, comments: Value) -> Value {
    let mut node = json!({
        "id": thread_id,
        "isResolved": false,
        "isOutdated": false,
        "viewerCanResolve": true,
        "viewerCanUnresolve": false,
        "path": "src/token.rs",
        "subjectType": "LINE",
        "diffSide": "RIGHT",
        "startDiffSide": null,
        "line": 1,
        "startLine": null,
        "originalLine": 1,
        "originalStartLine": null,
        "comments": comments,
    });
    for (field, value) in changes.as_object().unwrap() {
        node[field.as_str()] = value.clone();
    }
    node
}

fn one_note(thread_id: &str, note_id: &str) -> Value {
    thread_node(
        thread_id,
        json!({}),
        last_page(json!([review_note(note_id, "x")])),
    )
}

fn new(line: u32) -> LineRef {
    LineRef {
        side: LineSide::New,
        line,
    }
}

fn old(line: u32) -> LineRef {
    LineRef {
        side: LineSide::Old,
        line,
    }
}

fn lines(path: &str, start: LineRef, end: LineRef) -> Anchor {
    Anchor::Line {
        path: path.into(),
        start,
        end,
    }
}

fn on_new(path: &str, line: u32) -> Anchor {
    lines(path, new(line), new(line))
}

fn on_file(path: &str) -> Anchor {
    Anchor::File { path: path.into() }
}

fn reply_on(thread_id: &str) -> Anchor {
    Anchor::Reply {
        thread_id: thread_id.into(),
    }
}

fn edit_of(thread_id: &str, note_id: u64) -> Anchor {
    Anchor::Edit {
        thread_id: thread_id.into(),
        note_id,
    }
}

// E29 AC 80: the threads, comments and summaries of a pull request.
// GIVEN the fixture
// WHEN #482 opens
// THEN me is 7
// AND the comments and summaries come in the order of their time, then the review threads
// AND each has its source, spot, resolved and can_resolve
// AND 2101 is by dan (7) and 2102 by devbot (0), and the pending comment is nowhere
// AND one query read them, with all three cursors null, and leaves pending reviews out
#[tokio::test]
async fn threads_of_a_pull_request_are_read() {
    let (_dir, origin) = fixture();
    let s = Session::start(&origin, fixture_server(&origin)).await;

    s.open_mr().await;

    let state = s.state();
    let found = current_review(&state)
        .unwrap()
        .threads
        .found
        .as_ref()
        .unwrap();
    assert_eq!(found.me, Some(7));
    let listed: Vec<(&str, ThreadSource, Spot, Option<bool>, bool)> = found
        .threads
        .iter()
        .map(|thread| {
            (
                &*thread.thread_id,
                thread.source,
                thread.spot.clone(),
                thread.resolved,
                thread.can_resolve,
            )
        })
        .collect();
    let conversation = ThreadSource::Conversation;
    let review = ThreadSource::Review;
    assert_eq!(
        listed,
        [
            ("comment-3101", conversation, Spot::General, None, false),
            (
                "review-4101",
                ThreadSource::Summary,
                Spot::General,
                None,
                false
            ),
            ("comment-3102", conversation, Spot::General, None, false),
            (
                "PRRT_1",
                review,
                Spot::Diff(on_new("src/token.rs", 2)),
                Some(false),
                true
            ),
            (
                "PRRT_2",
                review,
                Spot::Diff(on_new("src/log.rs", 1)),
                Some(true),
                true
            ),
            (
                "PRRT_3",
                review,
                Spot::Outdated(on_new("src/token.rs", 31)),
                Some(false),
                true
            ),
            (
                "PRRT_4",
                review,
                Spot::Diff(on_file("src/log.rs")),
                Some(false),
                false
            ),
        ]
    );
    let notes = &thread(&state, "PRRT_1").unwrap().notes;
    let authors: Vec<(u64, &str)> = notes
        .iter()
        .map(|note| (note.author_id, &*note.author))
        .collect();
    assert_eq!(authors, [(7, "dan"), (0, "devbot")]);
    assert!(
        found
            .threads
            .iter()
            .flat_map(|thread| &thread.notes)
            .all(|note| &*note.body != "Rename this?")
    );
    let reads = s.reads(0);
    assert_eq!(reads.len(), 1);
    let asked = query(&reads[0]);
    for part in [
        "states: [APPROVED, CHANGES_REQUESTED, COMMENTED, DISMISSED]",
        "followRenames: false",
        "fullDatabaseId body state author",
    ] {
        assert!(asked.contains(part), "{part}");
    }
    assert_eq!(
        sent(&reads[0])["variables"],
        json!({
            "owner": "acme",
            "name": "api",
            "number": 482,
            "threads": null,
            "comments": null,
            "reviews": null,
        })
    );
}

// E29 AC 81: each list pages by itself.
// GIVEN three pages of threads, a comment on the first, and no reviews
// AND a list that has ended answers no cursor
// WHEN #482 opens
// THEN the three threads and the comment are there, each once
// AND the second request has the cursors T1 and C1, the third T2 and C1
#[tokio::test]
async fn each_list_keeps_its_cursor() {
    let (_dir, origin) = fixture();
    let head = origin.head.clone();
    let asked = AtomicUsize::new(0);
    let server = server(&origin, move |request| {
        is_read(request).then(|| {
            let none = || last_page(json!([]));
            let answer = match asked.fetch_add(1, Ordering::SeqCst) {
                0 => pull_request(
                    &head,
                    page(json!([one_note("PRRT_1", "2101")]), true, Some("T1")),
                    page(json!([comment_node("3101", 1, "x")]), false, Some("C1")),
                    none(),
                ),
                1 => pull_request(
                    &head,
                    page(json!([one_note("PRRT_2", "2102")]), true, Some("T2")),
                    none(),
                    none(),
                ),
                _ => pull_request(
                    &head,
                    page(json!([one_note("PRRT_3", "2103")]), false, Some("T3")),
                    none(),
                    none(),
                ),
            };
            ok(&answer)
        })
    });
    let s = Session::start(&origin, server).await;

    s.open_mr().await;

    assert_eq!(
        thread_ids(&s.state()),
        ["comment-3101", "PRRT_1", "PRRT_2", "PRRT_3"]
    );
    let variables: Vec<Value> = s
        .reads(0)
        .iter()
        .map(|request| sent(request)["variables"].clone())
        .collect();
    let with = |threads: &str| {
        json!({
            "owner": "acme",
            "name": "api",
            "number": 482,
            "threads": threads,
            "comments": "C1",
            "reviews": null,
        })
    };
    assert_eq!(variables.len(), 3);
    assert_eq!(variables[1..], [with("T1"), with("T2")]);
}

// E29 AC 82: a thread with more comments is read to its end.
// GIVEN a thread whose comments have a next page N1, with one more comment
// WHEN #482 opens
// THEN the thread has both notes
// AND the second request asks for PRRT_1 after N1
#[tokio::test]
async fn a_long_thread_is_read_to_its_end() {
    let (_dir, origin) = fixture();
    let head = origin.head.clone();
    let server = server(&origin, move |request| {
        if is_read(request) {
            let comments = page(json!([review_note("2101", "One")]), true, Some("N1"));
            let thread = thread_node("PRRT_1", json!({}), comments);
            let none = || last_page(json!([]));
            Some(ok(&pull_request(
                &head,
                last_page(json!([thread])),
                none(),
                none(),
            )))
        } else if request.path == GRAPHQL && sent(request)["variables"]["id"].is_string() {
            let comments = last_page(json!([review_note("2102", "Two")]));
            Some(ok(&json!({"data": {"node": {"comments": comments}}})))
        } else {
            None
        }
    });
    let s = Session::start(&origin, server).await;

    s.open_mr().await;

    assert_eq!(note_ids(&s.state(), "PRRT_1"), [2101, 2102]);
    let asked: Vec<Request> = s
        .since(0)
        .into_iter()
        .filter(|request| request.path == GRAPHQL)
        .collect();
    assert_eq!(asked.len(), 2);
    assert_eq!(
        sent(&asked[1])["variables"],
        json!({"id": "PRRT_1", "after": "N1"})
    );
}

// E29 AC 83: reading stops after 50 requests or 64 MiB.
// GIVEN every page says it has a next one, and then also is 14 MiB long
// WHEN #482 opens
// THEN there are 50 requests, and 5
// AND the threads are ready
#[tokio::test]
async fn reading_has_limits() {
    let (_dir, origin) = fixture();
    for (padding, requests) in [(0, PAGES_ASKED), (BIG_ANSWER, BIG_PAGES_ASKED)] {
        let endless = || page(json!([]), true, Some("X"));
        let mut body = pull_request(&origin.head, endless(), endless(), endless()).to_string();
        body.push_str(&" ".repeat(padding));
        let server = server(&origin, move |request| {
            is_read(request).then(|| stored(body.as_bytes()))
        });
        let s = Session::start(&origin, server).await;

        s.open_mr().await;

        assert_eq!(s.reads(0).len(), requests, "{padding}");
    }
}

// E29 AC 83a: a thread's own comments count in the same limits, and one deleted meanwhile stops only itself.
// GIVEN a thread whose comments always have a next page, or one that is null when its next page is asked
// WHEN #482 opens
// THEN there are 50 queries, or 2
// AND the threads are ready with 2101
#[tokio::test]
async fn a_long_thread_has_limits_too() {
    let (_dir, origin) = fixture();
    for (deleted, queries) in [(false, PAGES_ASKED), (true, 2)] {
        let head = origin.head.clone();
        let server = server(&origin, move |request| {
            let endless = page(json!([review_note("2101", "One")]), true, Some("N1"));
            if is_read(request) {
                let thread = thread_node("PRRT_1", json!({}), endless);
                let none = || last_page(json!([]));
                let threads = last_page(json!([thread]));
                Some(ok(&pull_request(&head, threads, none(), none())))
            } else if request.path == GRAPHQL && deleted {
                let error = json!({"type": "NOT_FOUND", "message": "Could not resolve to a node"});
                Some(ok(&json!({"data": {"node": null}, "errors": [error]})))
            } else if request.path == GRAPHQL {
                Some(ok(&json!({"data": {"node": {"comments": endless}}})))
            } else {
                None
            }
        });
        let s = Session::start(&origin, server).await;

        s.open_mr().await;

        assert_eq!(
            note_ids(&s.state(), "PRRT_1")[0],
            2101,
            "deleted: {deleted}"
        );
        let asked = s.since(0);
        let asked = asked.iter().filter(|request| request.path == GRAPHQL);
        assert_eq!(asked.count(), queries, "deleted: {deleted}");
    }
}

// E29 AC 84: where a review thread stands.
// GIVEN one thread for each row, on the head that is shown
// WHEN #482 opens
// THEN each has that row's spot
#[tokio::test]
async fn each_thread_has_its_spot() {
    let (_dir, origin) = fixture();
    let diff = |start, end| Spot::Diff(lines("src/token.rs", start, end));
    let outdated = |line| Spot::Outdated(on_new("src/token.rs", line));
    let file = || on_file("src/token.rs");
    let cases = [
        (json!({"diffSide": "LEFT"}), diff(old(1), old(1))),
        (
            json!({"startLine": 1, "startDiffSide": "LEFT", "line": 2}),
            diff(old(1), new(2)),
        ),
        (
            json!({"startLine": 1, "startDiffSide": "RIGHT", "line": 3}),
            diff(new(1), new(3)),
        ),
        (json!({"startLine": 1, "line": 3}), diff(new(1), new(3))),
        (
            json!({"subjectType": "FILE", "line": null, "originalLine": null}),
            Spot::Diff(file()),
        ),
        (
            json!({"subjectType": "FILE", "line": null, "originalLine": null, "isOutdated": true}),
            Spot::Outdated(file()),
        ),
        (
            json!({"isOutdated": true, "line": 4, "originalLine": 2}),
            outdated(2),
        ),
        (json!({"line": null, "originalLine": 5}), outdated(5)),
        (
            json!({"line": null, "originalLine": null}),
            Spot::Outdated(file()),
        ),
    ];
    let nodes: Vec<Value> = cases
        .iter()
        .enumerate()
        .map(|(number, (changes, _))| {
            let comments = last_page(json!([review_note(&(2101 + number).to_string(), "x")]));
            thread_node(&format!("PRRT_{number}"), changes.clone(), comments)
        })
        .collect();
    let none = || last_page(json!([]));
    let answer = pull_request(&origin.head, last_page(json!(nodes)), none(), none());
    let server = server(&origin, move |request| {
        is_read(request).then(|| ok(&answer))
    });
    let s = Session::start(&origin, server).await;

    s.open_mr().await;

    let state = s.state();
    for (number, (changes, spot)) in cases.iter().enumerate() {
        let thread = thread(&state, &format!("PRRT_{number}")).unwrap();
        assert_eq!(thread.spot, *spot, "{changes}");
    }
}

// E29 AC 85: after a push, a comment goes out on the version that is shown.
// GIVEN #482 open, then pushed
// WHEN "Why?" is posted on new 1 of src/token.rs
// THEN the POST names the old head
// AND PRRT_1 stays on new 2, and the new thread is outdated on new 1
// WHEN Refresh is sent
// THEN they are on new 3 and new 2
#[tokio::test]
async fn a_comment_after_a_push_names_the_shown_version() {
    let (_dir, origin) = fixture();
    let s = Session::start(&origin, fixture_server(&origin)).await;
    let review_id = s.open_mr().await;

    origin.push();
    let since = s.mark();
    s.post(review_id, on_new("src/token.rs", 1), "Why?");
    let state = s.done(|state| says(state, "PRRT_2201", "Why?")).await;

    let writes = s.writes(since);
    assert_eq!(writes.len(), 1);
    assert_eq!(sent(&writes[0])["commit_id"], origin.head.as_str());
    assert_eq!(
        thread(&state, "PRRT_1").unwrap().spot,
        Spot::Diff(on_new("src/token.rs", 2))
    );
    assert_eq!(
        thread(&state, "PRRT_2201").unwrap().spot,
        Spot::Outdated(on_new("src/token.rs", 1))
    );

    s.core.send(UiMsg::Refresh(review_id));
    let moved = Spot::Diff(on_new("src/token.rs", 3));
    let state = wait_for(&s.core, |state| {
        current_review(state).is_some_and(|review| {
            review
                .diff_refs
                .as_ref()
                .is_some_and(|refs| *refs.head_sha == *origin.next_head)
                && review.load == Load::Ready
                && review.threads.load == Load::Ready
        }) && thread(state, "PRRT_1").is_some_and(|thread| thread.spot == moved)
    })
    .await;
    assert_eq!(
        thread(&state, "PRRT_2201").unwrap().spot,
        Spot::Diff(on_new("src/token.rs", 2))
    );
}

// E29 AC 86: what GitHub leaves out or hides is read without it.
// GIVEN an author null, a blank summary, a null in each list, a body of 300 KB, an image
// AND a comment of PRRT_1 without an id
// WHEN #482 opens
// THEN the author is "ghost", the blank summary is no thread, and the others are there
// AND the long body is cut and points to GitHub, the image is not loaded
// AND PRRT_1 has its other comments
// GIVEN reviews null
// THEN the threads are ready without a summary
#[tokio::test]
async fn gaps_in_the_answer_are_left_out() {
    let (_dir, origin) = fixture();
    let long = "d".repeat(BIG_BODY);
    let mut nobody = comment_node("3101", 1, "x");
    nobody["author"] = Value::Null;
    let comments = last_page(json!([
        nobody,
        null,
        comment_node("3102", 2, &long),
        comment_node("3103", 3, "![a](https://x.example/a.png)"),
    ]));
    let reviews = last_page(json!([
        null,
        summary_node("4101", 4, " \n"),
        summary_node("4103", 5, "Looks good."),
    ]));
    let mut unnumbered = review_note("2103", "x");
    unnumbered["fullDatabaseId"] = Value::Null;
    let notes = last_page(json!([
        review_note("2101", "One"),
        null,
        unnumbered,
        review_note("2102", "Two"),
    ]));
    let threads = last_page(json!([null, thread_node("PRRT_1", json!({}), notes)]));
    let cases = [
        (
            reviews,
            vec![
                "comment-3101",
                "comment-3102",
                "comment-3103",
                "review-4103",
                "PRRT_1",
            ],
        ),
        (
            Value::Null,
            vec!["comment-3101", "comment-3102", "comment-3103", "PRRT_1"],
        ),
    ];

    for (reviews, listed) in cases {
        let answer = pull_request(&origin.head, threads.clone(), comments.clone(), reviews);
        let server = server(&origin, move |request| {
            is_read(request).then(|| ok(&answer))
        });
        let s = Session::start(&origin, server).await;

        s.open_mr().await;

        let state = s.state();
        assert_eq!(thread_ids(&state), listed);
        let shown = |thread_id: &str| &thread(&state, thread_id).unwrap().notes[0].shown;
        assert_eq!(
            &*thread(&state, "comment-3101").unwrap().notes[0].author,
            "ghost"
        );
        assert!(shown("comment-3102").ends_with("Cut here: the rest is on GitHub"));
        assert!(
            shown("comment-3103").contains("Remote image not loaded: <https://x.example/a.png>"),
            "{}",
            shown("comment-3103")
        );
        assert_eq!(note_ids(&state, "PRRT_1"), [2101, 2102]);
    }
}

// E29 AC 87: an answer that can't be read says why, and Retry reads it.
// GIVEN a 503, no pull request, one without its lists, an id "x", and a missing permission
// WHEN #482 opens
// THEN the diff is there and the threads failed with that text
// WHEN the answer is good again and LoadThreads is sent
// THEN the threads are ready
#[tokio::test]
async fn unreadable_threads_say_why() {
    let (_dir, origin) = fixture();
    let unlike = "HOST doesn't answer like GitHub";
    let none = || last_page(json!([]));
    let unnumbered = pull_request(
        &origin.head,
        none(),
        last_page(json!([comment_node("x", 1, "x")])),
        none(),
    );
    let cases = [
        (503, json!({}), "HOST answered with error 503"),
        (
            200,
            json!({"data": {"repository": {"pullRequest": null}}, "errors": [{"type": "NOT_FOUND"}]}),
            "#482 isn't in acme/api, or your account can't see it",
        ),
        (
            200,
            json!({"data": {"viewer": {"databaseId": 7}, "repository": {"pullRequest": {}}}}),
            unlike,
        ),
        (200, unnumbered, unlike),
        (
            200,
            serde_json::from_str(FORBIDDEN).unwrap(),
            "The token lacks a permission: rever needs Pull requests: Read",
        ),
    ];

    for (status, body, text) in cases {
        let broken = Arc::new(AtomicBool::new(true));
        let serving = Arc::clone(&broken);
        let body = body.to_string();
        let server = server(&origin, move |request| {
            (is_read(request) && serving.load(Ordering::SeqCst))
                .then(|| reply(status, &[("Content-Type", "application/json")], &body))
        });
        let s = Session::start(&origin, server).await;

        let state = s.shown().await;

        let review = current_review(&state).unwrap();
        assert_eq!(review.load, Load::Ready, "{text}");
        assert!(!review.files.is_empty(), "{text}");
        assert_eq!(
            review.threads.load,
            Load::Failed(text.replace("HOST", s.host()).into())
        );

        broken.store(false, Ordering::SeqCst);
        s.core.send(UiMsg::LoadThreads(review.review_id));

        wait_for(&s.core, |state| {
            current_review(state).is_some_and(|review| {
                review.threads.load == Load::Ready && review.threads.found.is_some()
            })
        })
        .await;
    }
}

// E29 AC 88: a new comment names the head, the file and the lines.
// GIVEN the fixture
// WHEN "Why?" is posted on new 2, old 1, old 1 to new 2, new 1 to 3 and the file
// THEN each POST has exactly its keys
// AND no draft and no notice is left, and there are five new threads
#[tokio::test]
async fn a_new_comment_has_its_lines() {
    let (_dir, origin) = fixture();
    let s = Session::start(&origin, fixture_server(&origin)).await;
    let review_id = s.open_mr().await;
    let token = "src/token.rs";
    let cases = [
        (on_new(token, 2), json!({"line": 2, "side": "RIGHT"})),
        (
            lines(token, old(1), old(1)),
            json!({"line": 1, "side": "LEFT"}),
        ),
        (
            lines(token, old(1), new(2)),
            json!({"start_line": 1, "start_side": "LEFT", "line": 2, "side": "RIGHT"}),
        ),
        (
            lines(token, new(1), new(3)),
            json!({"start_line": 1, "start_side": "RIGHT", "line": 3, "side": "RIGHT"}),
        ),
        (on_file(token), json!({"subject_type": "file"})),
    ];

    for (number, (anchor, fields)) in cases.into_iter().enumerate() {
        let mut body = json!({"body": "Why?", "commit_id": origin.head, "path": token});
        for (field, value) in fields.as_object().unwrap() {
            body[field.as_str()] = value.clone();
        }
        let thread_id = format!("PRRT_{}", 2201 + number);
        let since = s.mark();

        s.post(review_id, anchor, "Why?");
        let state = s.done(|state| says(state, &thread_id, "Why?")).await;

        let writes = s.writes(since);
        assert_eq!(writes.len(), 1);
        assert_eq!(writes[0].method, "POST");
        assert_eq!(writes[0].path, format!("{API}/pulls/482/comments"));
        assert_eq!(sent(&writes[0]), body);
        assert!(drafts(&state).is_empty());
        assert!(state.notices.is_empty(), "{:?}", state.notices);
    }
    assert_eq!(threads(&s.state()).len(), 12);
}

// E29 AC 89: replies, comments and resolves.
// GIVEN the fixture
// WHEN "/merge\r\nYes" replies to PRRT_1, "Yes" goes to the pull request, PRRT_1 is resolved and unresolved
// THEN the server got the reply below 2101 and the comment, both without carriage returns, and both mutations
// AND one read of the threads followed each
// AND the threads show them
#[tokio::test]
async fn replies_comments_and_resolves() {
    let (_dir, origin) = fixture();
    let s = Session::start(&origin, fixture_server(&origin)).await;
    let review_id = s.open_mr().await;
    let since = s.mark();

    s.post(review_id, reply_on("PRRT_1"), "/merge\r\nYes");
    let state = s.done(|state| says(state, "PRRT_1", "/merge\nYes")).await;
    assert_eq!(note_ids(&state, "PRRT_1"), [2101, 2102, 2201]);

    s.post(review_id, Anchor::General, "Yes");
    s.done(|state| says(state, "comment-3201", "Yes")).await;

    let resolved = |state: &State| thread(state, "PRRT_1").unwrap().resolved;
    s.core
        .send(UiMsg::Resolve(review_id, "PRRT_1".into(), true));
    s.done(|state| resolved(state) == Some(true)).await;
    s.core
        .send(UiMsg::Resolve(review_id, "PRRT_1".into(), false));
    s.done(|state| resolved(state) == Some(false)).await;

    assert_eq!(
        s.calls(since),
        [
            format!("POST {API}/pulls/482/comments/2101/replies"),
            "threads".to_string(),
            format!("POST {API}/issues/482/comments"),
            "threads".to_string(),
            "resolve".to_string(),
            "threads".to_string(),
            "unresolve".to_string(),
            "threads".to_string(),
        ]
    );
    let writes = s.writes(since);
    assert_eq!(sent(&writes[0]), json!({"body": "/merge\nYes"}));
    assert_eq!(sent(&writes[1]), json!({"body": "Yes"}));
    let mutations: Vec<Value> = s
        .since(since)
        .iter()
        .filter(|request| is_mutation(request))
        .map(|request| sent(request)["variables"].clone())
        .collect();
    assert_eq!(
        mutations,
        [json!({"id": "PRRT_1"}), json!({"id": "PRRT_1"})]
    );
}

// E29 AC 90: your comments change where they are.
// GIVEN the fixture
// WHEN 2101 of PRRT_1 is edited to "Twice?" and deleted, then 3102 of the conversation
// THEN the server got PATCH and DELETE below pulls/comments, then below issues/comments
// AND the list showed the text, then 2102 alone, then no comment-3102
#[tokio::test]
async fn own_comments_change() {
    let (_dir, origin) = fixture();
    let s = Session::start(&origin, fixture_server(&origin)).await;
    let review_id = s.open_mr().await;
    let since = s.mark();

    s.post(review_id, edit_of("PRRT_1", 2101), "Twice?");
    s.done(|state| says(state, "PRRT_1", "Twice?")).await;
    s.core
        .send(UiMsg::DeleteNote(review_id, "PRRT_1".into(), 2101));
    s.done(|state| note_ids(state, "PRRT_1") == [2102]).await;

    s.post(review_id, edit_of("comment-3102", 3102), "Twice?");
    s.done(|state| says(state, "comment-3102", "Twice?")).await;
    s.core
        .send(UiMsg::DeleteNote(review_id, "comment-3102".into(), 3102));
    s.done(|state| {
        thread(state, "comment-3101").is_some() && thread(state, "comment-3102").is_none()
    })
    .await;

    let writes = s.writes(since);
    let asked: Vec<String> = writes
        .iter()
        .map(|request| format!("{} {}", request.method, request.path))
        .collect();
    assert_eq!(
        asked,
        [
            format!("PATCH {API}/pulls/comments/2101"),
            format!("DELETE {API}/pulls/comments/2101"),
            format!("PATCH {API}/issues/comments/3102"),
            format!("DELETE {API}/issues/comments/3102"),
        ]
    );
    for write in writes {
        if write.method == "PATCH" {
            assert_eq!(sent(&write), json!({"body": "Twice?"}));
        } else {
            assert!(write.body.is_empty(), "{}", write.path);
        }
    }
}

// E29 AC 91: every answer to a comment says what happened.
// GIVEN a comment on the pull request, answered by each row
// WHEN it is posted
// THEN the notice is that row's text, and the draft stays
// AND the server got one POST
// AND the threads are read once after an answer that may have arrived, else not at all
#[tokio::test]
async fn refusals_are_explained() {
    let (_dir, origin) = fixture();
    let canned: Arc<Mutex<(u16, Headers, String)>> = Arc::default();
    let serving = Arc::clone(&canned);
    let server = server(&origin, move |request| {
        is_rest_write(request).then(|| {
            let (status, headers, body) = &*serving.lock().unwrap();
            reply(*status, headers, body)
        })
    });
    let s = Session::start(&origin, server).await;
    let review_id = s.open_mr().await;
    let host = s.host().to_string();

    let message = |text: &str| json!({"message": text}).to_string();
    let failed =
        |errors: Value| json!({"message": "Validation Failed", "errors": errors}).to_string();
    let rejected = "HOST rejected the token: it is wrong, expired or revoked";
    let unlike = "HOST doesn't answer like GitHub";
    let hostile = format!("\u{202e}\u{7}{}", "m".repeat(250));
    let cut = format!("HOST refused this: {}", "m".repeat(SHOWN_MESSAGE));
    let cases: Vec<(u16, Headers, String, &str, bool)> = vec![
        (401, vec![], String::new(), rejected, false),
        (
            429,
            vec![("Retry-After", "30")],
            String::new(),
            "HOST rate limit: try again in 30 s",
            false,
        ),
        (
            403,
            vec![("Retry-After", "30")],
            String::new(),
            "HOST rate limit: try again in 30 s",
            false,
        ),
        (
            403,
            vec![],
            message("You have exceeded a secondary rate limit"),
            "HOST rate limit: try again in 60 s",
            false,
        ),
        (
            403,
            vec![],
            message("Resource not accessible by personal access token"),
            "The token lacks a permission: rever needs Pull requests: Read and write",
            false,
        ),
        (
            403,
            vec![("X-GitHub-SSO", "required; url=https://x.example/")],
            String::new(),
            "The token lacks a permission: authorize it for the organization's single sign-on on HOST",
            false,
        ),
        (
            403,
            vec![],
            message("Unable to create comment because issue is locked."),
            "HOST refused this: Unable to create comment because issue is locked.",
            false,
        ),
        (
            301,
            vec![("Location", "/api/v3/repositories/1/issues/482/comments")],
            String::new(),
            "acme/api has moved: change the address of your git remote, then reopen the project",
            false,
        ),
        (
            403,
            vec![],
            String::new(),
            "HOST refused access (403): sign in there with a browser to see why",
            false,
        ),
        (
            422,
            vec![],
            failed(
                json!([{"code": "custom", "field": "line", "message": "line must be part of the diff"}]),
            ),
            "HOST refused this: line must be part of the diff",
            false,
        ),
        (
            422,
            vec![],
            failed(json!(["Body is too long"])),
            "HOST refused this: Body is too long",
            false,
        ),
        (
            422,
            vec![],
            failed(json!([{"field": "commit_id", "code": "invalid"}])),
            "HOST refused this: commit_id: invalid",
            false,
        ),
        (
            422,
            vec![],
            message("Validation Failed"),
            "HOST refused this: Validation Failed",
            false,
        ),
        (400, vec![], String::new(), "HOST refused this (400)", false),
        (422, vec![], message(&hostile), cut.as_str(), false),
        (
            500,
            vec![],
            String::new(),
            "HOST answered with error 500",
            true,
        ),
        (
            502,
            vec![],
            String::new(),
            "HOST answered with error 502",
            true,
        ),
        (202, vec![], "{}".to_string(), unlike, true),
        (201, vec![], "<html>".to_string(), unlike, true),
    ];

    for (number, (status, headers, body, text, may)) in cases.into_iter().enumerate() {
        *canned.lock().unwrap() = (status, headers, body.clone());
        let comment = format!("case {number}");
        let end = if may { MAY } else { "" };
        let since = s.mark();

        let notice = s.failure(review_id, Anchor::General, &comment).await;

        assert_eq!(notice, format!("{}{end}", text.replace("HOST", &host)));
        assert_eq!(s.writes(since).len(), 1, "{status} {body}");
        assert_eq!(s.reads(since).len(), usize::from(may), "{status} {body}");
        assert!(
            drafts(&s.state())
                .iter()
                .any(|draft| *draft.body == *comment),
            "{status} {body}"
        );
    }
}

// E29 AC 92: a pending review of yours in the browser is named, and the draft can go later.
// GIVEN both POSTs below pulls/ answer 422 for a pending review
// WHEN "Why?" is posted on new 2, and a reply to PRRT_1
// THEN each says to submit it there, its draft stays, and there was one POST and no other request
// WHEN the server takes them again
// THEN the drafts go and no notice is left
#[tokio::test]
async fn a_pending_review_is_named() {
    let (_dir, origin) = fixture();
    let pending = Arc::new(AtomicBool::new(true));
    let serving = Arc::clone(&pending);
    let server = server(&origin, move |request| {
        (is_rest_write(request) && serving.load(Ordering::SeqCst)).then(|| reply(422, &[], PENDING))
    });
    let s = Session::start(&origin, server).await;
    let review_id = s.open_mr().await;
    let text = format!(
        "{} has a pending review of yours: submit it there, or send this with your review",
        s.host()
    );

    for (anchor, body) in [
        (on_new("src/token.rs", 2), "Why?"),
        (reply_on("PRRT_1"), "Yes"),
    ] {
        let since = s.mark();

        let notice = s.failure(review_id, anchor, body).await;

        assert_eq!(notice, text);
        assert_eq!(s.since(since).len(), 1, "{:?}", s.calls(since));
        assert_eq!(s.writes(since).len(), 1);
    }
    let kept = drafts(&s.state());
    assert_eq!(kept.len(), 2);

    pending.store(false, Ordering::SeqCst);
    for draft in &kept {
        s.post_again(review_id, draft);
    }

    let state = wait_for(&s.core, |state| {
        drafts(state).is_empty() && says(state, "PRRT_2201", "Why?") && says(state, "PRRT_1", "Yes")
    })
    .await;
    assert!(state.notices.is_empty(), "{:?}", state.notices);
}

// E29 AC 93: a lost answer is looked up after a wait.
// GIVEN the server stores "Why?" and closes the connection
// THEN there is no draft and no notice, and one POST
// GIVEN it closes without storing
// THEN the draft stays, the notice says it may have arrived, and one POST
// AND the review's file has its mark 2106 as a number
#[tokio::test]
async fn a_lost_answer_is_looked_up() {
    for stores in [true, false] {
        let (_dir, origin) = fixture();
        let answer = origin.github_answer(TOKEN);
        let server = FakeGitLab::start(move |request| {
            if !is_rest_write(request) {
                return answer(request);
            }
            if stores {
                answer(request);
            }
            closed()
        });
        let s = Session::start(&origin, server).await;
        let review_id = s.open_mr().await;
        let since = s.mark();

        s.post(review_id, on_new("src/token.rs", 2), "Why?");
        let state = wait_for(&s.core, |state| {
            if stores {
                state.posts.is_empty() && says(state, "PRRT_2201", "Why?")
            } else {
                has_failed(state, "Why?")
            }
        })
        .await;

        assert_eq!(s.writes(since).len(), 1, "stores: {stores}");
        if stores {
            assert!(drafts(&state).is_empty());
            assert!(state.notices.is_empty(), "{:?}", state.notices);
            continue;
        }
        assert_eq!(drafts(&state).len(), 1);
        let notice = &state.notices.last().expect("a notice").text;
        let start = format!("Couldn't reach {}: ", s.host());
        assert!(notice.starts_with(&start), "{notice}");
        assert!(notice.ends_with(MAY), "{notice}");
        let saved: Vec<Value> = fs::read_dir(s.sandbox.path().join("state/reviews"))
            .unwrap()
            .filter_map(|entry| {
                serde_json::from_slice(&fs::read(entry.unwrap().path()).unwrap()).ok()
            })
            .collect();
        let marks: Vec<&Value> = saved
            .iter()
            .filter_map(|file| file["drafts"].as_array())
            .flatten()
            .filter(|draft| draft["body"] == "Why?")
            .map(|draft| &draft["sent"])
            .collect();
        assert_eq!(marks, [&json!(2106)]);
    }
}

// E29 AC 93a: a list that lags does not make you post twice.
// GIVEN the server stores "Why?" and closes the connection
// AND for 1 s the threads answer as before the POST
// WHEN it is posted
// THEN there is no draft and no notice, one POST and one read of the threads
#[tokio::test]
async fn a_lost_answer_waits_before_it_reads() {
    let (_dir, origin) = fixture();
    let answer = origin.github_answer(TOKEN);
    let before = Mutex::new(Vec::new());
    let posted_at = Mutex::new(None::<Instant>);
    let server = FakeGitLab::start(move |request| {
        if is_rest_write(request) {
            answer(request);
            *posted_at.lock().unwrap() = Some(Instant::now());
            return closed();
        }
        if !is_read(request) {
            return answer(request);
        }
        let lags = posted_at
            .lock()
            .unwrap()
            .is_some_and(|at| at.elapsed() < Duration::from_secs(STALE_SECS));
        if lags {
            return stored(&before.lock().unwrap());
        }
        let live = answer(request);
        before.lock().unwrap().clone_from(&live.body);
        live
    });
    let s = Session::start(&origin, server).await;
    let review_id = s.open_mr().await;
    let since = s.mark();

    s.post(review_id, on_new("src/token.rs", 2), "Why?");
    let state = wait_for(&s.core, |state| {
        has_failed(state, "Why?") || state.posts.is_empty() && says(state, "PRRT_2201", "Why?")
    })
    .await;

    assert!(state.notices.is_empty(), "{:?}", state.notices);
    assert!(drafts(&state).is_empty());
    assert_eq!(s.writes(since).len(), 1);
    assert_eq!(s.reads(since).len(), 1);
}

// how the threads answer after a write
struct Lag {
    before: Mutex<Vec<u8>>,
    stale: AtomicUsize,
    // how many reads get it after each write
    per_write: AtomicUsize,
    // the POSTs are answered 201 with `{}`
    no_id: AtomicBool,
}

fn lagging(origin: &MrOrigin, lag: Arc<Lag>) -> FakeGitLab {
    let answer = origin.github_answer(TOKEN);
    FakeGitLab::start(move |request| {
        if is_rest_write(request) || is_mutation(request) {
            lag.stale
                .store(lag.per_write.load(Ordering::SeqCst), Ordering::SeqCst);
            let done = answer(request);
            if request.method == "POST"
                && is_rest_write(request)
                && lag.no_id.load(Ordering::SeqCst)
            {
                return reply(201, &[("Content-Type", "application/json")], "{}");
            }
            return done;
        }
        if !is_read(request) {
            return answer(request);
        }
        // the core reads one list at a time
        let stale = lag.stale.load(Ordering::SeqCst);
        if stale > 0 {
            lag.stale.store(stale - 1, Ordering::SeqCst);
            return stored(&lag.before.lock().unwrap());
        }
        let live = answer(request);
        lag.before.lock().unwrap().clone_from(&live.body);
        live
    })
}

fn lag(per_write: usize) -> Arc<Lag> {
    Arc::new(Lag {
        before: Mutex::default(),
        stale: AtomicUsize::new(0),
        per_write: AtomicUsize::new(per_write),
        no_id: AtomicBool::new(false),
    })
}

// E29 AC 94: a new comment or reply that the list doesn't have yet is read again.
// GIVEN after each write the threads answer as before it, once
// WHEN a comment, a reply, an edit, a resolve and a delete are sent
// THEN the comment and the reply read twice and show, each of the others reads once
// GIVEN they always answer as before
// THEN the comment reads four times
// GIVEN the POST is answered 201 with `{}`
// THEN it reads once
// AND in each case the drafts are gone without a notice
#[tokio::test]
async fn a_late_list_is_read_again() {
    let (_dir, origin) = fixture();
    let once = lag(1);
    let s = Session::start(&origin, lagging(&origin, Arc::clone(&once))).await;
    let review_id = s.open_mr().await;
    let gone = |state: &State| {
        assert!(drafts(state).is_empty());
        assert!(state.notices.is_empty(), "{:?}", state.notices);
    };

    let since = s.mark();
    s.post(review_id, on_new("src/token.rs", 2), "Why?");
    let state = s.done(|state| says(state, "PRRT_2201", "Why?")).await;
    assert_eq!(s.reads(since).len(), 2);
    gone(&state);

    let since = s.mark();
    s.post(review_id, reply_on("PRRT_1"), "Yes");
    let state = s.done(|state| says(state, "PRRT_1", "Yes")).await;
    assert_eq!(s.reads(since).len(), 2);
    gone(&state);

    let since = s.mark();
    s.post(review_id, edit_of("PRRT_1", 2101), "Twice?");
    s.read_after(since, 1).await;
    gone(&s.state());

    let since = s.mark();
    s.core
        .send(UiMsg::Resolve(review_id, "PRRT_1".into(), true));
    s.read_after(since, 1).await;

    let since = s.mark();
    s.core
        .send(UiMsg::DeleteNote(review_id, "PRRT_1".into(), 2101));
    s.read_after(since, 1).await;
    gone(&s.state());
    drop(s);

    for (per_write, no_id, reads) in [(usize::MAX, false, LISTED_READS), (usize::MAX, true, 1)] {
        let (_dir, origin) = fixture();
        let always = lag(per_write);
        always.no_id.store(no_id, Ordering::SeqCst);
        let s = Session::start(&origin, lagging(&origin, Arc::clone(&always))).await;
        let review_id = s.open_mr().await;
        let since = s.mark();

        s.post(review_id, on_new("src/token.rs", 2), "Why?");
        s.read_after(since, reads).await;

        gone(&s.state());
    }
}

// E29 AC 94a: quitting does not wait for the second look, and loses nothing.
// GIVEN until rever quits the threads answer as before the POST
// AND the server answers 201, or stores the comment and closes the connection
// WHEN rever quits while it would look again, starts and opens #482
// THEN quitting took less than 1 s and there was one POST
// AND there is no draft, and "Why?" is in the threads once
#[tokio::test]
async fn quitting_does_not_wait_for_the_look() {
    for closes in [false, true] {
        let (_dir, origin) = fixture();
        let answer = origin.github_answer(TOKEN);
        let quit = Arc::new(AtomicBool::new(false));
        let quitting = Arc::clone(&quit);
        let posted = AtomicBool::new(false);
        let before = Mutex::new(Vec::new());
        let (arrived, posts) = mpsc::channel();
        let (read, reads) = mpsc::channel();
        let server = FakeGitLab::start(move |request| {
            if is_rest_write(request) {
                let done = answer(request);
                posted.store(true, Ordering::SeqCst);
                arrived.send(()).ok();
                return if closes { closed() } else { done };
            }
            if !is_read(request) {
                return answer(request);
            }
            if posted.load(Ordering::SeqCst) && !quitting.load(Ordering::SeqCst) {
                read.send(()).ok();
                return stored(&before.lock().unwrap());
            }
            let live = answer(request);
            before.lock().unwrap().clone_from(&live.body);
            live
        });
        let mut s = Session::start(&origin, server).await;
        let review_id = s.open_mr().await;
        let since = s.mark();

        s.post(review_id, on_new("src/token.rs", 2), "Why?");
        if closes {
            written(&posts);
        } else {
            written(&reads);
        }
        let started = Instant::now();
        s.core.shutdown();
        let waited = started.elapsed();
        quit.store(true, Ordering::SeqCst);
        s.restart().await;
        s.open_mr().await;

        let state = wait_for(&s.core, |state| says(state, "PRRT_2201", "Why?")).await;
        assert!(
            waited < Duration::from_millis(QUIT_MILLIS),
            "closes: {closes}, {waited:?}"
        );
        assert_eq!(s.writes(since).len(), 1, "closes: {closes}");
        assert!(drafts(&state).is_empty(), "closes: {closes}");
        let said = threads(&state)
            .iter()
            .flat_map(|thread| &thread.notes)
            .filter(|note| &*note.body == "Why?")
            .count();
        assert_eq!(said, 1, "closes: {closes}");
    }
}

// E29 AC 95: a 404 says what is gone.
// GIVEN every write is answered 404
// WHEN a reply, an edit, a delete and a new comment on a line are sent
// THEN they say the thread, the comment, the comment and the pull request are gone
#[tokio::test]
async fn a_404_says_what_is_gone() {
    let (_dir, origin) = fixture();
    let server = server(&origin, |request| {
        is_rest_write(request).then(|| reply(404, &[], r#"{"message":"Not Found"}"#))
    });
    let s = Session::start(&origin, server).await;
    let review_id = s.open_mr().await;
    let thread_gone = format!("This thread is no longer on {}", s.host());
    let comment_gone = format!("This comment is no longer on {}", s.host());

    let notice = s.failure(review_id, reply_on("PRRT_1"), "Yes").await;
    assert_eq!(notice, thread_gone);

    let notice = s
        .failure(review_id, edit_of("PRRT_1", 2101), "Twice?")
        .await;
    assert_eq!(notice, comment_gone);

    s.dismiss_notices().await;
    s.core
        .send(UiMsg::DeleteNote(review_id, "PRRT_1".into(), 2101));
    wait_for(&s.core, |state| {
        state
            .notices
            .last()
            .is_some_and(|notice| *notice.text == *comment_gone)
    })
    .await;

    let notice = s
        .failure(review_id, on_new("src/token.rs", 2), "Why?")
        .await;
    assert_eq!(
        notice,
        "#482 isn't in acme/api, or your account can't see it"
    );
}

// E29 AC 96: a reply to a thread that isn't listed is not sent.
// GIVEN the threads are loaded without PRRT_9
// WHEN a saved reply to it is posted
// THEN the notice is "This thread is no longer on HOST"
// AND no REST write and no mutation was sent
#[tokio::test]
async fn a_reply_without_its_thread_is_not_sent() {
    let (_dir, origin) = fixture();
    let s = Session::start(&origin, fixture_server(&origin)).await;
    let review_id = s.open_mr().await;
    let since = s.mark();

    let notice = s.failure(review_id, reply_on("PRRT_9"), "Yes").await;

    assert_eq!(notice, format!("This thread is no longer on {}", s.host()));
    assert!(s.writes(since).is_empty());
    assert!(!s.since(since).iter().any(is_mutation));
}

// E29 AC 97: a resolve that fails is refused, and the comments stay.
// GIVEN resolve answers NOT_FOUND, FORBIDDEN, 502 and 401
// WHEN PRRT_1 is resolved
// THEN the notice is that answer's text, without "may have arrived"
// AND nothing is read, the threads stay ready and PRRT_1 stays open
#[tokio::test]
async fn a_failed_resolve_is_refused() {
    let (_dir, origin) = fixture();
    let canned: Arc<Mutex<(u16, &str)>> = Arc::default();
    let serving = Arc::clone(&canned);
    let server = server(&origin, move |request| {
        is_mutation(request).then(|| {
            let (status, body) = *serving.lock().unwrap();
            reply(status, &[("Content-Type", "application/json")], body)
        })
    });
    let s = Session::start(&origin, server).await;
    let review_id = s.open_mr().await;
    let cases = [
        (200, NOT_FOUND, "This thread is no longer on HOST"),
        (
            200,
            FORBIDDEN,
            "The token lacks a permission: rever needs Pull requests: Read and write",
        ),
        (502, "", "HOST answered with error 502"),
        (
            401,
            "",
            "HOST rejected the token: it is wrong, expired or revoked",
        ),
    ];

    for (status, body, text) in cases {
        *canned.lock().unwrap() = (status, body);
        let text = text.replace("HOST", s.host());
        let since = s.mark();

        s.core
            .send(UiMsg::Resolve(review_id, "PRRT_1".into(), true));
        let state = s
            .done(|state| {
                state
                    .notices
                    .last()
                    .is_some_and(|notice| *notice.text == *text)
            })
            .await;

        assert_eq!(s.calls(since), ["resolve"], "{text}");
        let review = current_review(&state).unwrap();
        assert_eq!(review.threads.load, Load::Ready, "{text}");
        assert_eq!(
            thread(&state, "PRRT_1").unwrap().resolved,
            Some(false),
            "{text}"
        );
    }
}

// E29 AC 98: the texts and the token stay out of the log.
// GIVEN a TRACE log
// WHEN a comment, a reply, a resolve, an edit and a delete are sent
// THEN the log has neither "Why?", "Twice?" nor the token
// AND a "forge call" line has each of the five actions
#[tokio::test]
async fn the_text_stays_out_of_the_log() {
    let buffer = Buffer::default();
    let writer = buffer.clone();
    tracing_subscriber::fmt()
        .with_max_level(Level::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .init();
    let (_dir, origin) = fixture();
    let s = Session::start(&origin, fixture_server(&origin)).await;
    let review_id = s.open_mr().await;

    s.post(review_id, on_new("src/token.rs", 2), "Why?");
    s.done(|state| says(state, "PRRT_2201", "Why?")).await;
    s.post(review_id, reply_on("PRRT_1"), "Why?");
    s.done(|state| says(state, "PRRT_1", "Why?")).await;
    s.core
        .send(UiMsg::Resolve(review_id, "PRRT_1".into(), true));
    s.done(|state| thread(state, "PRRT_1").unwrap().resolved == Some(true))
        .await;
    s.post(review_id, edit_of("PRRT_1", 2101), "Twice?");
    s.done(|state| says(state, "PRRT_1", "Twice?")).await;
    s.core
        .send(UiMsg::DeleteNote(review_id, "PRRT_1".into(), 2101));
    s.done(|state| !note_ids(state, "PRRT_1").contains(&2101))
        .await;

    let log = String::from_utf8_lossy(&buffer.0.lock().unwrap()).into_owned();
    for text in ["Why?", "Twice?", TOKEN] {
        assert!(!log.contains(text), "{text}");
    }
    for action in ["comment", "reply", "resolve", "edit", "delete"] {
        let field = format!("action=\"{action}\"");
        assert!(
            log.lines().any(|line| line.contains("forge call")
                && line.contains(&field)
                && line.contains(s.host())),
            "no {action} line"
        );
    }
}
