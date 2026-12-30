#![cfg(unix)]

use std::{
    fs, io,
    net::TcpStream,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU16, AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use rever_core::{
    Anchor, Core, CoreConfig, DiffRefs, Draft, DraftInput, ForgeWrite, LineRef, LineSide, Load,
    PostState, ProjectId, Review, ReviewId, Source, Spot, State, Stored, Target, Thread, UiMsg,
};
use rever_testkit::{Answer, FakeGitLab, MrOrigin, Request, build_mr_origin, own_git};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::time::timeout;
use tracing::Level;

// past the 20 s a request may take
const WAIT_SECS: u64 = 30;
const HOLD_SECS: u64 = 2;
const QUIT_HOLD_SECS: u64 = 1;
const TOKEN: &str = "glpat-e15-secret";
const DISCUSSIONS: &str = "/api/v4/projects/acme%2Fapi/merge_requests/482/discussions";
const RENAMED: &str = "/api/v4/projects/acme%2Fapi/merge_requests/490/discussions";
const ARRIVED: &str = ". The comment may have arrived: check !482 before you post it again";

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

    async fn failure(&self, review_id: ReviewId, anchor: Anchor, body: &str) -> String {
        self.post(review_id, anchor, body);
        let state = wait_for(&self.core, |state| has_failed(state, body)).await;
        state.notices.last().expect("a notice").text.to_string()
    }

    // the discussion requests after the first `since` ones
    fn calls(&self, since: usize) -> Vec<String> {
        self.server.requests()[since..]
            .iter()
            .filter(|request| request.path.contains("/discussions"))
            .map(|request| format!("{} {}", request.method, request.path))
            .collect()
    }

    fn mark(&self) -> usize {
        self.server.requests().len()
    }

    fn sent(&self) -> Vec<Request> {
        self.server
            .requests()
            .into_iter()
            .filter(|request| request.method != "GET")
            .collect()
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
    token(sandbox, url);
}

fn token(sandbox: &Path, url: &str) {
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

fn thread<'a>(state: &'a State, thread_id: &str) -> Option<&'a Arc<Thread>> {
    let found = current_review(state)?.threads.found.as_ref()?;
    found
        .threads
        .iter()
        .find(|thread| &*thread.thread_id == thread_id)
}

fn has_general(state: &State, body: &str) -> bool {
    current_review(state)
        .and_then(|review| review.threads.found.as_ref())
        .is_some_and(|found| {
            found
                .threads
                .iter()
                .any(|thread| thread.spot == Spot::General && &*thread.notes[0].body == body)
        })
}

fn has_failed(state: &State, text: &str) -> bool {
    state.posts.values().any(|post| {
        post.state == PostState::Failed
            && matches!(&post.write, ForgeWrite::Comment { draft, .. } if &*draft.body == text)
    })
}

fn draft_bodies(state: &State) -> Vec<String> {
    current_review(state)
        .unwrap()
        .drafts
        .iter()
        .map(|draft| draft.body.to_string())
        .collect()
}

fn t3() -> String {
    "3".repeat(40)
}

fn on_t3() -> Anchor {
    Anchor::Reply {
        thread_id: t3().into(),
    }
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

// the fixture's server, handing each write to the test once it has arrived
fn watched(origin: &MrOrigin) -> (FakeGitLab, mpsc::Receiver<Request>) {
    let answer = origin.answer(TOKEN);
    let (arrived, writes) = mpsc::channel();
    let server = FakeGitLab::start(move |request| {
        if request.method != "GET" {
            arrived.send(request.clone()).ok();
        }
        answer(request)
    });
    (server, writes)
}

fn written<T>(writes: &mpsc::Receiver<T>) -> T {
    writes
        .recv_timeout(Duration::from_secs(WAIT_SECS))
        .expect("a write")
}

// a reply to 3…, a comment on the MR, resolve and unresolve
async fn answer_the_mr(s: &Session, review_id: ReviewId) -> Arc<State> {
    s.post(review_id, on_t3(), "Yes");
    wait_for(&s.core, |state| {
        state.posts.is_empty()
            && thread(state, &t3())
                .is_some_and(|thread| thread.notes.iter().any(|note| &*note.body == "Yes"))
    })
    .await;
    s.post(review_id, Anchor::General, "Yes");
    wait_for(&s.core, |state| {
        state.posts.is_empty() && has_general(state, "Yes")
    })
    .await;
    s.core.send(UiMsg::Resolve(review_id, t3().into(), true));
    wait_for(&s.core, |state| {
        state.posts.is_empty()
            && thread(state, &t3()).is_some_and(|thread| thread.resolved == Some(true))
    })
    .await;
    s.core.send(UiMsg::Resolve(review_id, t3().into(), false));
    wait_for(&s.core, |state| {
        state.posts.is_empty()
            && thread(state, &t3()).is_some_and(|thread| thread.resolved == Some(false))
    })
    .await
}

// AC 43
// GIVEN !490, which renames src/client.rs to src/http.rs, with diff.algorithm=histogram and diff.relative=true
// WHEN comments are posted on new 10, new 6, old 2, old 7, new 8 to 10, new 5 to 6 and the file
// THEN the server got old 9 new 10; new 6; old 2; old 7 new 8; a range from 7/8 to 9/10; a range from 6/5 to new 6; position_type file
// AND each has src/client.rs, src/http.rs, the MR's three SHAs and no line_code
// AND new 14, which only git's default diff method leaves unchanged, gets old 14 new 14
// AND the same with whitespace hidden
// AND the same with diff.interHunkContext=20 in that config
#[tokio::test]
async fn each_line_has_its_position() {
    let (_dir, origin) = fixture();
    let git_config = origin.repo.join(".git/config");
    let text = fs::read_to_string(&git_config).unwrap();
    fs::write(
        &git_config,
        format!(
            "{text}[diff]\n\talgorithm = histogram\n\trelative = true\n\tinterHunkContext = 20\n"
        ),
    )
    .unwrap();
    let (server, writes) = watched(&origin);
    let s = Session::start(&origin, server).await;
    let review_id = s.open_mr(490).await;
    let new = |line| LineRef {
        side: LineSide::New,
        line,
    };
    let old = |line| LineRef {
        side: LineSide::Old,
        line,
    };
    let lines = |start, end| Anchor::Line {
        path: "src/http.rs".into(),
        start,
        end,
    };
    let position = |fields: Value| {
        let mut position = json!({
            "position_type": "text",
            "base_sha": origin.base,
            "start_sha": origin.start,
            "head_sha": origin.renamed_head,
            "old_path": "src/client.rs",
            "new_path": "src/http.rs",
        });
        for (name, value) in fields.as_object().unwrap() {
            position[name] = value.clone();
        }
        position
    };
    let cases = [
        (
            lines(new(10), new(10)),
            position(json!({"old_line": 9, "new_line": 10})),
        ),
        (lines(new(6), new(6)), position(json!({"new_line": 6}))),
        (lines(old(2), old(2)), position(json!({"old_line": 2}))),
        (
            lines(old(7), old(7)),
            position(json!({"old_line": 7, "new_line": 8})),
        ),
        (
            lines(new(8), new(10)),
            position(json!({
                "old_line": 9,
                "new_line": 10,
                "line_range": {
                    "start": {"old_line": 7, "new_line": 8},
                    "end": {"old_line": 9, "new_line": 10},
                },
            })),
        ),
        (
            lines(new(5), new(6)),
            position(json!({
                "new_line": 6,
                "line_range": {
                    "start": {"old_line": 6, "new_line": 5},
                    "end": {"type": "new", "new_line": 6},
                },
            })),
        ),
        (
            lines(new(14), new(14)),
            position(json!({"old_line": 14, "new_line": 14})),
        ),
        (
            Anchor::File {
                path: "src/http.rs".into(),
            },
            position(json!({"position_type": "file"})),
        ),
    ];

    for hidden in [false, true] {
        if hidden {
            s.core.send(UiMsg::HideWhitespace(true));
            wait_for(&s.core, |state| {
                state.hide_whitespace
                    && current_review(state).is_some_and(|review| review.load == Load::Ready)
            })
            .await;
        }
        for (anchor, position) in &cases {
            s.post(review_id, anchor.clone(), "Why?");

            let request = written(&writes);

            assert_eq!(request.path, RENAMED);
            let body: Value = serde_json::from_slice(&request.body).unwrap();
            assert_eq!(
                body,
                json!({"body": "Why?", "position": position}),
                "whitespace hidden: {hidden}"
            );
            wait_for(&s.core, |state| state.posts.is_empty()).await;
        }
    }
}

// AC 44
// GIVEN !482 of the fixture
// WHEN "Yes" replies to 3…, "Yes" comments on the MR, 3… is resolved and unresolved
// THEN the server got POST 3…/notes and POST discussions with {"body":"Yes"}, then PUT resolved=true and false
// AND each is followed by the discussions' page 1
// AND the state has the new notes
#[tokio::test]
async fn replies_general_comments_and_resolves() {
    let (_dir, origin) = fixture();
    let s = Session::start(&origin, FakeGitLab::start(origin.answer(TOKEN))).await;
    let review_id = s.open_mr(482).await;
    let since = s.mark();

    let state = answer_the_mr(&s, review_id).await;

    let writes = [
        format!("POST {DISCUSSIONS}/{}/notes", t3()),
        format!("POST {DISCUSSIONS}"),
        format!("PUT {DISCUSSIONS}/{}?resolved=true", t3()),
        format!("PUT {DISCUSSIONS}/{}?resolved=false", t3()),
    ];
    let expected: Vec<String> = writes
        .into_iter()
        .flat_map(|write| {
            [
                write,
                format!("GET {DISCUSSIONS}?per_page=100&page=1"),
                format!("GET {DISCUSSIONS}?per_page=100&page=2"),
            ]
        })
        .collect();
    assert_eq!(s.calls(since), expected);
    for request in s.sent().iter().filter(|request| request.method == "POST") {
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        assert_eq!(body, json!({"body": "Yes"}), "{}", request.path);
    }
    let reply = thread(&state, &t3()).unwrap().notes.last().unwrap();
    assert_eq!((&*reply.body, reply.author_id), ("Yes", 7));
    assert!(has_general(&state, "Yes"));
    assert!(draft_bodies(&state).is_empty());
}

// AC 45
// GIVEN a comment on !482 answered 201, 200 and 204
// THEN the draft goes without a notice
// GIVEN it is answered 401, 403, 404, 429, other 3xx and 4xx, 502, 202, 203, 200 or 201 with a page that isn't JSON, nothing for 20 s or not reached, or there is no token
// THEN the notice is the table's text, with the "may have arrived" end for 502, 202, 203, the two pages and no answer
// AND the server got one POST each, none without a token, and no GET after a refusal
// AND a 404 for a reply says the thread is gone, a 403 for resolve names Merge Request: Update
#[tokio::test]
async fn refusals_are_explained() {
    let (_dir, origin) = fixture();
    let answer = origin.answer(TOKEN);
    let note = json!({"id": "9".repeat(40), "notes": [{"id": 2000}]}).to_string();
    // None: the server never answers
    let canned = Arc::new(Mutex::new(Some((201, note.clone()))));
    let served = Arc::clone(&canned);
    let (release, held) = mpsc::channel::<()>();
    let held = Mutex::new(held);
    let (arrived, writes) = mpsc::channel();
    let server = FakeGitLab::start(move |request| {
        if request.method == "GET" {
            return answer(request);
        }
        arrived.send(()).ok();
        let canned = served.lock().unwrap().clone();
        match canned {
            Some((status, body)) => reply(status, &body),
            None => {
                held.lock().unwrap().recv().ok();
                reply(201, "")
            }
        }
    });
    let s = Session::start(&origin, server).await;
    let review_id = s.open_mr(482).await;
    let host = s.host().to_string();
    let post = format!("POST {DISCUSSIONS}");
    let refused = vec![post.clone()];
    let read = vec![
        post.clone(),
        format!("GET {DISCUSSIONS}?per_page=100&page=1"),
        format!("GET {DISCUSSIONS}?per_page=100&page=2"),
    ];

    for (status, body) in [(201, note.as_str()), (200, note.as_str()), (204, "")] {
        *canned.lock().unwrap() = Some((status, body.to_string()));
        let since = s.mark();

        s.post(review_id, Anchor::General, "done");
        written(&writes);
        let state = wait_for(&s.core, |state| state.posts.is_empty()).await;

        assert!(draft_bodies(&state).is_empty(), "{status}");
        assert!(state.notices.is_empty(), "{status}: {:?}", state.notices);
        assert_eq!(s.calls(since), read, "{status}");
    }

    let long = json!({"message": "m".repeat(250)}).to_string();
    let cut = format!("HOST refused this: {}", "m".repeat(200));
    let hostile = json!({"message": "Note\u{202e} is\u{7} bad"}).to_string();
    let login = "<html>Sign in</html>";
    let cases = [
        (
            401,
            "",
            "HOST rejected the token: it is wrong, expired or revoked",
            false,
        ),
        (
            403,
            r#"{"error":"insufficient_granular_scope"}"#,
            "The token lacks a permission: rever needs Merge Request: Create",
            false,
        ),
        (
            403,
            r#"{"error":"insufficient_scope"}"#,
            "The token lacks the scope api",
            false,
        ),
        (
            403,
            r#"{"message":"403 Forbidden"}"#,
            "HOST doesn't let your account do this",
            false,
        ),
        (
            404,
            "",
            "!482 isn't in acme/api, or your account can't see it",
            false,
        ),
        (429, "", "HOST rate limit: try again in 30 s", false),
        (
            400,
            r#"{"message":"Note is too long"}"#,
            "HOST refused this: Note is too long",
            false,
        ),
        (
            422,
            r#"{"error":"position is invalid"}"#,
            "HOST refused this: position is invalid",
            false,
        ),
        (400, long.as_str(), cut.as_str(), false),
        (
            400,
            hostile.as_str(),
            "HOST refused this: Note is bad",
            false,
        ),
        (400, "", "HOST refused this (400)", false),
        (302, "", "HOST refused this (302)", false),
        (502, "", "HOST answered with error 502", true),
        (202, "", "HOST doesn't answer like GitLab", true),
        (203, "", "HOST doesn't answer like GitLab", true),
        (200, login, "HOST doesn't answer like GitLab", true),
        (201, login, "HOST doesn't answer like GitLab", true),
    ];
    for (number, (status, body, text, unknown)) in cases.into_iter().enumerate() {
        *canned.lock().unwrap() = Some((status, body.to_string()));
        let since = s.mark();
        let end = if unknown { ARRIVED } else { "" };

        let notice = s
            .failure(review_id, Anchor::General, &format!("case {number}"))
            .await;

        assert_eq!(notice, format!("{}{end}", text.replace("HOST", &host)));
        let calls = if unknown { &read } else { &refused };
        assert_eq!(s.calls(since), *calls, "{status} {body}");
    }

    *canned.lock().unwrap() = Some((404, String::new()));
    let since = s.mark();
    let notice = s.failure(review_id, on_t3(), "to a lost thread").await;
    assert_eq!(notice, format!("This thread is no longer on {host}"));
    assert_eq!(
        s.calls(since),
        [format!("POST {DISCUSSIONS}/{}/notes", t3())]
    );

    let scope = r#"{"error":"insufficient_granular_scope"}"#;
    *canned.lock().unwrap() = Some((403, scope.to_string()));
    let since = s.mark();
    s.core.send(UiMsg::Resolve(review_id, t3().into(), true));
    wait_for(&s.core, |state| {
        state.notices.iter().any(|notice| {
            &*notice.text == "The token lacks a permission: rever needs Merge Request: Update"
        })
    })
    .await;
    assert_eq!(
        s.calls(since),
        [format!("PUT {DISCUSSIONS}/{}?resolved=true", t3())]
    );

    fs::remove_file(s.sandbox.path().join("state/tokens.json")).unwrap();
    let since = s.mark();
    let notice = s
        .failure(review_id, Anchor::General, "without a token")
        .await;
    assert_eq!(
        notice,
        format!("No token for {host}: connect again with one")
    );
    assert!(s.calls(since).is_empty());
    token(s.sandbox.path(), &s.server.url);

    *canned.lock().unwrap() = None;
    let since = s.mark();
    let edit = Anchor::Edit {
        thread_id: t3().into(),
        note_id: 1130,
    };
    let notice = s.failure(review_id, edit, "no answer").await;
    assert_eq!(
        notice,
        format!("Couldn't reach {host}: no answer in 20 s{ARRIVED}")
    );
    let mut edited = read.clone();
    edited[0] = format!("PUT {DISCUSSIONS}/{}/notes/1130", t3());
    assert_eq!(s.calls(since), edited);
    drop(release);

    s.server.stop();
    let cause = TcpStream::connect(&host).unwrap_err();
    let since = s.mark();
    let notice = s.failure(review_id, Anchor::General, "not reached").await;
    assert_eq!(notice, format!("Couldn't reach {host}: {cause}"));
    assert_eq!(s.mark(), since);
}

// AC 56a
// GIVEN GET /user answers 403, and a comment on !482 whose POST is held
// WHEN the uncommitted changes are opened, the POST is answered and !482 is opened again
// THEN the review's file had "Why?" while the POST was held and hasn't it now
// AND the reopened review has no draft, the threads have "Why?" and there was one POST
#[tokio::test]
async fn a_left_comment_leaves_the_file() {
    let (_dir, origin) = fixture();
    let answer = origin.answer(TOKEN);
    let (arrived, writes) = mpsc::channel();
    let (release, held) = mpsc::channel::<()>();
    let held = Mutex::new(held);
    let server = FakeGitLab::start(move |request| {
        if request.path == "/api/v4/user" {
            return reply(403, r#"{"error":"insufficient_granular_scope"}"#);
        }
        if request.method != "GET" {
            arrived.send(()).ok();
            held.lock().unwrap().recv().ok();
        }
        answer(request)
    });
    let s = Session::start(&origin, server).await;
    let review_id = s.open_mr(482).await;
    let saved = || -> String {
        fs::read_dir(s.sandbox.path().join("state/reviews"))
            .unwrap()
            .map(|entry| fs::read_to_string(entry.unwrap().path()).unwrap())
            .collect()
    };

    s.post(review_id, Anchor::General, "Why?");
    written(&writes);
    assert!(saved().contains("Why?"), "{}", saved());
    s.core
        .send(UiMsg::OpenReview(s.project, Target::WorkingTree));
    wait_for(&s.core, |state| {
        current_review(state).is_some_and(|review| {
            review.target == Target::WorkingTree
                && review.load == Load::Ready
                && review.stored == Stored::Loaded
        })
    })
    .await;
    release.send(()).unwrap();
    wait_for(&s.core, |state| state.posts.is_empty()).await;
    s.open_mr(482).await;

    let state = s.core.state().borrow().clone();
    assert!(draft_bodies(&state).is_empty());
    assert!(has_general(&state, "Why?"));
    assert!(!saved().contains("Why?"), "{}", saved());
    assert_eq!(s.sent().len(), 1);
}

// AC 46
// GIVEN the server stores the comment and closes the connection
// THEN there is no draft and no notice, the comment is in the threads, and one POST
// GIVEN it closes without storing
// THEN the draft is there, with the "may have arrived" notice, and one POST
#[tokio::test]
async fn a_lost_answer_is_looked_up() {
    for stores in [true, false] {
        let (_dir, origin) = fixture();
        let answer = origin.answer(TOKEN);
        let server = FakeGitLab::start(move |request| {
            if request.method == "GET" {
                return answer(request);
            }
            if stores {
                answer(request);
            }
            reply(0, "")
        });
        let s = Session::start(&origin, server).await;
        let review_id = s.open_mr(482).await;

        s.post(review_id, Anchor::General, "Why?");
        let state = wait_for(&s.core, |state| {
            if stores {
                state.posts.is_empty() && has_general(state, "Why?")
            } else {
                has_failed(state, "Why?")
            }
        })
        .await;

        if stores {
            assert!(draft_bodies(&state).is_empty());
            assert!(state.notices.is_empty(), "{:?}", state.notices);
        } else {
            assert_eq!(draft_bodies(&state), ["Why?"]);
            let notice = &state.notices.last().expect("a notice").text;
            assert!(
                notice.starts_with(&format!("Couldn't reach {}: ", s.host())),
                "{notice}"
            );
            assert!(notice.ends_with(ARRIVED), "{notice}");
        }
        assert_eq!(s.sent().len(), 1, "stores: {stores}");
    }
}

// AC 47
// GIVEN the server stores a comment and holds its answer 1 s
// WHEN rever quits meanwhile, starts and opens !482
// THEN there was one POST and there is no draft
// AND quitting waited for the answer
// GIVEN the server never answers and stores nothing
// WHEN the same happens
// THEN there was one POST and the draft is there
#[tokio::test]
async fn quitting_loses_nothing() {
    for stores in [true, false] {
        let (_dir, origin) = fixture();
        let answer = origin.answer(TOKEN);
        let (arrived, writes) = mpsc::channel();
        let (release, held) = mpsc::channel::<()>();
        let held = Mutex::new(held);
        let server = FakeGitLab::start(move |request| {
            if request.method == "GET" {
                return answer(request);
            }
            if stores {
                let stored = answer(request);
                arrived.send(()).ok();
                let hold = Duration::from_secs(QUIT_HOLD_SECS);
                held.lock().unwrap().recv_timeout(hold).ok();
                stored
            } else {
                arrived.send(()).ok();
                held.lock().unwrap().recv().ok();
                reply(201, "")
            }
        });
        let mut s = Session::start(&origin, server).await;
        let review_id = s.open_mr(482).await;
        s.post(review_id, Anchor::General, "Why?");
        written(&writes);

        let quitting = Instant::now();
        s.core.shutdown();
        let waited = quitting.elapsed();
        s.restart().await;
        s.open_mr(482).await;

        let state = s.core.state().borrow().clone();
        assert_eq!(s.sent().len(), 1, "stores: {stores}");
        assert!(
            waited > Duration::from_secs(QUIT_HOLD_SECS) / 2,
            "stores: {stores}"
        );
        if stores {
            assert!(draft_bodies(&state).is_empty());
            assert!(has_general(&state, "Why?"));
        } else {
            assert_eq!(draft_bodies(&state), ["Why?"]);
        }
        assert!(state.posts.is_empty());
        drop(release);
    }
}

// AC 48
// GIVEN the answer to the first POST is held
// WHEN two comments are posted at once
// THEN the second POST comes after the first one's read
// AND both are in the threads
#[tokio::test]
async fn posts_take_turns() {
    let (_dir, origin) = fixture();
    let answer = origin.answer(TOKEN);
    let posts = AtomicUsize::new(0);
    let (arrived, second) = mpsc::channel::<()>();
    let second = Mutex::new(second);
    let server = FakeGitLab::start(move |request| {
        if request.method == "POST" {
            if posts.fetch_add(1, Ordering::SeqCst) == 0 {
                // without turns the second POST ends this hold at once
                let hold = Duration::from_secs(HOLD_SECS);
                second.lock().unwrap().recv_timeout(hold).ok();
            } else {
                arrived.send(()).ok();
            }
        }
        answer(request)
    });
    let s = Session::start(&origin, server).await;
    let review_id = s.open_mr(482).await;
    let since = s.mark();

    s.post(review_id, Anchor::General, "first");
    s.post(review_id, Anchor::General, "second");
    wait_for(&s.core, |state| {
        state.posts.is_empty() && has_general(state, "first") && has_general(state, "second")
    })
    .await;

    let turn = [
        format!("POST {DISCUSSIONS}"),
        format!("GET {DISCUSSIONS}?per_page=100&page=1"),
        format!("GET {DISCUSSIONS}?per_page=100&page=2"),
    ];
    assert_eq!(s.calls(since), [turn.clone(), turn].concat());
}

// AC 48a
// GIVEN the reviews folder is read-only
// WHEN PostNow is sent
// THEN there is no POST, the post is Failed
// AND the notice starts with "Couldn't save drafts: "
#[tokio::test]
async fn nothing_is_sent_unsaved() {
    let (_dir, origin) = fixture();
    let s = Session::start(&origin, FakeGitLab::start(origin.answer(TOKEN))).await;
    let review_id = s.open_mr(482).await;
    let reviews = s.sandbox.path().join("state/reviews");
    fs::create_dir_all(&reviews).unwrap();
    fs::set_permissions(&reviews, fs::Permissions::from_mode(0o555)).unwrap();
    // root writes there all the same
    if fs::write(reviews.join("probe"), "").is_ok() {
        return;
    }

    s.post(review_id, Anchor::General, "Why?");
    let state = wait_for(&s.core, |state| has_failed(state, "Why?")).await;
    fs::set_permissions(&reviews, fs::Permissions::from_mode(0o755)).unwrap();

    assert!(s.sent().is_empty());
    let notice = &state.notices.last().expect("a notice").text;
    assert!(notice.starts_with("Couldn't save drafts: "), "{notice}");
}

// AC 49
// GIVEN a TRACE log
// WHEN the replies, comments and resolves of AC 44 are sent
// THEN the log has neither "Yes" nor the token
// AND a "forge call" line has action="reply"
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
    let s = Session::start(&origin, FakeGitLab::start(origin.answer(TOKEN))).await;
    let review_id = s.open_mr(482).await;

    answer_the_mr(&s, review_id).await;

    let log = String::from_utf8_lossy(&buffer.0.lock().unwrap()).into_owned();
    for text in ["Yes", TOKEN] {
        assert!(!log.contains(text), "{text}");
    }
    assert!(
        log.lines().any(|line| line.contains("forge call")
            && line.contains(r#"action="reply""#)
            && line.contains(s.host())),
        "no reply line"
    );
}

// AC 61
// GIVEN !482, where note 1130 of 3… is yours
// WHEN it is edited to "Twice?" and deleted, each answered 403 insufficient_granular_scope and 404
// THEN the texts name Merge Request: Update and Merge Request: Delete
// AND a 404 says "This comment is no longer on HOST"
// AND nothing is read after a refusal
// WHEN the server takes both
// THEN it got PUT 3…/notes/1130 with {"body":"Twice?"} and DELETE of that path without a body
// AND note 1130 reads "Twice?", then it is gone and 1131 stays
#[tokio::test]
async fn own_notes_change() {
    let (_dir, origin) = fixture();
    let answer = origin.answer(TOKEN);
    // 0: the fixture answers the writes
    let refusal = Arc::new(AtomicU16::new(0));
    let served = Arc::clone(&refusal);
    let server = FakeGitLab::start(move |request| match served.load(Ordering::SeqCst) {
        status if status != 0 && request.method != "GET" => {
            reply(status, r#"{"error":"insufficient_granular_scope"}"#)
        }
        _ => answer(request),
    });
    let s = Session::start(&origin, server).await;
    let review_id = s.open_mr(482).await;
    let note = format!("{DISCUSSIONS}/{}/notes/1130", t3());
    let edit = || Anchor::Edit {
        thread_id: t3().into(),
        note_id: 1130,
    };
    let delete = || UiMsg::DeleteNote(review_id, t3().into(), 1130);
    let gone = format!("This comment is no longer on {}", s.host());
    let cases = [
        (
            403,
            "The token lacks a permission: rever needs Merge Request: Update".to_string(),
            "The token lacks a permission: rever needs Merge Request: Delete".to_string(),
        ),
        (404, gone.clone(), gone),
    ];

    for (status, not_edited, not_deleted) in cases {
        refusal.store(status, Ordering::SeqCst);
        let since = s.mark();

        let notice = s.failure(review_id, edit(), "Twice?").await;

        assert_eq!(notice, not_edited);
        assert_eq!(s.calls(since), [format!("PUT {note}")]);
        let state = s.core.state().borrow().clone();
        for job_id in state.posts.keys() {
            s.core.send(UiMsg::DismissPost(*job_id));
        }
        for notice in state.notices.iter() {
            s.core.send(UiMsg::DismissNotice(notice.notice_id));
        }
        wait_for(&s.core, |state| {
            state.posts.is_empty() && state.notices.is_empty()
        })
        .await;
        let since = s.mark();

        s.core.send(delete());
        wait_for(&s.core, |state| {
            state
                .notices
                .last()
                .is_some_and(|notice| *notice.text == *not_deleted)
        })
        .await;

        assert_eq!(s.calls(since), [format!("DELETE {note}")]);
    }

    refusal.store(0, Ordering::SeqCst);
    s.post(review_id, edit(), "Twice?");
    wait_for(&s.core, |state| {
        thread(state, &t3()).is_some_and(|thread| &*thread.notes[0].body == "Twice?")
    })
    .await;
    s.core.send(delete());
    let state = wait_for(&s.core, |state| {
        thread(state, &t3())
            .is_some_and(|thread| thread.notes.iter().all(|note| note.note_id != 1130))
    })
    .await;

    let left: Vec<u64> = thread(&state, &t3())
        .unwrap()
        .notes
        .iter()
        .map(|note| note.note_id)
        .collect();
    assert_eq!(left, [1131]);
    let sent = s.sent();
    let methods: Vec<&str> = sent.iter().map(|request| &*request.method).collect();
    assert_eq!(methods, ["PUT", "DELETE", "PUT", "DELETE", "PUT", "DELETE"]);
    for request in &sent {
        assert_eq!(request.path, note);
        if request.method == "PUT" {
            let body: Value = serde_json::from_slice(&request.body).unwrap();
            assert_eq!(body, json!({"body": "Twice?"}));
        } else {
            assert!(request.body.is_empty());
        }
    }
}

// AC 61
// GIVEN !482, and every write answered 502 with nothing changed
// WHEN note 1130 is deleted
// THEN the notice is "HOST answered with error 502" and 1130 is still listed
// WHEN it is edited to "Twice?"
// THEN the notice goes on with ". The comment may have arrived: check !482 before you post it again"
#[tokio::test]
async fn only_a_comment_may_have_arrived() {
    let (_dir, origin) = fixture();
    let answer = origin.answer(TOKEN);
    let server = FakeGitLab::start(move |request| {
        if request.method == "GET" {
            answer(request)
        } else {
            reply(502, "")
        }
    });
    let s = Session::start(&origin, server).await;
    let review_id = s.open_mr(482).await;
    let error = format!("{} answered with error 502", s.host());

    s.core.send(UiMsg::DeleteNote(review_id, t3().into(), 1130));
    let state = wait_for(&s.core, |state| !state.notices.is_empty()).await;

    assert_eq!(&*state.notices.last().unwrap().text, error);
    let listed = &thread(&state, &t3()).unwrap().notes;
    assert!(listed.iter().any(|note| note.note_id == 1130));

    let edit = Anchor::Edit {
        thread_id: t3().into(),
        note_id: 1130,
    };
    let notice = s.failure(review_id, edit, "Twice?").await;

    assert_eq!(notice, format!("{error}{ARRIVED}"));
}

fn version(base: &str, start: &str, head: &str) -> DiffRefs {
    DiffRefs {
        base_sha: base.into(),
        start_sha: start.into(),
        head_sha: head.into(),
    }
}

fn new_line(line: u32) -> LineRef {
    LineRef {
        side: LineSide::New,
        line,
    }
}

fn old_line(line: u32) -> LineRef {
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
    lines(path, new_line(line), new_line(line))
}

fn drafts(state: &State) -> Vec<Draft> {
    current_review(state).unwrap().drafts.to_vec()
}

fn places(state: &State) -> Vec<(Anchor, Option<DiffRefs>, bool)> {
    drafts(state)
        .into_iter()
        .map(|draft| (draft.anchor, draft.at, draft.outdated))
        .collect()
}

async fn keep(
    s: &Session,
    review_id: ReviewId,
    anchor: Anchor,
    quote: &str,
    body: &str,
    at: DiffRefs,
) {
    let input = DraftInput {
        draft_id: None,
        anchor,
        quote: quote.into(),
        body: body.into(),
        at: Some(at),
    };
    s.core.send(UiMsg::SaveDraft(review_id, input));
    wait_for(&s.core, |state| {
        draft_bodies(state).iter().any(|kept| kept == body)
    })
    .await;
}

async fn open_pushed(s: &Session, number: u64, head: &str) -> (ReviewId, Arc<State>) {
    s.core.send(UiMsg::OpenMr(s.project, format!("!{number}")));
    let state = wait_for(&s.core, |state| {
        current_review(state).is_some_and(|review| {
            review
                .diff_refs
                .as_ref()
                .is_some_and(|refs| *refs.head_sha == *head)
                && review.load == Load::Ready
                && review.stored == Stored::Loaded
                && review.threads.load == Load::Ready
                && review.threads.found.is_some()
                && review.drafts.iter().all(|draft| {
                    draft.outdated || draft.at.as_ref().is_some_and(|at| *at.head_sha == *head)
                })
        })
    })
    .await;
    (current_review(&state).unwrap().review_id, state)
}

async fn pushed_drafts(origin: &MrOrigin, attributes: &str) -> (Session, ReviewId, Arc<State>) {
    let s = Session::start(origin, FakeGitLab::start(origin.answer(TOKEN))).await;
    let review_id = s.open_mr(482).await;
    let v1 = version(&origin.base, &origin.start, &origin.head);
    let file = Anchor::File {
        path: "src/log.rs".into(),
    };
    let token = on_new("src/token.rs", 2);
    let log = on_new("src/log.rs", 1);
    keep(&s, review_id, token, "+    retry();", "Once?", v1.clone()).await;
    keep(
        &s,
        review_id,
        log,
        "+pub fn refreshed() {}",
        "Log what?",
        v1.clone(),
    )
    .await;
    keep(&s, review_id, file, "", "Split it", v1).await;

    fs::write(s.repo.join(".git/info/attributes"), attributes).unwrap();
    origin.push();
    let (review_id, state) = open_pushed(&s, 482, &origin.next_head).await;
    (s, review_id, state)
}

// AC 12
// GIVEN !482 with drafts on src/token.rs new 2, src/log.rs new 1 and the file src/log.rs
// WHEN the author pushes and the MR is opened again
// THEN the first is on new 3 at v2
// AND the second stays on new 1 at v1 and is outdated
// AND the file draft is at v2
// WHEN rever restarts and opens the MR
// THEN it is the same
// WHEN the same happens in a clone that marks src/log.rs as binary
// THEN the places are the same
#[tokio::test]
async fn drafts_follow_their_lines_after_a_push() {
    let (_dir, origin) = fixture();
    let v1 = version(&origin.base, &origin.start, &origin.head);
    let v2 = version(&origin.base, &origin.start, &origin.next_head);
    let file = Anchor::File {
        path: "src/log.rs".into(),
    };
    let expected = [
        (on_new("src/token.rs", 3), Some(v2.clone()), false),
        (on_new("src/log.rs", 1), Some(v1), true),
        (file, Some(v2), false),
    ];

    let (mut s, _, state) = pushed_drafts(&origin, "").await;

    assert_eq!(places(&state), expected);

    s.restart().await;
    s.open_mr(482).await;

    let state = s.core.state().borrow().clone();
    assert_eq!(places(&state), expected);
    assert_eq!(draft_bodies(&state), ["Once?", "Log what?", "Split it"]);

    let (_dir, origin) = fixture();
    let (_s, _, state) = pushed_drafts(&origin, "src/log.rs -diff\n").await;

    assert_eq!(places(&state), expected);
}

// AC 15
// GIVEN the outdated draft of AC 12 on src/log.rs new 1
// WHEN it is posted with PostNow
// THEN there is one POST with the position of new 1 on v1
// AND the draft is gone and the thread is outdated
#[tokio::test]
async fn an_outdated_draft_is_posted_on_its_version() {
    let (_dir, origin) = fixture();
    let (s, review_id, state) = pushed_drafts(&origin, "").await;
    let lost = drafts(&state)[1].clone();
    let input = DraftInput {
        draft_id: Some(lost.draft_id),
        anchor: lost.anchor,
        quote: lost.quote,
        body: lost.body,
        at: None,
    };

    s.core.send(UiMsg::PostNow(review_id, input));
    let posted = |state: &State| {
        current_review(state)
            .and_then(|review| review.threads.found.as_ref())
            .and_then(|found| {
                found
                    .threads
                    .iter()
                    .find(|thread| &*thread.notes[0].body == "Log what?")
                    .cloned()
            })
    };
    let state = wait_for(&s.core, |state| {
        state.posts.is_empty() && posted(state).is_some()
    })
    .await;

    let sent = s.sent();
    assert_eq!(sent.len(), 1);
    let body: Value = serde_json::from_slice(&sent[0].body).unwrap();
    assert_eq!(
        body,
        json!({"body": "Log what?", "position": {
            "position_type": "text",
            "base_sha": origin.base,
            "start_sha": origin.start,
            "head_sha": origin.head,
            "old_path": "src/log.rs",
            "new_path": "src/log.rs",
            "new_line": 1,
        }})
    );
    assert_eq!(draft_bodies(&state), ["Once?", "Split it"]);
    let spot = posted(&state).unwrap().spot.clone();
    assert!(matches!(spot, Spot::Outdated(_)), "{spot:?}");
}

// AC 13
// GIVEN !490 with drafts on src/http.rs new 6, new 6 to new 7 and old 2
// WHEN the author pushes and the MR is opened again
// THEN they are on src/net.rs new 7, new 7 to new 8 and old 3
// AND none is outdated
#[tokio::test]
async fn drafts_follow_a_rename_and_a_rebase() {
    let (_dir, origin) = fixture();
    let s = Session::start(&origin, FakeGitLab::start(origin.answer(TOKEN))).await;
    let review_id = s.open_mr(490).await;
    let v1 = version(&origin.base, &origin.start, &origin.renamed_head);
    let v2 = version(
        &origin.rebased_base,
        &origin.rebased_base,
        &origin.rebased_head,
    );
    let range = lines("src/http.rs", new_line(6), new_line(7));
    let removed = lines("src/http.rs", old_line(2), old_line(2));
    let one = on_new("src/http.rs", 6);
    keep(&s, review_id, one, "+// new a", "One", v1.clone()).await;
    keep(
        &s,
        review_id,
        range,
        "+// new a\n+// new b",
        "Two",
        v1.clone(),
    )
    .await;
    keep(&s, review_id, removed, "-// 2", "Gone", v1.clone()).await;
    // E19 AC 126: from a removed line to the unchanged one after it
    let across = lines("src/http.rs", old_line(2), new_line(2));
    keep(&s, review_id, across, "-// 2\n // 3", "Across", v1).await;

    origin.push();
    let (_, state) = open_pushed(&s, 490, &origin.rebased_head).await;

    let expected = [
        on_new("src/net.rs", 7),
        lines("src/net.rs", new_line(7), new_line(8)),
        lines("src/net.rs", old_line(3), old_line(3)),
        lines("src/net.rs", old_line(3), new_line(3)),
    ]
    .map(|anchor| (anchor, Some(v2.clone()), false));
    assert_eq!(places(&state), expected);
}

// E19 AC 125: a removed line that a push brings back is a line of the new side, as GitLab has it.
// GIVEN !482 with a draft on src/http.rs old 2 and one on old 2 to new 2, at the version of !490,
//       which renames src/client.rs and drops its line 2
// WHEN the author pushes and !482, whose src/client.rs is the one of the base, is opened again
// THEN the first is on src/client.rs new 2
// AND the second is outdated: a line of its range has changed
#[tokio::test]
async fn a_draft_on_a_line_that_came_back_is_on_the_new_side() {
    let (_dir, origin) = fixture();
    let s = Session::start(&origin, FakeGitLab::start(origin.answer(TOKEN))).await;
    s.open_mr(490).await;
    let review_id = s.open_mr(482).await;
    let dropped = version(&origin.base, &origin.start, &origin.renamed_head);
    let range = lines("src/http.rs", old_line(2), new_line(2));
    let one = lines("src/http.rs", old_line(2), old_line(2));
    keep(&s, review_id, one, "-// 2", "Why?", dropped.clone()).await;
    let quote = "-// 2\n // 3";
    keep(
        &s,
        review_id,
        range.clone(),
        quote,
        "Both?",
        dropped.clone(),
    )
    .await;

    origin.push();
    let (review_id, state) = open_pushed(&s, 482, &origin.next_head).await;

    let to = version(&origin.base, &origin.start, &origin.next_head);
    let back = lines("src/client.rs", new_line(2), new_line(2));
    assert_eq!(
        places(&state),
        [(back, Some(to), false), (range, Some(dropped), true)]
    );

    // E19 AC 126: it is posted on its own version, with the name that the file had before it
    let both = drafts(&state)[1].clone();
    let input = DraftInput {
        draft_id: Some(both.draft_id),
        anchor: both.anchor,
        quote: both.quote,
        body: both.body,
        at: None,
    };
    s.core.send(UiMsg::PostNow(review_id, input));
    wait_for(&s.core, |state| draft_bodies(state) == ["Why?"]).await;

    let body: Value = serde_json::from_slice(&s.sent()[0].body).unwrap();
    assert_eq!(
        body["position"],
        json!({
            "position_type": "text",
            "base_sha": origin.base,
            "start_sha": origin.start,
            "head_sha": origin.renamed_head,
            "old_path": "src/client.rs",
            "new_path": "src/http.rs",
            "old_line": 3,
            "new_line": 2,
            "line_range": {
                "start": {"type": "old", "old_line": 2},
                "end": {"old_line": 3, "new_line": 2},
            },
        })
    );
}

// E19 AC 126: a range of removed lines follows when only a new line between them changed.
// GIVEN !490 with a draft on src/http.rs old 2 to old 11, at a version whose new 6 is "// new z"
// WHEN the author pushes "// new a" there and the MR is opened again
// THEN the draft is on src/net.rs old 3 to old 12
// AND a draft on the file, whose version git lacks, is posted
#[tokio::test]
async fn a_range_of_removed_lines_ignores_the_new_ones() {
    let (dir, origin) = fixture();
    let s = Session::start(&origin, FakeGitLab::start(origin.answer(TOKEN))).await;
    let review_id = s.open_mr(490).await;
    let work = dir.path().join("reworded");
    let git = |cwd: &Path, args: &[&str]| {
        let output = Command::new("git")
            .current_dir(cwd)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .args(["-c", "user.name=Dan", "-c", "user.email=dan@example.com"])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    let folder = work.to_str().unwrap();
    let add = ["worktree", "add", "-q", "--detach", folder];
    git(&origin.repo, &[&add[..], &[&origin.renamed_head]].concat());
    let http = fs::read_to_string(work.join("src/http.rs")).unwrap();
    let reworded = http.replace("// new a", "// new z");
    fs::write(work.join("src/http.rs"), reworded).unwrap();
    git(&work, &["commit", "-q", "-a", "-m", "Reword"]);
    let head = git(&work, &["rev-parse", "HEAD"]);
    let at = version(&origin.base, &origin.start, &head);
    let range = lines("src/http.rs", old_line(2), old_line(11));
    keep(&s, review_id, range, "-// 2", "Why?", at).await;

    origin.push();
    let (review_id, state) = open_pushed(&s, 490, &origin.rebased_head).await;

    let to = version(
        &origin.rebased_base,
        &origin.rebased_base,
        &origin.rebased_head,
    );
    let moved = lines("src/net.rs", old_line(3), old_line(12));
    assert_eq!(places(&state), [(moved, Some(to), false)]);

    let gone = "f".repeat(40);
    let input = DraftInput {
        draft_id: None,
        anchor: Anchor::File {
            path: "src/http.rs".into(),
        },
        quote: "".into(),
        body: "Here?".into(),
        at: Some(version(&origin.base, &origin.start, &gone)),
    };
    s.core.send(UiMsg::PostNow(review_id, input));
    wait_for(&s.core, |state| {
        state.posts.is_empty() && !s.sent().is_empty()
    })
    .await;

    let body: Value = serde_json::from_slice(&s.sent()[0].body).unwrap();
    assert_eq!(body["position"]["head_sha"], gone);
    assert_eq!(body["position"]["old_path"], "src/http.rs");
}

// E19 AC 126: a range from a removed line to a new one follows only with all its lines.
// GIVEN !482 with a draft on src/token.rs old 1 to new 1, two lines that follow each other
// WHEN the author pushes a new line between them and the MR is opened again
// THEN the draft is outdated
#[tokio::test]
async fn a_range_with_a_new_line_inside_is_outdated() {
    let (_dir, origin) = fixture();
    let s = Session::start(&origin, FakeGitLab::start(origin.answer(TOKEN))).await;
    let review_id = s.open_mr(482).await;
    let v1 = version(&origin.base, &origin.start, &origin.head);
    let range = lines("src/token.rs", old_line(1), new_line(1));
    let quote = "-pub fn refresh() {}\n+pub fn refresh() {";
    keep(&s, review_id, range.clone(), quote, "Why?", v1.clone()).await;

    origin.push();
    let (_, state) = open_pushed(&s, 482, &origin.next_head).await;

    assert_eq!(places(&state), [(range, Some(v1), true)]);
}

// AC 14
// GIVEN !471 opened, then !482
// AND drafts whose version has the head 40 times "f", "--output=x" and the merged head,
//     the last on src/session.rs new 1 and on that file, and one at v1
// WHEN the author pushes and !482 is opened again
// THEN the first four are outdated with their text, and the last is on new 3 at v2
// WHEN the second is posted
// THEN the notice is "git: not a commit id", there is no POST and the draft stays
// AND git's log never holds "--output=x"
#[tokio::test]
async fn a_version_git_lacks_leaves_the_draft_outdated() {
    let (_dir, origin) = fixture();
    let s = Session::start(&origin, FakeGitLab::start(origin.answer(TOKEN))).await;
    s.open_mr(471).await;
    let review_id = s.open_mr(482).await;
    let at = |head: &str| version(&origin.base, &origin.start, head);
    let unknown = at(&"f".repeat(40));
    let option = at("--output=x");
    let merged = at(&origin.merged_head);
    let token = || on_new("src/token.rs", 2);
    let session = on_new("src/session.rs", 1);
    let session_file = Anchor::File {
        path: "src/session.rs".into(),
    };
    keep(
        &s,
        review_id,
        token(),
        "+    retry();",
        "Unknown",
        unknown.clone(),
    )
    .await;
    keep(
        &s,
        review_id,
        token(),
        "+    retry();",
        "Option",
        option.clone(),
    )
    .await;
    keep(
        &s,
        review_id,
        session.clone(),
        "+pub struct Session;",
        "Deleted",
        merged.clone(),
    )
    .await;
    keep(
        &s,
        review_id,
        session_file.clone(),
        "",
        "File",
        merged.clone(),
    )
    .await;
    keep(
        &s,
        review_id,
        token(),
        "+    retry();",
        "Good",
        at(&origin.head),
    )
    .await;

    origin.push();
    let (review_id, state) = open_pushed(&s, 482, &origin.next_head).await;

    assert_eq!(
        places(&state),
        [
            (token(), Some(unknown), true),
            (token(), Some(option), true),
            (session, Some(merged.clone()), true),
            (session_file, Some(merged), true),
            (
                on_new("src/token.rs", 3),
                Some(at(&origin.next_head)),
                false
            ),
        ]
    );
    assert_eq!(
        draft_bodies(&state),
        ["Unknown", "Option", "Deleted", "File", "Good"]
    );

    let again = |draft: &Draft| DraftInput {
        draft_id: Some(draft.draft_id),
        anchor: draft.anchor.clone(),
        quote: draft.quote.clone(),
        body: draft.body.clone(),
        at: None,
    };
    let kept = drafts(&state);
    s.core.send(UiMsg::PostNow(review_id, again(&kept[1])));
    let state = wait_for(&s.core, |state| has_failed(state, "Option")).await;

    let notice = &state.notices.last().expect("a notice").text;
    assert_eq!(&**notice, "git: not a commit id");
    assert!(s.sent().is_empty());
    assert_eq!(
        draft_bodies(&state),
        ["Unknown", "Option", "Deleted", "File", "Good"]
    );

    // a POST is seen when there is one
    s.core.send(UiMsg::PostNow(review_id, again(&kept[4])));
    wait_for(&s.core, |state| draft_bodies(state).len() == 4).await;
    assert_eq!(s.sent().len(), 1);

    let log = fs::read_to_string(s.sandbox.path().join("bin/log")).unwrap();
    let compared =
        |line: &str| line.contains("--name-status") && line.contains(&origin.merged_head);
    assert!(log.lines().any(compared), "no diff in the log");
    assert!(!log.contains("--output=x"), "{log}");
}

// E19 AC 119: a comment that arrived late is not posted a second time.
// GIVEN the server stores "Why?" and closes the connection, and its lists don't have it yet
// WHEN the lists have it and the draft is posted again
// THEN there is one POST, the comment shows and there is no draft
#[tokio::test]
async fn a_late_comment_is_not_posted_again() {
    let (_dir, origin) = fixture();
    let answer = origin.answer(TOKEN);
    let hidden = Arc::new(AtomicBool::new(false));
    let hides = Arc::clone(&hidden);
    let server = FakeGitLab::start(move |request| {
        let mut answered = answer(request);
        if request.method != "GET" {
            hides.store(true, Ordering::SeqCst);
            return reply(0, "");
        }
        if hides.load(Ordering::SeqCst) && request.path.starts_with(DISCUSSIONS) {
            let mut threads: Value = serde_json::from_slice(&answered.body).unwrap();
            threads
                .as_array_mut()
                .unwrap()
                .retain(|thread| thread["notes"][0]["body"] != "Why?");
            answered.body = threads.to_string().into_bytes();
        }
        answered
    });
    let s = Session::start(&origin, server).await;
    let review_id = s.open_mr(482).await;
    s.failure(review_id, Anchor::General, "Why?").await;
    let state = s.core.state().borrow().clone();
    let draft = current_review(&state).unwrap().drafts[0].clone();
    for job_id in state.posts.keys() {
        s.core.send(UiMsg::DismissPost(*job_id));
    }
    hidden.store(false, Ordering::SeqCst);

    let input = DraftInput {
        draft_id: Some(draft.draft_id),
        anchor: draft.anchor,
        quote: draft.quote,
        body: draft.body,
        at: None,
    };
    s.core.send(UiMsg::PostNow(review_id, input));

    let state = wait_for(&s.core, |state| {
        state.posts.is_empty() && has_general(state, "Why?")
    })
    .await;
    assert_eq!(s.sent().len(), 1);
    assert!(draft_bodies(&state).is_empty());
}

// E19 AC 119: without User: Read nobody can tell whether the comment arrived.
// GIVEN GET /user answers 403, and the server stores "Why?" and closes the connection
// WHEN the draft is posted again
// THEN there is one POST, the notice names User: Read and the draft stays
#[tokio::test]
async fn a_lost_comment_without_a_user_is_not_posted_again() {
    let (_dir, origin) = fixture();
    let answer = origin.answer(TOKEN);
    let server = FakeGitLab::start(move |request| {
        if request.path == "/api/v4/user" {
            return reply(403, r#"{"error":"insufficient_granular_scope"}"#);
        }
        let answered = answer(request);
        if request.method == "GET" {
            answered
        } else {
            reply(0, "")
        }
    });
    let s = Session::start(&origin, server).await;
    let review_id = s.open_mr(482).await;
    s.failure(review_id, Anchor::General, "Why?").await;
    let state = s.core.state().borrow().clone();
    let draft = current_review(&state).unwrap().drafts[0].clone();
    for job_id in state.posts.keys() {
        s.core.send(UiMsg::DismissPost(*job_id));
    }
    wait_for(&s.core, |state| state.posts.is_empty()).await;

    let input = DraftInput {
        draft_id: Some(draft.draft_id),
        anchor: draft.anchor,
        quote: draft.quote,
        body: draft.body,
        at: None,
    };
    s.core.send(UiMsg::PostNow(review_id, input));

    let state = wait_for(&s.core, |state| has_failed(state, "Why?")).await;
    let notice = &state.notices.last().expect("a notice").text;
    assert!(notice.ends_with("rever needs User: Read"), "{notice}");
    assert_eq!(s.sent().len(), 1);
    assert_eq!(draft_bodies(&state), ["Why?"]);
}
