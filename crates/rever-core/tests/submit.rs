#![cfg(unix)]

use std::{
    fs, io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use rever_core::{
    Anchor, Core, CoreConfig, DiffRefs, Draft, DraftInput, JobId, LineRef, LineSide, Load,
    PostState, ProjectId, Refresh, Review, ReviewId, Source, Spot, State, Stored, SubmitInput,
    Target, Thread, UiMsg, Verdict,
};
use rever_testkit::{Answer, FakeGitLab, MrOrigin, Publish, Request, build_mr_origin, own_git};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::time::{sleep, timeout};
use tracing::Level;

const WAIT_SECS: u64 = 90;
const POLL_MILLIS: u64 = 10;
const SLOW_SECS: u64 = 22;
const TOKEN: &str = "glpat-e17-secret";

const MR: &str = "GET /api/v4/projects/acme%2Fapi/merge_requests/482";
const METADATA: &str = "GET /api/v4/metadata";
const USER: &str = "GET /api/v4/user";
const LIST: &str =
    "GET /api/v4/projects/acme%2Fapi/merge_requests/482/draft_notes?per_page=100&page=1";
const UPLOAD: &str = "POST /api/v4/projects/acme%2Fapi/merge_requests/482/draft_notes";
const PUBLISH: &str =
    "POST /api/v4/projects/acme%2Fapi/merge_requests/482/draft_notes/bulk_publish";
const DELETE_501: &str = "DELETE /api/v4/projects/acme%2Fapi/merge_requests/482/draft_notes/501";
const DELETE_502: &str = "DELETE /api/v4/projects/acme%2Fapi/merge_requests/482/draft_notes/502";
const DISCUSSIONS: &str = "/api/v4/projects/acme%2Fapi/merge_requests/482/discussions";
const COMMENT: &str = "POST /api/v4/projects/acme%2Fapi/merge_requests/482/discussions";
const APPROVE: &str = "POST /api/v4/projects/acme%2Fapi/merge_requests/482/approve";
const APPROVALS: &str = "GET /api/v4/projects/acme%2Fapi/merge_requests/482/approvals";
const REVIEWERS: &str = "GET /api/v4/projects/acme%2Fapi/merge_requests/482/reviewers";

const RETRY: &str = "Should this retry more than once?";
const NOT_YET: &str = ". Nothing was posted yet";
const MISSING: &str = "GitLab didn't take 1 comment: it is still in your list";
const TWIN: &str =
    "You have two draft replies in one thread, and GitLab takes only one: delete one of them";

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

    async fn open_mr(&self, number: u64) -> ReviewId {
        self.core
            .send(UiMsg::OpenMr(self.project, format!("!{number}")));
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
        let at = current_review(&self.state()).unwrap().diff_refs.clone();
        self.keep_at(review_id, anchor, "", body, at).await;
    }

    async fn keep_at(
        &self,
        review_id: ReviewId,
        anchor: Anchor,
        quote: &str,
        body: &str,
        at: Option<DiffRefs>,
    ) {
        let kept = draft_bodies(&self.state()).len();
        let input = DraftInput {
            draft_id: None,
            anchor,
            quote: quote.into(),
            body: body.into(),
            at,
        };
        self.core.send(UiMsg::SaveDraft(review_id, input));
        wait_for(&self.core, |state| draft_bodies(state).len() > kept).await;
    }

    fn stored(&self, body: &str) -> Draft {
        drafts(&self.state())
            .into_iter()
            .find(|draft| &*draft.body == body)
            .expect("a draft with this text")
    }

    async fn rewrite(&self, review_id: ReviewId, old: &str, new: &str) {
        let draft = self.stored(old);
        let input = DraftInput {
            draft_id: Some(draft.draft_id),
            anchor: draft.anchor,
            quote: draft.quote,
            body: new.into(),
            at: None,
        };
        self.core.send(UiMsg::SaveDraft(review_id, input));
        wait_for(&self.core, |state| {
            draft_bodies(state).iter().any(|body| body == new)
        })
        .await;
    }

    async fn remove(&self, review_id: ReviewId, draft: Draft) {
        let kept = draft_bodies(&self.state()).len();
        self.core
            .send(UiMsg::DeleteDraft(review_id, draft.draft_id));
        wait_for(&self.core, |state| draft_bodies(state).len() < kept).await;
    }

    async fn until(&self, condition: impl Fn() -> bool) {
        timeout(Duration::from_secs(WAIT_SECS), async {
            while !condition() {
                sleep(Duration::from_millis(POLL_MILLIS)).await;
            }
        })
        .await
        .expect("in time");
    }

    async fn check(&self, review_id: ReviewId) -> Arc<State> {
        let since = self.mark();
        self.core.send(UiMsg::CheckSubmit(review_id));
        self.until(|| self.since(since).iter().any(|call| call == LIST))
            .await;
        wait_for(&self.core, |state| {
            matches!(state.submission.load, Some(Load::Ready | Load::Failed(_))) && settled(state)
        })
        .await
    }

    fn press(&self, review_id: ReviewId, summary: &str) -> Option<JobId> {
        self.press_as(review_id, summary, Verdict::Comment)
    }

    fn press_as(&self, review_id: ReviewId, summary: &str, verdict: Verdict) -> Option<JobId> {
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

    async fn submit(&self, review_id: ReviewId) -> Arc<State> {
        let before = self.press(review_id, "");
        self.ended(before).await
    }

    async fn submit_as(&self, review_id: ReviewId, verdict: Verdict) -> Arc<State> {
        let before = self.press_as(review_id, "", verdict);
        self.ended(before).await
    }

    async fn post_now(&self, review_id: ReviewId, input: DraftInput) -> Arc<State> {
        let since = self.mark();
        self.core.send(UiMsg::PostNow(review_id, input));
        self.until(|| self.mark() > since).await;
        wait_for(&self.core, |state| {
            state
                .posts
                .values()
                .all(|post| post.state == PostState::Failed)
                && settled(state)
        })
        .await
    }

    async fn comment_now(&self, review_id: ReviewId, body: &str) -> Arc<State> {
        let draft = self.stored(body);
        let input = DraftInput {
            draft_id: Some(draft.draft_id),
            anchor: draft.anchor,
            quote: draft.quote,
            body: draft.body,
            at: None,
        };
        self.post_now(review_id, input).await
    }

    fn mark(&self) -> usize {
        self.server.requests().len()
    }

    fn since(&self, since: usize) -> Vec<String> {
        self.server.requests()[since..].iter().map(call).collect()
    }

    fn writes(&self, since: usize) -> Vec<String> {
        let mut calls = self.since(since);
        calls.retain(|call| !call.starts_with("GET "));
        calls
    }

    fn times(&self, since: usize, wanted: &str) -> usize {
        self.since(since)
            .iter()
            .filter(|call| *call == wanted)
            .count()
    }

    fn uploaded(&self, since: usize) -> Vec<Value> {
        self.server.requests()[since..]
            .iter()
            .filter(|request| call(request) == UPLOAD)
            .map(body)
            .collect()
    }

    fn reviews(&self) -> PathBuf {
        self.sandbox.path().join("state/reviews")
    }

    fn uploads_path(&self) -> PathBuf {
        fs::read_dir(self.reviews())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "uploads")
            })
            .expect("an uploads file")
    }

    // without the texts and places of the uploads, which came with E19 AC 117 and 121
    fn file(&self) -> Value {
        let mut file: Value =
            serde_json::from_slice(&fs::read(self.uploads_path()).unwrap()).unwrap();
        file.as_object_mut().unwrap().remove("said");
        if let Some(sending) = file.get_mut("sending").and_then(Value::as_object_mut) {
            sending.remove("comment");
        }
        file
    }

    fn set_mark(&self, field: &str, value: u64) {
        let mut file: Value =
            serde_json::from_slice(&fs::read(self.uploads_path()).unwrap()).unwrap();
        assert!(file["publishing"].is_object(), "{file}");
        file["publishing"][field] = value.into();
        fs::write(self.uploads_path(), file.to_string()).unwrap();
    }

    fn saved(&self) -> String {
        fs::read_dir(self.reviews())
            .into_iter()
            .flatten()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "json")
            })
            .map(|path| fs::read_to_string(path).unwrap())
            .collect()
    }

    fn lock_reviews(&self) {
        let reviews = self.reviews();
        fs::create_dir_all(&reviews).unwrap();
        fs::set_permissions(&reviews, fs::Permissions::from_mode(0o555)).unwrap();
        let written = fs::write(reviews.join("probe"), "");
        assert!(written.is_err(), "root can write anywhere: run as a user");
    }

    fn unlock_reviews(&self) {
        fs::set_permissions(self.reviews(), fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn arriving(&self, text: &str) -> u64 {
        let start = format!(
            "Your last submit may still be arriving on {}: try again in ",
            self.host()
        );
        text.strip_prefix(&start)
            .and_then(|rest| rest.strip_suffix(" s"))
            .and_then(|seconds| seconds.parse().ok())
            .unwrap_or_else(|| panic!("{text}"))
    }

    fn changed(&self) -> String {
        format!(
            "Your drafts on {} have changed and nothing was posted: check the list, then submit \
             again",
            self.host()
        )
    }

    fn error_500(&self) -> String {
        format!(
            "{} answered with error 500. The comments still listed weren't posted",
            self.host()
        )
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
        format!("[[accounts]]\nurl = \"{url}\"\n"),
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

fn notice(state: &State) -> &str {
    &state.notices.last().expect("a notice").text
}

fn threads(state: &State) -> &[Arc<Thread>] {
    &current_review(state)
        .unwrap()
        .threads
        .found
        .as_ref()
        .unwrap()
        .threads
}

fn thread_of<'a>(state: &'a State, thread_id: &str) -> &'a Thread {
    threads(state)
        .iter()
        .find(|thread| &*thread.thread_id == thread_id)
        .expect("a thread")
}

fn spot_of(state: &State, body: &str) -> Spot {
    threads(state)
        .iter()
        .find(|thread| &*thread.notes[0].body == body)
        .expect("a thread")
        .spot
        .clone()
}

fn call(request: &Request) -> String {
    format!("{} {}", request.method, request.path)
}

// without the page query that a list request has
fn is(call: &str, wanted: &str) -> bool {
    call.split('?').next() == Some(wanted)
}

fn reviewer_state(origin: &MrOrigin) -> Value {
    let path = REVIEWERS.trim_start_matches("GET ");
    let answer = browser(origin, "GET", path, Value::Null);
    serde_json::from_slice::<Value>(&answer.body).unwrap()[0]["state"].clone()
}

fn body(request: &Request) -> Value {
    serde_json::from_slice(&request.body).unwrap_or_default()
}

fn position_of(calls: &[String], wanted: &str) -> usize {
    calls
        .iter()
        .position(|call| call == wanted)
        .unwrap_or_else(|| panic!("no {wanted} in {calls:?}"))
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn new_line(line: u32) -> LineRef {
    LineRef {
        side: LineSide::New,
        line,
    }
}

fn on_new(path: &str, line: u32) -> Anchor {
    Anchor::Line {
        path: path.into(),
        start: new_line(line),
        end: new_line(line),
    }
}

fn token_2() -> Anchor {
    on_new("src/token.rs", 2)
}

fn log_1() -> Anchor {
    on_new("src/log.rs", 1)
}

fn t(digit: &str) -> String {
    digit.repeat(40)
}

fn reply_to(digit: &str) -> Anchor {
    Anchor::Reply {
        thread_id: t(digit).into(),
    }
}

fn version(origin: &MrOrigin, head: &str) -> DiffRefs {
    DiffRefs {
        base_sha: origin.base.as_str().into(),
        start_sha: origin.start.as_str().into(),
        head_sha: head.into(),
    }
}

fn browser(origin: &MrOrigin, method: &str, path: &str, sent: Value) -> Answer {
    let request = Request {
        method: method.into(),
        path: path.into(),
        authorization: Some(format!("Bearer {TOKEN}")),
        headers: Vec::new(),
        body: sent.to_string().into_bytes(),
    };
    origin.answer(TOKEN)(&request)
}

fn comments(origin: &MrOrigin, text: &str) -> usize {
    ["1", "2"]
        .into_iter()
        .flat_map(|page| {
            let path = format!("{DISCUSSIONS}?per_page=100&page={page}");
            let answer = browser(origin, "GET", &path, Value::Null);
            serde_json::from_slice::<Vec<Value>>(&answer.body).unwrap()
        })
        .flat_map(|thread| thread["notes"].as_array().cloned().unwrap_or_default())
        .filter(|note| note["body"] == text)
        .count()
}

fn reply(status: u16, body: &str) -> Answer {
    let mut headers = vec![("Content-Type".to_string(), "application/json".to_string())];
    if status == 429 {
        headers.push(("Retry-After".to_string(), "30".to_string()));
    }
    Answer {
        status,
        headers,
        body: body.into(),
    }
}

fn server(
    origin: &MrOrigin,
    fault: impl Fn(&Request, &dyn Fn(&Request) -> Answer) -> Answer + Send + Sync + 'static,
) -> FakeGitLab {
    let answer = origin.answer(TOKEN);
    FakeGitLab::start(move |request| fault(request, &answer))
}

fn plain(origin: &MrOrigin) -> FakeGitLab {
    FakeGitLab::start(origin.answer(TOKEN))
}

fn garbles(origin: &MrOrigin, wanted: &'static str, status: u16) -> FakeGitLab {
    let done = AtomicBool::new(false);
    server(origin, move |request, answer| {
        if call(request) == wanted && !done.swap(true, Ordering::SeqCst) {
            answer(request);
            return reply(status, "");
        }
        answer(request)
    })
}

fn refuses(origin: &MrOrigin, wanted: &'static str, status: u16) -> FakeGitLab {
    let done = AtomicBool::new(false);
    server(origin, move |request, answer| {
        if call(request) == wanted && !done.swap(true, Ordering::SeqCst) {
            return reply(status, "");
        }
        answer(request)
    })
}

fn hangs_publish(origin: &MrOrigin) -> (FakeGitLab, mpsc::Receiver<()>) {
    let (arrived, publishes) = mpsc::channel();
    let done = AtomicBool::new(false);
    let server = server(origin, move |request, answer| {
        if call(request) == PUBLISH && !done.swap(true, Ordering::SeqCst) {
            answer(request);
            arrived.send(()).ok();
            hang();
        }
        answer(request)
    });
    (server, publishes)
}

fn hang() {
    let (_sender, never) = mpsc::channel::<()>();
    never.recv().ok();
}

fn arrived<T>(receiver: &mpsc::Receiver<T>) -> T {
    receiver
        .recv_timeout(Duration::from_secs(WAIT_SECS))
        .expect("a request")
}

fn limited(
    origin: &MrOrigin,
    after: impl Fn(&Request) -> Option<Answer> + Send + Sync + 'static,
) -> (FakeGitLab, Arc<AtomicBool>) {
    let lifted = Arc::new(AtomicBool::new(false));
    let served = Arc::clone(&lifted);
    let uploads = AtomicUsize::new(0);
    let server = server(origin, move |request, answer| {
        if served.load(Ordering::SeqCst) {
            return after(request).unwrap_or_else(|| answer(request));
        }
        if call(request) == UPLOAD {
            uploads.fetch_add(1, Ordering::SeqCst);
        }
        if uploads.load(Ordering::SeqCst) > 1 {
            return reply(429, "");
        }
        answer(request)
    });
    (server, lifted)
}

async fn failed_upload(
    origin: &MrOrigin,
    drafts: &[(Anchor, &str)],
    after: impl Fn(&Request) -> Option<Answer> + Send + Sync + 'static,
) -> (Session, ReviewId, Arc<AtomicBool>) {
    let (server, lifted) = limited(origin, after);
    let s = Session::start(origin, server).await;
    let review_id = s.open_mr(482).await;
    for (anchor, body) in drafts {
        s.keep(review_id, anchor.clone(), body).await;
    }
    s.check(review_id).await;
    s.submit(review_id).await;
    (s, review_id, lifted)
}

fn three_drafts() -> [(Anchor, &'static str); 3] {
    [
        (token_2(), "Why?"),
        (log_1(), "And here?"),
        (Anchor::General, "Split it"),
    ]
}

async fn cut_off(
    origin: &MrOrigin,
    from_browser: bool,
) -> (Session, ReviewId, Arc<AtomicBool>, usize) {
    let down = Arc::new(AtomicBool::new(false));
    let served = Arc::clone(&down);
    let done = AtomicBool::new(false);
    let server = server(origin, move |request, answer| {
        if call(request) == PUBLISH && !done.swap(true, Ordering::SeqCst) {
            answer(request);
            return reply(502, "");
        }
        if request.method == "GET" && served.load(Ordering::SeqCst) {
            return reply(503, "");
        }
        answer(request)
    });
    if from_browser {
        origin.draft("From the browser");
    }
    origin.set_publish(stops_after(1));
    let s = Session::start(origin, server).await;
    let review_id = s.open_mr(482).await;
    if !from_browser {
        s.keep(review_id, log_1(), "Why?").await;
    }
    s.keep(review_id, token_2(), RETRY).await;
    s.check(review_id).await;
    let since = s.mark();
    s.submit(review_id).await;
    (s, review_id, down, since)
}

async fn quit_during_the_publish(origin: &MrOrigin) -> (Session, ReviewId) {
    let (server, publishes) = hangs_publish(origin);
    origin.set_publish(stops_after(1));
    let mut s = Session::start(origin, server).await;
    let review_id = s.open_mr(482).await;
    s.keep(review_id, token_2(), "Why?").await;
    s.keep(review_id, log_1(), "And here?").await;
    s.check(review_id).await;
    s.press(review_id, "");
    arrived(&publishes);

    s.restart().await;
    let review_id = s.open_mr(482).await;
    wait_for(&s.core, |state| draft_bodies(state) == ["And here?"]).await;
    (s, review_id)
}

async fn keep_outdated(s: &Session, origin: &MrOrigin, review_id: ReviewId, body: &str) {
    let at = Some(version(origin, &origin.head));
    let quote = "+pub fn refreshed() {}";
    s.keep_at(review_id, log_1(), quote, body, at).await;
    wait_for(&s.core, |state| {
        drafts(state)
            .iter()
            .any(|draft| &*draft.body == body && draft.outdated)
    })
    .await;
}

// AC 15
// GIVEN 19.6.2 and "Why?" on src/token.rs new 2
// WHEN submitted
// THEN the requests are the MR, /metadata, the draft notes, user and discussions, one POST of a
//      draft note, the draft notes, bulk_publish, the draft notes, user and discussions
// AND the publish has no body, the thread is there, no draft, and the file is {"ids":[]}
// AND the file has "sending" while the POST is held and {"ids":[501]} while the next GET is
// Superseded by step 2: the reviewers are read before the publish, which sends
//      {"reviewer_state":"reviewed"}
// Superseded by AC 62a: nothing reads the reviewers
#[tokio::test]
async fn a_submit_uploads_publishes_and_reads_back() {
    let (_dir, origin) = fixture();
    let (arrivals, held) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let released = Mutex::new(released);
    let uploaded = AtomicBool::new(false);
    let listed = AtomicBool::new(false);
    let server = server(&origin, move |request, answer| {
        let answered = answer(request);
        let hold = (call(request) == UPLOAD && !uploaded.swap(true, Ordering::SeqCst))
            || (call(request) == LIST
                && uploaded.load(Ordering::SeqCst)
                && !listed.swap(true, Ordering::SeqCst));
        if hold {
            arrivals.send(()).ok();
            released.lock().unwrap().recv().ok();
        }
        answered
    });
    let s = Session::start(&origin, server).await;
    let review_id = s.open_mr(482).await;
    s.keep(review_id, token_2(), "Why?").await;
    s.check(review_id).await;
    let since = s.mark();

    let before = s.press(review_id, "");
    arrived(&held);
    assert_eq!(
        s.file(),
        json!({"ids": [], "sending": {"after": 0, "note": "Why?"}})
    );
    release.send(()).unwrap();
    arrived(&held);
    assert_eq!(s.file(), json!({"ids": [501]}));
    release.send(()).unwrap();
    let state = s.ended(before).await;

    let page = |page: u32| format!("GET {DISCUSSIONS}?per_page=100&page={page}");
    let read = [USER.to_string(), page(1), page(2)];
    let mut expected = vec![MR.to_string(), METADATA.to_string(), LIST.to_string()];
    expected.extend(read.clone());
    expected.extend([UPLOAD, LIST, PUBLISH, LIST].map(String::from));
    expected.extend(read);
    let mut calls = s.since(since);
    assert_eq!(calls.len(), expected.len(), "{calls:?}");
    for range in [3..6, 10..13] {
        calls[range.clone()].sort();
        expected[range].sort();
    }
    assert_eq!(calls, expected);
    let requests = s.server.requests();
    let publish = requests[since..]
        .iter()
        .find(|request| call(request) == PUBLISH)
        .unwrap();
    assert_eq!(body(publish), json!({"reviewer_state": "reviewed"}));
    assert_eq!(spot_of(&state, "Why?"), Spot::Diff(token_2()));
    assert!(draft_bodies(&state).is_empty());
    assert_eq!(problem(&state), None);
    assert_eq!(s.file(), json!({"ids": []}));
}

// AC 16
// GIVEN 19.7.0-ee and the browser draft "From the browser" (501), checked
// WHEN "Why?" is submitted
// THEN the publish sends {"ids":[502,501]} with no GET of the drafts right before it
// AND while it is held the file's "publishing" has both drafts, newest and arrived 1136 and since now
// Superseded by step 2: the publish sends {"ids":[502,501],"reviewer_state":"reviewed"}, and the
//      reviewers can be read right before it
#[tokio::test]
async fn from_19_7_the_publish_names_its_drafts() {
    let (_dir, origin) = fixture();
    origin.set_version("19.7.0-ee");
    assert_eq!(origin.draft("From the browser"), 501);
    let (arrivals, held) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let released = Mutex::new(released);
    let server = server(&origin, move |request, answer| {
        let answered = answer(request);
        if call(request) == PUBLISH {
            arrivals.send(()).ok();
            released.lock().unwrap().recv().ok();
        }
        answered
    });
    let s = Session::start(&origin, server).await;
    let review_id = s.open_mr(482).await;
    s.keep(review_id, token_2(), "Why?").await;
    s.check(review_id).await;
    let since = s.mark();

    let before = s.press(review_id, "");
    arrived(&held);
    let file = s.file();
    let publishing = &file["publishing"];
    assert_eq!(publishing["drafts"][0][0], 502);
    assert_eq!(publishing["drafts"][0][1]["draft"]["body"], "Why?");
    assert_eq!(publishing["browser"][0]["draft_note_id"], 501);
    assert_eq!(publishing["browser"][0]["body"], "From the browser");
    assert_eq!(publishing["newest"], 1136);
    assert_eq!(publishing["arrived"], 1136);
    let at = publishing["since"].as_u64().unwrap();
    assert!(at.abs_diff(now()) <= 5, "{at}");
    release.send(()).unwrap();
    s.ended(before).await;

    let calls = s.since(since);
    let publish = position_of(&calls, PUBLISH);
    assert_eq!(
        body(&s.server.requests()[since + publish]),
        json!({"ids": [502, 501], "reviewer_state": "reviewed"})
    );
    assert_eq!(calls[position_of(&calls, PUBLISH) - 1], UPLOAD);
}

// AC 17
// GIVEN "Why?" on new 2, a reply to 4…, "/close" and an outdated draft
// WHEN they are submitted
// THEN "Why?" has note, position_type text, new_line 2, the MR's three SHAs and no body
// AND the reply is note, in_reply_to_discussion_id and resolve_discussion true
// AND "/close" is sent as "\/close", and the outdated draft has the SHAs of its version
#[tokio::test]
async fn each_draft_note_has_its_json() {
    let (_dir, origin) = fixture();
    origin.push();
    let s = Session::start(&origin, plain(&origin)).await;
    let review_id = s.open_mr(482).await;
    s.keep(review_id, token_2(), "Why?").await;
    s.keep(review_id, reply_to("4"), "Yes").await;
    s.keep(review_id, Anchor::General, "/close").await;
    keep_outdated(&s, &origin, review_id, "Log what?").await;
    s.check(review_id).await;
    let since = s.mark();

    s.submit(review_id).await;

    let uploads = s.uploaded(since);
    let sent = |note: &str| {
        uploads
            .iter()
            .find(|upload| upload["note"] == note)
            .unwrap_or_else(|| panic!("no {note} in {uploads:?}"))
    };
    let why = sent("Why?");
    assert_eq!(why["position"]["position_type"], "text");
    assert_eq!(why["position"]["new_line"], 2);
    assert_eq!(why["position"]["base_sha"], origin.base.as_str());
    assert_eq!(why["position"]["start_sha"], origin.start.as_str());
    assert_eq!(why["position"]["head_sha"], origin.next_head.as_str());
    assert_eq!(why.get("body"), None);
    assert_eq!(
        *sent("Yes"),
        json!({"note": "Yes", "in_reply_to_discussion_id": t("4"), "resolve_discussion": true})
    );
    sent("\\/close");
    let lost = sent("Log what?");
    assert_eq!(lost["position"]["base_sha"], origin.base.as_str());
    assert_eq!(lost["position"]["start_sha"], origin.start.as_str());
    assert_eq!(lost["position"]["head_sha"], origin.head.as_str());
}

// AC 18
// GIVEN a reply to the resolved 4…
// WHEN it is submitted
// THEN 4… is still resolved
#[tokio::test]
async fn a_reply_leaves_a_resolved_thread_resolved() {
    let (_dir, origin) = fixture();
    let s = Session::start(&origin, plain(&origin)).await;
    let review_id = s.open_mr(482).await;
    s.keep(review_id, reply_to("4"), "Yes").await;
    s.check(review_id).await;

    let state = s.submit(review_id).await;

    let thread = thread_of(&state, &t("4"));
    assert_eq!(&*thread.notes.last().unwrap().body, "Yes");
    assert_eq!(thread.resolved, Some(true));
}

// AC 18a
// GIVEN the reply "Yes" to the resolved 4… and "And here?", the failure of AC 20, and 4… reopened by somebody
// WHEN checked and submitted
// THEN one DELETE of 501, and 4… is still open
#[tokio::test]
async fn an_uploaded_reply_does_not_resolve_a_thread_reopened_since() {
    let (_dir, origin) = fixture();
    let drafts = [(reply_to("4"), "Yes"), (log_1(), "And here?")];
    let (s, review_id, lifted) = failed_upload(&origin, &drafts, |_| None).await;
    lifted.store(true, Ordering::SeqCst);
    let reopened = format!("{DISCUSSIONS}/{}?resolved=false", t("4"));
    browser(&origin, "PUT", &reopened, Value::Null);
    s.check(review_id).await;
    let since = s.mark();

    let state = s.submit(review_id).await;

    assert_eq!(s.times(since, DELETE_501), 1);
    let thread = thread_of(&state, &t("4"));
    assert_eq!(&*thread.notes.last().unwrap().body, "Yes");
    assert_eq!(thread.resolved, Some(false));
}

// AC 19
// GIVEN a draft note with resolve_discussion true is answered 400 "not allowed to resolve"
// WHEN "Why?" and the reply "Yes" to 4… are submitted
// THEN three POSTs of draft notes, the last with resolve_discussion false, and both comments are there
#[tokio::test]
async fn a_reply_that_may_not_resolve_is_sent_without() {
    let (_dir, origin) = fixture();
    let server = server(&origin, |request, answer| {
        if call(request) == UPLOAD && body(request)["resolve_discussion"] == true {
            return reply(
                400,
                r#"{"message":{"base":["User is not allowed to resolve thread"]}}"#,
            );
        }
        answer(request)
    });
    let s = Session::start(&origin, server).await;
    let review_id = s.open_mr(482).await;
    s.keep(review_id, token_2(), "Why?").await;
    s.keep(review_id, reply_to("4"), "Yes").await;
    s.check(review_id).await;
    let since = s.mark();

    let state = s.submit(review_id).await;

    let uploads = s.uploaded(since);
    assert_eq!(uploads.len(), 3);
    assert_eq!(uploads[2]["note"], "Yes");
    assert_eq!(uploads[2]["resolve_discussion"], false);
    assert_eq!(comments(&origin, "Why?"), 1);
    assert_eq!(comments(&origin, "Yes"), 1);
    assert_eq!(problem(&state), None);
    assert!(draft_bodies(&state).is_empty());
}

// AC 19
// GIVEN a 400 to every reply
// THEN two POSTs with "Yes" and "Yes: HOST refused this (400). Nothing was posted yet"
// GIVEN a 400 to "Why?"
// THEN one POST and "token.rs:2: HOST refused this (400). Nothing was posted yet"
#[tokio::test]
async fn a_refused_draft_is_named() {
    let (_dir, origin) = fixture();
    let replies = server(&origin, |request, answer| {
        if call(request) == UPLOAD && body(request)["in_reply_to_discussion_id"].is_string() {
            return reply(400, "");
        }
        answer(request)
    });
    let s = Session::start(&origin, replies).await;
    let review_id = s.open_mr(482).await;
    s.keep(review_id, token_2(), "Why?").await;
    s.keep(review_id, reply_to("4"), "Yes").await;
    s.check(review_id).await;
    let since = s.mark();

    let state = s.submit(review_id).await;

    let uploads = s.uploaded(since);
    let yes = uploads.iter().filter(|upload| upload["note"] == "Yes");
    assert_eq!(yes.count(), 2);
    let text = format!("Yes: {} refused this (400){NOT_YET}", s.host());
    assert_eq!(problem(&state), Some(text.as_str()));

    let (_dir, origin) = fixture();
    let why = server(&origin, |request, answer| {
        if call(request) == UPLOAD && body(request)["note"] == "Why?" {
            return reply(400, "");
        }
        answer(request)
    });
    let s = Session::start(&origin, why).await;
    let review_id = s.open_mr(482).await;
    s.keep(review_id, token_2(), "Why?").await;
    s.check(review_id).await;
    let since = s.mark();

    let state = s.submit(review_id).await;

    assert_eq!(s.times(since, UPLOAD), 1);
    let text = format!("token.rs:2: {} refused this (400){NOT_YET}", s.host());
    assert_eq!(problem(&state), Some(text.as_str()));
}

// AC 19
// GIVEN "Why?" and the reply "Gone" to the thread 8…, which the server doesn't have
// WHEN submitted
// THEN "Gone: HOST refused this (400). Nothing was posted yet" and no publish
// WHEN "Gone" is deleted and submitted again
// THEN Done
#[tokio::test]
async fn a_reply_to_a_thread_that_is_gone_is_named() {
    let (_dir, origin) = fixture();
    let s = Session::start(&origin, plain(&origin)).await;
    let review_id = s.open_mr(482).await;
    s.keep(review_id, token_2(), "Why?").await;
    s.keep(review_id, reply_to("8"), "Gone").await;
    s.check(review_id).await;
    let since = s.mark();

    let state = s.submit(review_id).await;

    let text = format!("Gone: {} refused this (400){NOT_YET}", s.host());
    assert_eq!(problem(&state), Some(text.as_str()));
    assert_eq!(s.times(since, PUBLISH), 0);

    s.remove(review_id, s.stored("Gone")).await;
    let state = s.submit(review_id).await;

    assert_eq!(problem(&state), None);
    assert!(draft_bodies(&state).is_empty());
    assert_eq!(comments(&origin, "Why?"), 1);
}

// AC 19a
// GIVEN the reply "Yes" to 3… and a draft note in 3… made in the browser, checked
// WHEN submitted
// THEN no POST of a draft note, the problem is the two-replies text, and one more GET follows
// AND the same text for the replies "Yes" and "No" to 3… in one submit
#[tokio::test]
async fn one_draft_reply_per_thread() {
    let (_dir, origin) = fixture();
    let s = Session::start(&origin, plain(&origin)).await;
    let review_id = s.open_mr(482).await;
    s.keep(review_id, reply_to("3"), "Yes").await;
    let sent = json!({"note": "Mine", "in_reply_to_discussion_id": t("3")});
    let drafts_path = "/api/v4/projects/acme%2Fapi/merge_requests/482/draft_notes";
    assert_eq!(browser(&origin, "POST", drafts_path, sent).status, 201);
    s.check(review_id).await;
    let since = s.mark();

    let state = s.submit(review_id).await;

    assert_eq!(problem(&state), Some(TWIN));
    assert_eq!(s.times(since, UPLOAD), 0);
    assert_eq!(s.times(since, LIST), 2);

    let (_dir, origin) = fixture();
    let s = Session::start(&origin, plain(&origin)).await;
    let review_id = s.open_mr(482).await;
    s.keep(review_id, reply_to("3"), "Yes").await;
    s.keep(review_id, reply_to("3"), "No").await;
    s.check(review_id).await;
    let since = s.mark();

    let state = s.submit(review_id).await;

    assert_eq!(problem(&state), Some(TWIN));
    assert_eq!(s.times(since, UPLOAD), 0);
}

// AC 19a
// GIVEN the reply "Yes" to 3… and "Why?", the reply uploaded as 501 by a submit that failed
// AND the reply's text then changed to "No"
// WHEN submitted without a check
// THEN DELETE of 501, no two-replies text, Done, and "No" is in 3… once
#[tokio::test]
async fn a_changed_reply_replaces_its_upload() {
    let (_dir, origin) = fixture();
    let drafts = [(reply_to("3"), "Yes"), (token_2(), "Why?")];
    let (s, review_id, lifted) = failed_upload(&origin, &drafts, |_| None).await;
    lifted.store(true, Ordering::SeqCst);
    s.rewrite(review_id, "Yes", "No").await;
    let since = s.mark();

    let state = s.submit(review_id).await;

    assert_eq!(s.times(since, DELETE_501), 1);
    assert_eq!(problem(&state), None);
    assert!(draft_bodies(&state).is_empty());
    let notes = &thread_of(&state, &t("3")).notes;
    assert_eq!(notes.iter().filter(|note| &*note.body == "No").count(), 1);
    assert_eq!(comments(&origin, "No"), 1);
    assert_eq!(comments(&origin, "Yes"), 0);
}

// AC 20
// GIVEN three drafts and every request from the second draft note on answered 429
// WHEN submitted
// THEN "HOST rate limit: try again in 30 s. Nothing was posted yet" and no request after that 429
// AND the check stays Ready, no publish, three drafts, one draft note, the file is {"ids":[501]}
// WHEN the server answers again and it is submitted without a check
// THEN two more POSTs, one publish, three notes each once
// AND a check after the failure shows no browser draft
#[tokio::test]
async fn a_rate_limit_stops_the_submit_and_it_goes_on_later() {
    for checked in [false, true] {
        let (_dir, origin) = fixture();
        let (server, lifted) = limited(&origin, |_| None);
        let s = Session::start(&origin, server).await;
        let review_id = s.open_mr(482).await;
        for (anchor, body) in three_drafts() {
            s.keep(review_id, anchor, body).await;
        }
        s.check(review_id).await;
        let since = s.mark();

        let state = s.submit(review_id).await;

        let text = format!("{} rate limit: try again in 30 s{NOT_YET}", s.host());
        assert_eq!(problem(&state), Some(text.as_str()));
        assert_eq!(s.times(since, UPLOAD), 2);
        assert_eq!(s.since(since).last().unwrap(), UPLOAD);
        assert_eq!(state.submission.load, Some(Load::Ready));
        assert_eq!(s.times(since, PUBLISH), 0);
        assert_eq!(draft_bodies(&state), ["Why?", "And here?", "Split it"]);
        assert_eq!(origin.draft_notes(), ["Why?"]);
        assert_eq!(s.file(), json!({"ids": [501]}));
        for (_, body) in three_drafts() {
            assert_eq!(comments(&origin, body), 0);
        }

        lifted.store(true, Ordering::SeqCst);
        if checked {
            let state = s.check(review_id).await;
            assert!(browser_bodies(&state).is_empty());
        }
        let since = s.mark();

        let state = s.submit(review_id).await;

        assert_eq!(s.times(since, UPLOAD), 2, "checked: {checked}");
        assert_eq!(s.times(since, PUBLISH), 1);
        assert!(draft_bodies(&state).is_empty());
        for (_, body) in three_drafts() {
            assert_eq!(comments(&origin, body), 1, "{body}");
        }
    }
}

// AC 21
// GIVEN the failure of AC 20 and then the first draft's text changed to "Why not?"
// WHEN submitted
// THEN one DELETE of 501, and "Why?" was never public
// GIVEN 503 to that DELETE
// THEN no POST at all and "HOST answered with error 503. Nothing was posted yet"
#[tokio::test]
async fn a_changed_draft_takes_its_upload_along() {
    let (_dir, origin) = fixture();
    let (s, review_id, lifted) = failed_upload(&origin, &three_drafts(), |_| None).await;
    lifted.store(true, Ordering::SeqCst);
    s.rewrite(review_id, "Why?", "Why not?").await;
    let since = s.mark();

    s.submit(review_id).await;

    assert_eq!(s.times(since, DELETE_501), 1);
    assert_eq!(comments(&origin, "Why?"), 0);
    assert_eq!(comments(&origin, "Why not?"), 1);

    let (_dir, origin) = fixture();
    let refused = |request: &Request| (request.method == "DELETE").then(|| reply(503, ""));
    let (s, review_id, lifted) = failed_upload(&origin, &three_drafts(), refused).await;
    lifted.store(true, Ordering::SeqCst);
    s.rewrite(review_id, "Why?", "Why not?").await;
    let since = s.mark();

    let state = s.submit(review_id).await;

    assert!(!s.since(since).iter().any(|call| call.starts_with("POST ")));
    let text = format!("{} answered with error 503{NOT_YET}", s.host());
    assert_eq!(problem(&state), Some(text.as_str()));
}

fn draft_at(state: &State, anchor: &Anchor) -> Draft {
    drafts(state)
        .into_iter()
        .find(|draft| draft.anchor == *anchor)
        .expect("a draft there")
}

// AC 21
// GIVEN "nit" on src/token.rs new 2 and on src/log.rs new 1, the failure of AC 20
// AND then the first one deleted in rever
// WHEN submitted without a check
// THEN one DELETE of 501, and the one comment "nit" is on src/log.rs new 1
#[tokio::test]
async fn a_deleted_draft_takes_its_upload_along() {
    let (_dir, origin) = fixture();
    let drafts = [(token_2(), "nit"), (log_1(), "nit")];
    let (s, review_id, lifted) = failed_upload(&origin, &drafts, |_| None).await;
    lifted.store(true, Ordering::SeqCst);
    let first = draft_at(&s.state(), &token_2());
    s.remove(review_id, first).await;
    let since = s.mark();

    let state = s.submit(review_id).await;

    assert_eq!(s.times(since, DELETE_501), 1);
    assert_eq!(comments(&origin, "nit"), 1);
    assert_eq!(spot_of(&state, "nit"), Spot::Diff(log_1()));
}

// AC 21a
// GIVEN "nit" on src/token.rs new 1 to 2 and "And here?", the failure of AC 20
// AND then the first one deleted and "nit" written on new 2 alone
// WHEN checked and submitted
// THEN one DELETE of 501, and the one comment "nit" is on new 2 alone
#[tokio::test]
async fn an_upload_for_another_range_is_not_taken_over() {
    let (_dir, origin) = fixture();
    let range = Anchor::Line {
        path: "src/token.rs".into(),
        start: new_line(1),
        end: new_line(2),
    };
    let drafts = [(range.clone(), "nit"), (log_1(), "And here?")];
    let (s, review_id, lifted) = failed_upload(&origin, &drafts, |_| None).await;
    lifted.store(true, Ordering::SeqCst);
    let first = draft_at(&s.state(), &range);
    s.remove(review_id, first).await;
    s.keep(review_id, token_2(), "nit").await;
    s.check(review_id).await;
    let since = s.mark();

    let state = s.submit(review_id).await;

    assert_eq!(s.times(since, DELETE_501), 1);
    assert_eq!(comments(&origin, "nit"), 1);
    assert_eq!(spot_of(&state, "nit"), Spot::Diff(token_2()));
}

// AC 21b
// GIVEN the general browser draft "Split it" (501) and the same in rever, both listed, and the failure of AC 20
// WHEN the one in rever is changed to "Split this", checked and submitted
// THEN "Split it" is still a browser draft after the check, there is no DELETE of 501, and both are public
#[tokio::test]
async fn an_equal_browser_draft_stays_the_browsers() {
    let (_dir, origin) = fixture();
    origin.draft("Split it");
    let drafts = [
        (Anchor::General, "Split it"),
        (token_2(), "Why?"),
        (log_1(), "And here?"),
    ];
    let (s, review_id, lifted) = failed_upload(&origin, &drafts, |_| None).await;
    lifted.store(true, Ordering::SeqCst);
    let since = s.mark();
    s.rewrite(review_id, "Split it", "Split this").await;

    let state = s.check(review_id).await;

    assert_eq!(browser_bodies(&state), ["Split it"]);
    s.submit(review_id).await;
    assert_eq!(s.times(since, DELETE_501), 0);
    assert_eq!(comments(&origin, "Split it"), 1);
    assert_eq!(comments(&origin, "Split this"), 1);
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Next {
    Submit,
    Check,
    Comment,
}

async fn lose_the_upload(s: &Session, review_id: ReviewId, note: &str) {
    s.check(review_id).await;

    let state = s.submit(review_id).await;

    let text = problem(&state).expect("a problem");
    assert!(text.ends_with(NOT_YET), "{text}");
    assert_eq!(
        s.file(),
        json!({"ids": [], "sending": {"after": 0, "note": note}})
    );
}

// AC 22
// GIVEN the server stores the draft note of "Why?" and closes the connection
// WHEN submitted
// THEN the problem ends with ". Nothing was posted yet" and the file has "sending"
// WHEN submitted again
// THEN no second POST of a draft note, and the note is there once
// WHEN checked instead
// THEN no browser draft, the file is {"ids":[501]}, and a submit goes as before
// WHEN PostNow instead
// THEN DELETE of 501 comes before the one POST of a discussion, the note is there once,
//      no draft note is left and the file is {"ids":[]}
#[tokio::test]
async fn an_upload_whose_answer_is_lost_is_claimed() {
    for next in [Next::Submit, Next::Check, Next::Comment] {
        let (_dir, origin) = fixture();
        let s = Session::start(&origin, garbles(&origin, UPLOAD, 0)).await;
        let review_id = s.open_mr(482).await;
        s.keep(review_id, token_2(), "Why?").await;
        lose_the_upload(&s, review_id, "Why?").await;
        if next == Next::Check {
            let state = s.check(review_id).await;
            assert!(browser_bodies(&state).is_empty());
            assert_eq!(s.file(), json!({"ids": [501]}));
        }
        let since = s.mark();

        if next == Next::Comment {
            s.comment_now(review_id, "Why?").await;

            let calls = s.since(since);
            assert!(position_of(&calls, DELETE_501) < position_of(&calls, COMMENT));
            assert_eq!(s.times(since, COMMENT), 1);
            assert!(origin.draft_notes().is_empty());
            assert_eq!(s.file(), json!({"ids": []}));
        } else {
            s.submit(review_id).await;

            assert_eq!(s.times(since, UPLOAD), 0, "{next:?}");
        }
        assert_eq!(comments(&origin, "Why?"), 1, "{next:?}");
    }
}

// AC 22
// GIVEN the same with the outdated draft "Log what?" on src/log.rs new 1, on 19.7.0 and on 19.6.2
// WHEN submitted again, or checked and submitted
// THEN one DELETE of 501 and then the second POST of a draft note
// WHEN PostNow instead
// THEN DELETE of 501 comes before the POST of the discussion
// AND each time the note is there once and no draft note is left
// Superseded by E19 AC 124: GitLab moved it to another line, where rever can't tell it from one that
//      you wrote in the browser. So there is no DELETE of 501, and it stays as a browser draft
// WHEN submitted again on 19.7.0, or PostNow
// THEN the note is there once
// WHEN submitted again on 19.6.2, which would publish 501 too, or checked and submitted
// THEN nothing is published and the popover lists 501
#[tokio::test]
async fn a_lost_upload_of_an_outdated_draft_stays_in_the_browser() {
    for version in ["19.7.0-ee", "19.6.2-ee"] {
        for next in [Next::Submit, Next::Check, Next::Comment] {
            let (_dir, origin) = fixture();
            origin.set_version(version);
            origin.push();
            let s = Session::start(&origin, garbles(&origin, UPLOAD, 0)).await;
            let review_id = s.open_mr(482).await;
            keep_outdated(&s, &origin, review_id, "Log what?").await;
            lose_the_upload(&s, review_id, "Log what?").await;
            if next == Next::Check {
                s.check(review_id).await;
            }
            let since = s.mark();

            if next == Next::Comment {
                s.comment_now(review_id, "Log what?").await;
            } else if next == Next::Check {
                assert_eq!(browser_bodies(&s.state()), ["Log what?"]);
                s.press(review_id, "");
                wait_for(&s.core, |state| problem(state).is_some()).await;
            } else {
                s.submit(review_id).await;
            }

            let goes = next == Next::Comment || (next == Next::Submit && version == "19.7.0-ee");
            assert_eq!(s.times(since, DELETE_501), 0, "{version} {next:?}");
            assert_eq!(
                comments(&origin, "Log what?"),
                usize::from(goes),
                "{version} {next:?}"
            );
            assert!(
                origin.draft_notes().contains(&"Log what?".to_owned()),
                "{version} {next:?}"
            );
            if !goes {
                assert_eq!(browser_bodies(&s.state()), ["Log what?"]);
            }
        }
    }
}

// AC 23
// GIVEN 19.6.2, checked, then a draft "Not yet" made in the browser
// WHEN submitted
// THEN the drafts-changed text, no publish, and then the popover lists "Not yet"
// GIVEN 19.7.0-ee
// THEN the submit goes through and the server's draft notes are ["Not yet"]
#[tokio::test]
async fn an_unseen_browser_draft_stops_the_submit_before_19_7() {
    for named in [false, true] {
        let (_dir, origin) = fixture();
        if named {
            origin.set_version("19.7.0-ee");
        }
        let s = Session::start(&origin, plain(&origin)).await;
        let review_id = s.open_mr(482).await;
        s.keep(review_id, token_2(), "Why?").await;
        s.check(review_id).await;
        origin.draft("Not yet");
        let since = s.mark();

        let state = s.submit(review_id).await;

        if named {
            assert_eq!(problem(&state), None);
            assert_eq!(origin.draft_notes(), ["Not yet"]);
        } else {
            assert_eq!(problem(&state), Some(s.changed().as_str()));
            assert_eq!(s.times(since, PUBLISH), 0);
            assert_eq!(browser_bodies(&state), ["Not yet"]);
        }
    }
}

// AC 23
// GIVEN 19.7.0-ee and a listed browser draft whose text the server changed since, or that is gone
// WHEN submitted
// THEN the drafts-changed text and no publish
#[tokio::test]
async fn a_listed_browser_draft_that_changed_stops_the_submit() {
    for gone in [false, true] {
        let (_dir, origin) = fixture();
        origin.set_version("19.7.0-ee");
        origin.draft("From the browser");
        let reworded = Arc::new(AtomicBool::new(false));
        let served = Arc::clone(&reworded);
        let server = server(&origin, move |request, answer| {
            let mut answered = answer(request);
            if call(request) == LIST && served.load(Ordering::SeqCst) {
                let mut listed: Value = serde_json::from_slice(&answered.body).unwrap();
                listed[0]["note"] = "Reworded".into();
                answered.body = listed.to_string().into_bytes();
            }
            answered
        });
        let s = Session::start(&origin, server).await;
        let review_id = s.open_mr(482).await;
        s.keep(review_id, token_2(), "Why?").await;
        s.check(review_id).await;
        if gone {
            let path = "/api/v4/projects/acme%2Fapi/merge_requests/482/draft_notes/501";
            assert_eq!(browser(&origin, "DELETE", path, Value::Null).status, 204);
        } else {
            reworded.store(true, Ordering::SeqCst);
        }
        let since = s.mark();

        let state = s.submit(review_id).await;

        assert_eq!(problem(&state), Some(s.changed().as_str()), "gone: {gone}");
        assert_eq!(s.times(since, PUBLISH), 0);
    }
}

// AC 24
// GIVEN a submit that failed after "Why?" was uploaded, checked again
// AND that draft note then published in the browser
// WHEN Submit
// THEN no second note, the drafts-changed text, and the draft is gone once the lists are read
#[tokio::test]
async fn a_draft_published_in_the_browser_is_not_posted_again() {
    let (_dir, origin) = fixture();
    let s = Session::start(&origin, refuses(&origin, PUBLISH, 429)).await;
    let review_id = s.open_mr(482).await;
    s.keep(review_id, token_2(), "Why?").await;
    s.check(review_id).await;
    s.submit(review_id).await;
    s.check(review_id).await;
    let path = "/api/v4/projects/acme%2Fapi/merge_requests/482/draft_notes/bulk_publish";
    assert_eq!(browser(&origin, "POST", path, Value::Null).status, 204);

    let state = s.submit(review_id).await;

    assert_eq!(problem(&state), Some(s.changed().as_str()));
    assert!(draft_bodies(&state).is_empty());
    assert_eq!(comments(&origin, "Why?"), 1);
}

// AC 25
// GIVEN a publish that arrived with 204 and then 503 for the discussions
// THEN both drafts stay, "… Your comments may have arrived …" and the file still has "publishing"
// WHEN the server answers again and the popover is checked
// THEN both are gone and the file is {"ids":[501,502]}
// WHEN one more draft is written and submitted at once
// THEN Done, one more publish, no drafts-changed text
#[tokio::test]
async fn unread_lists_after_a_publish_are_looked_at_later() {
    let (_dir, origin) = fixture();
    let down = Arc::new(AtomicBool::new(false));
    let served = Arc::clone(&down);
    let published = AtomicBool::new(false);
    let server = server(&origin, move |request, answer| {
        if call(request) == PUBLISH && !published.swap(true, Ordering::SeqCst) {
            served.store(true, Ordering::SeqCst);
        } else if request.path.contains("/discussions") && served.load(Ordering::SeqCst) {
            return reply(503, "");
        }
        answer(request)
    });
    let s = Session::start(&origin, server).await;
    let review_id = s.open_mr(482).await;
    s.keep(review_id, token_2(), "Why?").await;
    s.keep(review_id, log_1(), "And here?").await;
    s.check(review_id).await;

    let state = s.submit(review_id).await;

    let text = format!(
        "{} answered with error 503. Your comments may have arrived: check !482 before you \
         submit again",
        s.host()
    );
    assert_eq!(problem(&state), Some(text.as_str()));
    assert_eq!(draft_bodies(&state), ["Why?", "And here?"]);
    assert!(s.file()["publishing"].is_object(), "{}", s.file());

    down.store(false, Ordering::SeqCst);
    s.check(review_id).await;
    wait_for(&s.core, |state| draft_bodies(state).is_empty()).await;
    assert_eq!(s.file(), json!({"ids": [501, 502]}));

    s.keep(review_id, Anchor::General, "Split it").await;
    let since = s.mark();

    let state = s.submit(review_id).await;

    assert_eq!(problem(&state), None);
    assert!(draft_bodies(&state).is_empty());
    assert_eq!(s.times(since, PUBLISH), 1);
}

// AC 26
// GIVEN the publish is done but the connection closes
// WHEN submitted
// THEN Done: no draft, no problem, one publish, no mark in the file
#[tokio::test]
async fn a_publish_whose_answer_is_lost_is_done() {
    let (_dir, origin) = fixture();
    let s = Session::start(&origin, garbles(&origin, PUBLISH, 0)).await;
    let review_id = s.open_mr(482).await;
    s.keep(review_id, token_2(), "Why?").await;
    s.check(review_id).await;
    let since = s.mark();

    let state = s.submit(review_id).await;

    assert!(draft_bodies(&state).is_empty());
    assert_eq!(problem(&state), None);
    assert_eq!(s.times(since, PUBLISH), 1);
    assert_eq!(s.file(), json!({"ids": []}));
}

// AC 27
// GIVEN a publish that stops after "Why?", with the text of 1130 as the second draft, and 502
// WHEN submitted
// THEN one publish, no DELETE, the first draft is gone and the second stays
// AND "… Some comments may still be arriving …"
// AND the file's "publishing" has the drafts 501 and 502 and "arrived":2000
#[tokio::test]
async fn a_publish_that_is_still_running_keeps_the_mark() {
    let (_dir, origin) = fixture();

    let (s, _, _, since) = cut_off(&origin, false).await;

    let state = s.state();
    assert_eq!(s.times(since, PUBLISH), 1);
    assert!(
        !s.since(since)
            .iter()
            .any(|call| call.starts_with("DELETE "))
    );
    assert_eq!(draft_bodies(&state), [RETRY]);
    let text = format!(
        "{} answered with error 502. Some comments may still be arriving: check !482 before you \
         submit again",
        s.host()
    );
    assert_eq!(problem(&state), Some(text.as_str()));
    let file = s.file();
    assert_eq!(file["publishing"]["drafts"][0][0], 501);
    assert_eq!(file["publishing"]["drafts"][1][0], 502);
    assert_eq!(file["publishing"]["arrived"], 2000);
}

// AC 28
// GIVEN the publish is answered 500 and does nothing
// WHEN submitted
// THEN "HOST answered with error 500. The comments still listed weren't posted", both drafts stay
//      and the file has no mark
// WHEN submitted again at once
// THEN each note is there once
#[tokio::test]
async fn a_500_says_what_was_not_posted() {
    let (_dir, origin) = fixture();
    let s = Session::start(&origin, refuses(&origin, PUBLISH, 500)).await;
    let review_id = s.open_mr(482).await;
    s.keep(review_id, token_2(), "Why?").await;
    s.keep(review_id, log_1(), "And here?").await;
    s.check(review_id).await;

    let state = s.submit(review_id).await;

    assert_eq!(problem(&state), Some(s.error_500().as_str()));
    assert_eq!(draft_bodies(&state), ["Why?", "And here?"]);
    assert_eq!(s.file().get("publishing"), None);

    let state = s.submit(review_id).await;

    assert!(draft_bodies(&state).is_empty());
    assert_eq!(comments(&origin, "Why?"), 1);
    assert_eq!(comments(&origin, "And here?"), 1);
}

// AC 28
// GIVEN a publish that stops after the first draft and is answered 500
// THEN also DELETE of 501
#[tokio::test]
async fn a_500_after_the_first_note_deletes_its_draft_note() {
    let (_dir, origin) = fixture();
    origin.set_publish(stops_after(1));
    let s = Session::start(&origin, garbles(&origin, PUBLISH, 500)).await;
    let review_id = s.open_mr(482).await;
    s.keep(review_id, token_2(), "Why?").await;
    s.keep(review_id, log_1(), "And here?").await;
    s.check(review_id).await;
    let since = s.mark();

    let state = s.submit(review_id).await;

    assert_eq!(s.times(since, DELETE_501), 1);
    assert_eq!(problem(&state), Some(s.error_500().as_str()));
    assert_eq!(draft_bodies(&state), ["And here?"]);
    assert_eq!(origin.draft_notes(), ["And here?"]);
}

async fn beside_the_browser(
    origin: &MrOrigin,
    server: FakeGitLab,
    version: &str,
    from_browser: &str,
    publish: Publish,
) -> (Session, ReviewId, Arc<State>, usize) {
    origin.set_version(version);
    origin.draft(from_browser);
    origin.set_publish(publish);
    let s = Session::start(origin, server).await;
    let review_id = s.open_mr(482).await;
    s.keep(review_id, token_2(), "Why?").await;
    s.check(review_id).await;
    let since = s.mark();
    let state = s.submit(review_id).await;
    (s, review_id, state, since)
}

fn first_fails() -> Publish {
    Publish {
        fails: vec![0],
        ..Publish::default()
    }
}

// AC 28
// GIVEN 18.11.0-ee, a browser draft, "Why?", the first failing, and 500
// WHEN submitted
// THEN "GitLab didn't take 1 comment: it is still in your list" and the browser draft is in rever
#[tokio::test]
async fn a_500_does_not_hide_a_lost_browser_draft() {
    let (_dir, origin) = fixture();
    let server = garbles(&origin, PUBLISH, 500);

    let (_s, _, state, _) = beside_the_browser(
        &origin,
        server,
        "18.11.0-ee",
        "From the browser",
        first_fails(),
    )
    .await;

    assert_eq!(problem(&state), Some(MISSING));
    assert_eq!(draft_bodies(&state), ["From the browser"]);
}

fn goes_down(origin: &MrOrigin, status: u16) -> (FakeGitLab, Arc<AtomicBool>) {
    let down = Arc::new(AtomicBool::new(false));
    let served = Arc::clone(&down);
    let published = AtomicBool::new(false);
    let server = server(origin, move |request, answer| {
        if call(request) == PUBLISH && !published.swap(true, Ordering::SeqCst) {
            answer(request);
            served.store(true, Ordering::SeqCst);
            return reply(status, "");
        }
        if request.method == "GET" && served.load(Ordering::SeqCst) {
            return reply(503, "");
        }
        answer(request)
    });
    (server, down)
}

fn stops_after(notes: usize) -> Publish {
    Publish {
        stops_after: Some(notes),
        ..Publish::default()
    }
}

fn may_have_arrived(s: &Session) -> String {
    format!(
        "{} answered with error 503. Your comments may have arrived: check !482 before you \
         submit again",
        s.host()
    )
}

// AC 28a
// GIVEN "Why?", 19.7.0-ee, a publish that handled nothing answered 502 or 500, then 503 for every GET
// WHEN submitted
// THEN "… Your comments may have arrived …" and the file still has "publishing"
// WHEN the server answers again, checked and submitted
// THEN no POST, and the may-still-be-arriving text
#[tokio::test]
async fn lists_that_cannot_be_read_keep_the_mark() {
    for status in [502, 500] {
        let (_dir, origin) = fixture();
        origin.set_version("19.7.0-ee");
        origin.set_publish(stops_after(0));
        let (server, down) = goes_down(&origin, status);
        let s = Session::start(&origin, server).await;
        let review_id = s.open_mr(482).await;
        s.keep(review_id, token_2(), "Why?").await;
        s.check(review_id).await;

        let state = s.submit(review_id).await;

        assert_eq!(problem(&state), Some(may_have_arrived(&s).as_str()));
        assert!(s.file()["publishing"].is_object(), "{}", s.file());

        down.store(false, Ordering::SeqCst);
        s.check(review_id).await;
        let since = s.mark();

        let state = s.submit(review_id).await;

        assert!(!s.since(since).iter().any(|call| call.starts_with("POST ")));
        let seconds = s.arriving(problem(&state).unwrap());
        assert!((120..=150).contains(&seconds), "{status}: {seconds}");
    }
}

// AC 28a
// GIVEN a browser draft, "Why?", a publish that stopped after the first, 500, then 503 for every GET
// WHEN the server answers again, checked, "since" set to 200 s ago, checked and submitted
// THEN one DELETE of 501, and each note is there once
#[tokio::test]
async fn a_publish_cut_off_behind_unread_lists_is_finished_later() {
    let (_dir, origin) = fixture();
    let (server, down) = goes_down(&origin, 500);
    let (s, review_id, state, since) = beside_the_browser(
        &origin,
        server,
        "19.7.0-ee",
        "From the browser",
        stops_after(1),
    )
    .await;
    assert_eq!(problem(&state), Some(may_have_arrived(&s).as_str()));

    down.store(false, Ordering::SeqCst);
    s.check(review_id).await;
    s.set_mark("since", now() - 200);
    s.check(review_id).await;
    s.submit(review_id).await;

    assert_eq!(s.times(since, DELETE_501), 1);
    assert_eq!(comments(&origin, "From the browser"), 1);
    assert_eq!(comments(&origin, "Why?"), 1);
}

// AC 28b
// GIVEN 429 and Retry-After 30 for the publish only
// WHEN submitted
// THEN "HOST rate limit: try again in 30 s. Nothing was posted yet", no GET after it, {"ids":[501]}
// WHEN submitted again at once
// THEN Done, one POST of a draft note in all, the note once
#[tokio::test]
async fn a_refused_publish_leaves_no_mark() {
    let (_dir, origin) = fixture();
    let s = Session::start(&origin, refuses(&origin, PUBLISH, 429)).await;
    let review_id = s.open_mr(482).await;
    s.keep(review_id, token_2(), "Why?").await;
    s.check(review_id).await;
    let since = s.mark();

    let state = s.submit(review_id).await;

    let text = format!("{} rate limit: try again in 30 s{NOT_YET}", s.host());
    assert_eq!(problem(&state), Some(text.as_str()));
    assert_eq!(s.since(since).last().unwrap(), PUBLISH);
    assert_eq!(state.submission.load, Some(Load::Ready));
    assert_eq!(s.file(), json!({"ids": [501]}));

    let state = s.submit(review_id).await;

    assert_eq!(problem(&state), None);
    assert!(draft_bodies(&state).is_empty());
    assert_eq!(s.times(since, UPLOAD), 1);
    assert_eq!(comments(&origin, "Why?"), 1);
}

// AC 29
// GIVEN a publish that fails the second draft and answers 204, with and without keeping it
// WHEN submitted
// THEN "GitLab didn't take 1 comment: it is still in your list", only the second draft stays
// WHEN submitted again
// THEN each note is there once
#[tokio::test]
async fn a_draft_gitlab_did_not_take_stays() {
    for keeps_failed in [true, false] {
        let (_dir, origin) = fixture();
        origin.set_publish(Publish {
            fails: vec![1],
            keeps_failed,
            stops_after: None,
        });
        let s = Session::start(&origin, plain(&origin)).await;
        let review_id = s.open_mr(482).await;
        s.keep(review_id, token_2(), "Why?").await;
        s.keep(review_id, log_1(), "And here?").await;
        s.check(review_id).await;

        let state = s.submit(review_id).await;

        assert_eq!(problem(&state), Some(MISSING), "keeps: {keeps_failed}");
        assert_eq!(draft_bodies(&state), ["And here?"]);

        let state = s.submit(review_id).await;

        assert_eq!(problem(&state), None, "keeps: {keeps_failed}");
        assert!(draft_bodies(&state).is_empty());
        assert_eq!(comments(&origin, "Why?"), 1);
        assert_eq!(comments(&origin, "And here?"), 1);
    }
}

// AC 30
// GIVEN a browser draft that fails, and "Why?", on 18.11.0-ee
// WHEN submitted
// THEN "Why?" is posted, the missing text, and the browser draft is in rever and in its file
// AND the same for "Hello\n/label ~bug", with both lines
// GIVEN the browser draft "/label ~bug"
// THEN Done and no draft
#[tokio::test]
async fn a_lost_browser_draft_comes_back() {
    let cases = [
        ("From the browser", true),
        ("Hello\n/label ~bug", true),
        ("/label ~bug", false),
    ];
    for (from_browser, lost) in cases {
        let (_dir, origin) = fixture();
        let server = plain(&origin);

        let (s, _, state, _) =
            beside_the_browser(&origin, server, "18.11.0-ee", from_browser, first_fails()).await;

        assert_eq!(comments(&origin, "Why?"), 1, "{from_browser}");
        if lost {
            assert_eq!(problem(&state), Some(MISSING), "{from_browser}");
            assert_eq!(draft_bodies(&state), [from_browser]);
            let written = json!(from_browser).to_string();
            s.until(|| s.saved().contains(&written)).await;
        } else {
            assert_eq!(problem(&state), None);
            assert!(draft_bodies(&state).is_empty());
        }
    }
}

// AC 30
// GIVEN a browser draft with a command line, 19.6.2, a publish that stopped after it, and 500
// WHEN submitted
// THEN DELETE of 501, and its note is there once, also after the next submit
// AND "/usr/bin is gone" stays in its note
#[tokio::test]
async fn a_browser_draft_is_found_without_its_command_lines() {
    let cases = [
        ("Hello\n/label ~bug", "Hello"),
        ("Hello\n/usr/bin is gone", "Hello\n/usr/bin is gone"),
    ];
    for (from_browser, note) in cases {
        let (_dir, origin) = fixture();
        let server = garbles(&origin, PUBLISH, 500);

        let (s, review_id, _, since) =
            beside_the_browser(&origin, server, "19.6.2-ee", from_browser, stops_after(1)).await;

        assert_eq!(s.times(since, DELETE_501), 1, "{from_browser}");
        assert_eq!(comments(&origin, note), 1);

        s.submit(review_id).await;

        assert_eq!(comments(&origin, note), 1, "{from_browser}");
        assert_eq!(comments(&origin, "Why?"), 1);
    }
}

// AC 30
// GIVEN 19.6.2 and a browser draft that fails and is kept
// WHEN submitted
// THEN the missing text, the popover still lists it, and no draft in rever
#[tokio::test]
async fn a_kept_browser_draft_stays_on_the_server() {
    let (_dir, origin) = fixture();
    let server = plain(&origin);
    let publish = Publish {
        keeps_failed: true,
        ..first_fails()
    };

    let (_s, _, state, _) =
        beside_the_browser(&origin, server, "19.6.2-ee", "From the browser", publish).await;

    assert_eq!(problem(&state), Some(MISSING));
    assert_eq!(browser_bodies(&state), ["From the browser"]);
    assert!(draft_bodies(&state).is_empty());
}

// AC 30a
// GIVEN the browser draft "/usr/bin is gone", "Why?", 19.7.0-ee, a publish that handled nothing and
//       whose connection closes
// WHEN submitted, "since" set to 200 s ago and checked
// THEN no DELETE, no such draft in rever, and the popover lists it
// WHEN submitted with the default
// THEN both notes are there once
#[tokio::test]
async fn a_command_only_browser_draft_that_is_still_there_stays() {
    let (_dir, origin) = fixture();
    let server = garbles(&origin, PUBLISH, 0);
    let (s, review_id, _, since) = beside_the_browser(
        &origin,
        server,
        "19.7.0-ee",
        "/usr/bin is gone",
        stops_after(0),
    )
    .await;
    s.set_mark("since", now() - 200);

    let state = s.check(review_id).await;

    assert!(
        !s.since(since)
            .iter()
            .any(|call| call.starts_with("DELETE "))
    );
    assert_eq!(draft_bodies(&state), ["Why?"]);
    assert_eq!(browser_bodies(&state), ["/usr/bin is gone"]);

    s.submit(review_id).await;

    assert_eq!(comments(&origin, "/usr/bin is gone"), 1);
    assert_eq!(comments(&origin, "Why?"), 1);
}

// AC 30a
// GIVEN 19.6.2, a publish that stopped after the command-only browser draft, and 500
// WHEN submitted
// THEN DELETE of 501, and its note is there once, also after the next submit
#[tokio::test]
async fn a_command_only_browser_draft_is_found_by_its_whole_text() {
    let (_dir, origin) = fixture();
    let server = garbles(&origin, PUBLISH, 500);

    let (s, review_id, _, since) = beside_the_browser(
        &origin,
        server,
        "19.6.2-ee",
        "/usr/bin is gone",
        stops_after(1),
    )
    .await;

    assert_eq!(s.times(since, DELETE_501), 1);
    assert_eq!(comments(&origin, "/usr/bin is gone"), 1);

    s.submit(review_id).await;

    assert_eq!(comments(&origin, "/usr/bin is gone"), 1);
}

// AC 30a
// GIVEN 19.6.2, a command-only browser draft that fails and is kept, and 204
// WHEN submitted
// THEN the missing text, no DELETE, the popover lists it, and no draft in rever
#[tokio::test]
async fn a_command_only_browser_draft_that_failed_is_missing() {
    let (_dir, origin) = fixture();
    let server = plain(&origin);
    let publish = Publish {
        keeps_failed: true,
        ..first_fails()
    };

    let (s, _, state, since) =
        beside_the_browser(&origin, server, "19.6.2-ee", "/usr/bin is gone", publish).await;

    assert_eq!(problem(&state), Some(MISSING));
    assert!(
        !s.since(since)
            .iter()
            .any(|call| call.starts_with("DELETE "))
    );
    assert_eq!(browser_bodies(&state), ["/usr/bin is gone"]);
    assert!(draft_bodies(&state).is_empty());
}

// AC 31
// GIVEN the draft "nit" on src/token.rs new 2 that fails
// AND a general comment "nit" by the same user while the publish is held
// WHEN it answers 204
// THEN the missing text and the draft stays
#[tokio::test]
async fn an_equal_text_elsewhere_is_not_the_drafts_note() {
    let (_dir, origin) = fixture();
    origin.set_publish(first_fails());
    let (arrivals, held) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let released = Mutex::new(released);
    let server = server(&origin, move |request, answer| {
        let answered = answer(request);
        if call(request) == PUBLISH {
            arrivals.send(()).ok();
            released.lock().unwrap().recv().ok();
        }
        answered
    });
    let s = Session::start(&origin, server).await;
    let review_id = s.open_mr(482).await;
    s.keep(review_id, token_2(), "nit").await;
    s.check(review_id).await;

    let before = s.press(review_id, "");
    arrived(&held);
    let posted = browser(&origin, "POST", DISCUSSIONS, json!({"body": "nit"}));
    assert_eq!(posted.status, 201);
    release.send(()).unwrap();
    let state = s.ended(before).await;

    assert_eq!(problem(&state), Some(MISSING));
    assert_eq!(draft_bodies(&state), ["nit"]);
}

// AC 31
// GIVEN the browser draft "nit" and rever's "nit", the first failing and kept, both handled, and 500
// WHEN submitted
// THEN one DELETE, of 502, and the server's draft notes are ["nit"]
// GIVEN a closed connection in place of the 500
// WHEN "since" is set to 200 s ago and the popover checked
// THEN also one DELETE, of 502, the popover lists "nit", and the next submit makes a second note
#[tokio::test]
async fn an_equal_browser_draft_does_not_take_the_note() {
    for status in [500, 0] {
        let (_dir, origin) = fixture();
        let server = garbles(&origin, PUBLISH, status);
        let publish = Publish {
            fails: vec![0],
            keeps_failed: true,
            stops_after: Some(2),
        };
        origin.draft("nit");
        origin.set_publish(publish);
        let s = Session::start(&origin, server).await;
        let review_id = s.open_mr(482).await;
        s.keep(review_id, token_2(), "nit").await;
        s.check(review_id).await;
        let since = s.mark();
        let deletes = |s: &Session| -> Vec<String> {
            let calls = s.since(since).into_iter();
            calls.filter(|call| call.starts_with("DELETE ")).collect()
        };

        let state = s.submit(review_id).await;

        assert!(draft_bodies(&state).is_empty(), "{status}");
        if status == 500 {
            assert_eq!(deletes(&s), [DELETE_502]);
            assert_eq!(origin.draft_notes(), ["nit"]);
            continue;
        }
        s.set_mark("since", now() - 200);
        let state = s.check(review_id).await;

        assert_eq!(deletes(&s), [DELETE_502]);
        assert_eq!(browser_bodies(&state), ["nit"]);

        s.submit(review_id).await;

        assert_eq!(comments(&origin, "nit"), 2);
    }
}

// AC 32
// GIVEN a push after the check
// WHEN submitted
// THEN no write at all, the review is at the new head and the draft has moved
#[tokio::test]
async fn a_push_stops_the_submit() {
    let (_dir, origin) = fixture();
    let s = Session::start(&origin, plain(&origin)).await;
    let review_id = s.open_mr(482).await;
    let at = Some(version(&origin, &origin.head));
    s.keep_at(review_id, token_2(), "+    retry();", "Why?", at)
        .await;
    s.check(review_id).await;
    origin.push();
    let since = s.mark();
    let next = version(&origin, &origin.next_head);

    let before = s.press(review_id, "");
    s.ended(before).await;
    let state = wait_for(&s.core, |state| {
        settled(state)
            && drafts(state)
                .iter()
                .all(|draft| draft.at.as_ref() == Some(&next))
    })
    .await;

    assert!(s.since(since).iter().all(|call| call.starts_with("GET ")));
    let refs = current_review(&state).unwrap().diff_refs.clone().unwrap();
    assert_eq!(&*refs.head_sha, origin.next_head.as_str());
    assert_eq!(drafts(&state)[0].anchor, on_new("src/token.rs", 3));
    assert!(!drafts(&state)[0].outdated);
}

// AC 33
// GIVEN "Why?" and "And here?", 19.6.2, a held publish that stopped after the first
// WHEN rever quits, starts and opens !482
// THEN only "And here?" is left
// WHEN checked
// THEN no browser draft and no DELETE
// WHEN submitted
// THEN no POST, no DELETE and the may-still-be-arriving text with 120 to 150 s
// WHEN the publish finishes and the lists are read
// THEN no draft is left, each note is there once, and a new draft can be submitted at once
#[tokio::test]
async fn a_restart_during_the_publish_waits_for_it() {
    let (_dir, origin) = fixture();
    let (s, review_id) = quit_during_the_publish(&origin).await;
    let since = s.mark();

    let state = s.check(review_id).await;

    assert!(browser_bodies(&state).is_empty());
    assert!(
        !s.since(since)
            .iter()
            .any(|call| call.starts_with("DELETE "))
    );

    let since = s.mark();
    let state = s.submit(review_id).await;

    assert!(
        !s.since(since)
            .iter()
            .any(|call| call.starts_with("POST ") || call.starts_with("DELETE "))
    );
    let seconds = s.arriving(problem(&state).unwrap());
    assert!((120..=150).contains(&seconds), "{seconds}");

    origin.finish_publish();
    s.check(review_id).await;
    wait_for(&s.core, |state| draft_bodies(state).is_empty()).await;
    assert_eq!(comments(&origin, "Why?"), 1);
    assert_eq!(comments(&origin, "And here?"), 1);

    s.keep(review_id, Anchor::General, "Split it").await;
    let state = s.submit(review_id).await;

    assert_eq!(problem(&state), None);
    assert_eq!(comments(&origin, "Split it"), 1);
}

// AC 33a
// GIVEN 18.11.0-ee, a browser draft that fails, "Why?", and a publish done but never answered
// WHEN rever quits, starts, opens !482 and the popover is checked
// THEN the browser draft is in rever and in its file, the missing text, the check is Ready and the
//      uploads file has no mark
// WHEN PostNow of a new comment comes in place of the check
// THEN no POST of a discussion, and that comment is still there too
#[tokio::test]
async fn a_lost_browser_draft_comes_back_after_a_restart() {
    for comment in [false, true] {
        let (_dir, origin) = fixture();
        origin.set_version("18.11.0-ee");
        origin.draft("From the browser");
        origin.set_publish(first_fails());
        let (server, publishes) = hangs_publish(&origin);
        let mut s = Session::start(&origin, server).await;
        let review_id = s.open_mr(482).await;
        s.keep(review_id, token_2(), "Why?").await;
        s.check(review_id).await;
        s.press(review_id, "");
        arrived(&publishes);
        s.restart().await;
        let review_id = s.open_mr(482).await;
        wait_for(&s.core, |state| draft_bodies(state).is_empty()).await;
        let since = s.mark();

        if comment {
            let input = DraftInput {
                draft_id: None,
                anchor: Anchor::General,
                quote: "".into(),
                body: "Split it".into(),
                at: None,
            };
            let state = s.post_now(review_id, input).await;

            assert_eq!(s.times(since, COMMENT), 0);
            let mut bodies = draft_bodies(&state);
            bodies.sort();
            assert_eq!(bodies, ["From the browser", "Split it"]);
            assert_eq!(notice(&state), MISSING);
        } else {
            let state = s.check(review_id).await;

            assert_eq!(draft_bodies(&state), ["From the browser"]);
            assert_eq!(problem(&state), Some(MISSING));
            assert_eq!(state.submission.load, Some(Load::Ready));
        }
        s.until(|| s.saved().contains("From the browser")).await;
        assert_eq!(s.file().get("publishing"), None, "comment: {comment}");
    }
}

// AC 34
// GIVEN the state of AC 27 and "since" set to 200 s ago
// WHEN submitted without a check
// THEN DELETE of 501, no POST of a draft note, one publish more, each note once, {"ids":[]}
#[tokio::test]
async fn the_mark_runs_out() {
    let (_dir, origin) = fixture();
    let (s, review_id, ..) = cut_off(&origin, false).await;
    s.set_mark("since", now() - 200);
    let since = s.mark();

    s.submit(review_id).await;

    assert_eq!(s.times(since, DELETE_501), 1);
    assert_eq!(s.times(since, UPLOAD), 0);
    assert_eq!(s.times(since, PUBLISH), 1);
    assert_eq!(comments(&origin, "Why?"), 1);
    assert_eq!(comments(&origin, RETRY), 2);
    assert_eq!(s.file(), json!({"ids": []}));
}

// AC 34
// GIVEN "since" 200 s ago and "arrived" set to 1136
// THEN no publish, the may-still-be-arriving text, "arrived":2000 and "since" now
// GIVEN "since" 200 s ago, the note 2000 deleted and a new comment by you
// THEN no publish and "arrived":2001
// GIVEN "since" an hour ahead
// THEN the text with 150 and "since" now
#[tokio::test]
async fn a_new_note_or_a_clock_that_was_ahead_restarts_the_wait() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Case {
        Unseen,
        Newer,
        Ahead,
    }
    for case in [Case::Unseen, Case::Newer, Case::Ahead] {
        let (_dir, origin) = fixture();
        let (s, review_id, ..) = cut_off(&origin, false).await;
        s.set_mark("since", now() - 200);
        match case {
            Case::Unseen => s.set_mark("arrived", 1136),
            Case::Newer => {
                let path = format!("{DISCUSSIONS}/{:040x}/notes/2000", 2000);
                assert_eq!(browser(&origin, "DELETE", &path, Value::Null).status, 204);
                let sent = json!({"body": "By hand"});
                assert_eq!(browser(&origin, "POST", DISCUSSIONS, sent).status, 201);
            }
            Case::Ahead => s.set_mark("since", now() + 3600),
        }
        let since = s.mark();

        let state = s.submit(review_id).await;

        assert_eq!(s.times(since, PUBLISH), 0, "{case:?}");
        let seconds = s.arriving(problem(&state).unwrap());
        let file = s.file();
        let arrived = if case == Case::Newer { 2001 } else { 2000 };
        assert_eq!(file["publishing"]["arrived"], arrived, "{case:?}");
        let at = file["publishing"]["since"].as_u64().unwrap();
        assert!(at.abs_diff(now()) <= 5, "{case:?}: {at}");
        if case == Case::Ahead {
            assert_eq!(seconds, 150);
        } else {
            assert!((120..=150).contains(&seconds), "{case:?}: {seconds}");
        }
    }
}

// AC 34
// GIVEN the browser draft "From the browser" as the one with the note and "since" 200 s ago
// WHEN checked
// THEN it is deleted, not listed, and not published again
// WHEN submitted without a check instead
// THEN it is deleted, no publish, and the drafts-changed text
#[tokio::test]
async fn a_published_browser_draft_is_deleted_when_the_mark_ends() {
    for checked in [true, false] {
        let (_dir, origin) = fixture();
        let (s, review_id, ..) = cut_off(&origin, true).await;
        s.set_mark("since", now() - 200);
        let since = s.mark();

        if checked {
            let state = s.check(review_id).await;

            assert_eq!(s.times(since, DELETE_501), 1);
            assert!(browser_bodies(&state).is_empty());

            s.submit(review_id).await;
        } else {
            let state = s.submit(review_id).await;

            assert_eq!(s.times(since, DELETE_501), 1);
            assert_eq!(s.times(since, PUBLISH), 0);
            assert_eq!(problem(&state), Some(s.changed().as_str()));
        }
        assert_eq!(comments(&origin, "From the browser"), 1, "{checked}");
    }
}

// AC 35
// GIVEN the state of AC 33 after the restart
// WHEN PostNow of "And here?"
// THEN no POST of a discussion, the may-still-be-arriving text, and the draft is there with a mark
// AND an edit of a posted comment goes through
// WHEN the publish finishes and the lists are read
// THEN the draft is gone and its note is there once
#[tokio::test]
async fn a_comment_waits_for_the_publish() {
    let (_dir, origin) = fixture();
    let (s, review_id) = quit_during_the_publish(&origin).await;
    let since = s.mark();

    let state = s.comment_now(review_id, "And here?").await;

    assert_eq!(s.times(since, COMMENT), 0);
    let seconds = s.arriving(notice(&state));
    assert!((120..=150).contains(&seconds), "{seconds}");
    assert_eq!(draft_bodies(&state), ["And here?"]);
    assert!(drafts(&state)[0].sent.is_some());

    let edit = DraftInput {
        draft_id: None,
        anchor: Anchor::Edit {
            thread_id: t("3").into(),
            note_id: 1130,
        },
        quote: "".into(),
        body: "Twice?".into(),
        at: None,
    };
    s.post_now(review_id, edit).await;
    wait_for(&s.core, |state| {
        &*thread_of(state, &t("3")).notes[0].body == "Twice?"
    })
    .await;

    origin.finish_publish();
    s.check(review_id).await;
    wait_for(&s.core, |state| {
        !draft_bodies(state).iter().any(|body| body == "And here?")
    })
    .await;
    assert_eq!(comments(&origin, "And here?"), 1);
}

// AC 35a
// GIVEN the state of AC 33 after the restart, and then the publish finished
// WHEN PostNow of "And here?" comes before the lists are read
// THEN no POST of a discussion, its note is there once, the draft is gone, no notice
#[tokio::test]
async fn comment_now_finds_what_the_submit_posted() {
    let (_dir, origin) = fixture();
    let (s, review_id) = quit_during_the_publish(&origin).await;
    origin.finish_publish();
    let since = s.mark();

    let state = s.comment_now(review_id, "And here?").await;

    assert_eq!(s.times(since, COMMENT), 0);
    assert_eq!(comments(&origin, "And here?"), 1);
    assert!(draft_bodies(&state).is_empty());
    assert!(state.notices.is_empty(), "{:?}", state.notices);
}

// AC 35a
// GIVEN "Why?" uploaded and then published in the browser, without a mark
// WHEN PostNow of "Why?"
// THEN no POST of a discussion, its note is there once, the draft is gone, no notice
#[tokio::test]
async fn comment_now_finds_what_the_browser_published() {
    let (_dir, origin) = fixture();
    let s = Session::start(&origin, refuses(&origin, PUBLISH, 429)).await;
    let review_id = s.open_mr(482).await;
    s.keep(review_id, token_2(), "Why?").await;
    s.check(review_id).await;
    s.submit(review_id).await;
    s.check(review_id).await;
    let path = "/api/v4/projects/acme%2Fapi/merge_requests/482/draft_notes/bulk_publish";
    assert_eq!(browser(&origin, "POST", path, Value::Null).status, 204);
    let since = s.mark();

    let state = s.comment_now(review_id, "Why?").await;

    assert_eq!(s.times(since, COMMENT), 0);
    assert_eq!(comments(&origin, "Why?"), 1);
    assert!(draft_bodies(&state).is_empty());
    assert!(state.notices.is_empty(), "{:?}", state.notices);
}

// AC 35b
// GIVEN the state of AC 33 after the restart, "since" 200 s ago and "arrived" 2000
// WHEN PostNow of "And here?"
// THEN DELETE of 502 comes before the one POST of a discussion, its note is there once,
//      and the file is {"ids":[501]}
#[tokio::test]
async fn a_cut_off_publish_leaves_the_rest_to_a_comment() {
    let (_dir, origin) = fixture();
    let (s, review_id) = quit_during_the_publish(&origin).await;
    s.set_mark("since", now() - 200);
    s.set_mark("arrived", 2000);
    let since = s.mark();

    s.comment_now(review_id, "And here?").await;

    let calls = s.since(since);
    assert!(position_of(&calls, DELETE_502) < position_of(&calls, COMMENT));
    assert_eq!(s.times(since, COMMENT), 1);
    assert_eq!(comments(&origin, "And here?"), 1);
    assert_eq!(s.file(), json!({"ids": [501]}));
}

// AC 36
// GIVEN the failure of AC 20, "Why?" uploaded as 501
// WHEN PostNow of "Why?"
// THEN DELETE of 501 comes before the POST of the discussion, and no draft note is left
// GIVEN that DELETE answers 503
// THEN no POST of a discussion, "HOST answered with error 503", the draft stays with sent 1136
#[tokio::test]
async fn comment_now_takes_its_upload_along() {
    let (_dir, origin) = fixture();
    let (s, review_id, lifted) = failed_upload(&origin, &three_drafts(), |_| None).await;
    lifted.store(true, Ordering::SeqCst);
    let since = s.mark();

    s.comment_now(review_id, "Why?").await;

    let calls = s.since(since);
    assert!(position_of(&calls, DELETE_501) < position_of(&calls, COMMENT));
    assert!(origin.draft_notes().is_empty());

    let (_dir, origin) = fixture();
    let refused = |request: &Request| (request.method == "DELETE").then(|| reply(503, ""));
    let (s, review_id, lifted) = failed_upload(&origin, &three_drafts(), refused).await;
    lifted.store(true, Ordering::SeqCst);
    let since = s.mark();

    let state = s.comment_now(review_id, "Why?").await;

    assert_eq!(s.times(since, COMMENT), 0);
    let text = format!("{} answered with error 503", s.host());
    assert_eq!(notice(&state), text);
    assert_eq!(s.stored("Why?").sent, Some(1136));
}

// AC 36
// GIVEN the state of AC 27 and 503 for every GET
// WHEN PostNow of the second draft
// THEN no POST of a discussion, "HOST answered with error 503", the draft stays with sent 1136
// WHEN the publish finishes, the server answers again and the lists are read
// THEN the draft is gone and its note is there once
#[tokio::test]
async fn comment_now_waits_while_the_lists_cannot_be_read() {
    let (_dir, origin) = fixture();
    let (s, review_id, down, _) = cut_off(&origin, false).await;
    down.store(true, Ordering::SeqCst);
    let since = s.mark();

    let state = s.comment_now(review_id, RETRY).await;

    assert_eq!(s.times(since, COMMENT), 0);
    let text = format!("{} answered with error 503", s.host());
    assert_eq!(notice(&state), text);
    assert_eq!(s.stored(RETRY).sent, Some(1136));

    origin.finish_publish();
    down.store(false, Ordering::SeqCst);
    s.core.send(UiMsg::LoadThreads(review_id));
    wait_for(&s.core, |state| draft_bodies(state).is_empty()).await;
    assert_eq!(comments(&origin, RETRY), 2);
}

// AC 36
// GIVEN the failure of AC 20, and the uploaded draft deleted in rever
// WHEN checked
// THEN DELETE of 501, and the popover lists no browser draft
// GIVEN the failure of AC 20 with "/close" as the first draft
// WHEN checked
// THEN no DELETE
#[tokio::test]
async fn a_check_deletes_what_rever_left_behind() {
    let (_dir, origin) = fixture();
    let (s, review_id, lifted) = failed_upload(&origin, &three_drafts(), |_| None).await;
    lifted.store(true, Ordering::SeqCst);
    s.remove(review_id, s.stored("Why?")).await;
    let since = s.mark();

    let state = s.check(review_id).await;

    assert_eq!(s.times(since, DELETE_501), 1);
    assert!(browser_bodies(&state).is_empty());

    let (_dir, origin) = fixture();
    let drafts = [(Anchor::General, "/close"), (token_2(), "Why?")];
    let (s, review_id, lifted) = failed_upload(&origin, &drafts, |_| None).await;
    lifted.store(true, Ordering::SeqCst);
    let since = s.mark();

    s.check(review_id).await;

    assert!(
        !s.since(since)
            .iter()
            .any(|call| call.starts_with("DELETE "))
    );
}

// AC 36
// GIVEN the state of AC 28 with a publish that stopped after the first, and 503 for its DELETE
// WHEN submitted
// THEN the text is that of the 500 and the file is {"ids":[501,502]}
// AND a later check or submit deletes 501
#[tokio::test]
async fn a_delete_that_failed_is_tried_again() {
    for submit in [false, true] {
        let (_dir, origin) = fixture();
        origin.set_publish(stops_after(1));
        let refused = Arc::new(AtomicBool::new(true));
        let served = Arc::clone(&refused);
        let published = AtomicBool::new(false);
        let server = server(&origin, move |request, answer| {
            if call(request) == PUBLISH && !published.swap(true, Ordering::SeqCst) {
                answer(request);
                return reply(500, "");
            }
            if request.method == "DELETE" && served.load(Ordering::SeqCst) {
                return reply(503, "");
            }
            answer(request)
        });
        let s = Session::start(&origin, server).await;
        let review_id = s.open_mr(482).await;
        s.keep(review_id, token_2(), "Why?").await;
        s.keep(review_id, log_1(), "And here?").await;
        s.check(review_id).await;

        let state = s.submit(review_id).await;

        assert_eq!(problem(&state), Some(s.error_500().as_str()));
        assert_eq!(s.file(), json!({"ids": [501, 502]}));

        refused.store(false, Ordering::SeqCst);
        let since = s.mark();
        if submit {
            s.submit(review_id).await;
        } else {
            s.check(review_id).await;
        }

        assert_eq!(s.times(since, DELETE_501), 1, "submit: {submit}");
    }
}

// AC 36
// GIVEN no uploads file, and then the file {"ids":[]}
// WHEN a comment is posted
// THEN no request but its own
#[tokio::test]
async fn a_comment_without_leftovers_asks_nothing_else() {
    let (_dir, origin) = fixture();
    let s = Session::start(&origin, plain(&origin)).await;
    let review_id = s.open_mr(482).await;
    let page = |page: u32| format!("GET {DISCUSSIONS}?per_page=100&page={page}");
    let mut own = [COMMENT.to_string(), USER.to_string(), page(1), page(2)];
    own.sort();
    let comment = |body: &str| DraftInput {
        draft_id: None,
        anchor: Anchor::General,
        quote: "".into(),
        body: body.into(),
        at: None,
    };

    for (round, body) in ["Before", "After"].into_iter().enumerate() {
        if round == 1 {
            s.keep(review_id, token_2(), "Why?").await;
            s.check(review_id).await;
            s.submit(review_id).await;
            assert_eq!(s.file(), json!({"ids": []}));
        }
        let since = s.mark();

        s.post_now(review_id, comment(body)).await;

        let mut calls = s.since(since);
        assert_eq!(calls[0], COMMENT, "{body}");
        calls.sort();
        assert_eq!(calls, own, "{body}");
    }
}

// AC 37
// GIVEN rever quits after the first of two POSTs of draft notes
// WHEN it starts, opens !482 and submits
// THEN every note is there once, and the text of the first draft went to the draft notes once
#[tokio::test]
async fn a_quit_during_the_uploads_doubles_nothing() {
    let (_dir, origin) = fixture();
    let (arrivals, second) = mpsc::channel();
    let uploads = AtomicUsize::new(0);
    let server = server(&origin, move |request, answer| {
        if call(request) == UPLOAD && uploads.fetch_add(1, Ordering::SeqCst) == 1 {
            arrivals.send(()).ok();
            hang();
        }
        answer(request)
    });
    let mut s = Session::start(&origin, server).await;
    let review_id = s.open_mr(482).await;
    s.keep(review_id, token_2(), "Why?").await;
    s.keep(review_id, log_1(), "And here?").await;
    s.check(review_id).await;
    s.press(review_id, "");
    arrived(&second);

    s.restart().await;
    let review_id = s.open_mr(482).await;
    s.check(review_id).await;
    let state = s.submit(review_id).await;

    assert_eq!(problem(&state), None);
    assert_eq!(comments(&origin, "Why?"), 1);
    assert_eq!(comments(&origin, "And here?"), 1);
    let first = s.uploaded(0);
    let first = first.iter().filter(|upload| upload["note"] == "Why?");
    assert_eq!(first.count(), 1);
}

// AC 37
// GIVEN a TRACE log
// WHEN the submits of AC 15, 20 and 38 run
// THEN the log has neither a comment's text nor the token
#[tokio::test]
async fn the_texts_stay_out_of_the_log() {
    let buffer = Buffer::default();
    let writer = buffer.clone();
    tracing_subscriber::fmt()
        .with_max_level(Level::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .init();
    let (_dir, origin) = fixture();
    let (s, review_id, lifted) = failed_upload(&origin, &three_drafts(), |_| None).await;
    lifted.store(true, Ordering::SeqCst);
    fs::write(s.uploads_path(), r#"{"ids":"Why?"}"#).unwrap();
    s.check(review_id).await;

    let state = s.submit(review_id).await;

    assert!(draft_bodies(&state).is_empty());
    let log = String::from_utf8_lossy(&buffer.0.lock().unwrap()).into_owned();
    for text in ["Why?", "And here?", "Split it", TOKEN] {
        assert!(!log.contains(text), "{text}");
    }
    assert!(
        log.lines()
            .any(|line| line.contains("forge call") && line.contains(r#"action="submit""#)),
        "no submit line"
    );
}

// AC 38
// GIVEN the failure of AC 20 and the file replaced by "{", by "[501]" and by {"ids":"Why?"}
// WHEN checked
// THEN "Why?" shows as a browser draft
// WHEN submitted with it
// THEN each note is there once
#[tokio::test]
async fn a_damaged_uploads_file_is_taken_as_empty() {
    for damaged in ["{", "[501]", r#"{"ids":"Why?"}"#] {
        let (_dir, origin) = fixture();
        let (s, review_id, lifted) = failed_upload(&origin, &three_drafts(), |_| None).await;
        lifted.store(true, Ordering::SeqCst);
        fs::write(s.uploads_path(), damaged).unwrap();

        let state = s.check(review_id).await;

        assert_eq!(browser_bodies(&state), ["Why?"], "{damaged}");

        s.submit(review_id).await;

        for (_, body) in three_drafts() {
            assert_eq!(comments(&origin, body), 1, "{damaged}: {body}");
        }
    }
}

// AC 39
// GIVEN a reviews folder that can't be written and the summary LGTM on disk
// WHEN submitted
// THEN "Couldn't save drafts: " and the reason, no request
// AND after a restart the message is "LGTM"
#[tokio::test]
async fn a_summary_that_cannot_be_saved_is_not_sent() {
    let (_dir, origin) = fixture();
    let mut s = Session::start(&origin, plain(&origin)).await;
    let review_id = s.open_mr(482).await;
    s.check(review_id).await;
    s.core.send(UiMsg::SetMessage(review_id, "LGTM".into()));
    s.until(|| s.saved().contains("LGTM")).await;
    s.lock_reviews();
    let since = s.mark();

    let before = s.press(review_id, "LGTM");
    let state = s.ended(before).await;
    s.unlock_reviews();

    let text = problem(&state).expect("a problem");
    assert!(text.starts_with("Couldn't save drafts: "), "{text}");
    assert_eq!(s.mark(), since);
    s.restart().await;
    s.open_mr(482).await;
    let state = s.state();
    assert_eq!(&*current_review(&state).unwrap().message.text, "LGTM");
}

// AC 39
// GIVEN a folder that can be written and 429 for every POST
// WHEN submitted and rever restarts
// THEN the message is "" and "LGTM" is a draft once
#[tokio::test]
async fn a_summary_that_was_not_sent_is_a_draft() {
    let (_dir, origin) = fixture();
    let server = server(&origin, |request, answer| {
        if request.method == "POST" {
            return reply(429, "");
        }
        answer(request)
    });
    let mut s = Session::start(&origin, server).await;
    let review_id = s.open_mr(482).await;
    s.check(review_id).await;
    s.core.send(UiMsg::SetMessage(review_id, "LGTM".into()));
    s.until(|| s.saved().contains("LGTM")).await;

    let before = s.press(review_id, "LGTM");
    s.ended(before).await;
    s.restart().await;
    s.open_mr(482).await;

    let state = s.state();
    assert_eq!(&*current_review(&state).unwrap().message.text, "");
    assert_eq!(draft_bodies(&state), ["LGTM"]);
}

// AC 39
// GIVEN 19.6.2, and the folder locked while the last GET of the draft notes before the publish is held
// WHEN submitted
// THEN no publish, and the problem ends with ". Nothing was posted yet"
#[tokio::test]
async fn an_unwritten_mark_stops_the_publish() {
    let (_dir, origin) = fixture();
    let (arrivals, held) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let released = Mutex::new(released);
    let uploaded = AtomicBool::new(false);
    let listed = AtomicBool::new(false);
    let server = server(&origin, move |request, answer| {
        if call(request) == UPLOAD {
            uploaded.store(true, Ordering::SeqCst);
        }
        if call(request) == LIST
            && uploaded.load(Ordering::SeqCst)
            && !listed.swap(true, Ordering::SeqCst)
        {
            arrivals.send(()).ok();
            released.lock().unwrap().recv().ok();
        }
        answer(request)
    });
    let s = Session::start(&origin, server).await;
    let review_id = s.open_mr(482).await;
    s.keep(review_id, token_2(), "Why?").await;
    s.check(review_id).await;
    let since = s.mark();

    let before = s.press(review_id, "");
    arrived(&held);
    s.lock_reviews();
    release.send(()).unwrap();
    let state = s.ended(before).await;
    s.unlock_reviews();

    assert_eq!(s.times(since, PUBLISH), 0);
    let text = problem(&state).expect("a problem");
    assert!(text.ends_with(NOT_YET), "{text}");
}

// AC 39a
// GIVEN a server that answers every POST after 22 s
// WHEN a comment, a reply and a submit are sent, each in its own session
// THEN each ends with no notice, no draft and its note once
#[tokio::test]
async fn a_slow_server_doubles_nothing() {
    async fn session() -> (TempDir, MrOrigin, Session, ReviewId) {
        let (dir, origin) = fixture();
        let server = server(&origin, |request, answer| {
            if request.method == "POST" {
                thread::sleep(Duration::from_secs(SLOW_SECS));
            }
            answer(request)
        });
        let s = Session::start(&origin, server).await;
        let review_id = s.open_mr(482).await;
        (dir, origin, s, review_id)
    }
    async fn commented(anchor: Anchor, text: &str) {
        let (_dir, origin, s, review_id) = session().await;
        let input = DraftInput {
            draft_id: None,
            anchor,
            quote: "".into(),
            body: text.into(),
            at: None,
        };

        let state = s.post_now(review_id, input).await;

        assert!(state.notices.is_empty(), "{text}: {:?}", state.notices);
        assert!(draft_bodies(&state).is_empty(), "{text}");
        assert_eq!(comments(&origin, text), 1, "{text}");
    }
    async fn submitted() {
        let (_dir, origin, s, review_id) = session().await;
        s.keep(review_id, token_2(), "Why?").await;
        s.check(review_id).await;

        let state = s.submit(review_id).await;

        assert!(state.notices.is_empty(), "{:?}", state.notices);
        assert!(draft_bodies(&state).is_empty());
        assert_eq!(comments(&origin, "Why?"), 1);
    }

    tokio::join!(
        commented(Anchor::General, "Split it"),
        commented(reply_to("3"), "Yes"),
        submitted(),
    );
}

// AC 54
// GIVEN !482, which you may approve, on 19.6.2
// THEN the check offers Comment, Approve and RequestChanges
// GIVEN you may not and haven't, THEN only Comment
// GIVEN you have approved, THEN Comment and RequestChanges
// GIVEN 18.11.0-ee, THEN Comment and Approve
// GIVEN your own MR (author.id 7) that you may approve, THEN Comment and Approve
// GIVEN it is merged, or /approvals answers 403, THEN only Comment
#[tokio::test]
async fn the_check_offers_only_the_verdicts_gitlab_takes() {
    use Verdict::{Approve, Comment, RequestChanges};
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Case {
        Allowed,
        NotAllowed,
        Approved,
        Old,
        Own,
        Merged,
        Unread,
    }
    let cases: [(Case, &[Verdict]); 7] = [
        (Case::Allowed, &[Comment, Approve, RequestChanges]),
        (Case::NotAllowed, &[Comment]),
        (Case::Approved, &[Comment, RequestChanges]),
        (Case::Old, &[Comment, Approve]),
        (Case::Own, &[Comment, Approve]),
        (Case::Merged, &[Comment]),
        (Case::Unread, &[Comment]),
    ];
    for (case, offered) in cases {
        let (_dir, origin) = fixture();
        match case {
            Case::NotAllowed => origin.set_may_approve(false),
            Case::Approved => {
                let path = APPROVE.trim_start_matches("POST ");
                let sent = json!({"sha": origin.head});
                assert_eq!(browser(&origin, "POST", path, sent).status, 201);
            }
            Case::Old => origin.set_version("18.11.0-ee"),
            _ => {}
        }
        let server = server(&origin, move |request, answer| {
            if case == Case::Unread && call(request) == APPROVALS {
                return reply(403, r#"{"message":"403 Forbidden"}"#);
            }
            let mut answered = answer(request);
            let change = match case {
                Case::Own => Some((r#""author":{"id":9"#, r#""author":{"id":7"#)),
                Case::Merged => Some((r#""state":"opened""#, r#""state":"merged""#)),
                _ => None,
            };
            if let Some((from, to)) = change.filter(|_| call(request) == MR) {
                let mr = String::from_utf8(answered.body).unwrap();
                assert!(mr.contains(from), "{mr}");
                answered.body = mr.replace(from, to).into_bytes();
            }
            answered
        });
        let s = Session::start(&origin, server).await;
        let review_id = s.open_mr(482).await;

        let state = s.check(review_id).await;

        assert_eq!(state.submission.load, Some(Load::Ready), "{case:?}");
        assert_eq!(&*state.submission.verdicts, offered, "{case:?}");
    }
}

// AC 55
// GIVEN nothing but Approve
// WHEN submitted
// THEN the only write is POST …/approve with {"sha":"<origin.head>"}
#[tokio::test]
async fn an_approval_alone_is_one_write() {
    let (_dir, origin) = fixture();
    let s = Session::start(&origin, plain(&origin)).await;
    let review_id = s.open_mr(482).await;
    s.check(review_id).await;
    let since = s.mark();

    let state = s.submit_as(review_id, Verdict::Approve).await;

    assert_eq!(s.writes(since), [APPROVE]);
    let calls = s.since(since);
    let approve = position_of(&calls, APPROVE);
    assert_eq!(
        body(&s.server.requests()[since + approve]),
        json!({"sha": origin.head})
    );
    assert_eq!(problem(&state), None);
}

// AC 56
// GIVEN the draft "Why?" and Approve
// WHEN submitted
// THEN the publish comes before the approval, the note is there once and no draft is left
#[tokio::test]
async fn the_comments_go_out_before_the_approval() {
    let (_dir, origin) = fixture();
    let s = Session::start(&origin, plain(&origin)).await;
    let review_id = s.open_mr(482).await;
    s.keep(review_id, token_2(), "Why?").await;
    s.check(review_id).await;
    let since = s.mark();

    let state = s.submit_as(review_id, Verdict::Approve).await;

    assert_eq!(s.writes(since), [UPLOAD, PUBLISH, APPROVE]);
    let calls = s.since(since);
    let publish = position_of(&calls, PUBLISH);
    assert!(s.server.requests()[since + publish].body.is_empty());
    assert_eq!(comments(&origin, "Why?"), 1);
    assert!(draft_bodies(&state).is_empty());
    assert_eq!(problem(&state), None);
}

// AC 57
// GIVEN the draft "Why?", and the approval answers 401 the first time
// WHEN submitted with Approve
// THEN /approvals is asked, the draft is gone and the problem is "Your comments are posted, but
//      !482 wasn't approved: HOST doesn't let your account approve this"
// WHEN submitted again
// THEN the only write is the approval, and no problem is left
#[tokio::test]
async fn an_approval_gitlab_refuses_is_sent_again_alone() {
    let (_dir, origin) = fixture();
    let s = Session::start(&origin, refuses(&origin, APPROVE, 401)).await;
    let review_id = s.open_mr(482).await;
    s.keep(review_id, token_2(), "Why?").await;
    s.check(review_id).await;
    let since = s.mark();

    let state = s.submit_as(review_id, Verdict::Approve).await;

    let calls = s.since(since);
    let asked = calls[position_of(&calls, APPROVE)..].iter();
    assert_eq!(asked.filter(|call| *call == APPROVALS).count(), 1);
    let text = format!(
        "Your comments are posted, but !482 wasn't approved: {} doesn't let your account approve \
         this",
        s.host()
    );
    assert_eq!(problem(&state), Some(text.as_str()));
    assert!(draft_bodies(&state).is_empty());
    assert_eq!(comments(&origin, "Why?"), 1);

    let since = s.mark();
    let state = s.submit_as(review_id, Verdict::Approve).await;

    assert_eq!(s.writes(since), [APPROVE]);
    assert_eq!(problem(&state), None);
}

// AC 58
// GIVEN the approval is stored and the connection closes
// WHEN submitted with Approve
// THEN no problem and one POST …/approve
// GIVEN you approved in the browser after the check, so that GitLab answers 401
// THEN the same
#[tokio::test]
async fn an_approval_that_is_already_there_is_done() {
    for lost in [true, false] {
        let (_dir, origin) = fixture();
        let server = if lost {
            garbles(&origin, APPROVE, 0)
        } else {
            plain(&origin)
        };
        let s = Session::start(&origin, server).await;
        let review_id = s.open_mr(482).await;
        s.check(review_id).await;
        if !lost {
            let path = APPROVE.trim_start_matches("POST ");
            let sent = json!({"sha": origin.head});
            assert_eq!(browser(&origin, "POST", path, sent).status, 201);
        }
        let since = s.mark();

        let state = s.submit_as(review_id, Verdict::Approve).await;

        assert_eq!(problem(&state), None, "lost: {lost}");
        assert_eq!(s.times(since, APPROVE), 1, "lost: {lost}");
    }
}

// AC 59
// GIVEN a push right before the approval, which GitLab then answers 409
// WHEN submitted with Approve and no comments
// THEN the problem is "!482 wasn't approved: " and the text of GitLab
#[tokio::test]
async fn an_approval_of_an_older_head_says_why() {
    let (_dir, origin) = fixture();
    let server = server(&origin, |request, answer| {
        if call(request) == APPROVE {
            let mut push = request.clone();
            push.path = "/push".into();
            answer(&push);
        }
        answer(request)
    });
    let s = Session::start(&origin, server).await;
    let review_id = s.open_mr(482).await;
    s.check(review_id).await;
    let since = s.mark();

    let state = s.submit_as(review_id, Verdict::Approve).await;

    assert_eq!(s.writes(since), [APPROVE]);
    let text = problem(&state).expect("a problem");
    let gitlab = format!(
        "SHA does not match HEAD of source branch: {}",
        origin.next_head
    );
    assert!(text.starts_with("!482 wasn't approved: "), "{text}");
    assert!(text.ends_with(&gitlab), "{text}");
}

// AC 60
// GIVEN RequestChanges alone on 19.7.0-ee
// WHEN submitted
// THEN the only write is the publish with {"ids":[],"reviewer_state":"requested_changes"}, the
//      reviewers are read after it, and your state is requested_changes
// GIVEN 19.2.0-ee
// THEN the same with {"reviewer_state":"requested_changes"}
#[tokio::test]
async fn request_changes_alone_is_one_publish() {
    let cases = [
        (
            "19.7.0-ee",
            json!({"ids": [], "reviewer_state": "requested_changes"}),
        ),
        ("19.2.0-ee", json!({"reviewer_state": "requested_changes"})),
    ];
    for (version, sent) in cases {
        let (_dir, origin) = fixture();
        origin.set_version(version);
        let s = Session::start(&origin, plain(&origin)).await;
        let review_id = s.open_mr(482).await;
        s.check(review_id).await;
        let since = s.mark();

        let state = s.submit_as(review_id, Verdict::RequestChanges).await;

        assert_eq!(s.writes(since), [PUBLISH], "{version}");
        let calls = s.since(since);
        let publish = position_of(&calls, PUBLISH);
        assert_eq!(body(&s.server.requests()[since + publish]), sent);
        assert!(
            calls[publish..].iter().any(|call| is(call, REVIEWERS)),
            "{calls:?}"
        );
        assert_eq!(problem(&state), None, "{version}");
        assert_eq!(reviewer_state(&origin), "requested_changes");
    }
}

// AC 60
// GIVEN 19.2.0-ee, checked, then a draft "Not yet" made in the browser
// WHEN submitted with RequestChanges
// THEN the drafts-changed text and no write
#[tokio::test]
async fn request_changes_does_not_publish_an_unseen_browser_draft() {
    let (_dir, origin) = fixture();
    origin.set_version("19.2.0-ee");
    let s = Session::start(&origin, plain(&origin)).await;
    let review_id = s.open_mr(482).await;
    s.check(review_id).await;
    origin.draft("Not yet");
    let since = s.mark();

    let state = s.submit_as(review_id, Verdict::RequestChanges).await;

    assert_eq!(problem(&state), Some(s.changed().as_str()));
    assert!(s.writes(since).is_empty());
}

// AC 61
// GIVEN a publish answered 204, but …/reviewers says reviewed
// WHEN submitted with RequestChanges
// THEN "Changes weren't requested"
// GIVEN the same with the draft "Why?"
// THEN "Your comments are posted, but changes weren't requested", and the draft is gone
#[tokio::test]
async fn a_state_gitlab_did_not_set_is_told() {
    let cases = [
        (false, "Changes weren't requested"),
        (
            true,
            "Your comments are posted, but changes weren't requested",
        ),
    ];
    for (commented, text) in cases {
        let (_dir, origin) = fixture();
        let server = server(&origin, |request, answer| {
            if is(&call(request), REVIEWERS) {
                return reply(200, r#"[{"user":{"id":7},"state":"reviewed"}]"#);
            }
            answer(request)
        });
        let s = Session::start(&origin, server).await;
        let review_id = s.open_mr(482).await;
        if commented {
            s.keep(review_id, token_2(), "Why?").await;
        }
        s.check(review_id).await;

        let state = s.submit_as(review_id, Verdict::RequestChanges).await;

        assert_eq!(problem(&state), Some(text));
        assert!(draft_bodies(&state).is_empty(), "{text}");
        assert_eq!(comments(&origin, "Why?"), usize::from(commented));
    }
}

// AC 62
// GIVEN "Why?" and Comment on 19.6.2
// THEN the publish sends {"reviewer_state":"reviewed"}
// GIVEN your state is requested_changes
// THEN it isn't sent and the state stays, on 19.7.0-ee with {"ids":[501]} alone
// GIVEN 18.11.0-ee
// THEN the publish has no body
// Superseded by the run on GitLab 19.7: a draft note alone turns requested_changes into
//      review_started, so requested_changes is sent again
#[tokio::test]
async fn a_comment_marks_you_as_reviewed_unless_you_asked_for_changes() {
    let cases = [
        ("19.6.2-ee", false, json!({"reviewer_state": "reviewed"})),
        (
            "19.6.2-ee",
            true,
            json!({"reviewer_state": "requested_changes"}),
        ),
        (
            "19.7.0-ee",
            true,
            json!({"ids": [501], "reviewer_state": "requested_changes"}),
        ),
        ("18.11.0-ee", false, Value::Null),
    ];
    for (version, requested, sent) in cases {
        let (_dir, origin) = fixture();
        origin.set_version(version);
        if requested {
            let path = PUBLISH.trim_start_matches("POST ");
            let state = json!({"reviewer_state": "requested_changes"});
            assert_eq!(browser(&origin, "POST", path, state).status, 204);
        }
        let s = Session::start(&origin, plain(&origin)).await;
        let review_id = s.open_mr(482).await;
        s.keep(review_id, token_2(), "Why?").await;
        s.check(review_id).await;
        let since = s.mark();

        let state = s.submit(review_id).await;

        let publish = position_of(&s.since(since), PUBLISH);
        let publish = &s.server.requests()[since + publish];
        assert_eq!(body(publish), sent, "{version} {requested}");
        assert_eq!(publish.body.is_empty(), sent.is_null(), "{version}");
        assert_eq!(problem(&state), None);
        if requested {
            assert_eq!(reviewer_state(&origin), "requested_changes");
        }
    }
}

// AC 62a
// GIVEN what you did on 19.7.0-ee before, in this order, and maybe a draft from the browser, which
//      makes your state review_started
// WHEN "Why?" is submitted as Comment
// THEN the publish sends the state beside it: changes are only requested again while your state
//      still says so, and nothing is sent when that can't be known
#[tokio::test]
async fn the_history_tells_whether_you_still_ask_for_changes() {
    let asked = "requested_changes";
    let cases: [(&[&str], bool, Value); 6] = [
        (&[], true, "reviewed".into()),
        (&["approve", asked], false, asked.into()),
        (&["approve", asked], true, Value::Null),
        (&[asked, "reviewed"], false, Value::Null),
        (&[asked, "approve"], false, "reviewed".into()),
        (&[asked, "approve"], true, "reviewed".into()),
    ];
    for (before, begun, sent) in cases {
        let (_dir, origin) = fixture();
        origin.set_version("19.7.0-ee");
        for step in before {
            if *step == "approve" {
                let path = APPROVE.trim_start_matches("POST ");
                assert_eq!(browser(&origin, "POST", path, json!({})).status, 201);
            } else {
                let path = PUBLISH.trim_start_matches("POST ");
                let state = json!({"ids": [], "reviewer_state": step});
                assert_eq!(browser(&origin, "POST", path, state).status, 204);
            }
        }
        if begun {
            origin.draft("From the browser");
        }
        let s = Session::start(&origin, plain(&origin)).await;
        let review_id = s.open_mr(482).await;
        s.keep(review_id, token_2(), "Why?").await;
        s.check(review_id).await;
        let since = s.mark();

        s.submit(review_id).await;

        let publish = position_of(&s.since(since), PUBLISH);
        let publish = &s.server.requests()[since + publish];
        assert_eq!(body(publish)["reviewer_state"], sent, "{before:?} {begun}");
    }
}

// AC 62b
// GIVEN someone else asked for changes, and you wrote "requested changes" as a comment
// WHEN "Why?" is submitted as Comment
// THEN the publish sends reviewed
#[tokio::test]
async fn only_your_own_request_for_changes_counts() {
    let (_dir, origin) = fixture();
    origin.request_changes_as_priya();
    let comment = json!({"body": "requested changes"});
    assert_eq!(browser(&origin, "POST", DISCUSSIONS, comment).status, 201);
    let s = Session::start(&origin, plain(&origin)).await;
    let review_id = s.open_mr(482).await;
    s.keep(review_id, token_2(), "Why?").await;
    s.check(review_id).await;
    let since = s.mark();

    s.submit(review_id).await;

    let publish = position_of(&s.since(since), PUBLISH);
    let publish = &s.server.requests()[since + publish];
    assert_eq!(body(publish), json!({"reviewer_state": "reviewed"}));
}

// AC 56a
// GIVEN "Why?" that GitLab doesn't take, answered 204, or a publish cut off before its first note
// WHEN submitted with Approve
// THEN no approval is sent and "Why?" is still there
#[tokio::test]
async fn an_approval_waits_for_every_comment() {
    for cut_off in [false, true] {
        let (_dir, origin) = fixture();
        let server = if cut_off {
            origin.set_publish(stops_after(0));
            garbles(&origin, PUBLISH, 0)
        } else {
            origin.set_publish(first_fails());
            plain(&origin)
        };
        let s = Session::start(&origin, server).await;
        let review_id = s.open_mr(482).await;
        s.keep(review_id, token_2(), "Why?").await;
        s.check(review_id).await;
        let since = s.mark();

        let state = s.submit_as(review_id, Verdict::Approve).await;

        assert_eq!(s.times(since, PUBLISH), 1);
        assert_eq!(s.times(since, APPROVE), 0, "{cut_off}");
        assert!(problem(&state).is_some());
        assert_eq!(draft_bodies(&state), ["Why?"]);
    }
}

// AC 61a
// GIVEN a publish answered 204 and a server that can't list the reviewers after it
// WHEN submitted with RequestChanges
// THEN the problem ends with "Changes may have been requested: check !482"
#[tokio::test]
async fn a_state_that_cannot_be_read_back_is_not_denied() {
    let (_dir, origin) = fixture();
    let server = server(&origin, |request, answer| {
        if is(&call(request), REVIEWERS) {
            return reply(503, "");
        }
        answer(request)
    });
    let s = Session::start(&origin, server).await;
    let review_id = s.open_mr(482).await;
    s.check(review_id).await;

    let state = s.submit_as(review_id, Verdict::RequestChanges).await;

    let text = problem(&state).expect("a problem");
    let end = "Changes may have been requested: check !482";
    assert!(text.ends_with(end), "{text}");
}

// AC 36a
// GIVEN a token that lost User: Read after the check, so nobody's notes are known as yours
// WHEN submitted
// THEN "The token lacks a permission: rever needs User: Read", no write, and the draft stays
#[tokio::test]
async fn a_submit_without_a_user_writes_nothing() {
    let (_dir, origin) = fixture();
    let lost = Arc::new(AtomicBool::new(false));
    let refuses = Arc::clone(&lost);
    let server = server(&origin, move |request, answer| {
        if call(request) == USER && refuses.load(Ordering::SeqCst) {
            return reply(403, r#"{"error":"insufficient_granular_scope"}"#);
        }
        answer(request)
    });
    let s = Session::start(&origin, server).await;
    let review_id = s.open_mr(482).await;
    s.keep(review_id, token_2(), "Why?").await;
    s.check(review_id).await;
    lost.store(true, Ordering::SeqCst);
    let since = s.mark();

    let state = s.submit(review_id).await;

    let text = problem(&state).expect("a problem");
    let start = "The token lacks a permission: rever needs User: Read";
    assert!(text.starts_with(start), "{text}");
    assert!(s.writes(since).is_empty());
    assert_eq!(draft_bodies(&state), ["Why?"]);
}

// E19 AC 117: a draft note that you edited in the browser is yours, and stays.
// GIVEN the failure of AC 20, and "Why?" then edited to "Mine" on GitLab
// WHEN checked
// THEN there is no DELETE and "Mine" is a browser draft
#[tokio::test]
async fn an_upload_edited_in_the_browser_stays() {
    let (_dir, origin) = fixture();
    let listed = origin.answer(TOKEN);
    let edited = move |request: &Request| {
        (call(request) == LIST).then(|| {
            let mut answer = listed(request);
            let mut notes: Value = serde_json::from_slice(&answer.body).unwrap();
            for note in notes.as_array_mut().unwrap() {
                if note["id"] == 501 {
                    note["note"] = "Mine".into();
                }
            }
            answer.body = notes.to_string().into_bytes();
            answer
        })
    };
    let (s, review_id, lifted) = failed_upload(&origin, &three_drafts(), edited).await;
    lifted.store(true, Ordering::SeqCst);
    let since = s.mark();

    let state = s.check(review_id).await;

    assert_eq!(s.times(since, DELETE_501), 0);
    assert_eq!(browser_bodies(&state), ["Mine"]);
}

// E19 AC 117: nor does a publish that stopped half way delete your edit.
// GIVEN a publish that posts "Why?" and answers 500, and its draft note is then edited to "Mine"
// WHEN submitted, then checked
// THEN there is no DELETE of 501 and "Mine" is a browser draft
#[tokio::test]
async fn an_edit_after_a_stopped_publish_stays() {
    let (_dir, origin) = fixture();
    origin.set_publish(stops_after(1));
    let published = AtomicBool::new(false);
    let server = server(&origin, move |request, answer| {
        if call(request) == PUBLISH && !published.swap(true, Ordering::SeqCst) {
            answer(request);
            return reply(500, "");
        }
        let mut answered = answer(request);
        if call(request) == LIST && published.load(Ordering::SeqCst) {
            let mut notes: Value = serde_json::from_slice(&answered.body).unwrap();
            for note in notes.as_array_mut().unwrap() {
                if note["id"] == 501 {
                    note["note"] = "Mine".into();
                }
            }
            answered.body = notes.to_string().into_bytes();
        }
        answered
    });
    let s = Session::start(&origin, server).await;
    let review_id = s.open_mr(482).await;
    s.keep(review_id, token_2(), "Why?").await;
    s.keep(review_id, log_1(), "And here?").await;
    s.check(review_id).await;
    let since = s.mark();

    s.submit(review_id).await;
    let state = s.check(review_id).await;

    assert_eq!(s.times(since, DELETE_501), 0);
    assert_eq!(browser_bodies(&state), ["Mine"]);
}

// E19 AC 121: a draft note is rever's lost upload only where that one was to go.
// GIVEN the upload of "Why?" on a line is lost before GitLab stores it
// AND you then write "Why?" on the merge request in the browser
// WHEN checked
// THEN there is no DELETE and "Why?" is a browser draft
#[tokio::test]
async fn an_equal_note_elsewhere_is_not_claimed() {
    let (_dir, origin) = fixture();
    let lost = AtomicBool::new(false);
    let server = server(&origin, move |request, answer| {
        if call(request) == UPLOAD && !lost.swap(true, Ordering::SeqCst) {
            return reply(0, "");
        }
        answer(request)
    });
    let s = Session::start(&origin, server).await;
    let review_id = s.open_mr(482).await;
    s.keep(review_id, token_2(), "Why?").await;
    s.check(review_id).await;
    s.submit(review_id).await;
    origin.draft("Why?");
    let since = s.mark();

    let state = s.check(review_id).await;

    assert_eq!(s.times(since, DELETE_501), 0);
    assert_eq!(browser_bodies(&state), ["Why?"]);
}

// E19 AC 121: nor after a push, which moves no draft that was up to date.
// GIVEN the upload of "Why?" on new 2 of src/token.rs is lost before GitLab stores it
// AND the author pushes, and you then write "Why?" on new 1 of that file in the browser
// WHEN checked
// THEN there is no DELETE and "Why?" is a browser draft
#[tokio::test]
async fn an_equal_note_after_a_push_is_not_claimed() {
    let (_dir, origin) = fixture();
    let lost = AtomicBool::new(false);
    let server = server(&origin, move |request, answer| {
        if call(request) == UPLOAD && !lost.swap(true, Ordering::SeqCst) {
            return reply(0, "");
        }
        answer(request)
    });
    let s = Session::start(&origin, server).await;
    let review_id = s.open_mr(482).await;
    s.keep(review_id, token_2(), "Why?").await;
    s.check(review_id).await;
    s.submit(review_id).await;
    origin.push();
    let note = json!({ "note": "Why?", "position": {
        "position_type": "text",
        "base_sha": origin.base,
        "start_sha": origin.start,
        "head_sha": origin.head,
        "old_path": "src/token.rs",
        "new_path": "src/token.rs",
        "new_line": 1,
    } });
    let path = "/api/v4/projects/acme%2Fapi/merge_requests/482/draft_notes";
    let stored = browser(&origin, "POST", path, note);
    assert!(stored.status < 300, "{}", stored.status);
    let since = s.mark();

    let state = s.check(review_id).await;

    assert_eq!(s.times(since, DELETE_501), 0);
    assert_eq!(browser_bodies(&state), ["Why?"]);
}
