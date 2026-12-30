#![cfg(unix)]

use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};

use rever_core::{
    Anchor, Core, CoreConfig, DiffRefs, DraftInput, Load, ProjectId, ProjectLoad, Repo, Review,
    Source, State, Stored, Target, UiMsg,
};
use rever_testkit::{Answer, FakeGitLab, MrOrigin, build_mr_origin, own_git, remote_pair, tls_ca};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::time::{sleep, timeout};
use tracing::Level;

const WAIT_SECS: u64 = 15;
const POLL_MS: u64 = 10;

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
    core: Core,
    project: ProjectId,
}

impl Session {
    async fn start(origin: &MrOrigin, server: FakeGitLab, ssh: bool, token: bool) -> Session {
        Session::start_in(sandbox(), origin, server, ssh, token, None).await
    }

    async fn start_in(
        sandbox: TempDir,
        origin: &MrOrigin,
        server: FakeGitLab,
        ssh: bool,
        token: bool,
        ca: Option<&Path>,
    ) -> Session {
        if ssh {
            origin.use_ssh();
        } else {
            origin.set_origin(&format!("{}/acme/api.git", server.url));
        }
        account(sandbox.path(), &server.url, token);
        if let Some(ca) = ca {
            let settings = sandbox.path().join("config/settings.toml");
            let text = fs::read_to_string(&settings).unwrap();
            fs::write(&settings, format!("{text}ca = \"{}\"\n", ca.display())).unwrap();
        }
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

    fn fetched(&self) -> bool {
        fs::read_to_string(self.bin().join("log")).is_ok_and(|log| {
            log.lines()
                .any(|line| line.split_whitespace().any(|word| word == "fetch"))
        })
    }

    async fn open_mr(&self, number: u64) -> Arc<State> {
        self.core
            .send(UiMsg::OpenMr(self.project, format!("!{number}")));
        wait_for(&self.core, |state| {
            current_review(state).is_some_and(|review| {
                matches!(&review.target, Target::Mr { number: found, .. } if *found == number)
                    && !matches!(review.load, Load::Loading { .. })
            })
        })
        .await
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

    async fn refusal(&self, number: u64) -> String {
        let state = self.open_mr(number).await;
        failed(&state)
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

fn account(sandbox: &Path, url: &str, token: bool) {
    fs::create_dir_all(sandbox.join("config")).unwrap();
    fs::write(
        sandbox.join("config/settings.toml"),
        format!("[[accounts]]\nurl = \"{url}\"\n"),
    )
    .unwrap();
    if token {
        fs::create_dir_all(sandbox.join("state")).unwrap();
        fs::write(
            sandbox.join("state/tokens.json"),
            format!("{{\"{url}\":\"glpat-e14-secret\"}}"),
        )
        .unwrap();
    }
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

fn opened(diff_refs: Value) -> Answer {
    reply(
        200,
        &[("Content-Type", "application/json")],
        &json!({"iid": 482, "state": "opened", "diff_refs": diff_refs}).to_string(),
    )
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

async fn open_repo(core: &Core, path: &Path) -> Arc<Repo> {
    core.send(UiMsg::OpenProject(Source::Local {
        path: path.to_path_buf(),
    }));
    let state = wait_for(core, |state| {
        state
            .projects
            .iter()
            .any(|project| matches!(project.load, ProjectLoad::Ready(_)))
    })
    .await;
    let ProjectLoad::Ready(repo) = &state.projects[0].load else {
        panic!("the project did not open");
    };
    Arc::clone(repo)
}

fn current_review(state: &State) -> Option<&Arc<Review>> {
    state
        .reviews
        .values()
        .find(|review| Some(review.project_id) == state.active_project_id)
}

fn failed(state: &State) -> String {
    match &current_review(state).unwrap().load {
        Load::Failed(text) => text.to_string(),
        load => panic!("the review did not fail: {load:?}"),
    }
}

fn all_text(dir: &Path) -> String {
    let Ok(entries) = fs::read_dir(dir) else {
        return String::new();
    };
    entries
        .flatten()
        .map(|entry| {
            let path = entry.path();
            if path.is_dir() {
                all_text(&path)
            } else {
                fs::read_to_string(path).unwrap_or_default()
            }
        })
        .collect()
}

async fn wait_saved(dir: &Path, text: &str) {
    timeout(Duration::from_secs(WAIT_SECS), async {
        while !all_text(dir).contains(text) {
            sleep(Duration::from_millis(POLL_MS)).await;
        }
    })
    .await
    .unwrap();
}

// An MR opens over http with its files, commits, refs and the token.
// GIVEN origin S/acme/api.git and !482
// WHEN the MR is opened
// THEN the review is Ready
// AND its files are src/log.rs and src/token.rs
// AND its commits are Log every refresh, then Retry a failed refresh
// AND diff_refs is base and head
// AND the server saw /api/v4/projects/acme%2Fapi/merge_requests/482 with Bearer glpat-e14-secret
// AND each request under /acme/api.git/ had no Authorization or exactly Basic b2F1dGgyOmdscGF0LWUxNC1zZWNyZXQ=
// AND at least one had it
#[tokio::test]
async fn an_mr_opens_over_http() {
    let (_dir, origin) = fixture();
    let s = Session::start(
        &origin,
        FakeGitLab::start(origin.answer("glpat-e14-secret")),
        false,
        true,
    )
    .await;

    let state = s.open_mr(482).await;
    let review = current_review(&state).unwrap();
    assert_eq!(review.load, Load::Ready);
    let files: Vec<&str> = review.files.iter().map(|file| &*file.new_path).collect();
    assert_eq!(files, ["src/log.rs", "src/token.rs"]);
    let subjects: Vec<&str> = review
        .commits
        .iter()
        .map(|commit| &*commit.subject)
        .collect();
    assert_eq!(subjects, ["Log every refresh", "Retry a failed refresh"]);
    assert_eq!(
        review.diff_refs,
        Some(DiffRefs {
            base_sha: origin.base.as_str().into(),
            start_sha: origin.start.as_str().into(),
            head_sha: origin.head.as_str().into(),
        })
    );

    let requests = s.server.requests();
    assert!(requests.iter().any(|request| {
        request.path == "/api/v4/projects/acme%2Fapi/merge_requests/482"
            && request.authorization.as_deref() == Some("Bearer glpat-e14-secret")
    }));
    let git_requests: Vec<_> = requests
        .iter()
        .filter(|request| request.path.starts_with("/acme/api.git/"))
        .collect();
    let basic = Some("Basic b2F1dGgyOmdscGF0LWUxNC1zZWNyZXQ=");
    assert!(git_requests.iter().all(|request| {
        request.authorization.is_none() || request.authorization.as_deref() == basic
    }));
    assert!(
        git_requests
            .iter()
            .any(|request| request.authorization.as_deref() == basic)
    );
    assert!(s.fetched());
}

// Opening an MR writes only its head ref.
// GIVEN the MR !482 opens over http
// WHEN the MR is opened
// THEN git for-each-ref differs from before only by refs/rever/mr/482/head = head, with no tag wip
// AND .git/config, git status and .git/index are the same
// AND there is no .git/FETCH_HEAD
#[tokio::test]
async fn only_the_mr_ref_is_written() {
    let (_dir, origin) = fixture();
    let s = Session::start(
        &origin,
        FakeGitLab::start(origin.answer("glpat-e14-secret")),
        false,
        true,
    )
    .await;
    let sandbox = s.sandbox.path();
    let repo = origin.repo.as_path();
    let refs_format = "--format=%(objectname) %(refname)";
    let refs_before = git(sandbox, repo, &["for-each-ref", refs_format]);
    let status_before = git(sandbox, repo, &["status"]);
    let index_before = fs::read(repo.join(".git/index")).unwrap();
    let config_before = fs::read(repo.join(".git/config")).unwrap();

    let state = s.open_mr(482).await;
    assert_eq!(current_review(&state).unwrap().load, Load::Ready);

    let mut expected: Vec<String> = refs_before.lines().map(String::from).collect();
    expected.push(format!("{} refs/rever/mr/482/head", origin.head));
    expected.sort();
    let mut actual: Vec<String> = git(sandbox, repo, &["for-each-ref", refs_format])
        .lines()
        .map(String::from)
        .collect();
    actual.sort();
    assert_eq!(actual, expected);
    assert_eq!(git(sandbox, repo, &["status"]), status_before);
    assert_eq!(fs::read(repo.join(".git/index")).unwrap(), index_before);
    assert_eq!(fs::read(repo.join(".git/config")).unwrap(), config_before);
    assert!(!repo.join(".git/FETCH_HEAD").exists());
}

// A merged MR opens over ssh, without a request to git over http.
// GIVEN origin over ssh and !471, merged, whose head ref is gone
// WHEN the MR is opened
// THEN the review is Ready
// AND its commit is Drop legacy session store
// AND its file is src/session.rs
// AND the server saw no path under /acme/api.git/
#[tokio::test]
async fn a_merged_mr_opens_over_ssh() {
    let (_dir, origin) = fixture();
    let s = Session::start(
        &origin,
        FakeGitLab::start(origin.answer("glpat-e14-secret")),
        true,
        true,
    )
    .await;

    let state = s.open_mr(471).await;
    let review = current_review(&state).unwrap();
    assert_eq!(review.load, Load::Ready);
    let subjects: Vec<&str> = review
        .commits
        .iter()
        .map(|commit| &*commit.subject)
        .collect();
    assert_eq!(subjects, ["Drop legacy session store"]);
    let files: Vec<&str> = review.files.iter().map(|file| &*file.new_path).collect();
    assert_eq!(files, ["src/session.rs"]);
    assert!(
        s.server
            .requests()
            .iter()
            .all(|request| !request.path.starts_with("/acme/api.git/"))
    );
}

// The fetch of an MR runs like a push: no lazy fetch, no token, batch ssh.
// GIVEN origin over ssh, and before-fetch writes its environment to a file
// WHEN !482 is opened
// THEN the review is Ready
// AND the environment has no GIT_NO_LAZY_FETCH and no REVER_TOKEN
// AND GIT_SSH_COMMAND ends with " -o BatchMode=yes"
#[tokio::test]
async fn the_fetch_runs_like_a_push() {
    let (_dir, origin) = fixture();
    let s = Session::start(
        &origin,
        FakeGitLab::start(origin.answer("glpat-e14-secret")),
        true,
        true,
    )
    .await;
    let env_file = s.sandbox.path().join("env.txt");
    script(
        &s.bin().join("before-fetch"),
        &format!("env > '{}'", env_file.display()),
    );

    let state = s.open_mr(482).await;
    assert_eq!(current_review(&state).unwrap().load, Load::Ready);
    let dump = fs::read_to_string(&env_file).unwrap();
    assert!(
        !dump
            .lines()
            .any(|line| line.starts_with("GIT_NO_LAZY_FETCH="))
    );
    assert!(!dump.lines().any(|line| line.starts_with("REVER_TOKEN=")));
    assert!(dump.lines().any(|line| {
        line.starts_with("GIT_SSH_COMMAND=") && line.ends_with(" -o BatchMode=yes")
    }));
}

// Each refusal of the forge says what to do.
// GIVEN a wrong token; no token in tokens.json; !999; a 403 insufficient_granular_scope; a 301 to S/api/v4/projects/7/merge_requests/482; "diff_refs":null; a 503
// WHEN the MR is opened, in each case
// THEN the review fails with "HOST rejected the token: it is wrong, expired or revoked"
// AND with "No token for HOST: connect again with one"
// AND with "!999 isn't in acme/api, or your account can't see it"
// AND with "The token lacks a permission: rever needs Merge Request: Read"
// AND with "acme/api has moved: change the address of your git remote, then reopen the project"
// AND with "HOST has no diff for !482 yet: try again in a moment"
// AND with "HOST answered with error 503"
// AND own_git's log has no fetch
#[tokio::test]
async fn answers_are_explained() {
    let (_dir, origin) = fixture();

    let s = Session::start(
        &origin,
        FakeGitLab::start(origin.answer("glpat-e14-other")),
        false,
        true,
    )
    .await;
    assert_eq!(
        s.refusal(482).await,
        format!(
            "{} rejected the token: it is wrong, expired or revoked",
            s.host()
        )
    );
    assert!(!s.fetched());
    drop(s);

    let s = Session::start(
        &origin,
        FakeGitLab::start(origin.answer("glpat-e14-secret")),
        false,
        false,
    )
    .await;
    assert_eq!(
        s.refusal(482).await,
        format!("No token for {}: connect again with one", s.host())
    );
    assert!(!s.fetched());
    drop(s);

    let s = Session::start(
        &origin,
        FakeGitLab::start(origin.answer("glpat-e14-secret")),
        false,
        true,
    )
    .await;
    assert_eq!(
        s.refusal(999).await,
        "!999 isn't in acme/api, or your account can't see it"
    );
    assert!(!s.fetched());
    drop(s);

    let answer = origin.answer("glpat-e14-secret");
    let server = FakeGitLab::start(move |request| match request.path.as_str() {
        "/api/v4/projects/acme%2Fapi/merge_requests/482" => {
            reply(403, &[], r#"{"error":"insufficient_granular_scope"}"#)
        }
        _ => answer(request),
    });
    let s = Session::start(&origin, server, false, true).await;
    assert_eq!(
        s.refusal(482).await,
        "The token lacks a permission: rever needs Merge Request: Read"
    );
    assert!(!s.fetched());
    drop(s);

    let own: Arc<OnceLock<String>> = Arc::new(OnceLock::new());
    let seen = Arc::clone(&own);
    let answer = origin.answer("glpat-e14-secret");
    let server = FakeGitLab::start(move |request| match request.path.as_str() {
        "/api/v4/projects/acme%2Fapi/merge_requests/482" => {
            let location = format!(
                "{}/api/v4/projects/7/merge_requests/482",
                seen.get().unwrap()
            );
            reply(301, &[("Location", location.as_str())], "")
        }
        _ => answer(request),
    });
    own.set(server.url.clone()).unwrap();
    let s = Session::start(&origin, server, false, true).await;
    assert_eq!(
        s.refusal(482).await,
        "acme/api has moved: change the address of your git remote, then reopen the project"
    );
    assert!(!s.fetched());
    drop(s);

    let answer = origin.answer("glpat-e14-secret");
    let server = FakeGitLab::start(move |request| match request.path.as_str() {
        "/api/v4/projects/acme%2Fapi/merge_requests/482" => opened(Value::Null),
        _ => answer(request),
    });
    let s = Session::start(&origin, server, false, true).await;
    assert_eq!(
        s.refusal(482).await,
        format!(
            "{} has no diff for !482 yet: try again in a moment",
            s.host()
        )
    );
    assert!(!s.fetched());
    drop(s);

    let answer = origin.answer("glpat-e14-secret");
    let server = FakeGitLab::start(move |request| match request.path.as_str() {
        "/api/v4/projects/acme%2Fapi/merge_requests/482" => reply(503, &[], ""),
        _ => answer(request),
    });
    let s = Session::start(&origin, server, false, true).await;
    assert_eq!(
        s.refusal(482).await,
        format!("{} answered with error 503", s.host())
    );
    assert!(!s.fetched());
}

// A base or head sha that is not a sha stops the open before git runs.
// GIVEN the API names base_sha, then head_sha, each once as --upload-pack=touch x and once as 40 hex digits and a newline
// WHEN !482 is opened
// THEN the review fails with "HOST doesn't answer like GitLab"
// AND no fetch is in the log
// Added 2026-12-24 (E15, step 1): start_sha is named the same two ways, with the same result
#[tokio::test]
async fn a_hostile_sha_never_reaches_git() {
    let (_dir, origin) = fixture();
    let hex = format!("{}\n", "a".repeat(40));
    let option = "--upload-pack=touch x".to_string();
    let (good_base, good_head) = (&origin.base, &origin.head);
    for (base, start, head) in [
        (&option, good_base, good_head),
        (&hex, good_base, good_head),
        (good_base, &option, good_head),
        (good_base, &hex, good_head),
        (good_base, good_base, &option),
        (good_base, good_base, &hex),
    ] {
        let answer = origin.answer("glpat-e14-secret");
        let (base, start, head) = (base.clone(), start.clone(), head.clone());
        let server = FakeGitLab::start(move |request| match request.path.as_str() {
            "/api/v4/projects/acme%2Fapi/merge_requests/482" => {
                opened(json!({"base_sha": base, "start_sha": start, "head_sha": head}))
            }
            _ => answer(request),
        });
        let s = Session::start(&origin, server, false, true).await;
        assert_eq!(
            s.refusal(482).await,
            format!("{} doesn't answer like GitLab", s.host())
        );
        assert!(!s.fetched());
    }
}

// An ssh failure says its reason, and a commit that is gone says so.
// GIVEN origin over ssh, and before-fetch prints a reason, then "fatal: Could not read from remote repository.", to stderr and exits 128
// WHEN !482 is opened, for each reason
// THEN "HOST refused your ssh key. Check ssh-agent, then retry" for "git@127.0.0.1: Permission denied (publickey)."
// AND "This server's ssh key isn't trusted yet. Connect once with ssh in a terminal, then retry" for "Host key verification failed."
// AND "This server's ssh key has changed. Find out why before you connect again" when ssh warns of that before the same line
// AND "git: ssh: connect to host 127.0.0.1 port 22: Connection timed out"
// AND "git: remote: ERROR: The project you were looking for could not be found" for GitLab's remote box
// AND "HOST no longer has the commits of !482" without before-fetch, when the API names 40 times 1 as head
#[tokio::test]
async fn ssh_failures_are_explained() {
    let (_dir, origin) = fixture();
    let fatal = "fatal: Could not read from remote repository.";

    let s = Session::start(
        &origin,
        FakeGitLab::start(origin.answer("glpat-e14-secret")),
        true,
        true,
    )
    .await;
    fetch_fails(
        &s,
        &["git@127.0.0.1: Permission denied (publickey).", fatal],
    );
    assert_eq!(
        s.refusal(482).await,
        format!(
            "{} refused your ssh key. Check ssh-agent, then retry",
            s.host()
        )
    );
    drop(s);

    let s = Session::start(
        &origin,
        FakeGitLab::start(origin.answer("glpat-e14-secret")),
        true,
        true,
    )
    .await;
    fetch_fails(&s, &["Host key verification failed.", fatal]);
    assert_eq!(
        s.refusal(482).await,
        "This server's ssh key isn't trusted yet. Connect once with ssh in a terminal, then retry"
    );
    drop(s);

    let s = Session::start(
        &origin,
        FakeGitLab::start(origin.answer("glpat-e14-secret")),
        true,
        true,
    )
    .await;
    fetch_fails(
        &s,
        &[
            "@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @",
            "Host key verification failed.",
            fatal,
        ],
    );
    assert_eq!(
        s.refusal(482).await,
        "This server's ssh key has changed. Find out why before you connect again"
    );
    drop(s);

    let s = Session::start(
        &origin,
        FakeGitLab::start(origin.answer("glpat-e14-secret")),
        true,
        true,
    )
    .await;
    fetch_fails(
        &s,
        &[
            "ssh: connect to host 127.0.0.1 port 22: Connection timed out",
            fatal,
        ],
    );
    assert_eq!(
        s.refusal(482).await,
        "git: ssh: connect to host 127.0.0.1 port 22: Connection timed out"
    );
    drop(s);

    let s = Session::start(
        &origin,
        FakeGitLab::start(origin.answer("glpat-e14-secret")),
        true,
        true,
    )
    .await;
    fetch_fails(
        &s,
        &[
            "remote: ",
            "remote: ========",
            "remote: ERROR: The project you were looking for could not be found",
            "remote: ========",
            "remote: ",
            fatal,
        ],
    );
    assert_eq!(
        s.refusal(482).await,
        "git: remote: ERROR: The project you were looking for could not be found"
    );
    drop(s);

    let head = "1".repeat(40);
    let base = origin.base.clone();
    let answer = origin.answer("glpat-e14-secret");
    let server = FakeGitLab::start(move |request| match request.path.as_str() {
        "/api/v4/projects/acme%2Fapi/merge_requests/482" => {
            opened(json!({"base_sha": base, "start_sha": base, "head_sha": head}))
        }
        _ => answer(request),
    });
    let s = Session::start(&origin, server, true, true).await;
    assert_eq!(
        s.refusal(482).await,
        format!("{} no longer has the commits of !482", s.host())
    );
}

// Hooks in the user's repository never run for an MR open.
// GIVEN .git/hooks/reference-transaction writes a file
// AND so does a hook that .git/config defines for reference-transaction and switches on
// WHEN !482 is opened
// THEN the review is Ready
// AND neither file is there
#[tokio::test]
async fn hooks_stay_off() {
    let (_dir, origin) = fixture();
    let s = Session::start(
        &origin,
        FakeGitLab::start(origin.answer("glpat-e14-secret")),
        false,
        true,
    )
    .await;
    let marker = s.sandbox.path().join("hook-ran");
    script(
        &origin.repo.join(".git/hooks/reference-transaction"),
        &format!("touch '{}'", marker.display()),
    );
    let config_marker = s.sandbox.path().join("config-hook-ran");
    let command = format!("touch '{}'", config_marker.display());
    for (key, value) in [
        ("hook.x.command", command.as_str()),
        ("hook.x.event", "reference-transaction"),
        ("hook.reference-transaction.enabled", "true"),
    ] {
        git(s.sandbox.path(), &origin.repo, &["config", key, value]);
    }

    let state = s.open_mr(482).await;
    assert_eq!(current_review(&state).unwrap().load, Load::Ready);
    assert!(!marker.exists());
    assert!(!config_marker.exists());
}

// The token goes only to its own server, never to git's other server.
// GIVEN the project is open, and git's URL for S is rewritten to a second server S2 that answers 401 with Basic realm="GitLab"
// WHEN !482 is opened
// THEN the review fails with "git: fatal: could not read Username for 'S2': terminal prompts disabled"
// AND S2 saw a request and none had Authorization
#[tokio::test]
async fn the_token_goes_only_to_its_server() {
    let (_dir, origin) = fixture();
    let second =
        FakeGitLab::start(|_| reply(401, &[("WWW-Authenticate", r#"Basic realm="GitLab""#)], ""));
    let s = Session::start(
        &origin,
        FakeGitLab::start(origin.answer("glpat-e14-secret")),
        false,
        true,
    )
    .await;
    let key = format!("url.{}/.insteadOf", second.url);
    let value = format!("{}/", s.server.url);
    git(s.sandbox.path(), &origin.repo, &["config", &key, &value]);

    assert_eq!(
        s.refusal(482).await,
        format!(
            "git: fatal: could not read Username for '{}': terminal prompts disabled",
            second.url
        )
    );
    let requests = second.requests();
    assert!(!requests.is_empty());
    assert!(
        requests
            .iter()
            .all(|request| request.authorization.is_none())
    );
}

// The token stays out of git's config, the environment, the log and the state.
// GIVEN the MR !482 opens over http with credential helpers in .git/config that write to FILE, and before-diff writing its environment to a file, and a TRACE log
// WHEN the MR is opened
// THEN the token and its Basic form are in none of: own_git's log, .git/config, the environment file, rever's log, format!("{state:?}")
// AND FILE does not exist
#[tokio::test]
async fn the_token_stays_out_of_sight() {
    let buffer = Buffer::default();
    let writer = buffer.clone();
    tracing_subscriber::fmt()
        .with_max_level(Level::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .init();

    let (_dir, origin) = fixture();
    let s = Session::start(
        &origin,
        FakeGitLab::start(origin.answer("glpat-e14-secret")),
        false,
        true,
    )
    .await;
    let sandbox = s.sandbox.path();
    let helper = sandbox.join("helper.txt");
    let env_file = sandbox.join("env.txt");
    let helper_command = format!("!f() {{ cat >> {}; }}; f", helper.display());
    let server_key = format!("credential.{}.helper", s.server.url);
    git(
        sandbox,
        &origin.repo,
        &["config", "credential.helper", &helper_command],
    );
    git(
        sandbox,
        &origin.repo,
        &["config", &server_key, &helper_command],
    );
    script(
        &s.bin().join("before-diff"),
        &format!("env > '{}'", env_file.display()),
    );

    let state = s.open_mr(482).await;
    assert_eq!(current_review(&state).unwrap().load, Load::Ready);

    let texts = [
        fs::read_to_string(s.bin().join("log")).unwrap(),
        fs::read_to_string(origin.repo.join(".git/config")).unwrap(),
        fs::read_to_string(&env_file).unwrap(),
        String::from_utf8_lossy(&buffer.0.lock().unwrap()).into_owned(),
        format!("{state:?}"),
    ];
    for text in &texts {
        assert!(!text.contains("glpat-e14-secret"));
        assert!(!text.contains("b2F1dGgyOmdscGF0LWUxNC1zZWNyZXQ="));
    }
    assert!(!helper.exists());
}

// Git's paths that refuse the token say the token lacks Code access.
// GIVEN the API answers, and git's paths give 401 always, then 403
// WHEN !482 is opened each time
// THEN each review fails with "The token lacks a permission: rever needs Code: Download"
#[tokio::test]
async fn a_token_without_code_access() {
    let (_dir, origin) = fixture();
    for status in [401, 403] {
        let answer = origin.answer("glpat-e14-secret");
        let server = FakeGitLab::start(move |request| {
            if request.path.starts_with("/acme/api.git/") {
                reply(
                    status,
                    &[("WWW-Authenticate", r#"Basic realm="GitLab""#)],
                    "",
                )
            } else {
                answer(request)
            }
        });
        let s = Session::start(&origin, server, false, true).await;
        assert_eq!(
            s.refusal(482).await,
            "The token lacks a permission: rever needs Code: Download"
        );
    }
}

// Git follows no redirect of the MR's remote.
// GIVEN git's paths give 302 to a second server
// WHEN !482 is opened
// THEN the review fails with a text ending in "The requested URL returned error: 302"
// AND the second server saw nothing
#[tokio::test]
async fn git_follows_no_redirect() {
    let (_dir, origin) = fixture();
    let second = FakeGitLab::start(|_| reply(200, &[], ""));
    let elsewhere = second.url.clone();
    let answer = origin.answer("glpat-e14-secret");
    let server = FakeGitLab::start(move |request| {
        if request.path.starts_with("/acme/api.git/") {
            let location = format!("{elsewhere}{}", request.path);
            reply(302, &[("Location", location.as_str())], "")
        } else {
            answer(request)
        }
    });
    let s = Session::start(&origin, server, false, true).await;

    let text = s.refusal(482).await;
    assert!(text.ends_with("The requested URL returned error: 302"));
    assert!(second.requests().is_empty());
}

// A proxy set in git's config does not reach a loopback server.
// GIVEN http.proxy is http://127.0.0.1:1 in the repository's config
// WHEN !482 is opened
// THEN the review is Ready
#[tokio::test]
async fn loopback_skips_the_proxy() {
    let (_dir, origin) = fixture();
    let s = Session::start(
        &origin,
        FakeGitLab::start(origin.answer("glpat-e14-secret")),
        false,
        true,
    )
    .await;
    git(
        s.sandbox.path(),
        &origin.repo,
        &["config", "http.proxy", "http://127.0.0.1:1"],
    );

    let state = s.open_mr(482).await;
    assert_eq!(current_review(&state).unwrap().load, Load::Ready);
}

// Remotes are read without their secrets or partial-clone settings.
// GIVEN origin https://ada:pw-e14@h.example/a/b.git with partialclonefilter blob:none, and a remote half with only its fetch line
// WHEN the project is opened
// THEN remotes is one entry: origin, https://h.example/a/b.git
// AND the state's debug text has no pw-e14
#[tokio::test]
async fn remotes_are_read() {
    let (repo, _) = remote_pair();
    let sandbox = sandbox();
    git(
        sandbox.path(),
        repo.path(),
        &[
            "remote",
            "set-url",
            "origin",
            "https://ada:pw-e14@h.example/a/b.git",
        ],
    );
    git(
        sandbox.path(),
        repo.path(),
        &["config", "remote.origin.partialclonefilter", "blob:none"],
    );
    git(
        sandbox.path(),
        repo.path(),
        &[
            "config",
            "remote.half.fetch",
            "+refs/heads/*:refs/remotes/half/*",
        ],
    );
    let core = Core::start(config(sandbox.path())).unwrap();

    let loaded = open_repo(&core, repo.path()).await;
    assert_eq!(loaded.remotes.len(), 1);
    assert_eq!(&*loaded.remotes[0].name, "origin");
    assert_eq!(&*loaded.remotes[0].url, "https://h.example/a/b.git");
    assert!(!format!("{:?}", core.state().borrow()).contains("pw-e14"));
    core.shutdown();
}

// A remote list that fails still opens the project, with no remotes.
// GIVEN before-remote exits 1
// WHEN the project is opened
// THEN the project is Ready
// AND remotes is empty
#[tokio::test]
async fn a_failing_remote_list_opens_the_project() {
    let (repo, _) = remote_pair();
    let sandbox = sandbox();
    script(&sandbox.path().join("bin/before-remote"), "exit 1");
    let core = Core::start(config(sandbox.path())).unwrap();

    let loaded = open_repo(&core, repo.path()).await;
    assert!(loaded.remotes.is_empty());
    core.shutdown();
}

// Drafts are kept per MR: one MR's drafts do not show on another.
// GIVEN a draft on src/log.rs saved on !482, then !471 opened
// WHEN !482 is opened again
// THEN !471 has no drafts
// AND !482 has the draft
#[tokio::test]
async fn drafts_belong_to_one_mr() {
    let (_dir, origin) = fixture();
    let s = Session::start(
        &origin,
        FakeGitLab::start(origin.answer("glpat-e14-secret")),
        false,
        true,
    )
    .await;
    let state = s.open_mr(482).await;
    let review_id = current_review(&state).unwrap().review_id;
    wait_for(&s.core, |state| {
        current_review(state).is_some_and(|review| review.stored == Stored::Loaded)
    })
    .await;
    s.core.send(UiMsg::SaveDraft(
        review_id,
        DraftInput {
            draft_id: None,
            anchor: Anchor::File {
                path: "src/log.rs".into(),
            },
            quote: "".into(),
            body: "Keep the log".into(),
            at: None,
        },
    ));
    wait_saved(&s.sandbox.path().join("state"), "Keep the log").await;

    s.open_mr(471).await;
    let state = wait_for(&s.core, |state| {
        current_review(state).is_some_and(|review| {
            review.stored == Stored::Loaded
                && matches!(review.target, Target::Mr { number: 471, .. })
        })
    })
    .await;
    assert!(current_review(&state).unwrap().drafts.is_empty());

    s.open_mr(482).await;
    let state = wait_for(&s.core, |state| {
        current_review(state).is_some_and(|review| {
            review.stored == Stored::Loaded
                && matches!(review.target, Target::Mr { number: 482, .. })
                && !review.drafts.is_empty()
        })
    })
    .await;
    let drafts = &current_review(&state).unwrap().drafts;
    assert_eq!(drafts.len(), 1);
    assert_eq!(&*drafts[0].body, "Keep the log");
}

// AC 40
// GIVEN the fixture's lists, with the user's id 7
// WHEN the list is asked for
// THEN review_requested is 482, mine 475, open 468 and more is false
// AND the server saw exactly /api/v4/user and the three lists, one with reviewer_id=7
#[tokio::test]
async fn the_three_groups_are_asked_for() {
    let (_dir, origin) = fixture();
    let s = Session::start(
        &origin,
        FakeGitLab::start(origin.answer("glpat-e14-secret")),
        false,
        true,
    )
    .await;

    let state = s.list().await;

    let list = &state.mr_lists[&s.project];
    assert_eq!(list.load, Load::Ready);
    let groups = list.groups.as_ref().unwrap();
    let numbers = [&groups.review_requested, &groups.mine, &groups.open]
        .map(|group| group.iter().map(|mr| mr.number).collect::<Vec<_>>());
    assert_eq!(numbers, [vec![482], vec![475], vec![468]]);
    assert!(!groups.more);

    let all =
        "/api/v4/projects/acme%2Fapi/merge_requests?state=opened&order_by=updated_at&per_page=100";
    let mut expected = vec![
        "/api/v4/user".to_string(),
        format!("{all}&reviewer_id=7"),
        format!("{all}&scope=created_by_me"),
        all.to_string(),
    ];
    expected.sort();
    let mut seen: Vec<String> = s
        .server
        .requests()
        .into_iter()
        .map(|request| request.path)
        .collect();
    seen.sort();
    assert_eq!(seen, expected);
}

// AC 41
// GIVEN the list of all is 100 MRs, each with a 100 KB description and a title of 300 x
// WHEN the list is asked for
// THEN it is Ready and more is true
// AND the server saw four requests
// AND the titles have 200 characters
#[tokio::test]
async fn the_list_is_bounded() {
    let (_dir, origin) = fixture();
    let description = "d".repeat(100 * 1024);
    let title = "x".repeat(300);
    let mrs: Vec<Value> = (1000..1100)
        .map(|iid| {
            json!({
                "iid": iid,
                "title": title,
                "state": "opened",
                "author": {"id": 9, "username": "devbot", "name": "devbot"},
                "description": description,
                "updated_at": "2026-01-06T00:00:00Z",
            })
        })
        .collect();
    let big = Value::Array(mrs).to_string();
    let answer = origin.answer("glpat-e14-secret");
    let server = FakeGitLab::start(move |request| {
        let all = "/api/v4/projects/acme%2Fapi/merge_requests?state=opened&order_by=updated_at&per_page=100";
        if request.path == all {
            reply(200, &[("Content-Type", "application/json")], &big)
        } else {
            answer(request)
        }
    });
    let s = Session::start(&origin, server, false, true).await;

    let state = s.list().await;

    let list = &state.mr_lists[&s.project];
    assert_eq!(list.load, Load::Ready);
    let groups = list.groups.as_ref().unwrap();
    assert!(groups.more);
    assert_eq!(s.server.requests().len(), 4);
    assert_eq!(groups.open.len(), 100);
    assert!(groups.open.iter().all(|mr| mr.title.chars().count() == 200));
}

// AC 42
// GIVEN the lists give 404; /user gives 403 insufficient_granular_scope; the lists give that 403; the lists give 503
// WHEN the list is asked for, in each case
// THEN it fails with "acme/api isn't on HOST, or your account can't see it"
// AND with "The token lacks a permission: rever needs User: Read"
// AND with "The token lacks a permission: rever needs Merge Request: Read"
// AND with "HOST answered with error 503"
#[tokio::test]
async fn list_failures_are_explained() {
    let (_dir, origin) = fixture();
    let scope = r#"{"error":"insufficient_granular_scope"}"#;
    let cases = [
        (
            "/merge_requests?",
            404,
            "",
            "acme/api isn't on HOST, or your account can't see it",
        ),
        (
            "/api/v4/user",
            403,
            scope,
            "The token lacks a permission: rever needs User: Read",
        ),
        (
            "/merge_requests?",
            403,
            scope,
            "The token lacks a permission: rever needs Merge Request: Read",
        ),
        ("/merge_requests?", 503, "", "HOST answered with error 503"),
    ];

    for (broken, status, body, text) in cases {
        let answer = origin.answer("glpat-e14-secret");
        let server = FakeGitLab::start(move |request| {
            if request.path.contains(broken) {
                reply(status, &[], body)
            } else {
                answer(request)
            }
        });
        let s = Session::start(&origin, server, false, true).await;

        let state = s.list().await;

        let expected = text.replace("HOST", s.host());
        assert_eq!(
            state.mr_lists[&s.project].load,
            Load::Failed(expected.as_str().into())
        );
    }
}

// Certificates are checked, whatever the repository's config says.
// AC 55
// GIVEN a server over TLS and the account's ca, a copy of the server's CA
// AND http.sslVerify=false and http.<S>/.sslVerify=false in .git/config
// AND the server empties the copy when it answers the MR
// WHEN !482 is opened
// THEN the review is Failed
// AND the server saw no request below /acme/api.git/
#[tokio::test]
async fn certificates_are_always_checked() {
    let (_dir, origin) = fixture();
    let sandbox = sandbox();
    let ca = sandbox.path().join("ca.pem");
    fs::copy(tls_ca(), &ca).unwrap();
    let answer = origin.answer("glpat-e14-secret");
    let copy = ca.clone();
    let server = FakeGitLab::start_on(0, true, move |request| {
        if request.path == "/api/v4/projects/acme%2Fapi/merge_requests/482" {
            fs::write(&copy, "").unwrap();
        }
        answer(request)
    });
    let s = Session::start_in(sandbox, &origin, server, false, true, Some(&ca)).await;
    let server_key = format!("http.{}/.sslVerify", s.server.url);
    for key in ["http.sslVerify", server_key.as_str()] {
        git(s.sandbox.path(), &origin.repo, &["config", key, "false"]);
    }

    let state = s.open_mr(482).await;

    let load = &current_review(&state).unwrap().load;
    assert!(matches!(load, Load::Failed(_)), "{load:?}");
    assert!(s.fetched());
    assert!(
        s.server
            .requests()
            .iter()
            .all(|request| !request.path.starts_with("/acme/api.git/"))
    );
}

// Git checks the server against the account's CA.
// AC 56
// GIVEN a server over TLS and the account's ca, the server's CA
// WHEN !482 is opened
// THEN the review is Ready
// AND it is with the ca as a path relative to rever's working directory
#[tokio::test]
async fn git_trusts_the_accounts_ca() {
    let relative = Path::new("../rever-testkit/fixtures/tls/ca.pem");
    assert!(relative.exists());
    for ca in [tls_ca().as_path(), relative] {
        let (_dir, origin) = fixture();
        let server = FakeGitLab::start_on(0, true, origin.answer("glpat-e14-secret"));
        let s = Session::start_in(sandbox(), &origin, server, false, true, Some(ca)).await;

        let state = s.open_mr(482).await;

        assert_eq!(current_review(&state).unwrap().load, Load::Ready, "{ca:?}");
    }
}

// The repository's settings for the server change neither redirects nor the proxy.
// AC 57
// GIVEN http.<S>/.followRedirects=true and http.<S>/.proxy=<S2> in .git/config
// AND the server answers git with a 302 to S2
// WHEN !482 is opened
// THEN the review is Failed
// AND the server saw a git request
// AND S2 saw none
#[tokio::test]
async fn settings_for_one_server_change_nothing() {
    let (_dir, origin) = fixture();
    let second = FakeGitLab::start(|_| reply(200, &[], ""));
    let elsewhere = second.url.clone();
    let answer = origin.answer("glpat-e14-secret");
    let server = FakeGitLab::start(move |request| {
        if request.path.starts_with("/acme/api.git/") {
            let location = format!("{elsewhere}{}", request.path);
            reply(302, &[("Location", location.as_str())], "")
        } else {
            answer(request)
        }
    });
    let s = Session::start(&origin, server, false, true).await;
    for (name, value) in [("followRedirects", "true"), ("proxy", second.url.as_str())] {
        let key = format!("http.{}/.{name}", s.server.url);
        git(s.sandbox.path(), &origin.repo, &["config", &key, value]);
    }

    let state = s.open_mr(482).await;

    let load = &current_review(&state).unwrap().load;
    assert!(matches!(load, Load::Failed(_)), "{load:?}");
    assert!(
        s.server
            .requests()
            .iter()
            .any(|request| request.path.starts_with("/acme/api.git/"))
    );
    assert!(second.requests().is_empty());
}
