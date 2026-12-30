#![cfg(unix)]

use std::{
    collections::BTreeSet,
    env, fs,
    io::{self, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};

use rever_core::{
    Anchor, Core, CoreConfig, DraftInput, FileStatus, Load, ProjectId, Push, Pushes, Rebase,
    Refresh, Review, ReviewId, Source, State, Stored, SubmitInput, Target, UiMsg, Verdict,
    is_viewed,
};
use rever_testkit::{Answer, FakeGitLab, MrOrigin, Request, build_mr_origin, own_git};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::time::{sleep, timeout};
use tracing::Level;

const WAIT_SECS: u64 = 90;
const POLL_MILLIS: u64 = 10;
const TOKEN: &str = "glpat-e18-secret";
const BASIC: &str = "b2F1dGgyOmdscGF0LWUxOC1zZWNyZXQ=";
const NOT_SAVED: &str = "Couldn't save the last reviewed version: ";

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
    async fn start(origin: &MrOrigin) -> Session {
        let server = FakeGitLab::start(origin.answer(TOKEN));
        Session::start_in(TempDir::new().unwrap(), origin, server, false).await
    }

    async fn start_in(
        sandbox: TempDir,
        origin: &MrOrigin,
        server: FakeGitLab,
        ssh: bool,
    ) -> Session {
        own_git(&sandbox.path().join("bin"));
        own_git(&sandbox.path().join("tools"));
        if ssh {
            origin.use_ssh();
        } else {
            origin.set_origin(&format!("{}/acme/api.git", server.url));
        }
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

    async fn restart(&mut self, between: impl FnOnce(&Session)) {
        self.core.shutdown();
        between(self);
        self.core = Core::start(config(self.sandbox.path())).unwrap();
        let state = open(&self.core, &self.repo).await;
        self.project = state.active_project_id.unwrap();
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

    async fn keep(&self, review_id: ReviewId, body: &str) {
        let input = DraftInput {
            draft_id: None,
            anchor: Anchor::General,
            quote: "".into(),
            body: body.into(),
            at: None,
        };
        self.core.send(UiMsg::SaveDraft(review_id, input));
        self.until(|| self.saved_drafts().iter().any(|saved| saved == body))
            .await;
    }

    async fn view(&self, review_id: ReviewId, path: &str) {
        self.core
            .send(UiMsg::MarkViewed(review_id, path.into(), true));
        self.until(|| self.saved()["viewed"][path].is_string())
            .await;
    }

    async fn submit(&self, review_id: ReviewId, bodies: &[&str], verdict: Verdict) {
        self.core.send(UiMsg::CheckSubmit(review_id));
        wait_for(&self.core, |state| {
            state.submission.load == Some(Load::Ready) && settled(state)
        })
        .await;
        let state = self.state();
        let draft_ids = current_review(&state)
            .unwrap()
            .drafts
            .iter()
            .filter(|draft| bodies.contains(&&*draft.body))
            .map(|draft| draft.draft_id)
            .collect();
        let input = SubmitInput {
            draft_ids,
            browser: Vec::new(),
            summary: "".into(),
            verdict,
        };
        self.core.send(UiMsg::Submit(review_id, input));
        wait_for(&self.core, |state| {
            state
                .submission
                .job_id
                .is_some_and(|job_id| !state.posts.contains_key(&job_id))
                && settled(state)
        })
        .await;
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

    fn mr_file(&self) -> Option<PathBuf> {
        fs::read_dir(self.sandbox.path().join("state/reviews"))
            .ok()?
            .flatten()
            .map(|entry| entry.path())
            .find(|path| {
                fs::read(path)
                    .ok()
                    .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                    .is_some_and(|file| {
                        file["target"]
                            .as_str()
                            .is_some_and(|target| target.starts_with("mr "))
                    })
            })
    }

    fn saved(&self) -> Value {
        self.mr_file()
            .and_then(|path| fs::read(path).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn saved_drafts(&self) -> Vec<String> {
        self.saved()["drafts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|draft| draft["body"].as_str().map(str::to_string))
            .collect()
    }

    fn set_reviewed(&self, reviewed: &str) {
        let mut file = self.saved();
        file["reviewed"] = reviewed.into();
        fs::write(self.mr_file().expect("the MR's file"), file.to_string()).unwrap();
    }

    fn git_log(&self) -> String {
        fs::read_to_string(self.sandbox.path().join("bin/log")).unwrap()
    }

    fn fetches(&self) -> Vec<String> {
        self.git_log()
            .lines()
            .filter(|line| line.split_whitespace().any(|word| word == "fetch"))
            .map(str::to_string)
            .collect()
    }

    fn git(&self, args: &[&str]) -> String {
        let mut command = Command::new(self.sandbox.path().join("tools/git"));
        for (name, _) in env::vars_os() {
            if name.as_encoded_bytes().starts_with(b"GIT_") {
                command.env_remove(name);
            }
        }
        let output = command.current_dir(&self.repo).args(args).output().unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }

    fn host(&self) -> &str {
        self.server.url.trim_start_matches("http://")
    }

    fn version_requests(&self) -> Vec<String> {
        self.server
            .requests()
            .into_iter()
            .map(|request| request.path)
            .filter(|path| path.contains("/versions"))
            .collect()
    }

    async fn look(&self, review_id: ReviewId) {
        let hide = !self.state().hide_viewed;
        self.core.send(UiMsg::Look(review_id));
        self.core.send(UiMsg::HideViewed(hide));
        wait_for(&self.core, |state| {
            state.hide_viewed == hide && state.refresh == Refresh::Idle
        })
        .await;
    }

    async fn refresh(&self, review_id: ReviewId) {
        self.core.send(UiMsg::Refresh(review_id));
        wait_for(&self.core, |state| {
            matches!(state.refresh, Refresh::Done(_)) && settled(state)
        })
        .await;
    }

    async fn compare(&self, from: u32, to: u32, rebase: Rebase) -> Arc<Review> {
        let state = self.state();
        let review = current_review(&state).unwrap();
        let push = |number: u32| {
            review
                .past
                .pushes
                .list()
                .iter()
                .find(|push| push.number == number)
                .cloned()
                .expect("the push")
        };
        let target = Target::Pushes {
            from: push(from),
            to: push(to),
            rebase,
        };
        let before = review.review_id;
        self.core.send(UiMsg::OpenReview(self.project, target));
        let state = wait_for(&self.core, |state| {
            current_review(state).is_some_and(|review| {
                review.review_id != before && !matches!(review.load, Load::Loading { .. })
            })
        })
        .await;
        current_review(&state).unwrap().clone()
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
    .expect("in time")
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

async fn since_found(session: &Session) -> Arc<Review> {
    let state = wait_for(&session.core, |state| {
        current_review(state)
            .is_some_and(|review| review.past.since.rewritten || !review.past.since.new.is_empty())
    })
    .await;
    current_review(&state).unwrap().clone()
}

fn new_commits(review: &Review) -> Vec<String> {
    review
        .past
        .since
        .new
        .iter()
        .map(ToString::to_string)
        .collect()
}

fn draft_bodies(review: &Review) -> Vec<String> {
    review
        .drafts
        .iter()
        .map(|draft| draft.body.to_string())
        .collect()
}

async fn submitted_at_one(origin: &MrOrigin) -> Session {
    let session = Session::start(origin).await;
    let review_id = session.open_mr(482).await;
    session.keep(review_id, "Why?").await;
    session.keep(review_id, "Later").await;
    session.view(review_id, "src/log.rs").await;
    session.submit(review_id, &["Why?"], Verdict::Comment).await;
    session
        .until(|| {
            session.saved()["reviewed"] == origin.head.as_str()
                && session.saved_drafts() == ["Later"]
        })
        .await;
    session
}

// AC 11: after a restart and a push, the commits since the review are found
// GIVEN !482 submitted at version 1
// WHEN rever restarts, the author pushes, and the MR opens
// THEN since.new is next_head and rewritten is false
// AND the file holds "reviewed" with head, and the draft and viewed mark it had
#[tokio::test]
async fn the_pushed_commit_is_new_since_the_review() {
    let (_dir, origin) = fixture();
    let mut s = submitted_at_one(&origin).await;
    s.restart(|_| {}).await;
    origin.push();

    s.open_mr(482).await;
    let review = since_found(&s).await;

    assert_eq!(new_commits(&review), [origin.next_head.as_str()]);
    assert!(!review.past.since.rewritten);
    assert_eq!(review.past.reviewed.as_deref(), Some(origin.head.as_str()));
    assert_eq!(draft_bodies(&review), ["Later"]);
    assert!(review.viewed.contains_key("src/log.rs"));
    assert_eq!(s.saved()["reviewed"], origin.head.as_str());
    assert_eq!(s.saved_drafts(), ["Later"]);
    assert!(s.saved()["viewed"]["src/log.rs"].is_string());
}

// AC 12: a rewritten history is told apart
// GIVEN !482 submitted at version 1
// WHEN the author pushes three times, to version 4, and the MR opens
// THEN rewritten is true and new is fourth_head
#[tokio::test]
async fn a_rewritten_history_is_noticed() {
    let (_dir, origin) = fixture();
    let mut s = submitted_at_one(&origin).await;
    s.restart(|_| {}).await;
    origin.push();
    origin.push();
    origin.push();

    s.open_mr(482).await;
    let review = since_found(&s).await;

    assert!(review.past.since.rewritten);
    assert_eq!(new_commits(&review), [origin.fourth_head.as_str()]);
}

// AC 13: a reviewed head that is gone makes every commit new
// GIVEN a file whose "reviewed" is "f" forty times
// WHEN the MR opens
// THEN rewritten is true and new has every listed commit
// AND there is no notice
#[tokio::test]
async fn a_missing_reviewed_head_counts_as_rewritten() {
    let (_dir, origin) = fixture();
    let mut s = Session::start(&origin).await;
    let review_id = s.open_mr(482).await;
    s.keep(review_id, "Why?").await;
    s.restart(|s| s.set_reviewed(&"f".repeat(40))).await;

    s.open_mr(482).await;
    let review = since_found(&s).await;

    let listed: BTreeSet<String> = review
        .commits
        .iter()
        .map(|commit| commit.sha.to_string())
        .collect();
    assert_eq!(listed.len(), 2);
    assert!(review.past.since.rewritten);
    assert_eq!(new_commits(&review), Vec::from_iter(listed));
    assert!(s.state().notices.is_empty(), "{:?}", s.state().notices);
}

// AC 14: a reviewed head that is not a commit id never reaches git
// GIVEN a file whose "reviewed" is "--output=x"
// WHEN the MR opens
// THEN since is the default and git never gets "--output=x"
// AND the log has "git: not a commit id"
#[tokio::test]
async fn a_reviewed_head_that_is_no_sha_stays_from_git() {
    let buffer = Buffer::default();
    let writer = buffer.clone();
    tracing_subscriber::fmt()
        .with_max_level(Level::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .init();
    let (_dir, origin) = fixture();
    let mut s = Session::start(&origin).await;
    let review_id = s.open_mr(482).await;
    s.keep(review_id, "Why?").await;
    s.restart(|s| s.set_reviewed("--output=x")).await;

    s.open_mr(482).await;
    s.until(|| String::from_utf8_lossy(&buffer.0.lock().unwrap()).contains("git: not a commit id"))
        .await;

    let state = s.state();
    let review = current_review(&state).unwrap();
    assert_eq!(review.load, Load::Ready);
    assert_eq!(review.past.since, Default::default());
    assert!(!s.git_log().contains("--output=x"));
}

// AC 15: a file from before the field still loads and keeps what it has
// GIVEN a file without "reviewed", with a draft and a viewed mark
// WHEN the MR opens
// THEN both load and reviewed is None
// WHEN a submit ends well
// THEN the viewed mark is still in the file
#[tokio::test]
async fn a_file_without_the_field_keeps_its_marks() {
    let (_dir, origin) = fixture();
    let mut s = Session::start(&origin).await;
    let review_id = s.open_mr(482).await;
    s.keep(review_id, "Why?").await;
    s.view(review_id, "src/log.rs").await;
    s.restart(|s| assert!(s.saved().get("reviewed").is_none()))
        .await;

    let review_id = s.open_mr(482).await;

    let state = s.state();
    let review = current_review(&state).unwrap();
    assert_eq!(draft_bodies(review), ["Why?"]);
    assert!(review.viewed.contains_key("src/log.rs"));
    assert_eq!(review.past.reviewed, None);

    s.submit(review_id, &["Why?"], Verdict::Comment).await;

    s.until(|| s.saved()["reviewed"] == origin.head.as_str() && s.saved_drafts().is_empty())
        .await;
    assert!(s.saved()["viewed"]["src/log.rs"].is_string());
}

// AC 16: a head that can't be saved is said
// GIVEN a reviews folder that turns read-only as GitLab takes the verdict
// WHEN a submit of a verdict only ends well
// THEN a notice starts with "Couldn't save the last reviewed version: "
#[tokio::test]
async fn a_head_that_cannot_be_saved_is_said() {
    let (_dir, origin) = fixture();
    let sandbox = TempDir::new().unwrap();
    let reviews = sandbox.path().join("state/reviews");
    let locked = reviews.clone();
    let answer = origin.answer(TOKEN);
    let server = FakeGitLab::start(move |request: &Request| -> Answer {
        if request.method == "POST" && request.path.ends_with("/approve") {
            fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
        }
        answer(request)
    });
    let s = Session::start_in(sandbox, &origin, server, false).await;
    let review_id = s.open_mr(482).await;

    s.submit(review_id, &[], Verdict::Approve).await;

    wait_for(&s.core, |state| {
        state
            .notices
            .iter()
            .any(|notice| notice.text.starts_with(NOT_SAVED))
    })
    .await;
    fs::set_permissions(&reviews, fs::Permissions::from_mode(0o755)).unwrap();
}

fn changed(review: &Review) -> Vec<(FileStatus, &str, &str)> {
    review
        .files
        .iter()
        .map(|file| (file.status, &*file.old_path, &*file.new_path))
        .collect()
}

fn modified(path: &str) -> (FileStatus, &str, &str) {
    (FileStatus::Modified, path, path)
}

fn conflicted(review: &Review) -> bool {
    match &review.target {
        Target::Pushes { rebase, .. } => *rebase == Rebase::Conflicts,
        target => panic!("not a comparison: {target:?}"),
    }
}

fn pushed(origin: &MrOrigin, times: usize) {
    for _ in 0..times {
        origin.push();
    }
}

fn listed(state: &State) -> Vec<Push> {
    let review = current_review(state).unwrap();
    assert!(
        matches!(review.past.pushes, Pushes::Listed(_)),
        "{:?}",
        review.past.pushes
    );
    review.past.pushes.list().to_vec()
}

fn reply(status: u16, next_page: &str, body: String) -> Answer {
    Answer {
        status,
        headers: vec![
            ("Content-Type".into(), "application/json".into()),
            ("x-next-page".into(), next_page.into()),
        ],
        body: body.into(),
    }
}

fn versions_answered(
    origin: &MrOrigin,
    versions: impl Fn(&str) -> Answer + Send + Sync + 'static,
) -> FakeGitLab {
    let answer = origin.answer(TOKEN);
    FakeGitLab::start(move |request: &Request| {
        if request.path.contains("/merge_requests/482/versions") {
            versions(&request.path)
        } else {
            answer(request)
        }
    })
}

fn version(head: Value, created_at: &str, state: &str) -> Value {
    json!({
        "head_commit_sha": head,
        "base_commit_sha": "b".repeat(40),
        "start_commit_sha": "c".repeat(40),
        "created_at": created_at,
        "state": state,
    })
}

fn script(path: &Path, body: &str) {
    let mut child = Command::new("sh")
        .arg("-c")
        .arg(r#"cat > "$1" && chmod 755 "$1""#)
        .arg("sh")
        .arg(path)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(format!("#!/bin/sh\n{body}\n").as_bytes())
        .unwrap();
    assert!(child.wait().unwrap().success());
}

// AC 32: the pushes come with the MR
// GIVEN !482 at version 3
// WHEN it opens
// THEN past.pushes lists 3, 2, 1 with GitLab's times and the SHAs of the fixture
// AND one request asked for the versions
// AND a look sends none, a refresh one
#[tokio::test]
async fn an_mr_opens_with_its_pushes() {
    let (_dir, origin) = fixture();
    pushed(&origin, 2);
    let s = Session::start(&origin).await;

    let review_id = s.open_mr(482).await;

    let found: Vec<(u32, String, String, String, String)> = listed(&s.state())
        .iter()
        .map(|push| {
            (
                push.number,
                push.at.to_string(),
                push.diff_refs.base_sha.to_string(),
                push.diff_refs.start_sha.to_string(),
                push.diff_refs.head_sha.to_string(),
            )
        })
        .collect();
    let row = |number, at: &str, base: &String, head: &String| {
        (
            number,
            at.to_string(),
            base.clone(),
            origin.start.clone(),
            head.clone(),
        )
    };
    assert_eq!(
        found,
        [
            row(3, "2026-01-13 08:00", &origin.start, &origin.third_head),
            row(2, "2026-01-07 14:05", &origin.base, &origin.next_head),
            row(1, "2026-01-04 09:30", &origin.base, &origin.head),
        ]
    );
    let asked = s.version_requests();
    assert_eq!(
        asked,
        ["/api/v4/projects/acme%2Fapi/merge_requests/482/versions?per_page=100&page=1"]
    );

    s.look(review_id).await;
    assert_eq!(s.version_requests().len(), 1);

    s.refresh(review_id).await;
    assert_eq!(s.version_requests().len(), 2);
}

// AC 33: a list that can't be read doesn't stop the MR
// GIVEN the versions are answered 503, 403 insufficient_granular_scope, 404 or {}
// WHEN !482 opens
// THEN its files and threads are there, past.pushes is Failed with the reason
// AND there is no notice
#[tokio::test]
async fn a_failed_list_of_pushes_keeps_the_mr() {
    let scope = r#"{"error":"insufficient_granular_scope"}"#;
    let cases = [
        (503, "", "HOST answered with error 503"),
        (
            403,
            scope,
            "The token lacks a permission: rever needs Merge Request: Read",
        ),
        (
            404,
            "",
            "!482 isn't in acme/api, or your account can't see it",
        ),
        (200, "{}", "HOST doesn't answer like GitLab"),
    ];
    for (status, body, text) in cases {
        let (_dir, origin) = fixture();
        let server = versions_answered(&origin, move |_| reply(status, "", body.into()));
        let s = Session::start_in(TempDir::new().unwrap(), &origin, server, false).await;

        s.open_mr(482).await;

        let state = s.state();
        let review = current_review(&state).unwrap();
        let expected = text.replace("HOST", s.host());
        assert_eq!(review.past.pushes, Pushes::Failed(expected.as_str().into()));
        assert_eq!(
            changed(review),
            [
                (FileStatus::Added, "src/log.rs", "src/log.rs"),
                modified("src/token.rs")
            ]
        );
        assert!(!review.threads.found.as_ref().unwrap().threads.is_empty());
        assert!(state.notices.is_empty(), "{:?}", state.notices);
    }
}

// AC 34: empty versions take no number, bad SHAs are left out after counting
// GIVEN five versions, the middle one empty, and of the four others the first with a head
//       "--upload-pack=touch x" and the third with no head
// WHEN !482 opens
// THEN the numbers 3 and 1 are left
// AND "now" and a time with a control character give no time, and a time with a bidi mark gives "2026-01-07 14:05"
#[tokio::test]
async fn bad_versions_are_left_out() {
    for no_time in ["now", "2026-01-0\u{1b}T10:00"] {
        let good = || json!("a".repeat(40));
        let list = json!([
            version(
                json!("--upload-pack=touch x"),
                "2026-01-09T10:00:00.000Z",
                "collected"
            ),
            version(good(), no_time, "collected"),
            version(good(), "2026-01-08T10:00:00.000Z", "empty"),
            version(Value::Null, "2026-01-07T10:00:00.000Z", "collected"),
            version(good(), "2026-01-07T14:05\u{202e}", "collected"),
        ])
        .to_string();
        let (_dir, origin) = fixture();
        let server = versions_answered(&origin, move |_| reply(200, "", list.clone()));
        let s = Session::start_in(TempDir::new().unwrap(), &origin, server, false).await;

        s.open_mr(482).await;

        let found: Vec<(u32, String)> = listed(&s.state())
            .iter()
            .map(|push| (push.number, push.at.to_string()))
            .collect();
        assert_eq!(
            found,
            [(3, String::new()), (1, "2026-01-07 14:05".to_string())]
        );
    }
}

// AC 35: every page of versions is counted
// GIVEN 130 versions on two pages
// WHEN !482 opens
// THEN the numbers go from 130 to 1
#[tokio::test]
async fn the_pushes_of_two_pages_are_numbered() {
    let entry = version(
        json!("a".repeat(40)),
        "2026-01-07T14:05:00.000Z",
        "collected",
    );
    let first = Value::from(vec![entry.clone(); 100]).to_string();
    let second = Value::from(vec![entry; 30]).to_string();
    let (_dir, origin) = fixture();
    let server = versions_answered(&origin, move |path| {
        if path.ends_with("&page=1") {
            reply(200, "2", first.clone())
        } else {
            reply(200, "", second.clone())
        }
    });
    let s = Session::start_in(TempDir::new().unwrap(), &origin, server, false).await;

    s.open_mr(482).await;

    let numbers: Vec<u32> = listed(&s.state()).iter().map(|push| push.number).collect();
    assert_eq!(numbers, (1..=130).rev().collect::<Vec<_>>());
}

// AC 36: the pushes are fetched once, without a ref
// GIVEN the first open of !482 ever, at version 3
// WHEN 1 and 2 are compared
// THEN there is one fetch more, with both SHAs and no ":refs/"
// AND refs/rever holds only the MR's head, and the files are src/log.rs and src/token.rs
// WHEN they are compared again with the server stopped
// THEN the same files and no fetch
#[tokio::test]
async fn old_pushes_are_fetched_once() {
    let (_dir, origin) = fixture();
    pushed(&origin, 2);
    let s = Session::start(&origin).await;
    s.open_mr(482).await;
    let before = s.fetches().len();

    let review = s.compare(1, 2, Rebase::Hidden).await;

    let expected = [modified("src/log.rs"), modified("src/token.rs")];
    assert_eq!(review.load, Load::Ready);
    assert_eq!(changed(&review), expected);
    let fetches = s.fetches();
    assert_eq!(fetches.len(), before + 1, "{fetches:?}");
    let fetch = fetches.last().unwrap();
    assert!(fetch.contains(&origin.head), "{fetch}");
    assert!(fetch.contains(&origin.next_head), "{fetch}");
    assert!(!fetch.contains(":refs/"), "{fetch}");
    assert_eq!(
        s.git(&["for-each-ref", "--format=%(refname)", "refs/rever"]),
        "refs/rever/mr/482/head\n"
    );

    s.server.stop();
    let review = s.compare(1, 2, Rebase::Hidden).await;

    assert_eq!(review.load, Load::Ready);
    assert_eq!(changed(&review), expected);
    assert_eq!(s.fetches().len(), before + 1);
}

// AC 37: what only came from a newer base is hidden
// GIVEN !482 at version 4 and !490 at version 2
// WHEN 1 to 2, 1 to 3, 2 to 3 and 3 to 4 of !482 and 1 to 2 of !490 are compared with Hidden
// THEN the files are those of the fixture's table
// AND only 3 to 4 conflicts
#[tokio::test]
async fn a_newer_base_is_hidden() {
    let (_dir, origin) = fixture();
    pushed(&origin, 3);
    let s = Session::start(&origin).await;
    s.open_mr(482).await;
    let both = vec![modified("src/log.rs"), modified("src/token.rs")];
    let cases = [
        (1, 2, both.clone(), false),
        (1, 3, both, false),
        (2, 3, vec![modified("src/log.rs")], false),
        (3, 4, vec![modified("src/token.rs")], true),
    ];

    for (from, to, files, conflicts) in cases {
        let review = s.compare(from, to, Rebase::Hidden).await;

        assert_eq!(review.load, Load::Ready, "{from} to {to}");
        assert_eq!(changed(&review), files, "{from} to {to}");
        assert_eq!(conflicted(&review), conflicts, "{from} to {to}");
        if (from, to) == (2, 3) {
            let patch = &review.files[0].patch;
            for line in [
                "-pub fn refreshed() { log(); }",
                "+pub fn refreshed() { log_all(); }",
            ] {
                assert!(patch.lines().any(|found| found == line), "{patch}");
            }
        }
    }

    s.open_mr(490).await;
    let review = s.compare(1, 2, Rebase::Hidden).await;

    assert_eq!(review.load, Load::Ready);
    assert_eq!(
        changed(&review),
        [(FileStatus::Renamed, "src/http.rs", "src/net.rs")]
    );
    assert!(!conflicted(&review));
}

// AC 37: a file viewed in the full diff is viewed between pushes
// GIVEN !482 at version 3 with src/log.rs marked viewed
// WHEN 2 and 3 are compared
// THEN src/log.rs has the blob of the newer head and is viewed
#[tokio::test]
async fn a_viewed_file_stays_viewed_between_pushes() {
    let (_dir, origin) = fixture();
    pushed(&origin, 2);
    let s = Session::start(&origin).await;
    let review_id = s.open_mr(482).await;
    s.view(review_id, "src/log.rs").await;
    let state = s.state();
    let full = current_review(&state).unwrap();
    let blob = full
        .files
        .iter()
        .find(|file| &*file.new_path == "src/log.rs")
        .unwrap()
        .blob
        .clone();

    let review = s.compare(2, 3, Rebase::Hidden).await;

    assert_eq!(review.files[0].blob, blob);
    assert!(is_viewed(&review, &review.files[0]));
}

// AC 38: a replay only where it can change something
// GIVEN !482 at version 3
// WHEN 1 and 3 are compared with Shown, and 1 and 2 with Hidden
// THEN later.txt shows in the first
// AND git never ran merge-tree
#[tokio::test]
async fn no_replay_when_asked_or_on_one_base() {
    let (_dir, origin) = fixture();
    pushed(&origin, 2);
    let s = Session::start(&origin).await;
    s.open_mr(482).await;

    let review = s.compare(1, 3, Rebase::Shown).await;

    assert_eq!(review.load, Load::Ready);
    let paths: Vec<&str> = review.files.iter().map(|file| &*file.new_path).collect();
    assert!(paths.contains(&"later.txt"), "{paths:?}");

    let review = s.compare(1, 2, Rebase::Hidden).await;

    assert_eq!(review.load, Load::Ready);
    assert!(!s.git_log().contains("merge-tree"));
}

// AC 39: the replay runs no merge driver
// GIVEN merge.evil.driver with "* merge=evil" in the checkout's .gitattributes, or in the file
//       that core.attributesFile names, or with merge.default=evil,
//       or merge.text.driver alone
// WHEN 1 and 2 of !490 are compared
// THEN the driver never ran and there is no conflict
#[tokio::test]
async fn the_replay_runs_no_merge_driver() {
    for case in ["attributes", "attributes file", "default", "text"] {
        let (_dir, origin) = fixture();
        origin.push();
        let s = Session::start(&origin).await;
        s.open_mr(490).await;
        let ran = s.sandbox.path().join("ran");
        let driver = format!("touch '{}'; false", ran.display());
        s.git(&["config", "merge.evil.driver", &driver]);
        match case {
            "attributes" => {
                fs::write(origin.repo.join(".gitattributes"), "* merge=evil\n").unwrap();
            }
            "attributes file" => {
                let attributes = s.sandbox.path().join("attributes");
                fs::write(&attributes, "* merge=evil\n").unwrap();
                let attributes = attributes.display().to_string();
                s.git(&["config", "core.attributesFile", &attributes]);
            }
            "default" => {
                s.git(&["config", "merge.default", "evil"]);
            }
            _ => {
                s.git(&["config", "merge.text.driver", &driver]);
            }
        }

        let review = s.compare(1, 2, Rebase::Hidden).await;

        assert_eq!(review.load, Load::Ready, "{case}");
        assert!(!ran.exists(), "{case}");
        assert!(!conflicted(&review), "{case}");
    }
}

// AC 40: commits that GitLab no longer has are said
// GIVEN origin over ssh, the first versions forgotten, and the first open at version 3
// WHEN 1 and 3 are compared
// THEN the load fails with "HOST no longer has the commits of !482"
#[tokio::test]
async fn forgotten_pushes_are_said() {
    let (_dir, origin) = fixture();
    pushed(&origin, 2);
    origin.forget_first_versions();
    let server = FakeGitLab::start(origin.answer(TOKEN));
    let s = Session::start_in(TempDir::new().unwrap(), &origin, server, true).await;
    s.open_mr(482).await;

    let review = s.compare(1, 3, Rebase::Hidden).await;

    let text = format!("{} no longer has the commits of !482", s.host());
    assert_eq!(review.load, Load::Failed(text.as_str().into()));
}

// AC 41: a comparison leaves the checkout alone
// GIVEN the checkout has staged, unstaged and untracked changes
// WHEN 1 and 3 are compared
// THEN git status and HEAD are as before
#[tokio::test]
async fn a_comparison_leaves_the_checkout_alone() {
    let (_dir, origin) = fixture();
    pushed(&origin, 2);
    let s = Session::start(&origin).await;
    s.open_mr(482).await;
    fs::write(origin.repo.join("staged.rs"), "staged\n").unwrap();
    s.git(&["add", "staged.rs"]);
    fs::write(origin.repo.join("staged.rs"), "changed again\n").unwrap();
    fs::write(origin.repo.join("untracked.rs"), "untracked\n").unwrap();
    let status = s.git(&["status", "--porcelain=v2"]);
    let head = s.git(&["rev-parse", "HEAD"]);

    let review = s.compare(1, 3, Rebase::Hidden).await;

    assert_eq!(review.load, Load::Ready);
    assert_eq!(s.git(&["status", "--porcelain=v2"]), status);
    assert_eq!(s.git(&["rev-parse", "HEAD"]), head);
}

// AC 42: the fetch of the pushes runs like the MR's
// GIVEN hooks in the checkout and a credential helper in its config
// WHEN 1 and 2 are compared and fetched
// THEN no hook and no helper ran
// AND the token and its Basic form are in none of git's arguments and config
#[tokio::test]
async fn the_fetch_of_pushes_keeps_hooks_off_and_the_token_hidden() {
    let (_dir, origin) = fixture();
    pushed(&origin, 2);
    let s = Session::start(&origin).await;
    s.open_mr(482).await;
    let marker = s.sandbox.path().join("hook-ran");
    script(
        &origin.repo.join(".git/hooks/reference-transaction"),
        &format!("touch '{}'", marker.display()),
    );
    let config_marker = s.sandbox.path().join("config-hook-ran");
    let command = format!("touch '{}'", config_marker.display());
    let helper = s.sandbox.path().join("helper.txt");
    let helper_command = format!("!f() {{ cat >> {}; }}; f", helper.display());
    let server_key = format!("credential.{}.helper", s.server.url);
    for (key, value) in [
        ("hook.x.command", command.as_str()),
        ("hook.x.event", "reference-transaction"),
        ("hook.reference-transaction.enabled", "true"),
        ("credential.helper", helper_command.as_str()),
        (server_key.as_str(), helper_command.as_str()),
    ] {
        s.git(&["config", key, value]);
    }
    let before = s.fetches().len();

    let review = s.compare(1, 2, Rebase::Hidden).await;

    assert_eq!(review.load, Load::Ready);
    assert_eq!(s.fetches().len(), before + 1);
    assert!(!marker.exists());
    assert!(!config_marker.exists());
    assert!(!helper.exists());
    let config = fs::read_to_string(origin.repo.join(".git/config")).unwrap();
    for text in [s.git_log(), config] {
        assert!(!text.contains(TOKEN));
        assert!(!text.contains(BASIC));
    }
}
