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
    Anchor, BrowserDraft, Core, CoreConfig, Draft, DraftInput, JobId, LineRef, LineSide, Load,
    NoticeId, PostState, ProjectId, Refresh, Review, ReviewId, Source, State, Stored, SubmitInput,
    Target, UiMsg, Verdict,
};
use rever_testkit::{Answer, FakeGitLab, MrOrigin, Request, build_mr_origin, own_git};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::time::{sleep, timeout};
use tracing::Level;

const WAIT_SECS: u64 = 90;
const POLL_MILLIS: u64 = 10;
const LOST_SECS: u64 = 2;
const PAUSE_SECS: u64 = 1;
const FREE_THREADS: usize = 20;
const MANY_DRAFTS: usize = 22;
const QUIT_SECS: u64 = 10;
const FIRST_PAGE_END: u64 = 2401;
const TOKEN: &str = "ghp_e29secret";
const GRAPHQL: &str = "/api/graphql";
const ADD_REVIEW: &str = "addPullRequestReview";
const THREAD: &str = "addPullRequestReviewThread";
const REPLY: &str = "addPullRequestReviewThreadReply";
const SUBMIT: &str = "submitPullRequestReview";
const DELETE_COMMENT: &str = "deletePullRequestReviewComment";
const DELETE_REVIEW: &str = "deletePullRequestReview";
const MUTATIONS: [&str; 6] = [
    ADD_REVIEW,
    THREAD,
    REPLY,
    SUBMIT,
    DELETE_COMMENT,
    DELETE_REVIEW,
];
const PENDING: &str = "pending";
const REVIEW_STATE: &str = "state";
const THREADS: &str = "threads";
const PRIYAS: &str = "And the limit?";
const POST_LINE: &str = "POST /api/v3/repos/acme/api/pulls/482/comments";
const POST_ISSUE: &str = "POST /api/v3/repos/acme/api/issues/482/comments";
const GITLAB_DRAFT_NOTES: &str =
    "GET /api/v4/projects/acme%2Fapi/merge_requests/482/draft_notes?per_page=100&page=1";
const GITLAB_DELETE_501: &str =
    "DELETE /api/v4/projects/acme%2Fapi/merge_requests/482/draft_notes/501";
const NOT_YET: &str = ". Nothing was posted yet";
const MAY_HAVE_ARRIVED: &str = ". Your review may have arrived: check #482 before you submit again";
const NULL_THREAD: &str = r#"{"data":{"addPullRequestReviewThread":{"thread":null}}}"#;
const TOO_LONG: &str = r#"{"data":{"addPullRequestReviewThread":null},"errors":[{"type":"UNPROCESSABLE","message":"Body is too long"}]}"#;
const GONE_REPLY: &str = r#"{"data":{"addPullRequestReviewThreadReply":null},"errors":[{"type":"NOT_FOUND","message":"Could not resolve to a node"}]}"#;
const RATE_LIMITED: &str =
    r#"{"data":null,"errors":[{"type":"RATE_LIMITED","message":"API rate limit exceeded"}]}"#;

type Github = Arc<dyn Fn(&Request) -> Answer + Send + Sync>;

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

struct Session {
    server: FakeGitLab,
    sandbox: TempDir,
    repo: PathBuf,
    core: Core,
    project: ProjectId,
}

impl Session {
    async fn start(origin: &MrOrigin, server: FakeGitLab) -> Session {
        Session::start_as(origin, server, "forge = \"github\"\n").await
    }

    // `forge`: the account's extra settings line
    async fn start_as(origin: &MrOrigin, server: FakeGitLab, forge: &str) -> Session {
        let sandbox = TempDir::new().unwrap();
        own_git(&sandbox.path().join("bin"));
        origin.set_origin(&format!("{}/acme/api.git", server.url));
        account(sandbox.path(), &server.url, forge);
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

    async fn open_mr(&self, number: u64) -> ReviewId {
        self.open_as(&format!("#{number}"), number).await
    }

    async fn open_as(&self, query: &str, number: u64) -> ReviewId {
        self.core
            .send(UiMsg::OpenMr(self.project, query.to_string()));
        let state = wait_for(&self.core, |state| {
            current_review(state).is_some_and(|review| {
                matches!(review.target, Target::Mr { number: found, .. } if found == number)
                    && review.load == Load::Ready
                    && review.stored == Stored::Loaded
                    && review.threads.load == Load::Ready
                    && review.threads.found.is_some()
            })
        })
        .await;
        current_review(&state).unwrap().review_id
    }

    async fn keep(&self, review_id: ReviewId, anchor: Anchor, body: &str) {
        let input = DraftInput {
            draft_id: None,
            anchor,
            quote: "".into(),
            body: body.into(),
            at: current_review(&self.state()).unwrap().diff_refs.clone(),
        };
        self.core.send(UiMsg::SaveDraft(review_id, input));
        wait_for(&self.core, |state| {
            draft_bodies(state).iter().any(|kept| kept == body)
        })
        .await;
    }

    async fn check(&self, review_id: ReviewId) -> Arc<State> {
        let since = self.mark();
        self.core.send(UiMsg::CheckSubmit(review_id));
        until(|| self.calls(since).iter().any(|call| call == PENDING)).await;
        self.checked().await
    }

    async fn checked(&self) -> Arc<State> {
        wait_for(&self.core, |state| {
            matches!(state.submission.load, Some(Load::Ready | Load::Failed(_))) && settled(state)
        })
        .await
    }

    fn press(&self, review_id: ReviewId, summary: &str, verdict: Verdict) -> Option<JobId> {
        let state = self.state();
        let review = current_review(&state).unwrap();
        let input = SubmitInput {
            draft_ids: review.drafts.iter().map(|draft| draft.draft_id).collect(),
            browser: state
                .submission
                .browser
                .iter()
                .map(|draft| draft.draft_note_id)
                .collect(),
            summary: summary.into(),
            verdict,
        };
        self.core.send(UiMsg::Submit(review_id, input));
        state.submission.job_id
    }

    async fn ended(&self, before: Option<JobId>) -> Arc<State> {
        wait_for(&self.core, |state| {
            state.submission.job_id != before
                && state
                    .submission
                    .job_id
                    .is_some_and(|job_id| !state.posts.contains_key(&job_id))
                && settled(state)
        })
        .await
    }

    async fn submit(&self, review_id: ReviewId, summary: &str, verdict: Verdict) -> Arc<State> {
        let before = self.press(review_id, summary, verdict);
        self.ended(before).await
    }

    fn comment_now(&self, review_id: ReviewId, draft_id: Option<&str>, anchor: Anchor, body: &str) {
        let kept = draft_id.map(|kept| {
            drafts(&self.state())
                .into_iter()
                .find(|draft| &*draft.body == kept)
                .expect("a draft with this text")
                .draft_id
        });
        let input = DraftInput {
            draft_id: kept,
            anchor,
            quote: "".into(),
            body: body.into(),
            at: None,
        };
        self.core.send(UiMsg::PostNow(review_id, input));
    }

    async fn post_failed(&self) -> Arc<State> {
        wait_for(&self.core, |state| {
            !state.posts.is_empty()
                && state
                    .posts
                    .values()
                    .all(|post| post.state == PostState::Failed)
                && settled(state)
        })
        .await
    }

    fn mark(&self) -> usize {
        self.server.requests().len()
    }

    fn calls(&self, since: usize) -> Vec<String> {
        self.server.requests()[since..].iter().map(call).collect()
    }

    // every request that can change something on the server; git's own fetches are POSTs too
    fn writes(&self, since: usize) -> Vec<String> {
        let mut calls = self.calls(since);
        calls.retain(|call| {
            MUTATIONS.contains(&call.as_str())
                || !call.starts_with("GET ") && call.contains(" /api/")
        });
        calls
    }

    fn times(&self, since: usize, wanted: &str) -> usize {
        self.calls(since)
            .iter()
            .filter(|call| *call == wanted)
            .count()
    }

    fn sent_to(&self, since: usize, wanted: &str) -> Vec<Value> {
        self.server.requests()[since..]
            .iter()
            .filter(|request| call(request) == wanted)
            .map(variables)
            .collect()
    }

    fn reviews(&self) -> PathBuf {
        self.sandbox.path().join("state/reviews")
    }

    fn review_files(&self, extension: &str) -> Vec<PathBuf> {
        fs::read_dir(self.reviews())
            .into_iter()
            .flatten()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|found| found == extension))
            .collect()
    }

    fn file(&self) -> Value {
        let files = self.review_files("uploads");
        let path = files.first().expect("an uploads file");
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    }

    fn changed(&self) -> String {
        format!(
            "Your drafts on {} have changed and nothing was posted: check the list, then submit \
             again",
            self.host()
        )
    }

    fn unreachable(&self) -> String {
        format!("Couldn't reach {}: ", self.host())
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

fn account(sandbox: &Path, url: &str, forge: &str) {
    fs::create_dir_all(sandbox.join("config")).unwrap();
    fs::write(
        sandbox.join("config/settings.toml"),
        format!("[[accounts]]\nurl = \"{url}\"\n{forge}"),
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

fn arrived<T>(receiver: &mpsc::Receiver<T>) -> T {
    receiver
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

fn settled(state: &State) -> bool {
    !matches!(state.submission.load, Some(Load::Loading { .. }))
        && !matches!(state.refresh, Refresh::Looking(_) | Refresh::Running(_))
        && current_review(state)
            .is_some_and(|review| !matches!(review.threads.load, Load::Loading { .. }))
}

fn drafts(state: &State) -> Vec<Draft> {
    current_review(state).unwrap().drafts.to_vec()
}

fn draft_bodies(state: &State) -> Vec<String> {
    drafts(state)
        .iter()
        .map(|draft| draft.body.to_string())
        .collect()
}

fn browser_bodies(state: &State) -> Vec<String> {
    state
        .submission
        .browser
        .iter()
        .map(|draft| draft.body.to_string())
        .collect()
}

fn problem(state: &State) -> Option<&str> {
    state.submission.problem.as_deref()
}

// how many notes of the loaded comments say `body`
fn said(state: &State, body: &str) -> usize {
    current_review(state)
        .and_then(|review| review.threads.found.as_ref())
        .map_or(0, |found| {
            found
                .threads
                .iter()
                .flat_map(|thread| &thread.notes)
                .filter(|note| &*note.body == body)
                .count()
        })
}

fn newest_notice(state: &State) -> Option<NoticeId> {
    state.notices.iter().map(|notice| notice.notice_id).max()
}

fn sent(request: &Request) -> Value {
    serde_json::from_slice(&request.body).unwrap_or_default()
}

fn variables(request: &Request) -> Value {
    sent(request)["variables"].clone()
}

// a GraphQL request by its mutation or by what it asks, else the method and the path
fn call(request: &Request) -> String {
    if request.path != GRAPHQL {
        return format!("{} {}", request.method, request.path);
    }
    let query = sent(request)["query"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    if let Some(name) = MUTATIONS
        .iter()
        .find(|name| query.contains(&format!("{name}(")))
    {
        return name.to_string();
    }
    let name = if query.contains("viewerDidAuthor") {
        PENDING
    } else if query.contains("reviewThreads") {
        THREADS
    } else if query.contains("node(") && !query.contains("PullRequestReviewThread") {
        REVIEW_STATE
    } else {
        "query"
    };
    name.into()
}

fn reply(status: u16, body: &str) -> Answer {
    Answer {
        status,
        headers: vec![("Content-Type".into(), "application/json".into())],
        body: body.into(),
    }
}

fn closed() -> Answer {
    reply(0, "")
}

fn hang() {
    let (_sender, never) = mpsc::channel::<()>();
    never.recv().ok();
}

fn github(origin: &MrOrigin) -> Github {
    Arc::new(origin.github_answer(TOKEN))
}

fn server(
    github: &Github,
    fault: impl Fn(&Request, &dyn Fn(&Request) -> Answer) -> Answer + Send + Sync + 'static,
) -> FakeGitLab {
    let github = Arc::clone(github);
    FakeGitLab::start(move |request| fault(request, &*github))
}

fn plain(github: &Github) -> FakeGitLab {
    server(github, |request, answer| answer(request))
}

// the call of `wanted` number `nth`, from 0, gets `instead` and stores nothing
fn refusing(
    github: &Github,
    wanted: &'static str,
    nth: usize,
    instead: &'static str,
) -> FakeGitLab {
    let calls = AtomicUsize::new(0);
    server(github, move |request, answer| {
        if call(request) == wanted && calls.fetch_add(1, Ordering::SeqCst) == nth {
            return reply(200, instead);
        }
        answer(request)
    })
}

// the answer to the query of the pending review, with `change` over the pull request
fn altered(mut answer: Answer, change: impl FnOnce(&mut Value)) -> Answer {
    let mut body: Value = serde_json::from_slice(&answer.body).unwrap();
    change(&mut body["data"]["repository"]["pullRequest"]);
    answer.body = body.to_string().into_bytes();
    answer
}

// #471 is merged and your own: the popover must have been checked while it wasn't
fn looks_open(github: &Github) -> FakeGitLab {
    server(github, |request, answer| {
        if call(request) != PENDING {
            return answer(request);
        }
        altered(answer(request), |pull| {
            pull["state"] = "OPEN".into();
            pull["viewerDidAuthor"] = false.into();
        })
    })
}

// what is done on GitHub itself, which the server's log doesn't have
fn on_github(github: &Github, path: &str, body: &Value) -> Value {
    let request = Request {
        method: "POST".into(),
        path: path.into(),
        authorization: Some(format!("Bearer {TOKEN}")),
        headers: Vec::new(),
        body: body.to_string().into_bytes(),
    };
    serde_json::from_slice(&github(&request).body).unwrap_or_default()
}

fn mutate(github: &Github, name: &str, variables: Value) {
    let query = format!("mutation {{ {name}(input: {{}}) {{ clientMutationId }} }}");
    let body = json!({ "query": query, "variables": variables });
    let answer = on_github(github, GRAPHQL, &body);
    assert!(answer["errors"].is_null(), "{answer}");
}

// the ids of the comments in your pending review of #482; None: you have none
fn pending_ids(github: &Github) -> Option<Vec<String>> {
    let body = json!({ "query": "query { viewerDidAuthor }", "variables": { "number": 482 } });
    let answer = on_github(github, GRAPHQL, &body);
    let review = &answer["data"]["repository"]["pullRequest"]["reviews"]["nodes"][0];
    let comments = review["comments"]["nodes"].as_array()?;
    Some(
        comments
            .iter()
            .filter_map(|comment| comment["fullDatabaseId"].as_str().map(str::to_string))
            .collect(),
    )
}

fn new_line(line: u32) -> LineRef {
    LineRef {
        side: LineSide::New,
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
    lines(path, new_line(line), new_line(line))
}

fn token(line: u32) -> Anchor {
    on_new("src/token.rs", line)
}

fn reply_to_first() -> Anchor {
    Anchor::Reply {
        thread_id: "PRRT_1".into(),
    }
}

// the drafts of AC 111: a line, a range over both sides, a file, a reply and a general one
async fn keep_five(s: &Session, review_id: ReviewId, bodies: [&str; 5]) {
    let old = LineRef {
        side: LineSide::Old,
        line: 1,
    };
    let anchors = [
        token(2),
        lines("src/token.rs", old, new_line(2)),
        Anchor::File {
            path: "src/log.rs".into(),
        },
        reply_to_first(),
        Anchor::General,
    ];
    for (anchor, body) in anchors.into_iter().zip(bodies) {
        s.keep(review_id, anchor, body).await;
    }
}

// "One" on new 1 and "Two" on new 2 of src/token.rs, checked and submitted
async fn submit_two(origin: &MrOrigin, server: FakeGitLab) -> (Session, ReviewId, Arc<State>) {
    let s = Session::start(origin, server).await;
    let review_id = s.open_mr(482).await;
    s.keep(review_id, token(1), "One").await;
    s.keep(review_id, token(2), "Two").await;
    s.check(review_id).await;
    let state = s.submit(review_id, "", Verdict::Comment).await;
    (s, review_id, state)
}

// AC 115's first row: GitHub takes "One" and not "Two"
async fn one_of_two(origin: &MrOrigin, github: &Github) -> (Session, ReviewId) {
    let server = refusing(github, THREAD, 1, NULL_THREAD);
    let (s, review_id, _) = submit_two(origin, server).await;
    (s, review_id)
}

// "One" on new 2 and the general "Five", submitted: GitHub stores the review and closes the
// connection, and its state can't be read while `down`
async fn lost_and_unread(
    origin: &MrOrigin,
    github: &Github,
) -> (Session, ReviewId, Arc<AtomicBool>, Arc<State>) {
    let down = Arc::new(AtomicBool::new(true));
    let serving = Arc::clone(&down);
    let server = server(github, move |request, answer| {
        match call(request).as_str() {
            SUBMIT => {
                answer(request);
                closed()
            }
            REVIEW_STATE if serving.load(Ordering::SeqCst) => reply(502, ""),
            _ => answer(request),
        }
    });
    let s = Session::start(origin, server).await;
    let review_id = s.open_mr(482).await;
    s.keep(review_id, token(2), "One").await;
    s.keep(review_id, Anchor::General, "Five").await;
    s.check(review_id).await;
    let state = s.submit(review_id, "", Verdict::Comment).await;
    (s, review_id, down, state)
}

// the end of AC 121: the check finds the review, and with its drafts gone the mark goes too
async fn assert_found(s: &Session, review_id: ReviewId) {
    let since = s.mark();
    let state = s.check(review_id).await;

    assert_eq!(state.submission.load, Some(Load::Ready));
    assert!(drafts(&state).is_empty(), "{:?}", draft_bodies(&state));
    assert!(s.writes(since).is_empty(), "{:?}", s.calls(since));
    assert_eq!(s.file(), json!({ "ids": [] }));
}

// E29 AC 110: the check offers the verdicts that GitHub takes from you.
// GIVEN #482, the merged #471 by you, #482 as your own and #482 closed
// WHEN the popover is checked
// THEN #482 offers all three verdicts, the others Comment alone
// AND there is no browser draft, one query of the pending review, no mutation and no uploads file
#[tokio::test]
async fn the_check_offers_the_verdicts_github_takes() {
    let all = [Verdict::Comment, Verdict::Approve, Verdict::RequestChanges];
    let cases = [
        (482, None, &all[..]),
        (471, None, &all[..1]),
        (482, Some(("viewerDidAuthor", json!(true))), &all[..1]),
        (482, Some(("state", json!("CLOSED"))), &all[..1]),
    ];
    for (number, change, verdicts) in cases {
        let (_dir, origin) = fixture();
        let github = github(&origin);
        let case = format!("#{number} {change:?}");
        let server = server(&github, move |request, answer| match &change {
            Some((field, value)) if call(request) == PENDING => {
                altered(answer(request), |pull| pull[*field] = value.clone())
            }
            _ => answer(request),
        });
        let s = Session::start(&origin, server).await;
        let review_id = s.open_mr(number).await;
        let since = s.mark();

        let state = s.check(review_id).await;

        assert_eq!(state.submission.load, Some(Load::Ready), "{case}");
        assert_eq!(state.submission.verdicts[..], *verdicts, "{case}");
        assert!(state.submission.browser.is_empty(), "{case}");
        assert_eq!(s.times(since, PENDING), 1, "{case}");
        assert!(s.writes(since).is_empty(), "{:?}", s.calls(since));
        assert!(s.review_files("uploads").is_empty(), "{case}");
    }
}

// E29 AC 111: a submit sends one review with everything in it.
// GIVEN "One" on new 2, "Two" on old 1 to new 2, "Three" on a file, "Four" in reply, "Five" general
// WHEN submitted with the summary "Sum" and Approve
// THEN a review is opened on the head, each comment is added and the review is submitted
// AND its text is "Sum", a blank line and "Five"
// AND there is no draft, problem or notice, the comments show and the uploads file is empty
#[tokio::test]
async fn a_review_goes_out_as_one() {
    let (_dir, origin) = fixture();
    let github = github(&origin);
    let s = Session::start(&origin, plain(&github)).await;
    let review_id = s.open_mr(482).await;
    keep_five(&s, review_id, ["One", "Two", "Three", "Four", "Five"]).await;
    s.check(review_id).await;
    let since = s.mark();

    let state = s.submit(review_id, "Sum", Verdict::Approve).await;

    assert_eq!(
        s.writes(since),
        [ADD_REVIEW, THREAD, THREAD, THREAD, REPLY, SUBMIT]
    );
    assert_eq!(
        s.sent_to(since, ADD_REVIEW),
        [json!({ "id": "PR_482", "commit": origin.head })]
    );
    assert_eq!(
        s.sent_to(since, THREAD),
        [
            json!({ "review": "PRR_1", "body": "One", "path": "src/token.rs", "subject": "LINE",
                    "line": 2, "side": "RIGHT" }),
            json!({ "review": "PRR_1", "body": "Two", "path": "src/token.rs", "subject": "LINE",
                    "line": 2, "side": "RIGHT", "startLine": 1, "startSide": "LEFT" }),
            json!({ "review": "PRR_1", "body": "Three", "path": "src/log.rs", "subject": "FILE" }),
        ]
    );
    assert_eq!(
        s.sent_to(since, REPLY),
        [json!({ "review": "PRR_1", "thread": "PRRT_1", "body": "Four" })]
    );
    assert_eq!(
        s.sent_to(since, SUBMIT),
        [json!({ "review": "PRR_1", "event": "APPROVE", "body": "Sum\n\nFive" })]
    );
    assert!(drafts(&state).is_empty());
    assert_eq!(problem(&state), None);
    assert!(state.notices.is_empty(), "{:?}", state.notices);
    for body in ["One", "Two", "Three", "Four", "Sum\n\nFive"] {
        assert_eq!(said(&state, body), 1, "{body}");
    }
    assert_eq!(s.file(), json!({ "ids": [] }));
}

// E29 AC 112: a verdict can go without comments, but Request changes needs a text.
// GIVEN no drafts
// WHEN submitted with Approve, with Request changes and "Sum", with Request changes and nothing
// THEN the first has the event APPROVE and no body, the second REQUEST_CHANGES with "Sum"
// AND the third says that it needs a comment or a summary, and sends no mutation
#[tokio::test]
async fn a_verdict_goes_without_comments() {
    let cases = [
        (
            "",
            Verdict::Approve,
            Some(json!({ "review": "PRR_1", "event": "APPROVE" })),
        ),
        (
            "Sum",
            Verdict::RequestChanges,
            Some(json!({ "review": "PRR_1", "event": "REQUEST_CHANGES", "body": "Sum" })),
        ),
        ("", Verdict::RequestChanges, None),
    ];
    for (summary, verdict, submitted) in cases {
        let (_dir, origin) = fixture();
        let github = github(&origin);
        let s = Session::start(&origin, plain(&github)).await;
        let review_id = s.open_mr(482).await;
        s.check(review_id).await;
        let since = s.mark();

        let state = s.submit(review_id, summary, verdict).await;

        match submitted {
            Some(submitted) => {
                assert_eq!(problem(&state), None, "{submitted}");
                assert_eq!(s.writes(since), [ADD_REVIEW, SUBMIT], "{submitted}");
                assert_eq!(s.sent_to(since, SUBMIT), [submitted]);
            }
            None => {
                let text = format!("Requesting changes needs a comment or a summary{NOT_YET}");
                assert_eq!(problem(&state), Some(&*text));
                assert!(s.writes(since).is_empty(), "{:?}", s.calls(since));
            }
        }
    }
}

// E29 AC 113: a review that you started in the browser goes along.
// GIVEN a pending review with "From the browser" and a draft "One"
// WHEN checked
// THEN the browser draft 2301 on new 1 of src/log.rs is listed
// WHEN submitted
// THEN no review is opened, both comments are posted and 2301 is never deleted
#[tokio::test]
async fn a_pending_review_of_the_browser_goes_along() {
    let (_dir, origin) = fixture();
    let github = github(&origin);
    on_github(&github, "/pending", &Value::Null);
    let s = Session::start(&origin, plain(&github)).await;
    let review_id = s.open_mr(482).await;
    s.keep(review_id, token(2), "One").await;
    let since = s.mark();

    let state = s.check(review_id).await;

    let from_browser = BrowserDraft {
        draft_note_id: 2301,
        anchor: on_new("src/log.rs", 1),
        body: "From the browser".into(),
        at: None,
    };
    assert_eq!(state.submission.browser[..], [from_browser]);

    let state = s.submit(review_id, "", Verdict::Comment).await;

    assert_eq!(s.writes(since), [THREAD, SUBMIT]);
    assert_eq!(problem(&state), None);
    assert!(drafts(&state).is_empty());
    assert!(state.submission.browser.is_empty());
    assert_eq!(said(&state, "From the browser"), 1);
    assert_eq!(said(&state, "One"), 1);
}

// E29 AC 114: what you haven't seen is not posted.
// GIVEN a checked pending review with "From the browser"
// WHEN its text changes, or a second comment is added, and you submit
// THEN it says that your drafts have changed, sends no mutation and lists what is there now
#[tokio::test]
async fn changed_browser_drafts_stop_the_submit() {
    let cases = [
        (true, &["Changed in the browser"][..]),
        (false, &["From the browser", "Second"][..]),
    ];
    for (edited, listed) in cases {
        let (_dir, origin) = fixture();
        let github = github(&origin);
        on_github(&github, "/pending", &Value::Null);
        let changed = Arc::new(AtomicBool::new(false));
        let serving = Arc::clone(&changed);
        let server = server(&github, move |request, answer| {
            if call(request) == PENDING && serving.load(Ordering::SeqCst) {
                return altered(answer(request), |pull| {
                    pull["reviews"]["nodes"][0]["comments"]["nodes"][0]["body"] =
                        "Changed in the browser".into();
                });
            }
            answer(request)
        });
        let s = Session::start(&origin, server).await;
        let review_id = s.open_mr(482).await;
        s.keep(review_id, token(2), "One").await;
        s.check(review_id).await;
        if edited {
            changed.store(true, Ordering::SeqCst);
        } else {
            let comment = json!({ "review": "PRR_1", "body": "Second", "path": "src/log.rs",
                                  "subject": "LINE", "line": 1, "side": "RIGHT" });
            mutate(&github, THREAD, comment);
        }
        let since = s.mark();

        let state = s.submit(review_id, "", Verdict::Comment).await;

        assert_eq!(problem(&state), Some(&*s.changed()), "{edited}");
        assert!(s.writes(since).is_empty(), "{:?}", s.calls(since));
        assert_eq!(browser_bodies(&state), listed, "{edited}");
        assert_eq!(draft_bodies(&state), ["One"], "{edited}");
    }
}

// E29 AC 115: a comment that GitHub doesn't take stops the submit and is named.
// GIVEN the second thread answers null or "Body is too long", or a reply answers NOT_FOUND
// WHEN submitted
// THEN the problem names the draft and the reason, and says that nothing was posted yet
// AND nothing is submitted and all drafts stay
// AND after a refusal with errors the uploads file has no sending
#[tokio::test]
async fn a_refused_comment_is_named() {
    let two = vec![(token(1), "One"), (token(2), "Two")];
    let cases = [
        (
            THREAD,
            1,
            NULL_THREAD,
            two.clone(),
            "token.rs:2: HOST didn't take this comment: its line may not be in HOST's diff",
        ),
        (
            THREAD,
            1,
            TOO_LONG,
            two,
            "token.rs:2: HOST answered with an error: Body is too long",
        ),
        (
            REPLY,
            0,
            GONE_REPLY,
            vec![(reply_to_first(), "Four")],
            "Four: This thread is no longer on HOST",
        ),
    ];
    for (wanted, nth, instead, kept, text) in cases {
        let (_dir, origin) = fixture();
        let github = github(&origin);
        let s = Session::start(&origin, refusing(&github, wanted, nth, instead)).await;
        let review_id = s.open_mr(482).await;
        for (anchor, body) in &kept {
            s.keep(review_id, anchor.clone(), body).await;
        }
        s.check(review_id).await;
        let since = s.mark();

        let state = s.submit(review_id, "", Verdict::Comment).await;

        let text = format!("{}{NOT_YET}", text.replace("HOST", s.host()));
        assert_eq!(problem(&state), Some(&*text));
        assert_eq!(s.times(since, SUBMIT), 0, "{text}");
        let bodies: Vec<&str> = kept.iter().map(|&(_, body)| body).collect();
        assert_eq!(draft_bodies(&state), bodies, "{text}");
        if instead.contains("errors") {
            assert!(s.file()["sending"].is_null(), "{}", s.file());
        }
    }
}

// E29 AC 116: what a stopped submit left behind is deleted, and not taken for the browser's.
// GIVEN the submit of AC 115, and then a server that is well
// WHEN checked
// THEN one deletePullRequestReview is the only mutation and there is no browser draft
// AND none either when the server still lists the deleted comment at the next look
// AND the check after that empties the file
// WHEN submitted
// THEN each draft is posted once
#[tokio::test]
async fn leftovers_are_deleted_with_their_review() {
    let (_dir, origin) = fixture();
    let github = github(&origin);
    // after the delete the list of the pending review comes once more as before it
    let before = Mutex::new(Vec::new());
    let deleted = AtomicBool::new(false);
    let stale = AtomicBool::new(false);
    let threads = AtomicUsize::new(0);
    let server = server(&github, move |request, answer| {
        match call(request).as_str() {
            THREAD if threads.fetch_add(1, Ordering::SeqCst) == 1 => reply(200, NULL_THREAD),
            DELETE_REVIEW => {
                if !deleted.swap(true, Ordering::SeqCst) {
                    stale.store(true, Ordering::SeqCst);
                }
                answer(request)
            }
            PENDING => {
                if stale.swap(false, Ordering::SeqCst) {
                    return reply(200, &String::from_utf8_lossy(&before.lock().unwrap()));
                }
                let live = answer(request);
                before.lock().unwrap().clone_from(&live.body);
                live
            }
            _ => answer(request),
        }
    });
    let (s, review_id, _) = submit_two(&origin, server).await;

    let since = s.mark();
    let state = s.check(review_id).await;

    assert_eq!(s.writes(since), [DELETE_REVIEW]);
    assert!(state.submission.browser.is_empty());

    let state = s.check(review_id).await;

    assert_eq!(state.submission.load, Some(Load::Ready));
    assert!(state.submission.browser.is_empty());

    let state = s.check(review_id).await;

    assert!(state.submission.browser.is_empty());
    assert_eq!(s.file(), json!({ "ids": [] }));

    let state = s.submit(review_id, "", Verdict::Comment).await;

    assert_eq!(problem(&state), None);
    assert!(drafts(&state).is_empty());
    assert_eq!(said(&state, "One"), 1);
    assert_eq!(said(&state, "Two"), 1);
}

// E29 AC 117: in a review of the browser only rever's own comments are deleted.
// GIVEN AC 115 in a review with the browser's 2301, and the same after you deleted 2301 there
// WHEN checked
// THEN only PRRC_2201 is deleted and the review stays
// AND the browser draft is 2301, or there is none
#[tokio::test]
async fn a_browser_review_keeps_what_rever_did_not_add() {
    for removed in [false, true] {
        let (_dir, origin) = fixture();
        let github = github(&origin);
        on_github(&github, "/pending", &Value::Null);
        let (s, review_id) = one_of_two(&origin, &github).await;
        if removed {
            mutate(&github, DELETE_COMMENT, json!({ "id": "PRRC_2301" }));
        }
        let since = s.mark();

        let state = s.check(review_id).await;

        assert_eq!(s.writes(since), [DELETE_COMMENT], "{removed}");
        assert_eq!(
            s.sent_to(since, DELETE_COMMENT),
            [json!({ "id": "PRRC_2201" })]
        );
        let listed: Vec<u64> = state
            .submission
            .browser
            .iter()
            .map(|draft| draft.draft_note_id)
            .collect();
        let left: &[u64] = if removed { &[] } else { &[2301] };
        assert_eq!(listed, left, "{removed}");
        let theirs: &[&str] = if removed { &[] } else { &["2301"] };
        assert_eq!(pending_ids(&github).unwrap(), theirs, "{removed}");
    }
}

// E29 AC 118: a comment whose upload answer is lost is still known as rever's.
// GIVEN the second thread is stored and the connection closed
// WHEN submitted and checked
// THEN the problem has no name and says that nothing was posted
// AND the check deletes the review, once
#[tokio::test]
async fn a_lost_upload_is_claimed() {
    let (_dir, origin) = fixture();
    let github = github(&origin);
    let threads = AtomicUsize::new(0);
    let server = server(&github, move |request, answer| {
        if call(request) == THREAD && threads.fetch_add(1, Ordering::SeqCst) == 1 {
            answer(request);
            return closed();
        }
        answer(request)
    });
    let (s, review_id, state) = submit_two(&origin, server).await;

    let text = problem(&state).expect("a problem");
    assert!(text.starts_with(&s.unreachable()), "{text}");
    assert!(text.ends_with(NOT_YET), "{text}");

    let state = s.check(review_id).await;

    assert!(state.submission.browser.is_empty());
    assert_eq!(s.times(0, DELETE_REVIEW), 1);
    assert_eq!(s.times(0, DELETE_COMMENT), 0);
}

// E29 AC 118: a review whose opening was lost is deleted, unless it has a text of its own.
// GIVEN addPullRequestReview is stored and the connection closed
// WHEN submitted
// THEN nothing else is sent, and the uploads file has opened
// WHEN checked
// THEN the empty review is deleted
// AND a pending review with a text of its own is left alone
#[tokio::test]
async fn a_review_whose_opening_was_lost_is_deleted() {
    for texted in [false, true] {
        let (_dir, origin) = fixture();
        let github = github(&origin);
        let server = server(&github, move |request, answer| {
            match call(request).as_str() {
                ADD_REVIEW => {
                    answer(request);
                    closed()
                }
                PENDING if texted => altered(answer(request), |pull| {
                    if let Some(review) = pull["reviews"]["nodes"].get_mut(0) {
                        review["body"] = "Written by a tool".into();
                    }
                }),
                _ => answer(request),
            }
        });
        let s = Session::start(&origin, server).await;
        let review_id = s.open_mr(482).await;
        s.keep(review_id, token(2), "One").await;
        s.check(review_id).await;
        let since = s.mark();

        let state = s.submit(review_id, "", Verdict::Comment).await;

        let text = problem(&state).expect("a problem");
        assert!(text.ends_with(NOT_YET), "{text}");
        assert_eq!(s.writes(since), [ADD_REVIEW], "{texted}");
        assert_eq!(s.file()["opened"], true, "{}", s.file());
        let since = s.mark();

        s.check(review_id).await;

        let deleted: &[&str] = if texted { &[] } else { &[DELETE_REVIEW] };
        assert_eq!(s.writes(since), deleted, "{texted}");
        assert_eq!(pending_ids(&github), texted.then(Vec::new), "{texted}");
    }
}

// E29 AC 119: a rate limit stops the submit at once, without a draft's name.
// GIVEN the second thread answers RATE_LIMITED
// WHEN submitted
// THEN the problem is the rate limit's text and that nothing was posted
// AND nothing is written or looked up after it
#[tokio::test]
async fn a_rate_limit_stops_the_review() {
    let (_dir, origin) = fixture();
    let github = github(&origin);
    let server = refusing(&github, THREAD, 1, RATE_LIMITED);

    let (s, _, state) = submit_two(&origin, server).await;

    let text = format!("{} rate limit: try again in 60 s{NOT_YET}", s.host());
    assert_eq!(problem(&state), Some(&*text));
    let calls = s.calls(0);
    let at = calls.iter().rposition(|call| call == THREAD).unwrap();
    let after = &calls[at + 1..];
    assert!(
        !after
            .iter()
            .any(|call| call == PENDING || MUTATIONS.contains(&call.as_str())),
        "{after:?}"
    );
}

// E29 AC 120: a submit whose answer is lost is looked up after a wait.
// GIVEN GitHub stores the review and closes the connection
// WHEN submitted
// THEN after 2 s there is no draft and no problem
// AND the review was submitted once, and the state of PRR_1 was asked once
// Superseded by E19 AC 118: and once more by the check that drops the mark
#[tokio::test]
async fn a_lost_submit_is_looked_up() {
    let (_dir, origin) = fixture();
    let github = github(&origin);
    let times = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&times);
    let server = server(&github, move |request, answer| {
        match call(request).as_str() {
            SUBMIT => {
                answer(request);
                log.lock().unwrap().push(Instant::now());
                closed()
            }
            REVIEW_STATE => {
                log.lock().unwrap().push(Instant::now());
                answer(request)
            }
            _ => answer(request),
        }
    });
    let s = Session::start(&origin, server).await;
    let review_id = s.open_mr(482).await;
    s.keep(review_id, token(2), "One").await;
    s.keep(review_id, Anchor::General, "Five").await;
    s.check(review_id).await;

    let state = s.submit(review_id, "", Verdict::Comment).await;

    assert_eq!(problem(&state), None);
    assert!(drafts(&state).is_empty(), "{:?}", draft_bodies(&state));
    assert_eq!(s.times(0, SUBMIT), 1);
    assert_eq!(
        s.sent_to(0, REVIEW_STATE),
        [
            json!({ "id": "PRR_1", "after": null }),
            json!({ "id": "PRR_1", "after": null })
        ]
    );
    let times = times.lock().unwrap();
    let waited = times[1] - times[0];
    assert!(waited >= Duration::from_secs(LOST_SECS), "{waited:?}");
}

// E29 AC 121 and 122: a submit that can't be looked up is found at a later check.
// GIVEN the review is stored, the connection closed and its state answers 502
// WHEN submitted
// THEN the problem says that the review may have arrived, and "Five" stays
// WHEN the state answers and you check, also after a restart of rever
// THEN there is no draft, no mutation, and the file gets empty
#[tokio::test]
async fn an_unread_submit_is_found_later() {
    for restarted in [false, true] {
        let (_dir, origin) = fixture();
        let github = github(&origin);
        let (mut s, mut review_id, down, state) = lost_and_unread(&origin, &github).await;

        let text = problem(&state).expect("a problem");
        assert!(text.starts_with(&s.unreachable()), "{text}");
        assert!(text.ends_with(MAY_HAVE_ARRIVED), "{text}");
        assert!(draft_bodies(&state).iter().any(|body| body == "Five"));

        down.store(false, Ordering::SeqCst);
        if restarted {
            s.restart().await;
            review_id = s.open_mr(482).await;
        }

        assert_found(&s, review_id).await;
    }
}

// E29 AC 123: a review that is still pending after a lost answer is not submitted.
// GIVEN GitHub closes the connection without submitting, and its state answers 502 at first
// WHEN submitted, then checked
// THEN the review is deleted and the drafts stay, also when the delete answers 502 the first time
// AND with that 502 the mark is still in the file, and the next check goes on
// WHEN submitted again
// THEN each draft is posted once
#[tokio::test]
async fn a_review_that_stayed_pending_is_sent_again() {
    for delete_fails in [false, true] {
        let (_dir, origin) = fixture();
        let github = github(&origin);
        let down = Arc::new(AtomicBool::new(true));
        let serving = Arc::clone(&down);
        let submits = AtomicUsize::new(0);
        let deletes = AtomicUsize::new(0);
        let server = server(&github, move |request, answer| {
            match call(request).as_str() {
                SUBMIT if submits.fetch_add(1, Ordering::SeqCst) == 0 => closed(),
                REVIEW_STATE if serving.load(Ordering::SeqCst) => reply(502, ""),
                DELETE_REVIEW if delete_fails && deletes.fetch_add(1, Ordering::SeqCst) == 0 => {
                    reply(502, "")
                }
                _ => answer(request),
            }
        });
        let s = Session::start(&origin, server).await;
        let review_id = s.open_mr(482).await;
        s.keep(review_id, token(2), "One").await;
        s.keep(review_id, Anchor::General, "Five").await;
        s.check(review_id).await;
        let state = s.submit(review_id, "", Verdict::Comment).await;

        let text = problem(&state).expect("a problem");
        assert!(text.ends_with(MAY_HAVE_ARRIVED), "{text}");
        down.store(false, Ordering::SeqCst);
        if delete_fails {
            let state = s.check(review_id).await;

            assert!(matches!(state.submission.load, Some(Load::Failed(_))));
            assert!(s.file()["publishing"].is_object(), "{}", s.file());
        }
        let since = s.mark();

        let state = s.check(review_id).await;

        assert_eq!(s.writes(since), [DELETE_REVIEW], "{delete_fails}");
        assert_eq!(draft_bodies(&state), ["One", "Five"], "{delete_fails}");
        assert!(s.file()["publishing"].is_null(), "{}", s.file());

        let state = s.submit(review_id, "", Verdict::Comment).await;

        assert_eq!(problem(&state), None, "{delete_fails}");
        assert!(drafts(&state).is_empty(), "{delete_fails}");
        assert_eq!(said(&state, "One"), 1, "{delete_fails}");
        assert_eq!(said(&state, "Five"), 1, "{delete_fails}");
    }
}

// E29 AC 124: GitHub's refusal of the verdict shows, and the drafts stay.
// GIVEN #471, your own, whose popover showed Approve
// WHEN submitted with Approve
// THEN the problem is GitHub's text and that nothing was posted, and the draft stays
#[tokio::test]
async fn a_refused_verdict_keeps_the_drafts() {
    let (_dir, origin) = fixture();
    let github = github(&origin);
    let s = Session::start(&origin, looks_open(&github)).await;
    let review_id = s.open_mr(471).await;
    s.keep(review_id, on_new("src/session.rs", 1), "One").await;
    let state = s.check(review_id).await;
    assert!(state.submission.verdicts.contains(&Verdict::Approve));

    let state = s.submit(review_id, "", Verdict::Approve).await;

    let text = format!(
        "{} answered with an error: Can not approve your own pull request{NOT_YET}",
        s.host()
    );
    assert_eq!(problem(&state), Some(&*text));
    assert_eq!(draft_bodies(&state), ["One"]);
}

// E29 AC 125: a comment first deletes what a stopped submit left behind.
// GIVEN the submit of AC 115, in a review of its own or in one with the browser's 2301
// WHEN a comment on another line is posted now
// THEN the leftovers are deleted before the POST
// AND without 2301 the comment is posted, with it GitHub's pending review is named and 2301 stays
#[tokio::test]
async fn comment_now_deletes_the_leftovers_first() {
    for in_browser in [false, true] {
        let (_dir, origin) = fixture();
        let github = github(&origin);
        if in_browser {
            on_github(&github, "/pending", &Value::Null);
        }
        let (s, review_id) = one_of_two(&origin, &github).await;
        let since = s.mark();

        s.comment_now(review_id, None, token(3), "Three");

        if in_browser {
            let state = s.post_failed().await;
            let text = format!(
                "{} has a pending review of yours: submit it there, or send this with your review",
                s.host()
            );
            assert_eq!(&*state.notices.last().expect("a notice").text, text);
            assert_eq!(s.writes(since), [DELETE_COMMENT, POST_LINE]);
            assert_eq!(pending_ids(&github).unwrap(), ["2301"]);
        } else {
            let state = wait_for(&s.core, |state| {
                state.posts.is_empty() && said(state, "Three") == 1 && settled(state)
            })
            .await;
            assert_eq!(s.writes(since), [DELETE_REVIEW, POST_LINE]);
            assert_eq!(draft_bodies(&state), ["One", "Two"]);
        }
    }
}

// E29 AC 126: a general draft that went with a lost review is not posted a second time.
// GIVEN AC 121, and the state answers again
// WHEN "Five" is posted now
// THEN there is no comment on the conversation, the draft is gone and there is no notice
#[tokio::test]
async fn comment_now_of_a_posted_general_draft_sends_nothing() {
    let (_dir, origin) = fixture();
    let github = github(&origin);
    let (s, review_id, down, _) = lost_and_unread(&origin, &github).await;
    down.store(false, Ordering::SeqCst);
    let since = s.mark();

    s.comment_now(review_id, Some("Five"), Anchor::General, "Five");

    let state = wait_for(&s.core, |state| {
        state.posts.is_empty()
            && !draft_bodies(state).iter().any(|body| body == "Five")
            && settled(state)
    })
    .await;
    assert!(
        !s.writes(since).iter().any(|call| call == POST_ISSUE),
        "{:?}",
        s.calls(since)
    );
    assert!(state.notices.is_empty(), "{:?}", state.notices);
}

// E29 AC 126: while the review can't be looked up, nothing is posted now.
// GIVEN AC 121
// WHEN "Five" is posted now while the state still answers 502
// THEN nothing is sent, the draft stays and there is a notice
#[tokio::test]
async fn comment_now_waits_for_the_state_of_the_review() {
    let (_dir, origin) = fixture();
    let github = github(&origin);
    let (s, review_id, _, state) = lost_and_unread(&origin, &github).await;
    let shown = newest_notice(&state);
    let since = s.mark();

    s.comment_now(review_id, Some("Five"), Anchor::General, "Five");

    let state = s.post_failed().await;
    assert!(s.writes(since).is_empty(), "{:?}", s.calls(since));
    assert!(draft_bodies(&state).iter().any(|body| body == "Five"));
    assert!(newest_notice(&state) > shown, "{:?}", state.notices);
}

// E29 AC 127: a push after the check stops the submit.
// GIVEN a checked popover, then a push
// WHEN submitted
// THEN it says that #482 has new commits, and sends no mutation
#[tokio::test]
async fn a_push_before_the_submit_stops_it() {
    let (_dir, origin) = fixture();
    let github = github(&origin);
    let s = Session::start(&origin, plain(&github)).await;
    let review_id = s.open_mr(482).await;
    s.keep(review_id, token(2), "One").await;
    s.check(review_id).await;
    origin.push();
    let since = s.mark();

    let state = s.submit(review_id, "", Verdict::Comment).await;

    assert_eq!(
        problem(&state),
        Some("#482 has new commits and nothing was posted: check your comments, then submit again")
    );
    assert!(s.writes(since).is_empty(), "{:?}", s.calls(since));
}

// E29 AC 128: many comments go up slowly enough for GitHub's limits.
// GIVEN 22 line drafts
// WHEN submitted
// THEN there are 22 threads, the 21st and 22nd each at least 1 s after the one before
// AND the first 20 come without the pause
#[tokio::test]
async fn many_comments_are_paced() {
    let (_dir, origin) = fixture();
    let github = github(&origin);
    let times = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&times);
    let server = server(&github, move |request, answer| {
        if call(request) == THREAD {
            log.lock().unwrap().push(Instant::now());
        }
        answer(request)
    });
    let s = Session::start(&origin, server).await;
    let review_id = s.open_mr(482).await;
    let bodies: Vec<String> = (0..MANY_DRAFTS)
        .map(|number| format!("Draft {number}"))
        .collect();
    for body in &bodies {
        s.keep(review_id, token(2), body).await;
    }
    s.check(review_id).await;

    let state = s.submit(review_id, "", Verdict::Comment).await;

    assert_eq!(problem(&state), None);
    for body in &bodies {
        assert_eq!(said(&state, body), 1, "{body}");
    }
    let times = times.lock().unwrap();
    assert_eq!(times.len(), MANY_DRAFTS);
    let pause = Duration::from_secs(PAUSE_SECS);
    for at in FREE_THREADS..MANY_DRAFTS {
        let gap = times[at] - times[at - 1];
        assert!(gap >= pause, "thread {at}: {gap:?}");
    }
    // a pause before each of them would take 19 of these
    let free = times[FREE_THREADS - 1] - times[0];
    assert!(free < pause * 19, "{free:?}");
}

// E29 AC 129: quitting during a submit loses nothing.
// GIVEN the review is submitted and the answer hangs
// WHEN rever quits, starts, opens #482 and the popover is checked
// THEN rever quit within 10 s, the file had the mark, and the end is that of AC 122
#[tokio::test]
async fn a_quit_during_the_submit_is_found_later() {
    let (_dir, origin) = fixture();
    let github = github(&origin);
    let (arrivals, submits) = mpsc::channel();
    let server = server(&github, move |request, answer| {
        if call(request) == SUBMIT {
            answer(request);
            arrivals.send(()).ok();
            hang();
        }
        answer(request)
    });
    let mut s = Session::start(&origin, server).await;
    let review_id = s.open_mr(482).await;
    s.keep(review_id, token(2), "One").await;
    s.keep(review_id, Anchor::General, "Five").await;
    s.check(review_id).await;
    s.press(review_id, "", Verdict::Comment);
    arrived(&submits);

    let started = Instant::now();
    s.core.shutdown();
    let waited = started.elapsed();

    assert!(waited < Duration::from_secs(QUIT_SECS), "{waited:?}");
    assert_eq!(s.file()["publishing"]["review"], "PRR_1", "{}", s.file());
    s.restart().await;
    let review_id = s.open_mr(482).await;
    assert_found(&s, review_id).await;
}

// E29 AC 129a: what you submitted in the browser is not sent again.
// GIVEN the submit of AC 115, whose review you then submit in the browser
// WHEN you submit again without a check
// THEN no mutation is sent, "One" is gone from the drafts and "Two" stays
// AND the problem says that your drafts have changed
#[tokio::test]
async fn leftovers_submitted_in_the_browser_are_not_sent_again() {
    let (_dir, origin) = fixture();
    let github = github(&origin);
    let (s, review_id) = one_of_two(&origin, &github).await;
    on_github(&github, "/submit", &Value::Null);
    let since = s.mark();

    let state = s.submit(review_id, "", Verdict::Comment).await;

    assert!(s.writes(since).is_empty(), "{:?}", s.calls(since));
    assert_eq!(draft_bodies(&state), ["Two"]);
    assert_eq!(problem(&state), Some(&*s.changed()));
}

// E29 AC 129b: what you submitted in the browser is not posted now.
// GIVEN the submit of AC 115, whose review you then submit in the browser
// WHEN "One" is posted now
// THEN there is no POST of a comment, the draft is gone and there is no notice
#[tokio::test]
async fn comment_now_finds_what_the_browser_submitted() {
    let (_dir, origin) = fixture();
    let github = github(&origin);
    let (s, review_id) = one_of_two(&origin, &github).await;
    on_github(&github, "/submit", &Value::Null);
    let since = s.mark();

    s.comment_now(review_id, Some("One"), token(1), "One");

    let state = wait_for(&s.core, |state| {
        state.posts.is_empty() && draft_bodies(state) == ["Two"] && settled(state)
    })
    .await;
    assert!(
        !s.writes(since).iter().any(|call| call == POST_LINE),
        "{:?}",
        s.calls(since)
    );
    assert!(state.notices.is_empty(), "{:?}", state.notices);
}

// E29 AC 129c: a summary that the browser left out stays a draft.
// GIVEN AC 124's refusal with the summary "Sum" and a line draft
// AND the review then submitted in the browser
// WHEN checked
// THEN the line draft is gone and "Sum" stays
#[tokio::test]
async fn a_summary_left_out_by_the_browser_stays() {
    let (_dir, origin) = fixture();
    let github = github(&origin);
    let s = Session::start(&origin, looks_open(&github)).await;
    let review_id = s.open_mr(471).await;
    s.keep(review_id, on_new("src/session.rs", 1), "One").await;
    s.check(review_id).await;
    s.submit(review_id, "Sum", Verdict::Approve).await;
    on_github(&github, "/submit", &Value::Null);

    let state = s.check(review_id).await;

    assert_eq!(draft_bodies(&state), ["Sum"]);
}

// E29 AC 129d: a submit that GitHub didn't get is sent again, unless you sent it yourself.
// GIVEN GitHub closes the connection without submitting, and the review is still pending
// WHEN submitted
// THEN the problem says that nothing was posted, and the file has the mark
// WHEN submitted again without a check
// THEN each draft is posted once
// GIVEN the review submitted in the browser before the second press
// THEN no mutation is sent, it says that the last review did arrive, and no line draft stays
#[tokio::test]
async fn a_submit_that_did_not_arrive_is_sent_again() {
    for in_browser in [false, true] {
        let (_dir, origin) = fixture();
        let github = github(&origin);
        let submits = AtomicUsize::new(0);
        let server = server(&github, move |request, answer| {
            if call(request) == SUBMIT && submits.fetch_add(1, Ordering::SeqCst) == 0 {
                return closed();
            }
            answer(request)
        });
        let s = Session::start(&origin, server).await;
        let review_id = s.open_mr(482).await;
        s.keep(review_id, token(2), "One").await;
        s.keep(review_id, Anchor::General, "Five").await;
        s.check(review_id).await;

        let state = s.submit(review_id, "", Verdict::Comment).await;

        let text = problem(&state).expect("a problem");
        assert!(text.starts_with(&s.unreachable()), "{text}");
        assert!(text.ends_with(NOT_YET), "{text}");
        assert!(s.file()["publishing"].is_object(), "{}", s.file());
        if in_browser {
            on_github(&github, "/submit", &Value::Null);
        }
        let since = s.mark();

        let state = s.submit(review_id, "", Verdict::Comment).await;

        if in_browser {
            assert!(s.writes(since).is_empty(), "{:?}", s.calls(since));
            let text = format!(
                "Your last review did arrive on {}: check the list, then submit again",
                s.host()
            );
            assert_eq!(problem(&state), Some(&*text));
            assert_eq!(draft_bodies(&state), ["Five"]);
        } else {
            assert_eq!(problem(&state), None);
            assert!(drafts(&state).is_empty(), "{:?}", draft_bodies(&state));
            assert_eq!(said(&state, "One"), 1);
            assert_eq!(said(&state, "Five"), 1);
        }
    }
}

// E29 AC 129e: what happens while the comments go up stops the submit.
// GIVEN the second thread is held
// WHEN the author pushes meanwhile, or a comment 2302 comes up in the pending review
// THEN the review isn't submitted, and the problem is that of AC 127 or of AC 114
#[tokio::test]
async fn a_change_during_the_uploads_stops_the_submit() {
    for pushed in [true, false] {
        let (_dir, origin) = fixture();
        let github = github(&origin);
        let (arrivals, second) = mpsc::channel();
        let (release, released) = mpsc::channel::<()>();
        let released = Mutex::new(released);
        let added = Arc::new(AtomicBool::new(false));
        let serving = Arc::clone(&added);
        let threads = AtomicUsize::new(0);
        let server = server(&github, move |request, answer| {
            match call(request).as_str() {
                THREAD if threads.fetch_add(1, Ordering::SeqCst) == 1 => {
                    arrivals.send(()).ok();
                    released.lock().unwrap().recv().ok();
                    answer(request)
                }
                PENDING if serving.load(Ordering::SeqCst) => altered(answer(request), |pull| {
                    let comment = json!({ "id": "PRRC_2302", "fullDatabaseId": "2302",
                    "body": "Meanwhile", "path": "src/log.rs", "line": 1, "replyTo": null });
                    pull["reviews"]["nodes"][0]["comments"]["nodes"]
                        .as_array_mut()
                        .unwrap()
                        .push(comment);
                }),
                _ => answer(request),
            }
        });
        let s = Session::start(&origin, server).await;
        let review_id = s.open_mr(482).await;
        s.keep(review_id, token(1), "One").await;
        s.keep(review_id, token(2), "Two").await;
        s.check(review_id).await;
        let since = s.mark();
        let before = s.press(review_id, "", Verdict::Comment);
        arrived(&second);

        if pushed {
            origin.push();
        } else {
            added.store(true, Ordering::SeqCst);
        }
        release.send(()).unwrap();
        let state = s.ended(before).await;

        assert_eq!(s.times(since, SUBMIT), 0, "{pushed}");
        let text = if pushed {
            "#482 has new commits and nothing was posted: check your comments, then submit again"
                .to_string()
        } else {
            s.changed()
        };
        assert_eq!(problem(&state), Some(&*text), "{pushed}");
    }
}

// the list of threads with one more, priya's, whose comment is above rever's pending ones
fn with_priyas(answer: Answer) -> Answer {
    altered(answer, |pull| {
        let threads = pull["reviewThreads"]["nodes"].as_array_mut().unwrap();
        let mut added = threads[1].clone();
        added["id"] = "PRRT_9000".into();
        added["comments"]["nodes"][0]["fullDatabaseId"] = "9000".into();
        added["comments"]["nodes"][0]["body"] = PRIYAS.into();
        threads.push(added);
    })
}

// E29 AC 129f: a draft is looked for above the mark of its first try.
// GIVEN AC 129a, where rever has read a later comment of priya's before the browser's submit
// WHEN submitted again without a check
// THEN no mutation is sent and "One" is gone from the drafts
// AND the problem says that your drafts have changed
#[tokio::test]
async fn leftovers_are_found_after_others_commented() {
    let (_dir, origin) = fixture();
    let github = github(&origin);
    let commented = Arc::new(AtomicBool::new(false));
    let serving = Arc::clone(&commented);
    let threads = AtomicUsize::new(0);
    let server = server(&github, move |request, answer| {
        match call(request).as_str() {
            THREAD if threads.fetch_add(1, Ordering::SeqCst) == 1 => reply(200, NULL_THREAD),
            THREADS if serving.load(Ordering::SeqCst) => with_priyas(answer(request)),
            _ => answer(request),
        }
    });
    let (s, review_id, _) = submit_two(&origin, server).await;
    commented.store(true, Ordering::SeqCst);
    s.core.send(UiMsg::Refresh(review_id));
    wait_for(&s.core, |state| said(state, PRIYAS) == 1 && settled(state)).await;
    on_github(&github, "/submit", &Value::Null);
    let since = s.mark();

    let state = s.submit(review_id, "", Verdict::Comment).await;

    assert!(s.writes(since).is_empty(), "{:?}", s.calls(since));
    assert_eq!(draft_bodies(&state), ["Two"]);
    assert_eq!(problem(&state), Some(&*s.changed()));
}

// E29 AC 129g: a comment that you deleted in the browser stays a draft.
// GIVEN AC 124's refusal with two line drafts
// AND the second's pending comment then deleted, and the review submitted, in the browser
// WHEN checked
// THEN the first draft is gone and the second stays
#[tokio::test]
async fn a_comment_deleted_in_the_browser_stays_a_draft() {
    let (_dir, origin) = fixture();
    let github = github(&origin);
    let s = Session::start(&origin, looks_open(&github)).await;
    let review_id = s.open_mr(471).await;
    s.keep(review_id, on_new("src/session.rs", 1), "One").await;
    s.keep(review_id, on_new("src/session.rs", 2), "Two").await;
    s.check(review_id).await;
    s.submit(review_id, "", Verdict::Approve).await;
    mutate(&github, DELETE_COMMENT, json!({ "id": "PRRC_2202" }));
    on_github(&github, "/submit", &Value::Null);

    let state = s.check(review_id).await;

    assert_eq!(draft_bodies(&state), ["Two"]);
}

fn pending_page(head: &str, ids: std::ops::Range<u64>, cursor: Option<&str>) -> Value {
    let comments: Vec<Value> = ids
        .map(|id| {
            json!({ "id": format!("PRRC_{id}"), "fullDatabaseId": id.to_string(), "body": "x",
                    "path": "src/log.rs", "line": 1, "replyTo": null })
        })
        .collect();
    let page = json!({ "hasNextPage": cursor.is_some(), "endCursor": cursor });
    json!({ "data": { "repository": { "pullRequest": {
        "id": "PR_482",
        "state": "OPEN",
        "viewerDidAuthor": false,
        "headRefOid": head,
        "reviews": { "nodes": [{ "id": "PRR_1", "body": "",
            "comments": { "pageInfo": page, "nodes": comments } }] },
    } } } })
}

// E29 AC 130: a long pending review is read to its end.
// GIVEN 101 comments in the pending review, on two pages
// WHEN checked
// THEN there are 101 browser drafts, and the second query has the cursor
#[tokio::test]
async fn a_long_pending_review_is_read_to_its_end() {
    let (_dir, origin) = fixture();
    let github = github(&origin);
    let first = pending_page(&origin.head, 2301..FIRST_PAGE_END, Some("C1"));
    let second = pending_page(&origin.head, FIRST_PAGE_END..FIRST_PAGE_END + 1, None);
    let server = server(&github, move |request, answer| {
        if call(request) != PENDING {
            return answer(request);
        }
        let page = if variables(request)["after"] == "C1" {
            &second
        } else {
            &first
        };
        reply(200, &page.to_string())
    });
    let s = Session::start(&origin, server).await;
    let review_id = s.open_mr(482).await;
    let since = s.mark();

    let state = s.check(review_id).await;

    assert_eq!(state.submission.browser.len(), 101);
    let asked = s.sent_to(since, PENDING);
    assert_eq!(asked.len(), 2, "{asked:?}");
    assert_eq!(asked[1]["after"], "C1");
}

// E29 AC 131: a submit's texts and the token stay out of the log.
// GIVEN a TRACE log
// WHEN the submits of AC 111 and 115 run
// THEN the log has neither a draft's text nor the token, and one line "submit" per submit
#[tokio::test]
async fn the_drafts_stay_out_of_the_log() {
    let buffer = Buffer::default();
    let writer = buffer.clone();
    tracing_subscriber::fmt()
        .with_max_level(Level::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .init();
    let (_dir, origin) = fixture();
    let github = github(&origin);
    let s = Session::start(&origin, plain(&github)).await;
    let review_id = s.open_mr(482).await;
    let bodies = [
        "Zebra one",
        "Zebra two",
        "Zebra three",
        "Zebra four",
        "Zebra five",
    ];
    keep_five(&s, review_id, bodies).await;
    s.check(review_id).await;
    s.submit(review_id, "Zebra sum", Verdict::Approve).await;
    let first_host = s.host().to_string();
    drop(s);

    let (_dir, origin) = fixture();
    let github = self::github(&origin);
    let s = Session::start(&origin, refusing(&github, THREAD, 1, NULL_THREAD)).await;
    let review_id = s.open_mr(482).await;
    s.keep(review_id, token(1), "Zebra one").await;
    s.keep(review_id, token(2), "Zebra two").await;
    s.check(review_id).await;
    s.submit(review_id, "", Verdict::Comment).await;

    let log = String::from_utf8_lossy(&buffer.0.lock().unwrap()).into_owned();
    for text in ["Zebra", TOKEN] {
        assert!(!log.contains(text), "{text}");
    }
    // the other tests of this file log here too, each with its own server
    for host in [&*first_host, s.host()] {
        let submits = log
            .lines()
            .filter(|line| line.contains("forge call") && line.contains(r#"action="submit""#))
            .filter(|line| line.contains(host))
            .count();
        assert_eq!(submits, 1, "{host}");
    }
}

// E29 AC 132: an uploads file of GitLab from before this step is read as it was.
// GIVEN !482 with a browser draft 501 and a file that names it, with a mark and no new field
// WHEN the popover is checked
// THEN rever deletes 501 as its own, lists no browser draft and drops the mark
// Superseded by E19 AC 117: the file doesn't tell what went up, so 501 stays as a browser draft
#[tokio::test]
async fn an_old_uploads_file_of_gitlab_is_read() {
    let (_dir, origin) = fixture();
    let server = FakeGitLab::start(origin.answer(TOKEN));
    let s = Session::start_as(&origin, server, "").await;
    origin.draft("Left behind");
    let review_id = s.open_as("!482", 482).await;
    s.keep(review_id, Anchor::General, "Why?").await;
    let saved = || {
        s.review_files("json")
            .into_iter()
            .find(|path| fs::read_to_string(path).is_ok_and(|text| text.contains("Why?")))
    };
    until(|| saved().is_some()).await;
    let old =
        r#"{"ids":[501],"publishing":{"drafts":[],"browser":[],"newest":0,"since":0,"arrived":0}}"#;
    fs::write(saved().unwrap().with_extension("uploads"), old).unwrap();
    let since = s.mark();

    s.core.send(UiMsg::CheckSubmit(review_id));
    until(|| s.calls(since).iter().any(|call| call == GITLAB_DRAFT_NOTES)).await;
    let state = s.checked().await;

    assert_eq!(state.submission.load, Some(Load::Ready));
    assert_eq!(s.times(since, GITLAB_DELETE_501), 0, "{:?}", s.calls(since));
    assert_eq!(browser_bodies(&state), ["Left behind"]);
    assert!(s.file()["publishing"].is_null(), "{}", s.file());
}

// E19 AC 117: a comment that you edited in the browser is yours, and stays.
// GIVEN the submit of AC 115, and "One" then edited to "Mine" on GitHub
// WHEN checked
// THEN nothing is deleted and "Mine" is a browser draft
#[tokio::test]
async fn an_upload_edited_in_the_browser_stays() {
    let (_dir, origin) = fixture();
    let github = github(&origin);
    let threads = AtomicUsize::new(0);
    let edited = Arc::new(AtomicBool::new(false));
    let serving = Arc::clone(&edited);
    let server = server(&github, move |request, answer| {
        match call(request).as_str() {
            THREAD if threads.fetch_add(1, Ordering::SeqCst) == 1 => reply(200, NULL_THREAD),
            PENDING if serving.load(Ordering::SeqCst) => altered(answer(request), |pull| {
                pull["reviews"]["nodes"][0]["comments"]["nodes"][0]["body"] = "Mine".into();
            }),
            _ => answer(request),
        }
    });
    let (s, review_id, _) = submit_two(&origin, server).await;
    edited.store(true, Ordering::SeqCst);
    let since = s.mark();

    let state = s.check(review_id).await;

    assert!(s.writes(since).is_empty(), "{:?}", s.calls(since));
    assert_eq!(browser_bodies(&state), ["Mine"]);
    assert_eq!(draft_bodies(&state), ["One", "Two"]);
}

// E19 AC 118: quitting while the comments are read after a submit brings no summary back.
// GIVEN a review submitted with the summary "Sum", and the read of the threads after it hangs
// WHEN rever quits, starts, opens #482 and the popover is checked
// THEN rever quit within 10 s and the end is that of AC 122
#[tokio::test]
async fn a_quit_after_the_submit_loses_the_summary_draft() {
    let (_dir, origin) = fixture();
    let github = github(&origin);
    let holds = Arc::new(AtomicBool::new(false));
    let holding = Arc::clone(&holds);
    let (arrivals, reads) = mpsc::channel();
    let server = server(&github, move |request, answer| {
        match call(request).as_str() {
            SUBMIT => holding.store(true, Ordering::SeqCst),
            THREADS if holding.load(Ordering::SeqCst) => {
                arrivals.send(()).ok();
                hang();
            }
            _ => {}
        }
        answer(request)
    });
    let mut s = Session::start(&origin, server).await;
    let review_id = s.open_mr(482).await;
    s.keep(review_id, token(2), "One").await;
    s.check(review_id).await;
    s.press(review_id, "Sum", Verdict::Comment);
    arrived(&reads);

    let started = Instant::now();
    s.core.shutdown();
    let waited = started.elapsed();

    assert!(waited < Duration::from_secs(QUIT_SECS), "{waited:?}");
    holds.store(false, Ordering::SeqCst);
    s.restart().await;
    let review_id = s.open_mr(482).await;
    assert_found(&s, review_id).await;
}

// E19 AC 118: the mark of an arrived review doesn't swallow a new comment that says the same.
// GIVEN a review submitted with the summary "Sum", and GitHub loses the first comment after it
// WHEN "Sum" is posted now, and then again
// THEN the second one is posted, and the uploads file is empty
#[tokio::test]
async fn a_comment_like_the_summary_is_posted() {
    let (_dir, origin) = fixture();
    let github = github(&origin);
    let lost = AtomicBool::new(false);
    let server = server(&github, move |request, answer| {
        if call(request) == POST_ISSUE && !lost.swap(true, Ordering::SeqCst) {
            return closed();
        }
        answer(request)
    });
    let s = Session::start(&origin, server).await;
    let review_id = s.open_mr(482).await;
    s.check(review_id).await;
    s.submit(review_id, "Sum", Verdict::Comment).await;
    let since = s.mark();

    s.comment_now(review_id, None, Anchor::General, "Sum");
    let state = s.post_failed().await;
    for job_id in state.posts.keys() {
        s.core.send(UiMsg::DismissPost(*job_id));
    }
    s.comment_now(review_id, Some("Sum"), Anchor::General, "Sum");

    wait_for(&s.core, |state| {
        state.posts.is_empty() && drafts(state).is_empty() && settled(state)
    })
    .await;
    assert_eq!(s.times(since, POST_ISSUE), 2, "{:?}", s.calls(since));
    assert_eq!(s.file(), json!({ "ids": [] }));
}

// E19 AC 120: a summary that you wrote anew in the browser is not rever's.
// GIVEN AC 124's refusal with the summary "Sum" and a line draft
// AND the review then submitted in the browser with "Sum, after the fix"
// WHEN checked
// THEN the line draft is gone and "Sum" stays
#[tokio::test]
async fn a_summary_changed_in_the_browser_stays() {
    let (_dir, origin) = fixture();
    let github = github(&origin);
    let s = Session::start(&origin, looks_open(&github)).await;
    let review_id = s.open_mr(471).await;
    s.keep(review_id, on_new("src/session.rs", 1), "One").await;
    s.check(review_id).await;
    s.submit(review_id, "Sum", Verdict::Approve).await;
    let review = json!({ "event": "COMMENT", "body": "Sum, after the fix" });
    mutate(&github, SUBMIT, review);

    let state = s.check(review_id).await;

    assert_eq!(draft_bodies(&state), ["Sum"]);
}

// E19 AC 118: a new summary that repeats a posted one goes out.
// GIVEN AC 121, and a check that finds the review with "Five"
// WHEN "Five" is submitted as the summary with Approve
// THEN there is one more submit, no problem and no draft, and "Five" is there twice
#[tokio::test]
async fn a_summary_can_be_said_again() {
    let (_dir, origin) = fixture();
    let github = github(&origin);
    let (s, review_id, down, _) = lost_and_unread(&origin, &github).await;
    down.store(false, Ordering::SeqCst);
    s.check(review_id).await;
    let since = s.mark();

    let state = s.submit(review_id, "Five", Verdict::Approve).await;

    assert_eq!(s.times(since, SUBMIT), 1);
    assert_eq!(problem(&state), None);
    assert!(drafts(&state).is_empty(), "{:?}", draft_bodies(&state));
    assert_eq!(said(&state, "Five"), 2);
}

// E19 AC 121: a comment is rever's lost upload only where that one was to go.
// GIVEN the upload of "Two" on src/token.rs is lost before GitHub stores it
// AND you then write "Two" on src/log.rs in the browser
// WHEN checked
// THEN only "One" is deleted, and "Two" is a browser draft
#[tokio::test]
async fn an_equal_comment_elsewhere_is_not_claimed() {
    let (_dir, origin) = fixture();
    let github = github(&origin);
    let threads = AtomicUsize::new(0);
    let server = server(&github, move |request, answer| {
        if call(request) == THREAD && threads.fetch_add(1, Ordering::SeqCst) == 1 {
            return closed();
        }
        answer(request)
    });
    let (s, review_id, _) = submit_two(&origin, server).await;
    let comment = json!({ "review": "PRR_1", "body": "Two", "path": "src/log.rs",
                          "subject": "LINE", "line": 1, "side": "RIGHT" });
    mutate(&github, THREAD, comment);
    let since = s.mark();

    let state = s.check(review_id).await;

    assert_eq!(s.writes(since), [DELETE_COMMENT]);
    assert_eq!(browser_bodies(&state), ["Two"]);
}

// E19 AC 122: what you edit in the browser while the comments go up isn't sent unseen.
// GIVEN "One" is edited to "Mine" on GitHub once "Two" is up
// WHEN submitted
// THEN the review isn't submitted, the drafts stay and the problem says that they have changed
#[tokio::test]
async fn an_edit_during_the_uploads_stops_the_submit() {
    let (_dir, origin) = fixture();
    let github = github(&origin);
    let threads = AtomicUsize::new(0);
    let server = server(&github, move |request, answer| {
        match call(request).as_str() {
            THREAD => {
                threads.fetch_add(1, Ordering::SeqCst);
                answer(request)
            }
            PENDING if threads.load(Ordering::SeqCst) == 2 => altered(answer(request), |pull| {
                pull["reviews"]["nodes"][0]["comments"]["nodes"][0]["body"] = "Mine".into();
            }),
            _ => answer(request),
        }
    });

    let (s, _, state) = submit_two(&origin, server).await;

    assert_eq!(s.times(0, SUBMIT), 0);
    assert_eq!(problem(&state), Some(&*s.changed()));
    assert_eq!(draft_bodies(&state), ["One", "Two"]);
}

// E19 AC 121: a comment on the last line of a range is not the comment on the range.
// GIVEN the upload of "Two" on old 1 to new 2 is lost before GitHub stores it
// AND you then write "Two" on new 2 in the browser
// WHEN checked
// THEN nothing is deleted, and "Two" is a browser draft
#[tokio::test]
async fn an_equal_comment_on_the_last_line_is_not_claimed() {
    let (_dir, origin) = fixture();
    let github = github(&origin);
    let threads = AtomicUsize::new(0);
    let server = server(&github, move |request, answer| {
        if call(request) == THREAD && threads.fetch_add(1, Ordering::SeqCst) == 0 {
            return closed();
        }
        answer(request)
    });
    let s = Session::start(&origin, server).await;
    let review_id = s.open_mr(482).await;
    let range = Anchor::Line {
        path: "src/token.rs".into(),
        start: LineRef {
            side: LineSide::Old,
            line: 1,
        },
        end: new_line(2),
    };
    s.keep(review_id, range, "Two").await;
    s.check(review_id).await;
    s.submit(review_id, "", Verdict::Comment).await;
    let comment = json!({ "review": "PRR_1", "body": "Two", "path": "src/token.rs",
                          "subject": "LINE", "line": 2, "side": "RIGHT" });
    mutate(&github, THREAD, comment);
    let since = s.mark();

    let state = s.check(review_id).await;

    assert!(s.writes(since).is_empty(), "{:?}", s.calls(since));
    assert_eq!(browser_bodies(&state), ["Two"]);
}

// E19 AC 118: a summary typed again after a failed submit isn't lost with the first one.
// GIVEN GitHub closes the connection without submitting "LGTM", which you then submit in the browser
// WHEN "LGTM" is submitted once more
// THEN the problem says that the last review did arrive, and one "LGTM" stays
// WHEN submitted again
// THEN it goes out
#[tokio::test]
async fn a_summary_typed_again_stays() {
    let (_dir, origin) = fixture();
    let github = github(&origin);
    let submits = AtomicUsize::new(0);
    let server = server(&github, move |request, answer| {
        if call(request) == SUBMIT && submits.fetch_add(1, Ordering::SeqCst) == 0 {
            return closed();
        }
        answer(request)
    });
    let s = Session::start(&origin, server).await;
    let review_id = s.open_mr(482).await;
    s.check(review_id).await;
    s.submit(review_id, "LGTM", Verdict::Comment).await;
    let review = json!({ "event": "COMMENT", "body": "LGTM" });
    mutate(&github, SUBMIT, review);

    let state = s.submit(review_id, "LGTM", Verdict::Approve).await;

    let text = problem(&state).expect("a problem");
    assert!(text.starts_with("Your last review did arrive"), "{text}");
    assert_eq!(draft_bodies(&state), ["LGTM"]);

    let state = s.submit(review_id, "", Verdict::Approve).await;

    assert_eq!(problem(&state), None);
    assert!(drafts(&state).is_empty(), "{:?}", draft_bodies(&state));
    assert_eq!(said(&state, "LGTM"), 2);
}
