#![cfg(unix)]

use std::{
    fs,
    path::Path,
    process::Command,
    sync::{Arc, Mutex},
    time::Duration,
};

use rever_core::{
    Anchor, Core, CoreConfig, LineRef, LineSide, Load, ProjectId, Refresh, Review, ReviewId,
    Source, Spot, State, Stored, Target, UiMsg,
};
use rever_testkit::{Answer, FakeGitLab, MrOrigin, build_mr_origin, own_git};
use serde_json::json;
use tempfile::TempDir;
use tokio::time::timeout;

const WAIT_SECS: u64 = 30;
const TOKEN: &str = "glpat-e16-secret";
const MR: &str = "/api/v4/projects/acme%2Fapi/merge_requests/482";

struct Session {
    server: FakeGitLab,
    sandbox: TempDir,
    core: Core,
    project: ProjectId,
}

impl Session {
    async fn start(origin: &MrOrigin, server: FakeGitLab) -> Session {
        let sandbox = TempDir::new().unwrap();
        own_git(&sandbox.path().join("bin"));
        own_git(&sandbox.path().join("tools"));
        origin.set_origin(&format!("{}/acme/api.git", server.url));
        account(sandbox.path(), &server.url);
        let core = Core::start(config(sandbox.path())).unwrap();
        let state = open(&core, &origin.repo).await;
        Session {
            server,
            sandbox,
            core,
            project: state.active_project_id.unwrap(),
        }
    }

    fn host(&self) -> &str {
        self.server.url.trim_start_matches("http://")
    }

    async fn open_mr(&self) -> ReviewId {
        self.core
            .send(UiMsg::OpenMr(self.project, "!482".to_string()));
        let state = wait_for(&self.core, |state| {
            current_review(state).is_some_and(|review| {
                matches!(review.target, Target::Mr { number: 482, .. })
                    && review.load == Load::Ready
                    && review.stored == Stored::Loaded
                    && review.threads.load == Load::Ready
                    && review.threads.found.is_some()
            })
        })
        .await;
        current_review(&state).unwrap().review_id
    }

    async fn look(&self, review_id: ReviewId) -> Arc<State> {
        let hide = !self.core.state().borrow().hide_viewed;
        self.core.send(UiMsg::Look(review_id));
        self.core.send(UiMsg::HideViewed(hide));
        wait_for(&self.core, |state| {
            state.hide_viewed == hide && state.refresh == Refresh::Idle
        })
        .await
    }

    fn mark(&self) -> usize {
        self.server.requests().len()
    }

    fn api(&self, since: usize) -> Vec<String> {
        self.server.requests()[since..]
            .iter()
            .filter(|request| request.path.starts_with("/api/"))
            .map(|request| format!("{} {}", request.method, request.path))
            .collect()
    }

    fn fetches(&self) -> usize {
        fs::read_to_string(self.sandbox.path().join("bin/log"))
            .unwrap()
            .lines()
            .filter(|line| line.split_whitespace().any(|word| word == "fetch"))
            .count()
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

fn spot(state: &State, digit: char) -> &Spot {
    let thread_id = digit.to_string().repeat(40);
    let found = current_review(state).unwrap().threads.found.as_ref();
    &found
        .unwrap()
        .threads
        .iter()
        .find(|thread| *thread.thread_id == *thread_id)
        .expect("the thread")
        .spot
}

fn assert_refresh_requests(seen: &[String]) {
    let discussions = format!("GET {MR}/discussions?per_page=100");
    assert_eq!(seen.len(), 4, "{seen:?}");
    assert_eq!(seen[0], format!("GET {MR}"));
    let mut together = seen[1..3].to_vec();
    together.sort();
    assert_eq!(
        together,
        [
            format!("{discussions}&page=1"),
            "GET /api/v4/user".to_string()
        ]
    );
    assert_eq!(seen[3], format!("{discussions}&page=2"));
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

// AC 36
// GIVEN !482 open
// WHEN Look is sent
// THEN the server saw the MR, the user and both discussion pages, and git fetched nothing
// WHEN the author pushes and Look is sent
// THEN it saw one GET and no fetch, and newer names the history
// WHEN Refresh is sent
// THEN there is one fetch, refs/rever/mr/482/head is next_head, the newest commit is "Count the retries"
// AND thread 3 is on new 3 of src/token.rs, and threads 4 and 7 are outdated
// Superseded 2026-12-27 (E18, step 2): the refresh also asks for the versions, at no fixed place
#[tokio::test]
async fn a_push_is_noticed_and_loaded() {
    let (_dir, origin) = fixture();
    let s = Session::start(&origin, FakeGitLab::start(origin.answer(TOKEN))).await;
    let review_id = s.open_mr().await;
    let fetches = s.fetches();

    let since = s.mark();
    s.look(review_id).await;

    assert_refresh_requests(&s.api(since));
    assert_eq!(s.fetches(), fetches);

    origin.push();
    let since = s.mark();
    let state = s.look(review_id).await;

    assert_eq!(s.api(since), [format!("GET {MR}")]);
    assert_eq!(s.fetches(), fetches);
    let review = current_review(&state).unwrap();
    assert_eq!(state.newer, Some(review.history.clone()));
    assert_eq!(&*review.diff_refs.as_ref().unwrap().head_sha, origin.head);

    let since = s.mark();
    s.core.send(UiMsg::Refresh(review_id));
    let state = wait_for(&s.core, |state| {
        !matches!(state.refresh, Refresh::Looking(_) | Refresh::Running(_))
            && current_review(state).is_some_and(|review| {
                review
                    .diff_refs
                    .as_ref()
                    .is_some_and(|refs| *refs.head_sha == *origin.next_head)
                    && review.load == Load::Ready
                    && review.threads.load == Load::Ready
                    && review.threads.found.is_some()
            })
    })
    .await;

    let mut seen = s.api(since);
    let versions = format!("GET {MR}/versions?per_page=100&page=1");
    let at = seen
        .iter()
        .position(|request| *request == versions)
        .expect("the versions");
    seen.remove(at);
    assert_refresh_requests(&seen);
    assert_eq!(s.fetches(), fetches + 1);
    let output = Command::new(s.sandbox.path().join("tools/git"))
        .current_dir(&origin.repo)
        .args(["rev-parse", "refs/rever/mr/482/head"])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        origin.next_head
    );
    let review = current_review(&state).unwrap();
    assert_eq!(&*review.commits[0].subject, "Count the retries");
    let line = LineRef {
        side: LineSide::New,
        line: 3,
    };
    let third = Anchor::Line {
        path: "src/token.rs".into(),
        start: line,
        end: line,
    };
    assert_eq!(spot(&state, '3'), &Spot::Diff(third));
    for digit in ['4', '7'] {
        assert!(matches!(spot(&state, digit), Spot::Outdated(_)), "{digit}");
    }
}

// AC 37
// GIVEN !482 open
// WHEN the MR is answered 404; 503; 429 with Retry-After 30; with no diff_refs; with a head_sha
//      "--upload-pack=touch x"; or the server is stopped
// THEN Refresh shows the reason as a notice and the files stay
// AND Look shows no notice and sets no newer
#[tokio::test]
async fn a_refusal_is_said_on_refresh_only() {
    let (_dir, origin) = fixture();
    let answer = origin.answer(TOKEN);
    let canned: Arc<Mutex<Option<(u16, String)>>> = Arc::default();
    let seen = Arc::clone(&canned);
    let server = FakeGitLab::start(move |request| match seen.lock().unwrap().clone() {
        Some((status, body)) if request.path == MR => reply(status, &body),
        _ => answer(request),
    });
    let s = Session::start(&origin, server).await;
    let review_id = s.open_mr().await;
    let state = s.core.state().borrow().clone();
    let files = current_review(&state).unwrap().files.clone();
    let diff_refs = current_review(&state).unwrap().diff_refs.clone();
    let fetches = s.fetches();
    let host = s.host().to_string();

    let no_diff = json!({"iid": 482, "state": "opened", "diff_refs": null}).to_string();
    let hostile = json!({"iid": 482, "state": "opened", "diff_refs": {
        "base_sha": origin.base,
        "start_sha": origin.start,
        "head_sha": "--upload-pack=touch x",
    }})
    .to_string();
    let cases = [
        (
            404,
            String::new(),
            "!482 isn't in acme/api, or your account can't see it",
        ),
        (503, String::new(), "HOST answered with error 503"),
        (429, String::new(), "HOST rate limit: try again in 30 s"),
        (
            200,
            no_diff,
            "HOST has no diff for !482 yet: try again in a moment",
        ),
        (200, hostile, "HOST doesn't answer like GitLab"),
    ];
    for (status, body, text) in cases {
        *canned.lock().unwrap() = Some((status, body));
        let expected = text.replace("HOST", &host);
        let since = s.mark();

        s.core.send(UiMsg::Refresh(review_id));
        let state = wait_for(&s.core, |state| {
            state.refresh == Refresh::Idle
                && state
                    .notices
                    .last()
                    .is_some_and(|notice| *notice.text == *expected)
        })
        .await;

        let review = current_review(&state).unwrap();
        assert_eq!(review.load, Load::Ready, "{expected}");
        assert_eq!(review.files, files, "{expected}");
        assert_eq!(review.diff_refs, diff_refs, "{expected}");

        let notices = state.notices.clone();
        let state = s.look(review_id).await;

        assert_eq!(state.notices, notices, "{expected}");
        assert_eq!(state.newer, None, "{expected}");
        let review = current_review(&state).unwrap();
        assert_eq!(review.load, Load::Ready, "{expected}");
        assert_eq!(review.files, files, "{expected}");
        let mr = format!("GET {MR}");
        assert_eq!(s.api(since), [mr.clone(), mr], "{expected}");
        assert_eq!(s.fetches(), fetches, "{expected}");
    }

    s.server.stop();
    let unreached = format!("Couldn't reach {host}: ");

    s.core.send(UiMsg::Refresh(review_id));
    let state = wait_for(&s.core, |state| {
        state.refresh == Refresh::Idle
            && state
                .notices
                .last()
                .is_some_and(|notice| notice.text.starts_with(&unreached))
    })
    .await;

    assert_eq!(current_review(&state).unwrap().files, files);
    let notices = state.notices.clone();
    let state = s.look(review_id).await;
    assert_eq!(state.notices, notices);
    assert_eq!(state.newer, None);
    assert_eq!(current_review(&state).unwrap().files, files);
}
