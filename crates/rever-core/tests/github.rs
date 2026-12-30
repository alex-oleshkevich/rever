#![cfg(unix)]

use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use rever_core::{
    Anchor, Core, CoreConfig, DiffRefs, DraftInput, LineRef, LineSide, Load, Mr, MrState,
    ProjectId, ProjectLoad, Push, Pushes, Refresh, Review, ReviewId, Source, State, Stored, Target,
    UiMsg,
};
use rever_testkit::{Answer, FakeGitLab, MrOrigin, Request, build_mr_origin, fake_gh, own_git};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::time::{sleep, timeout};

const WAIT_SECS: u64 = 30;
const POLL_MILLIS: u64 = 10;
const RESET_SECS: u64 = 90;
const LEAST_WAIT_SECS: u64 = 85;
const BIG_BODY: usize = 300 * 1024;
const MESSAGE_LIMIT: usize = 200;
const LISTED: u64 = 100;
const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0100_0000_01b3;
const TOKEN: &str = "ghp_e29secret";
const GITLAB_TOKEN: &str = "glpat-e29-secret";
const BASIC: &str = "Basic eC1hY2Nlc3MtdG9rZW46Z2hwX2UyOXNlY3JldA==";
const PULL: &str = "/api/v3/repos/acme/api/pulls/482";
const COMPARE: &str = "/api/v3/repos/acme/api/compare/";
const ACTIVITY: &str = "/api/v3/repos/acme/api/activity?ref=refs%2Fheads%2Fretry&per_page=100";
const GRAPHQL: &str = "/api/graphql";
const GIT: &str = "/acme/api.git/";

struct Session {
    server: FakeGitLab,
    sandbox: TempDir,
    core: Core,
    project: ProjectId,
}

impl Session {
    async fn start(origin: &MrOrigin, server: FakeGitLab) -> Session {
        Session::start_in(
            sandbox(),
            origin,
            server,
            false,
            "forge = \"github\"\n",
            TOKEN,
        )
        .await
    }

    async fn over_ssh(origin: &MrOrigin, server: FakeGitLab) -> Session {
        Session::start_in(
            sandbox(),
            origin,
            server,
            true,
            "forge = \"github\"\n",
            TOKEN,
        )
        .await
    }

    async fn start_in(
        sandbox: TempDir,
        origin: &MrOrigin,
        server: FakeGitLab,
        ssh: bool,
        forge: &str,
        token: &str,
    ) -> Session {
        if ssh {
            origin.use_ssh();
        } else {
            origin.set_origin(&format!("{}/acme/api.git", server.url));
        }
        account(sandbox.path(), &server.url, forge, token);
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

    fn bin(&self) -> PathBuf {
        self.sandbox.path().join("bin")
    }

    fn state(&self) -> Arc<State> {
        self.core.state().borrow().clone()
    }

    fn git_log(&self) -> String {
        fs::read_to_string(self.bin().join("log")).unwrap()
    }

    fn fetched(&self) -> bool {
        self.git_log()
            .lines()
            .any(|line| line.split_whitespace().any(|word| word == "fetch"))
    }

    fn api(&self) -> Vec<String> {
        self.server
            .requests()
            .into_iter()
            .filter(|request| request.path.starts_with("/api/"))
            .map(|request| request.path)
            .collect()
    }

    fn git_requests(&self) -> Vec<Request> {
        self.server
            .requests()
            .into_iter()
            .filter(|request| request.path.starts_with(GIT))
            .collect()
    }

    async fn open_mr(&self, number: u64) -> Arc<State> {
        self.core
            .send(UiMsg::OpenMr(self.project, format!("#{number}")));
        wait_for(&self.core, |state| {
            current_review(state).is_some_and(|review| {
                matches!(review.target, Target::Mr { number: found, .. } if found == number)
                    && (matches!(review.load, Load::Failed(_))
                        || review.load == Load::Ready
                            && review.stored == Stored::Loaded
                            && review.threads.load == Load::Ready
                            && review.threads.found.is_some())
            })
        })
        .await
    }

    async fn review_id(&self) -> ReviewId {
        let state = self.open_mr(482).await;
        let review = current_review(&state).unwrap();
        assert_eq!(review.load, Load::Ready);
        review.review_id
    }

    async fn refusal(&self) -> String {
        let state = self.open_mr(482).await;
        match &current_review(&state).unwrap().load {
            Load::Failed(text) => text.to_string(),
            load => panic!("the review did not fail: {load:?}"),
        }
    }

    async fn list(&self) -> Arc<State> {
        self.core.send(UiMsg::ListMrs(self.project));
        wait_for(&self.core, |state| {
            state
                .mr_lists
                .get(&self.project)
                .is_some_and(|list| !matches!(list.load, Load::Loading { .. }))
        })
        .await
    }

    async fn look(&self, review_id: ReviewId) -> Arc<State> {
        let hide = !self.state().hide_viewed;
        self.core.send(UiMsg::Look(review_id));
        self.core.send(UiMsg::HideViewed(hide));
        wait_for(&self.core, |state| {
            state.hide_viewed == hide
                && state.refresh == Refresh::Idle
                && current_review(state).is_some_and(|review| review.threads.load == Load::Ready)
        })
        .await
    }

    async fn keep(&self, review_id: ReviewId) {
        let review = current_review(&self.state()).unwrap().clone();
        let line = LineRef {
            side: LineSide::New,
            line: 2,
        };
        let input = DraftInput {
            draft_id: None,
            anchor: Anchor::Line {
                path: "src/token.rs".into(),
                start: line,
                end: line,
            },
            quote: "+    retry();".into(),
            body: "Why once?".into(),
            at: review.diff_refs.clone(),
        };
        self.core.send(UiMsg::SaveDraft(review_id, input));
        wait_for(&self.core, |state| {
            current_review(state).is_some_and(|review| !review.drafts.is_empty())
        })
        .await;
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.core.shutdown();
    }
}

fn sandbox() -> TempDir {
    let dir = TempDir::new().unwrap();
    own_git(&dir.path().join("bin"));
    own_git(&dir.path().join("tools"));
    dir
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

fn account(sandbox: &Path, url: &str, forge: &str, token: &str) {
    fs::create_dir_all(sandbox.join("config")).unwrap();
    fs::write(
        sandbox.join("config/settings.toml"),
        format!("[[accounts]]\nurl = \"{url}\"\n{forge}"),
    )
    .unwrap();
    if !token.is_empty() {
        fs::create_dir_all(sandbox.join("state")).unwrap();
        fs::write(
            sandbox.join("state/tokens.json"),
            format!("{{\"{url}\":\"{token}\"}}"),
        )
        .unwrap();
    }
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

fn git(sandbox: &Path, repo: &Path, args: &[&str]) -> String {
    let mut command = Command::new(sandbox.join("tools/git"));
    for (name, _) in env::vars_os() {
        if name.as_encoded_bytes().starts_with(b"GIT_") {
            command.env_remove(name);
        }
    }
    let output = command.current_dir(repo).args(args).output().unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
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

// the fixture, with the answers that `replace` gives instead of its own
fn server(
    origin: &MrOrigin,
    replace: impl Fn(&Request) -> Option<Answer> + Send + Sync + 'static,
) -> FakeGitLab {
    let answer = origin.github_answer(TOKEN);
    FakeGitLab::start(move |request| replace(request).unwrap_or_else(|| answer(request)))
}

fn pull(base: &str, head: &str) -> Value {
    json!({
        "number": 482,
        "title": "Fix token refresh race",
        "body": "Only one caller refreshes now.",
        "state": "open",
        "merged": false,
        "draft": false,
        "user": {"login": "devbot"},
        "created_at": "2026-01-04T12:00:00Z",
        "head": {"sha": head, "ref": "retry", "repo": {"full_name": "acme/api"}},
        "base": {"sha": base},
    })
}

fn node(number: u64, author: Value) -> Value {
    json!({"number": number, "title": format!("Change {number}"), "author": author})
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

fn fetch_fails(s: &Session, stderr: &[&str]) {
    let lines: Vec<String> = stderr.iter().map(|line| format!("'{line}'")).collect();
    script(
        &s.bin().join("before-fetch"),
        &format!("printf '%s\\n' {} >&2\nexit 128", lines.join(" ")),
    );
}

fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(FNV_OFFSET, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(FNV_PRIME)
    })
}

// E29 AC 46: a pull request opens over http from its two REST answers.
// GIVEN the fixture and its GitHub account
// WHEN #482 is opened
// THEN diff_refs are the merge base twice and the head
// AND the title, the author devbot and the state Open are shown
// AND refs/rever/mr/482/head is the head
// AND the API saw only the pull request, page 2 of compare, the activity and the threads
// AND there is one push, and the threads are ready and empty
#[tokio::test]
async fn a_pull_request_opens_over_http() {
    let (_dir, origin) = fixture();
    let none = json!({"pageInfo": {"hasNextPage": false, "endCursor": null}, "nodes": []});
    let no_threads = json!({"data": {
        "viewer": {"databaseId": 7},
        "repository": {"pullRequest": {
            "headRefOid": origin.head,
            "reviewThreads": none,
            "comments": none,
            "reviews": none,
        }},
    }});
    let server = server(&origin, move |request| {
        (request.path == GRAPHQL).then(|| ok(&no_threads))
    });
    let s = Session::start(&origin, server).await;

    let state = s.open_mr(482).await;

    let review = current_review(&state).unwrap();
    assert_eq!(review.load, Load::Ready);
    assert_eq!(
        review.diff_refs,
        Some(DiffRefs {
            base_sha: origin.base.as_str().into(),
            start_sha: origin.base.as_str().into(),
            head_sha: origin.head.as_str().into(),
        })
    );
    let mr = review.mr.as_ref().unwrap();
    assert_eq!(&*mr.title, "Fix token refresh race");
    assert_eq!(&*mr.author, "devbot");
    assert_eq!(mr.state, MrState::Open);
    let head_ref = git(
        s.sandbox.path(),
        &origin.repo,
        &["rev-parse", "refs/rever/mr/482/head"],
    );
    assert_eq!(head_ref.trim(), origin.head);
    assert_eq!(
        s.api(),
        [
            PULL.to_string(),
            format!(
                "{COMPARE}{}...{}?per_page=1&page=2",
                origin.start, origin.head
            ),
            ACTIVITY.to_string(),
            GRAPHQL.to_string(),
        ]
    );
    let opened_with = Push {
        number: 1,
        at: "2026-01-04 09:30".into(),
        diff_refs: DiffRefs {
            base_sha: origin.base.as_str().into(),
            start_sha: origin.base.as_str().into(),
            head_sha: origin.head.as_str().into(),
        },
    };
    assert_eq!(review.past.pushes, Pushes::Listed([opened_with].into()));
    assert_eq!(review.threads.load, Load::Ready);
    assert!(review.threads.found.as_ref().unwrap().threads.is_empty());
}

// E29 AC 47: git gets the token as the password of x-access-token, and nowhere else.
// GIVEN the fixture and its GitHub account
// WHEN #482 is opened
// THEN each request of git has that Basic header or none, and one has it
// AND the token is in neither git's arguments nor .git/config
#[tokio::test]
async fn git_signs_in_as_x_access_token() {
    let (_dir, origin) = fixture();
    let s = Session::start(&origin, FakeGitLab::start(origin.github_answer(TOKEN))).await;

    s.review_id().await;

    let requests = s.git_requests();
    assert!(requests.iter().all(|request| {
        request.authorization.is_none() || request.authorization.as_deref() == Some(BASIC)
    }));
    assert!(
        requests
            .iter()
            .any(|request| request.authorization.as_deref() == Some(BASIC))
    );
    let config = fs::read_to_string(origin.repo.join(".git/config")).unwrap();
    for text in [s.git_log(), config] {
        assert!(!text.contains(TOKEN), "{text}");
        assert!(!text.contains(BASIC.trim_start_matches("Basic ")), "{text}");
    }
}

// E29 AC 48: a pull request opens over ssh, without git over http.
// GIVEN the remote git@127.0.0.1:acme/api.git
// WHEN #482 is opened
// THEN it is ready
// AND the server saw no request below /acme/api.git/
#[tokio::test]
async fn a_pull_request_opens_over_ssh() {
    let (_dir, origin) = fixture();
    let s = Session::over_ssh(&origin, FakeGitLab::start(origin.github_answer(TOKEN))).await;

    s.review_id().await;

    assert!(s.git_requests().is_empty());
}

// E29 AC 49: a pull request's state, author and body are read as GitHub means them.
// GIVEN merged and closed; closed; open and draft; no user; no body
// WHEN #482 is opened, in each case
// THEN it is Merged; Closed; Draft; by "ghost"; with an empty description
#[tokio::test]
async fn a_pull_requests_state_and_author_are_read() {
    let (_dir, origin) = fixture();
    let cases = [
        (
            json!({"state": "closed", "merged": true}),
            MrState::Merged,
            "devbot",
        ),
        (
            json!({"state": "closed", "merged": false}),
            MrState::Closed,
            "devbot",
        ),
        (json!({"draft": true}), MrState::Draft, "devbot"),
        (json!({"user": null}), MrState::Open, "ghost"),
        (json!({"body": null}), MrState::Open, "devbot"),
    ];

    for (changes, expected, author) in cases {
        let mut answer = pull(&origin.start, &origin.head);
        for (field, value) in changes.as_object().unwrap() {
            answer[field.as_str()] = value.clone();
        }
        let body = answer.to_string();
        let server = server(&origin, move |request| {
            (request.path == PULL).then(|| reply(200, &[], &body))
        });
        let s = Session::start(&origin, server).await;

        let state = s.open_mr(482).await;

        let review = current_review(&state).unwrap();
        assert_eq!(review.load, Load::Ready, "{changes}");
        let mr = review.mr.as_ref().unwrap();
        assert_eq!(mr.state, expected, "{changes}");
        assert_eq!(&*mr.author, author, "{changes}");
        if changes.get("body").is_some() {
            assert_eq!(&*mr.description, "", "{changes}");
        }
    }
}

// E29 AC 50: the list is one GraphQL request with two searches.
// GIVEN the fixture's list
// WHEN the list is asked for
// THEN review requested is 482 by devbot, mine 475 by dan, open 468 by priya, and more is false
// AND the server saw one POST /api/graphql with the variables of the two searches
// AND the query doesn't follow renames
#[tokio::test]
async fn the_list_is_one_graphql_request() {
    let (_dir, origin) = fixture();
    let s = Session::start(&origin, FakeGitLab::start(origin.github_answer(TOKEN))).await;

    let state = s.list().await;

    let list = &state.mr_lists[&s.project];
    assert_eq!(list.load, Load::Ready);
    let groups = list.groups.as_ref().unwrap();
    let listed = |mrs: &[Mr]| {
        mrs.iter()
            .map(|mr| (mr.number, mr.author.to_string()))
            .collect::<Vec<_>>()
    };
    assert_eq!(listed(&groups.review_requested), [(482, "devbot".into())]);
    assert_eq!(listed(&groups.mine), [(475, "dan".into())]);
    assert_eq!(listed(&groups.open), [(468, "priya".into())]);
    assert!(!groups.more);
    let requests = s.server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].method, "POST");
    assert_eq!(requests[0].path, GRAPHQL);
    let sent: Value = serde_json::from_slice(&requests[0].body).unwrap();
    assert_eq!(
        sent["variables"],
        json!({
            "requested": "repo:acme/api is:pr is:open review-requested:@me sort:updated-desc",
            "mine": "repo:acme/api is:pr is:open author:@me sort:updated-desc",
            "owner": "acme",
            "name": "api",
        })
    );
    let query: String = sent["query"].as_str().unwrap().split_whitespace().collect();
    assert!(query.contains("followRenames:false"), "{query}");
}

// E29 AC 51: a deleted author is "ghost", a hidden node is left out, and 100 open ones are more.
// GIVEN 100 open pull requests, one without an author
// AND a null among the review requested ones
// WHEN the list is asked for
// THEN it is ready, more is true and that author is "ghost"
// AND the others are listed
#[tokio::test]
async fn a_full_list_keeps_its_entries() {
    let (_dir, origin) = fixture();
    let author = json!({"login": "devbot"});
    let open: Vec<Value> = (1000..1000 + LISTED)
        .map(|number| match number {
            1007 => node(number, Value::Null),
            _ => node(number, author.clone()),
        })
        .collect();
    let answer = json!({"data": {
        "requested": {"nodes": [null, node(482, author.clone())]},
        "mine": {"nodes": [node(475, author)]},
        "repository": {"pullRequests": {"nodes": open}},
    }});
    let server = server(&origin, move |request| {
        (request.path == GRAPHQL).then(|| ok(&answer))
    });
    let s = Session::start(&origin, server).await;

    let state = s.list().await;

    let list = &state.mr_lists[&s.project];
    assert_eq!(list.load, Load::Ready);
    let groups = list.groups.as_ref().unwrap();
    assert!(groups.more);
    let numbers = |mrs: &[Mr]| mrs.iter().map(|mr| mr.number).collect::<Vec<_>>();
    assert_eq!(numbers(&groups.review_requested), [482]);
    assert_eq!(numbers(&groups.mine), [475]);
    assert_eq!(
        numbers(&groups.open),
        (1000..1000 + LISTED).collect::<Vec<_>>()
    );
    assert_eq!(
        &*groups
            .open
            .iter()
            .find(|mr| mr.number == 1007)
            .unwrap()
            .author,
        "ghost"
    );
}

// E29 AC 52: each GraphQL error says what to do.
// GIVEN status 200 with a rate limit and 90 s to its reset; any error with no points left
// AND the errors saml_failure, INSUFFICIENT_SCOPES, FORBIDDEN, and NOT_FOUND with no repository
// WHEN the list is asked for, in each case
// THEN it fails with that error's text
#[tokio::test]
async fn graphql_errors_are_explained() {
    let (_dir, origin) = fixture();
    let nothing = json!({"requested": {"nodes": []}, "mine": {"nodes": []}, "repository": null});
    let sso =
        "The token lacks a permission: authorize it for the organization's single sign-on on HOST";
    let cases = [
        (
            true,
            Value::Null,
            json!({"type": "RATE_LIMITED", "message": "x"}),
            "HOST rate limit: try again in N s",
        ),
        (
            false,
            Value::Null,
            json!({"type": "RATE_LIMITED", "message": "x"}),
            "HOST rate limit: try again in 60 s",
        ),
        (
            false,
            Value::Null,
            json!({"message": "You have exceeded a secondary rate limit"}),
            "HOST rate limit: try again in 60 s",
        ),
        (
            true,
            Value::Null,
            json!({"message": "x"}),
            "HOST rate limit: try again in N s",
        ),
        (
            false,
            Value::Null,
            json!({"type": "FORBIDDEN", "extensions": {"saml_failure": true}, "message": "x"}),
            sso,
        ),
        (
            false,
            Value::Null,
            json!({"type": "INSUFFICIENT_SCOPES", "message": "x"}),
            "The token lacks a permission: rever needs the scope repo",
        ),
        (
            false,
            Value::Null,
            json!({"type": "FORBIDDEN", "message": "Resource not accessible by personal access token"}),
            "The token lacks a permission: rever needs Pull requests: Read",
        ),
        (
            false,
            Value::Null,
            json!({"type": "FORBIDDEN", "message": "acme forbids classic tokens"}),
            "HOST answered with an error: acme forbids classic tokens",
        ),
        (
            false,
            nothing,
            json!({"type": "NOT_FOUND", "message": "x"}),
            "acme/api isn't on HOST, or your account can't see it",
        ),
    ];

    for (spent, data, error, text) in cases {
        let body = json!({"data": data, "errors": [error]}).to_string();
        let server = server(&origin, move |request| {
            (request.path == GRAPHQL).then(|| {
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_secs();
                let reset = (now + RESET_SECS).to_string();
                let mut headers = vec![("Content-Type", "application/json")];
                if spent {
                    headers.push(("x-ratelimit-remaining", "0"));
                    headers.push(("x-ratelimit-reset", reset.as_str()));
                }
                reply(200, &headers, &body)
            })
        });
        let s = Session::start(&origin, server).await;

        let state = s.list().await;

        let Load::Failed(found) = &state.mr_lists[&s.project].load else {
            panic!("the list did not fail for {text}");
        };
        let expected = text.replace("HOST", s.host());
        match expected.split_once('N') {
            Some((before, after)) if spent => {
                let seconds: u64 = found
                    .strip_prefix(before)
                    .and_then(|rest| rest.strip_suffix(after))
                    .and_then(|seconds| seconds.parse().ok())
                    .unwrap_or_else(|| panic!("{found}"));
                assert!((LEAST_WAIT_SECS..=RESET_SECS).contains(&seconds), "{found}");
            }
            _ => assert_eq!(&**found, expected),
        }
    }
}

// E29 AC 52: another GraphQL error shows its message, cleaned and cut.
// GIVEN an error whose message is ESC [31m and 300 x
// WHEN the list is asked for
// THEN it fails with "HOST answered with an error: " and the message
// AND without a control character, with at most 200 characters of the message
#[tokio::test]
async fn an_unknown_graphql_error_is_cleaned() {
    let (_dir, origin) = fixture();
    let message = format!("\x1b[31m{}", "x".repeat(300));
    let answer = json!({"errors": [{"message": message}]});
    let server = server(&origin, move |request| {
        (request.path == GRAPHQL).then(|| ok(&answer))
    });
    let s = Session::start(&origin, server).await;

    let state = s.list().await;

    let Load::Failed(found) = &state.mr_lists[&s.project].load else {
        panic!("the list did not fail");
    };
    assert!(!found.chars().any(char::is_control), "{found:?}");
    let prefix = format!("{} answered with an error: ", s.host());
    let shown = found
        .strip_prefix(&prefix)
        .unwrap_or_else(|| panic!("{found}"));
    assert!(shown.contains("xxx"), "{found}");
    assert!(shown.chars().count() <= MESSAGE_LIMIT, "{found}");
}

// E29 AC 53: an answer of the API that refuses the pull request says why.
// GIVEN 404, a 301 to the repository's new address, and a fine-grained token's 403
// WHEN #482 is opened, with each for the pull request and for compare
// THEN it says it isn't in acme/api; that acme/api has moved; which permission it needs
// AND git fetched nothing
#[tokio::test]
async fn api_refusals_are_explained() {
    let (_dir, origin) = fixture();
    let missing = "#482 isn't in acme/api, or your account can't see it";
    let moved =
        "acme/api has moved: change the address of your git remote, then reopen the project";
    let denied = r#"{"message":"Resource not accessible by personal access token"}"#;
    let cases = [
        (PULL, 404, "", missing),
        (COMPARE, 404, "", missing),
        (PULL, 301, "pulls/482", moved),
        (COMPARE, 301, "compare/x", moved),
        (
            PULL,
            403,
            denied,
            "The token lacks a permission: rever needs Pull requests: Read",
        ),
        (
            COMPARE,
            403,
            denied,
            "The token lacks a permission: rever needs Contents: Read",
        ),
    ];

    for (broken, status, body, text) in cases {
        let url = Arc::new(OnceLock::<String>::new());
        let own = Arc::clone(&url);
        let server = server(&origin, move |request| {
            request.path.starts_with(broken).then(|| match status {
                301 => {
                    let location = format!("{}/api/v3/repositories/1/{body}", own.get().unwrap());
                    reply(status, &[("Location", location.as_str())], "")
                }
                _ => reply(status, &[], body),
            })
        });
        url.set(server.url.clone()).unwrap();
        let s = Session::start(&origin, server).await;

        assert_eq!(s.refusal().await, text, "{broken} {status}");
        assert!(!s.fetched(), "{broken} {status}");
    }
}

// E29 AC 53: git's refusals name the permission.
// GIVEN git's paths answer 401, then 403
// WHEN #482 is opened each time
// THEN it says "The token lacks a permission: rever needs Contents: Read"
#[tokio::test]
async fn git_refusals_name_contents() {
    let (_dir, origin) = fixture();
    for status in [401, 403] {
        let server = server(&origin, move |request| {
            request.path.starts_with(GIT).then(|| {
                reply(
                    status,
                    &[("WWW-Authenticate", r#"Basic realm="GitHub""#)],
                    "",
                )
            })
        });
        let s = Session::start(&origin, server).await;

        assert_eq!(
            s.refusal().await,
            "The token lacks a permission: rever needs Contents: Read",
            "{status}"
        );
    }
}

// E29 AC 53: a failed fetch says what GitHub meant.
// GIVEN a fetch that fails with "not our ref", with SAML SSO over https, and with SAML SSO over ssh
// WHEN #482 is opened each time
// THEN it says the commits are gone; to authorize the token; to authorize the ssh key
#[tokio::test]
async fn fetch_failures_are_explained() {
    let (_dir, origin) = fixture();
    let saml = "The acme organization has enabled or enforced SAML SSO.";
    let https: [&str; 2] = [
        &format!("remote: {saml}"),
        "fatal: unable to access the repository: The requested URL returned error: 403",
    ];
    let ssh: [&str; 2] = [
        &format!("ERROR: {saml}"),
        "fatal: Could not read from remote repository.",
    ];

    let s = Session::start(&origin, FakeGitLab::start(origin.github_answer(TOKEN))).await;
    fetch_fails(
        &s,
        &["fatal: remote error: upload-pack: not our ref 1111111"],
    );
    assert_eq!(
        s.refusal().await,
        format!("{} no longer has the commits of #482", s.host())
    );
    drop(s);

    let s = Session::start(&origin, FakeGitLab::start(origin.github_answer(TOKEN))).await;
    fetch_fails(&s, &https);
    assert_eq!(
        s.refusal().await,
        format!(
            "The token lacks a permission: authorize it for the organization's single sign-on on {}",
            s.host()
        )
    );
    drop(s);

    let s = Session::over_ssh(&origin, FakeGitLab::start(origin.github_answer(TOKEN))).await;
    fetch_fails(&s, &ssh);
    assert_eq!(
        s.refusal().await,
        format!(
            "Your ssh key isn't authorized for the organization's single sign-on on {}",
            s.host()
        )
    );
}

// E29 AC 54: a SHA that is not a SHA reaches neither git nor compare.
// GIVEN head.sha, base.sha or the merge base as "--upload-pack=x", "" or 39 digits
// WHEN #482 is opened
// THEN it fails with "HOST doesn't answer like GitHub"
// AND compare isn't asked for a bad head or base, and git saw nothing
#[tokio::test]
async fn a_hostile_sha_from_github_never_reaches_git() {
    let (_dir, origin) = fixture();
    let short = "a".repeat(39);

    for bad in ["--upload-pack=x", "", short.as_str()] {
        for field in ["head", "base", "merge_base_commit"] {
            let (head, base, bad) = (origin.head.clone(), origin.start.clone(), bad.to_string());
            let server = server(&origin, move |request| {
                if request.path == PULL {
                    let mut answer = pull(&base, &head);
                    if field != "merge_base_commit" {
                        answer[field]["sha"] = bad.as_str().into();
                    }
                    Some(ok(&answer))
                } else if request.path.starts_with(COMPARE) && field == "merge_base_commit" {
                    Some(ok(&json!({"merge_base_commit": {"sha": bad}})))
                } else {
                    None
                }
            });
            let s = Session::start(&origin, server).await;

            assert_eq!(
                s.refusal().await,
                format!("{} doesn't answer like GitHub", s.host()),
                "{field}"
            );
            let compared = s
                .api()
                .iter()
                .filter(|path| path.starts_with(COMPARE))
                .count();
            assert_eq!(
                compared,
                usize::from(field == "merge_base_commit"),
                "{field}"
            );
            assert!(!s.fetched(), "{field}");
            assert!(s.git_requests().is_empty(), "{field}");
        }
    }
}

// E29 AC 55: a target branch that moves is not a new push.
// GIVEN an open pull request
// WHEN GitHub answers another base.sha, with the same head and merge base, and a look runs
// THEN there is no notice of a new push
// AND the threads are ready
#[tokio::test]
async fn a_moved_target_branch_is_not_a_push() {
    let (_dir, origin) = fixture();
    let moved = Arc::new(AtomicBool::new(false));
    let switched = Arc::clone(&moved);
    let (base, head) = (origin.next_head.clone(), origin.head.clone());
    let server = server(&origin, move |request| {
        (request.path == PULL && switched.load(Ordering::SeqCst)).then(|| ok(&pull(&base, &head)))
    });
    let s = Session::start(&origin, server).await;
    let review_id = s.review_id().await;
    let diff_refs = current_review(&s.state()).unwrap().diff_refs.clone();

    moved.store(true, Ordering::SeqCst);
    let state = s.look(review_id).await;

    let asked = format!("{COMPARE}{}...{}", origin.next_head, origin.head);
    assert!(s.api().iter().any(|path| path.starts_with(&asked)));
    assert_eq!(state.newer, None);
    assert_eq!(current_review(&state).unwrap().diff_refs, diff_refs);
    assert_eq!(current_review(&state).unwrap().threads.load, Load::Ready);
}

// E29 AC 56: a push is noticed, and Refresh moves the drafts to the new lines.
// GIVEN an open pull request with a draft on line 2 of src/token.rs
// WHEN the author pushes and a look runs
// THEN the history is newer
// WHEN Refresh is sent
// THEN head_sha is the new head
// AND the draft is on line 3
#[tokio::test]
async fn a_push_to_a_pull_request_moves_drafts() {
    let (_dir, origin) = fixture();
    let s = Session::start(&origin, FakeGitLab::start(origin.github_answer(TOKEN))).await;
    let review_id = s.review_id().await;
    s.keep(review_id).await;

    origin.push();
    let state = s.look(review_id).await;

    assert_eq!(
        state.newer,
        Some(current_review(&state).unwrap().history.clone())
    );

    s.core.send(UiMsg::Refresh(review_id));
    let line = LineRef {
        side: LineSide::New,
        line: 3,
    };
    let moved = Anchor::Line {
        path: "src/token.rs".into(),
        start: line,
        end: line,
    };
    let state = wait_for(&s.core, |state| {
        current_review(state).is_some_and(|review| {
            review.load == Load::Ready
                && review
                    .diff_refs
                    .as_ref()
                    .is_some_and(|refs| *refs.head_sha == *origin.next_head)
                && review.drafts.iter().any(|draft| draft.anchor == moved)
        })
    })
    .await;
    assert!(!current_review(&state).unwrap().drafts[0].outdated);
}

// E29 AC 58: a long description is cut and points to GitHub.
// GIVEN a body of 300 KB
// WHEN #482 is opened
// THEN the description ends with "Cut here: the rest is on GitHub"
#[tokio::test]
async fn a_long_body_is_cut() {
    let (_dir, origin) = fixture();
    let mut answer = pull(&origin.start, &origin.head);
    answer["body"] = "d".repeat(BIG_BODY).into();
    let server = server(&origin, move |request| {
        (request.path == PULL).then(|| ok(&answer))
    });
    let s = Session::start(&origin, server).await;

    let state = s.open_mr(482).await;

    let review = current_review(&state).unwrap();
    assert_eq!(review.load, Load::Ready);
    let description = &review.mr.as_ref().unwrap().description;
    assert!(description.ends_with("Cut here: the rest is on GitHub"));
}

// E29 AC 59: a cancelled open doesn't kill gh.
// GIVEN no stored token, and a gh that takes a second
// WHEN #482 is opened, and the uncommitted changes once gh has started
// THEN gh ends on its own
#[tokio::test]
async fn gh_is_not_killed_by_a_cancel() {
    let (_dir, origin) = fixture();
    let sandbox = sandbox();
    let started = sandbox.path().join("started");
    let done = sandbox.path().join("done");
    fake_gh(
        &sandbox.path().join("bin"),
        &format!(
            ": > '{}'\nsleep 1\n: > '{}'\necho {TOKEN}",
            started.display(),
            done.display()
        ),
    );
    let s = Session::start_in(
        sandbox,
        &origin,
        FakeGitLab::start(origin.github_answer(TOKEN)),
        false,
        "forge = \"github\"\n",
        "",
    )
    .await;

    s.core.send(UiMsg::OpenMr(s.project, "#482".to_string()));
    until(|| started.exists()).await;
    s.core
        .send(UiMsg::OpenReview(s.project, Target::WorkingTree));

    until(|| done.exists()).await;
}

// E29 AC 62: drafts saved before the forge was known are still found.
// GIVEN a drafts file of !482 written by hand, named by its target without the forge
// WHEN the merge request of the fake GitLab opens
// THEN its draft is there
#[tokio::test]
async fn drafts_of_a_merge_request_keep_their_file() {
    let (_dir, origin) = fixture();
    let s = Session::start_in(
        sandbox(),
        &origin,
        FakeGitLab::start(origin.answer(GITLAB_TOKEN)),
        false,
        "",
        GITLAB_TOKEN,
    )
    .await;
    let state = s.state();
    let repo = state
        .projects
        .iter()
        .find_map(|project| match &project.load {
            ProjectLoad::Ready(repo) => Some(Arc::clone(&repo.path)),
            _ => None,
        })
        .unwrap();
    let target = format!("mr {}/acme/api!482", s.host());
    let mut name = repo.as_os_str().as_encoded_bytes().to_vec();
    name.push(0);
    name.extend(target.as_bytes());
    let reviews = s.sandbox.path().join("state/reviews");
    fs::create_dir_all(&reviews).unwrap();
    let draft = json!({
        "anchor": {"file": {"path": "src/log.rs"}},
        "quote": "",
        "body": "Kept from before",
    });
    fs::write(
        reviews.join(format!("{:016x}.json", fnv1a(&name))),
        json!({"repo": repo.to_string_lossy(), "target": target, "drafts": [draft]}).to_string(),
    )
    .unwrap();

    s.core.send(UiMsg::OpenMr(s.project, "!482".to_string()));
    let state = wait_for(&s.core, |state| {
        current_review(state).is_some_and(|review| {
            matches!(review.target, Target::Mr { .. }) && review.stored == Stored::Loaded
        })
    })
    .await;

    let drafts = &current_review(&state).unwrap().drafts;
    assert_eq!(drafts.len(), 1);
    assert_eq!(&*drafts[0].body, "Kept from before");
}
