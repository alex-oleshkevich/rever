#![cfg(unix)]

use std::{
    fs, io,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use rever_core::{
    Anchor, Core, CoreConfig, LineRef, LineSide, Load, MrInfo, MrState, ProjectId, Review, Source,
    Spot, State, Stored, Target, ThreadList, UiMsg,
};
use rever_testkit::{Answer, FakeGitLab, MrOrigin, build_mr_origin, own_git};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::time::timeout;
use tracing::Level;

const WAIT_SECS: u64 = 15;
const PAGES_SECS: u64 = 30;
const TOKEN: &str = "glpat-e15-secret";
const MR: &str = "/api/v4/projects/acme%2Fapi/merge_requests/482";
const DISCUSSIONS: &str = "/api/v4/projects/acme%2Fapi/merge_requests/482/discussions";

type Pages = fn(u32) -> (Value, Option<u32>);
type NoteFields<'a> = (u64, u64, &'a str, bool, &'a str);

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
    _sandbox: TempDir,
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
            _sandbox: sandbox,
            core,
            project: state.active_project_id.unwrap(),
        }
    }

    fn host(&self) -> &str {
        self.server.url.trim_start_matches("http://")
    }

    async fn open_mr(&self) -> Arc<State> {
        self.core
            .send(UiMsg::OpenMr(self.project, "!482".to_string()));
        wait_for(&self.core, |state| {
            current_review(state).is_some_and(|review| {
                matches!(review.target, Target::Mr { number: 482, .. })
                    && !matches!(review.load, Load::Loading { .. })
                    && !matches!(review.threads.load, Load::Loading { .. })
            })
        })
        .await
    }

    fn paths(&self) -> Vec<String> {
        self.server
            .requests()
            .into_iter()
            .map(|request| request.path)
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

fn found(state: &State) -> &ThreadList {
    let threads = &current_review(state).unwrap().threads;
    assert_eq!(threads.load, Load::Ready);
    threads.found.as_ref().expect("the threads")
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

fn serving(origin: &MrOrigin, discussions: Vec<Value>) -> FakeGitLab {
    let answer = origin.answer(TOKEN);
    let discussions = Value::from(discussions);
    FakeGitLab::start(move |request| {
        if request.path.starts_with(DISCUSSIONS) {
            ok(&discussions)
        } else {
            answer(request)
        }
    })
}

fn discussion(thread_id: &str, notes: Vec<Value>) -> Value {
    json!({"id": thread_id, "individual_note": false, "notes": notes})
}

fn note(note_id: u64, body: &str) -> Value {
    json!({
        "id": note_id,
        "body": body,
        "author": {"id": 12, "username": "sam", "name": "Sam Ito"},
        "system": false,
        "resolvable": true,
        "resolved": false,
    })
}

async fn shown(bodies: &[(String, String)], s: &Session) {
    let state = s.open_mr().await;
    let notes = &found(&state).threads[0].notes;
    assert_eq!(notes.len(), bodies.len());
    for (note, (body, expected)) in notes.iter().zip(bodies) {
        assert!(
            *note.shown == **expected,
            "{body:.60?} shows as {:.120?}",
            note.shown
        );
    }
}

fn one_thread(bodies: &[(String, String)]) -> Vec<Value> {
    let notes = (1..)
        .zip(bodies)
        .map(|(note_id, (body, _))| note(note_id, body))
        .collect();
    vec![discussion(&"a".repeat(40), notes)]
}

// AC 8
// GIVEN the fixture's !482, whose discussions are 2 pages, 1… and 3… to 7… with a system thread 2… between
// WHEN it is opened
// THEN mr is "Fix token refresh race", Open, devbot, project_url S/acme/api
// AND its description has "Remote image not loaded: <S/acme/api/uploads/0123456789abcdef/spikes.png>" for the image
// AND me is 7
// AND the threads are 1…, 3…, 4…, 5…, 6…, 7… on General, new 2, new 1, outdated new 31, General and the file src/log.rs
// AND resolved is false, false, true, false, None, false
// AND only note 1135 is internal
// AND the server saw /api/v4/user and the pages 1 and 2 of the discussions once each
#[tokio::test]
async fn the_discussion_is_read() {
    let (_dir, origin) = fixture();
    let s = Session::start(&origin, FakeGitLab::start(origin.answer(TOKEN))).await;

    let state = s.open_mr().await;

    let review = current_review(&state).unwrap();
    let project_url = format!("{}/acme/api", s.server.url);
    let description = format!(
        "Concurrent requests could each refresh the token.\n\nRemote image not loaded: <{project_url}/uploads/0123456789abcdef/spikes.png>\n\nOnly one caller refreshes now."
    );
    assert_eq!(
        review.mr,
        Some(Arc::new(MrInfo {
            title: "Fix token refresh race".into(),
            state: MrState::Open,
            author: "devbot".into(),
            description: description.into(),
            project_url: project_url.into(),
        }))
    );

    let list = found(&state);
    assert_eq!(list.me, Some(7));
    let threads: Vec<(&str, Spot, Option<bool>)> = list
        .threads
        .iter()
        .map(|thread| (&*thread.thread_id, thread.spot.clone(), thread.resolved))
        .collect();
    let line = |path: &str, line: u32| {
        let line = LineRef {
            side: LineSide::New,
            line,
        };
        Anchor::Line {
            path: path.into(),
            start: line,
            end: line,
        }
    };
    let ids = ["1", "3", "4", "5", "6", "7"].map(|digit| digit.repeat(40));
    let file = Anchor::File {
        path: "src/log.rs".into(),
    };
    assert_eq!(
        threads,
        [
            (ids[0].as_str(), Spot::General, Some(false)),
            (
                ids[1].as_str(),
                Spot::Diff(line("src/token.rs", 2)),
                Some(false)
            ),
            (
                ids[2].as_str(),
                Spot::Diff(line("src/log.rs", 1)),
                Some(true)
            ),
            (
                ids[3].as_str(),
                Spot::Outdated(line("src/token.rs", 31)),
                Some(false)
            ),
            (ids[4].as_str(), Spot::General, None),
            (ids[5].as_str(), Spot::Diff(file), Some(false)),
        ]
    );

    let notes: Vec<Vec<NoteFields>> = list
        .threads
        .iter()
        .map(|thread| {
            thread
                .notes
                .iter()
                .map(|note| {
                    (
                        note.note_id,
                        note.author_id,
                        &*note.author,
                        note.internal,
                        &*note.shown,
                    )
                })
                .collect()
        })
        .collect();
    assert_eq!(
        notes,
        [
            vec![
                (
                    1126,
                    12,
                    "Sam Ito",
                    false,
                    "Does this also fix the 401 spikes we saw on Monday?"
                ),
                (1129, 9, "devbot", false, "Yes. The new test reproduces it."),
            ],
            vec![
                (
                    1130,
                    7,
                    "Dan Hale",
                    false,
                    "Should this retry more than once?"
                ),
                (1131, 9, "devbot", false, "Once is enough for now."),
            ],
            vec![(1132, 11, "Priya Raman", false, "Log the tenant too?")],
            vec![
                (
                    1133,
                    7,
                    "Dan Hale",
                    false,
                    "This returns true one second early."
                ),
                (1134, 9, "devbot", false, "Fixed by comparing Instants."),
            ],
            vec![(1135, 12, "Sam Ito", true, "Ask security before the merge.")],
            vec![(1136, 9, "devbot", false, "New module.")],
        ]
    );

    let paths = s.paths();
    for wanted in [
        "/api/v4/user".to_string(),
        format!("{DISCUSSIONS}?per_page=100&page=1"),
        format!("{DISCUSSIONS}?per_page=100&page=2"),
    ] {
        let seen = paths.iter().filter(|path| **path == wanted).count();
        assert_eq!(seen, 1, "{wanted} in {paths:?}");
    }
}

// AC 9
// GIVEN !482 answered as opened with draft true, as merged, as closed and as locked
// WHEN it is opened
// THEN the state is Draft, Merged, Closed and Open
#[tokio::test]
async fn the_state_of_an_mr() {
    let (_dir, origin) = fixture();
    let cases = [
        ("opened", true, MrState::Draft),
        ("merged", false, MrState::Merged),
        ("closed", false, MrState::Closed),
        ("locked", false, MrState::Open),
    ];

    for (sent, draft, expected) in cases {
        let mr = json!({
            "iid": 482,
            "state": sent,
            "draft": draft,
            "diff_refs": {
                "base_sha": origin.base,
                "start_sha": origin.start,
                "head_sha": origin.head,
            },
        });
        let answer = origin.answer(TOKEN);
        let server = FakeGitLab::start(move |request| {
            if request.path == MR {
                ok(&mr)
            } else {
                answer(request)
            }
        });
        let s = Session::start(&origin, server).await;

        let state = s.open_mr().await;

        let info = current_review(&state).unwrap().mr.clone().expect("the MR");
        assert_eq!(info.state, expected, "{sent}");
    }
}

// AC 10
// GIVEN page 1 with one thread and x-next-page 2, page 2 empty with 3, page 3 with one thread and no header
// WHEN !482 is opened
// THEN there are 2 threads and the pages 1, 2 and 3 were asked for
// GIVEN page 1 says the next page is 1
// THEN there is 1 request
// GIVEN every page says the next number
// THEN there are 50 requests
// GIVEN every page says so and is 14 MiB long
// THEN there are 5 requests, the last one past 64 MiB, and 5 threads
// AND all of it ends within 30 s
#[tokio::test]
async fn pages_follow_the_header() {
    let three: Pages = |page| {
        let thread = |digit: &str| discussion(&digit.repeat(40), vec![note(1, "a")]);
        match page {
            1 => (json!([thread("a")]), Some(2)),
            2 => (json!([]), Some(3)),
            _ => (json!([thread("b")]), None),
        }
    };
    let stuck: Pages = |_| (json!([]), Some(1));
    let endless: Pages = |page| (json!([]), Some(page + 1));
    let heavy: Pages = |page| {
        let notes = vec![note(page.into(), "LONG")];
        let thread = discussion(&format!("{page:040x}"), notes);
        (json!([thread]), Some(page + 1))
    };
    let cases = [
        (three, 3, 2),
        (stuck, 1, 0),
        (endless, 50, 0),
        (heavy, 5, 5),
    ];

    let (_dir, origin) = fixture();
    timeout(Duration::from_secs(PAGES_SECS), async {
        for (pages, requests, threads) in cases {
            let answer = origin.answer(TOKEN);
            let long = "a".repeat(14 << 20);
            let server = FakeGitLab::start(move |request| {
                if !request.path.starts_with(DISCUSSIONS) {
                    return answer(request);
                }
                let (_, page) = request.path.rsplit_once("&page=").unwrap();
                let (body, next) = pages(page.parse().unwrap());
                // put in after `to_string`, which takes seconds for this much in a debug build
                let body = body.to_string().replace("LONG", &long);
                let mut sent = reply(200, &[("Content-Type", "application/json")], &body);
                if let Some(next) = next {
                    sent.headers
                        .push(("x-next-page".to_string(), next.to_string()));
                }
                sent
            });
            let s = Session::start(&origin, server).await;

            let state = s.open_mr().await;

            assert_eq!(found(&state).threads.len(), threads);
            let asked: Vec<String> = s
                .paths()
                .into_iter()
                .filter(|path| path.starts_with(DISCUSSIONS))
                .collect();
            let expected: Vec<String> = (1..=requests)
                .map(|page| format!("{DISCUSSIONS}?per_page=100&page={page}"))
                .collect();
            assert_eq!(asked, expected);
        }
    })
    .await
    .unwrap();
}

// AC 11
// GIVEN the discussions answer 503, 403 insufficient_granular_scope, 404, {} or a thread with the id ../../user
// WHEN !482 is opened, in each case
// THEN the review is Ready with src/log.rs and src/token.rs
// AND threads.load is Failed with "HOST answered with error 503", "The token lacks a permission: rever needs Merge Request: Read", "!482 isn't in acme/api, or your account can't see it" and twice "HOST doesn't answer like GitLab"
// WHEN the server answers well and LoadThreads is sent
// THEN threads.load is Ready
#[tokio::test]
async fn failed_threads_leave_the_diff() {
    let (_dir, origin) = fixture();
    let scope = r#"{"error":"insufficient_granular_scope"}"#;
    let hostile = json!([discussion("../../user", vec![note(1, "a")])]).to_string();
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
        (200, hostile.as_str(), "HOST doesn't answer like GitLab"),
    ];

    for (status, body, text) in cases {
        let answer = origin.answer(TOKEN);
        let body = body.to_string();
        let mended = Arc::new(AtomicBool::new(false));
        let works = Arc::clone(&mended);
        let server = FakeGitLab::start(move |request| {
            if request.path.starts_with(DISCUSSIONS) && !works.load(Ordering::SeqCst) {
                reply(status, &[("Content-Type", "application/json")], &body)
            } else {
                answer(request)
            }
        });
        let s = Session::start(&origin, server).await;

        let state = s.open_mr().await;

        let review = current_review(&state).unwrap();
        assert_eq!(review.load, Load::Ready, "{text}");
        let files: Vec<&str> = review.files.iter().map(|file| &*file.new_path).collect();
        assert_eq!(files, ["src/log.rs", "src/token.rs"], "{text}");
        let expected = text.replace("HOST", s.host());
        assert_eq!(review.threads.load, Load::Failed(expected.as_str().into()));

        mended.store(true, Ordering::SeqCst);
        s.core.send(UiMsg::LoadThreads(review.review_id));

        wait_for(&s.core, |state| {
            current_review(state).is_some_and(|review| review.threads.load == Load::Ready)
        })
        .await;
    }
}

// AC 12
// GIVEN /api/v4/user answers 403 insufficient_granular_scope
// WHEN !482 is opened
// THEN me is None
// AND there are 6 threads
#[tokio::test]
async fn without_user_read_nothing_is_yours() {
    let (_dir, origin) = fixture();
    let answer = origin.answer(TOKEN);
    let server = FakeGitLab::start(move |request| {
        if request.path == "/api/v4/user" {
            reply(403, &[], r#"{"error":"insufficient_granular_scope"}"#)
        } else {
            answer(request)
        }
    });
    let s = Session::start(&origin, server).await;

    let state = s.open_mr().await;

    let list = found(&state);
    assert_eq!(list.me, None);
    assert_eq!(list.threads.len(), 6);
}

// AC 13
// GIVEN one discussion each, at the MR's SHAs: new_line 2; old_line 1; 3 and 4; a range from old 1 to new 2; a range from an unchanged 3/4 to new 6; image; file; new_path null; text without lines; both paths null
// AND three with another base_sha, start_sha and head_sha
// WHEN !482 is opened
// THEN they stand at new 2; old 1; new 4; old 1 to new 2; new 4 to 6; the file; the file; the old_path; the file; General; outdated three times
#[tokio::test]
async fn positions_become_anchors() {
    let (_dir, origin) = fixture();
    let at = |fields: Value| {
        let mut position = json!({
            "base_sha": origin.base,
            "start_sha": origin.start,
            "head_sha": origin.head,
            "old_path": "src/token.rs",
            "new_path": "src/token.rs",
            "position_type": "text",
            "old_line": null,
            "new_line": null,
            "line_range": null,
        });
        for (name, value) in fields.as_object().unwrap() {
            position[name] = value.clone();
        }
        position
    };
    let old = |line| LineRef {
        side: LineSide::Old,
        line,
    };
    let new = |line| LineRef {
        side: LineSide::New,
        line,
    };
    let lines = |path: &str, start, end| Anchor::Line {
        path: path.into(),
        start,
        end,
    };
    let token = |start, end| Spot::Diff(lines("src/token.rs", start, end));
    let file = || {
        Spot::Diff(Anchor::File {
            path: "src/token.rs".into(),
        })
    };
    let outdated = || Spot::Outdated(lines("src/token.rs", new(2), new(2)));
    let other = "0".repeat(40);
    let cases = [
        (at(json!({"new_line": 2})), token(new(2), new(2))),
        (at(json!({"old_line": 1})), token(old(1), old(1))),
        (
            at(json!({"old_line": 3, "new_line": 4})),
            token(new(4), new(4)),
        ),
        (
            at(json!({
                "new_line": 2,
                "line_range": {"start": {"type": "old", "old_line": 1, "new_line": 1}},
            })),
            token(old(1), new(2)),
        ),
        (
            at(json!({
                "new_line": 6,
                "line_range": {"start": {"type": null, "old_line": 3, "new_line": 4}},
            })),
            token(new(4), new(6)),
        ),
        (at(json!({"position_type": "image"})), file()),
        (at(json!({"position_type": "file"})), file()),
        (
            at(json!({"old_path": "src/old.rs", "new_path": null, "old_line": 1})),
            Spot::Diff(lines("src/old.rs", old(1), old(1))),
        ),
        (at(json!({})), file()),
        (
            at(json!({"old_path": null, "new_path": null, "new_line": 2})),
            Spot::General,
        ),
        (at(json!({"new_line": 2, "base_sha": other})), outdated()),
        (at(json!({"new_line": 2, "start_sha": other})), outdated()),
        (at(json!({"new_line": 2, "head_sha": other})), outdated()),
    ];
    let discussions = (1..)
        .zip(&cases)
        .map(|(note_id, (position, _))| {
            let mut first = note(note_id, "a");
            first["position"] = position.clone();
            discussion(&format!("{note_id:040x}"), vec![first])
        })
        .collect();
    let s = Session::start(&origin, serving(&origin, discussions)).await;

    let state = s.open_mr().await;

    let threads = &found(&state).threads;
    assert_eq!(threads.len(), cases.len());
    for (thread, (position, spot)) in threads.iter().zip(&cases) {
        assert_eq!(thread.spot, *spot, "{position}");
    }
}

// AC 14
// GIVEN a thread of a note, a system note and a note; a thread of system notes only; a note whose author ghost has no name
// WHEN !482 is opened
// THEN the first thread has 2 notes
// AND the second is not there
// AND the third one's author is ghost
#[tokio::test]
async fn system_notes_are_left_out() {
    let (_dir, origin) = fixture();
    let system = |note_id| {
        let mut system = note(note_id, "added 1 commit");
        system["system"] = json!(true);
        system
    };
    let mut nameless = note(6, "three");
    nameless["author"] = json!({"id": 3, "username": "ghost"});
    let ids = ["a", "b", "c"].map(|digit| digit.repeat(40));
    let discussions = vec![
        discussion(&ids[0], vec![note(1, "one"), system(2), note(3, "two")]),
        discussion(&ids[1], vec![system(4), system(5)]),
        discussion(&ids[2], vec![nameless]),
    ];
    let s = Session::start(&origin, serving(&origin, discussions)).await;

    let state = s.open_mr().await;

    let threads = &found(&state).threads;
    let kept: Vec<(&str, Vec<u64>)> = threads
        .iter()
        .map(|thread| {
            let notes = thread.notes.iter().map(|note| note.note_id).collect();
            (&*thread.thread_id, notes)
        })
        .collect();
    assert_eq!(
        kept,
        [(ids[0].as_str(), vec![1, 3]), (ids[2].as_str(), vec![6])]
    );
    assert_eq!(&*threads[1].notes[0].author, "ghost");
}

// AC 15
// GIVEN notes with images inline, with a size, with a title, by reference and inside a link
// AND the first one inside backticks and in a fenced block; two images in one line
// AND "a", U+202E, "b", U+0007, "c", CR, LF, "d"; a script tag; 70,000 times x
// WHEN !482 is opened
// THEN each image reads "Remote image not loaded: " and its URL, inside a link the URL in backticks
// AND the code and the script tag are unchanged
// AND the controls give "abc\nd"
// AND the long text is 65,536 times x, then "\n\nCut here: the rest is on GitLab"
#[tokio::test]
async fn images_and_control_characters() {
    let first = "a ![x](https://e.example/p.png) b";
    let in_backticks = format!("`{first}`");
    let fenced = format!("```\n{first}\n```");
    let script = "<script>alert(1)</script>";
    let cases = [
        (
            first,
            "a Remote image not loaded: <https://e.example/p.png> b",
        ),
        (
            "![x](/uploads/ab/p.png){width=900 height=600}",
            "Remote image not loaded: <PROJECT/uploads/ab/p.png>",
        ),
        ("![x](p.png \"t\")", "Remote image not loaded: p.png"),
        // E19 AC 124
        (
            "![x](a`b`*c*[d])",
            r"Remote image not loaded: a\`b\`\*c\*\[d\]",
        ),
        (
            "![x](p!)[docs](https://e.example)",
            r"Remote image not loaded: p\![docs](https://e.example)",
        ),
        (in_backticks.as_str(), in_backticks.as_str()),
        (fenced.as_str(), fenced.as_str()),
        ("a\u{202e}b\u{7}c\r\nd", "abc\nd"),
        (script, script),
        (
            "![a][r]\n\n[r]: https://e.example/r.png",
            "Remote image not loaded: <https://e.example/r.png>\n\n[r]: https://e.example/r.png",
        ),
        (
            "[![Build](https://e.example/b.svg)](https://ci.example)",
            "[Remote image not loaded: `https://e.example/b.svg`](https://ci.example)",
        ),
        (
            "![a](https://e.example/a.png) and ![b](https://e.example/b.png)",
            "Remote image not loaded: <https://e.example/a.png> and Remote image not loaded: <https://e.example/b.png>",
        ),
    ];
    let mut cases: Vec<(String, String)> = cases
        .iter()
        .map(|(body, expected)| (body.to_string(), expected.to_string()))
        .collect();
    cases.push((
        "x".repeat(70_000),
        format!("{}\n\nCut here: the rest is on GitLab", "x".repeat(65_536)),
    ));
    let (_dir, origin) = fixture();
    let s = Session::start(&origin, serving(&origin, one_thread(&cases))).await;
    let project_url = format!("{}/acme/api", s.server.url);
    for (_, expected) in &mut cases {
        *expected = expected.replace("PROJECT", &project_url);
    }

    shown(&cases, &s).await;
}

// AC 15a
// GIVEN notes of 2,000 lines "a"; of 2,001 lines "a"; of "a", 60,000 LF and "b"
// WHEN !482 is opened
// THEN the first is unchanged
// AND the others end with line 2,000, then "\n\nCut here: the rest is on GitLab"
#[tokio::test]
async fn many_lines_are_cut() {
    let cut = "\n\nCut here: the rest is on GitLab";
    let full = vec!["a"; 2_000].join("\n");
    let cases = [
        (full.clone(), full.clone()),
        (format!("{full}\na"), format!("{full}{cut}")),
        (
            format!("a{}b", "\n".repeat(60_000)),
            format!("a{}{cut}", "\n".repeat(1_999)),
        ),
    ];
    let (_dir, origin) = fixture();
    let s = Session::start(&origin, serving(&origin, one_thread(&cases))).await;

    shown(&cases, &s).await;
}

// AC 15b
// GIVEN a note with one definition of 30,000 characters and 5 images that use it
// AND a note with an image whose URL holds 3 encoded line feeds
// WHEN !482 is opened
// THEN the first is shown as it was written, as a code block
// AND the second reads "Remote image not loaded: a   b" on one line
#[tokio::test]
async fn a_rewritten_text_stays_small() {
    let repeated = format!(
        "[r]: https://e.example/{}\n\n{}",
        "x".repeat(30_000),
        "![r]".repeat(5)
    );
    let block = format!("```text\n{repeated}\n```");
    let cases = [
        (repeated, block),
        (
            "![x](a&#10;&#10;&#10;b)".to_string(),
            "Remote image not loaded: a   b".to_string(),
        ),
    ];
    let (_dir, origin) = fixture();
    let s = Session::start(&origin, serving(&origin, one_thread(&cases))).await;

    shown(&cases, &s).await;
}

// AC 15c
// GIVEN notes of 4,000 "- " and "a", which take minutes to parse; 33 "1) " and "a"; 11 "> - > " and "a"; 5,001 "|"; a table of 200 columns and 60 rows; 100 links to one URL of 30,000 characters
// AND "- - - - -"; the numbers 1 to 40; a table of 5 columns and 300 rows; 100 links to one short URL
// WHEN !482 is opened
// THEN each of the first 6 is a code block
// AND the last 4 are unchanged
#[tokio::test]
async fn costly_text_becomes_code() {
    let costly = [
        format!("{}a", "- ".repeat(4_000)),
        format!("{}a", "1) ".repeat(33)),
        format!("{}a", "> - > ".repeat(11)),
        "|".repeat(5_001),
        format!(
            "{}\n{}\n{}",
            "|a".repeat(200),
            "|-".repeat(200),
            vec!["a"; 60].join("\n")
        ),
        format!(
            "[r]: https://e.example/{}\n\n{}",
            "x".repeat(30_000),
            "[r]".repeat(100)
        ),
    ];
    let numbers: Vec<String> = (1..=40).map(|number| number.to_string()).collect();
    let fine = [
        "- - - - -".to_string(),
        numbers.join(" "),
        format!(
            "a|b|c|d|e\n-|-|-|-|-\n{}",
            vec!["1|2|3|4|5"; 300].join("\n")
        ),
        format!("[r]: https://e.example/r\n\n{}", "[r] ".repeat(100)),
    ];
    let mut cases: Vec<(String, String)> = costly
        .into_iter()
        .map(|body| {
            let block = format!("```text\n{body}\n```");
            (body, block)
        })
        .collect();
    cases.extend(fine.map(|body| (body.clone(), body)));
    let (_dir, origin) = fixture();
    let s = Session::start(&origin, serving(&origin, one_thread(&cases))).await;

    shown(&cases, &s).await;
}

// AC 16
// GIVEN notes of 5,000 ">"; 200 "- "; 300 "1." and TAB; 2,000 stars, "a", 2,000 stars; the same between two "$"; 20 nested lists; the stars above a line of four backticks; 5,001 stars; the stars as the URL of an image; the stars between two "$`"
// AND 28 ">"; 13 nested lists; 200 lines "* item"; a table of 100 rows; 200 "**a** "; 500 "*a "; 500 "["
// WHEN !482 is opened
// THEN each of the first 10 is a code block: ``` and text, the body, ```, with 5 backticks around the body that has 4
// AND the last 7 are unchanged
#[tokio::test]
async fn deep_nesting_becomes_text() {
    let nested_lists = |deep: usize| {
        let lines: Vec<String> = (0..deep)
            .map(|level| format!("{}- a", "  ".repeat(level)))
            .collect();
        lines.join("\n")
    };
    let stars = format!("{}a{}", "*".repeat(2_000), "*".repeat(2_000));
    let deep = [
        format!("{}a", ">".repeat(5_000)),
        format!("{}a", "- ".repeat(200)),
        format!("{}a", "1.\t".repeat(300)),
        stars.clone(),
        format!("${stars}$"),
        nested_lists(20),
        format!("{stars}\n````"),
        "*".repeat(5_001),
        format!("![x]({stars})"),
        format!("$`{stars}$`"),
    ];
    let flat = [
        format!("{}a", ">".repeat(28)),
        nested_lists(13),
        vec!["* item"; 200].join("\n"),
        format!(
            "| a | b |\n| - | - |\n{}",
            vec!["| **a** | [b](c) |"; 100].join("\n")
        ),
        "**a** ".repeat(200),
        "*a ".repeat(500),
        "[".repeat(500),
    ];
    let mut cases: Vec<(String, String)> = deep
        .into_iter()
        .map(|body| {
            let fence = if body.contains("````") {
                "`````"
            } else {
                "```"
            };
            let block = format!("{fence}text\n{body}\n{fence}");
            (body, block)
        })
        .collect();
    cases.extend(flat.map(|body| (body.clone(), body)));
    let (_dir, origin) = fixture();
    let s = Session::start(&origin, serving(&origin, one_thread(&cases))).await;

    shown(&cases, &s).await;
}

// AC 17
// GIVEN the fixture's !482 and a TRACE log
// WHEN it is opened and its threads are read
// THEN the log has neither the token, nor "Should this retry more than once?", nor "Concurrent requests"
// AND one "forge call" line has action="threads"
#[tokio::test]
async fn comments_stay_out_of_the_log() {
    let buffer = Buffer::default();
    let writer = buffer.clone();
    tracing_subscriber::fmt()
        .with_max_level(Level::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .init();
    let (_dir, origin) = fixture();
    let s = Session::start(&origin, FakeGitLab::start(origin.answer(TOKEN))).await;

    let state = s.open_mr().await;

    assert_eq!(found(&state).threads.len(), 6);
    let log = String::from_utf8_lossy(&buffer.0.lock().unwrap()).into_owned();
    for text in [
        TOKEN,
        "Should this retry more than once?",
        "Concurrent requests",
    ] {
        assert!(!log.contains(text), "{text}");
    }
    let calls = log
        .lines()
        .filter(|line| line.contains("forge call") && line.contains(r#"action="threads""#))
        .filter(|line| line.contains(s.host()))
        .count();
    assert_eq!(calls, 1);
}
