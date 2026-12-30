#![cfg(unix)]

use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

use rever_core::{
    Anchor, Core, CoreConfig, DraftId, DraftInput, LineRef, LineSide, Load, ProjectId, ProjectLoad,
    Refresh, RemoteCheck, Review, Source, SshConfig, State, Stored, Target, UiMsg,
};
use rever_testkit::{FakeSsh, build_staging_repo, fake_ssh, own_git};
use tempfile::TempDir;
use tokio::time::{sleep, timeout};

const WAIT_SECS: u64 = 60;
const POLL_MILLIS: u64 = 10;
const GATHER_MILLIS: u64 = 50;
const BIG_CONFIG_BYTES: usize = 2 * 1024 * 1024;
const HOST: &str = "devbox";
const REFUSED_CONNECTION: &str = "ssh: connect to host devbox port 22: Connection refused";
const OFFLINE_TEXT: &str =
    "Couldn't reach devbox: ssh: connect to host devbox port 22: Connection refused";
const BAD_OBJECT: &str = "fatal: bad object";

struct Sandbox {
    _dir: TempDir,
    root: PathBuf,
    ssh: FakeSsh,
}

impl Sandbox {
    fn new() -> Sandbox {
        let dir = TempDir::new_in("/tmp").unwrap();
        let root = dir.path().canonicalize().unwrap();
        let ssh = fake_ssh(&root.join("bin"), &root.join("server"));
        own_git(&root.join("bin"));
        fs::create_dir_all(root.join("home")).unwrap();
        Sandbox {
            _dir: dir,
            root,
            ssh,
        }
    }

    fn start(&self) -> Session {
        let config = CoreConfig {
            config_dir: self.root.join("config"),
            state_dir: self.root.join("state"),
            search_path: Some(self.root.join("bin").into()),
            home_dir: Some(self.root.join("home")),
            visual: None,
            editor: None,
            keyring: None,
            ssh: SshConfig {
                gather: Duration::from_millis(GATHER_MILLIS),
                ..SshConfig::default()
            },
        };
        Session {
            core: Core::start(config).unwrap(),
        }
    }

    // a repository in the home folder of the server, with uncommitted changes
    fn server_repo(&self, name: &str) -> PathBuf {
        let repo = self.ssh.home().join(name);
        build_staging_repo(&repo);
        repo
    }

    fn local_repo(&self) -> PathBuf {
        let repo = self.root.join("local");
        build_staging_repo(&repo);
        repo
    }

    fn saved(&self) -> Vec<String> {
        let text = fs::read_to_string(self.root.join("state/projects.json")).unwrap_or_default();
        let mut lines: Vec<String> = serde_json::from_str(&text).unwrap_or_default();
        lines.sort();
        lines
    }

    async fn until_saved(&self, wanted: &[String]) {
        let mut wanted = wanted.to_vec();
        wanted.sort();
        let deadline = Instant::now() + Duration::from_secs(WAIT_SECS);
        while self.saved() != wanted {
            assert!(
                Instant::now() < deadline,
                "projects.json is {:?}, not {wanted:?}",
                self.saved()
            );
            sleep(Duration::from_millis(POLL_MILLIS)).await;
        }
    }

    // the review files that name this address
    fn review_files(&self, address: &str) -> Vec<String> {
        let Ok(entries) = fs::read_dir(self.root.join("state/reviews")) else {
            return Vec::new();
        };
        entries
            .map(|entry| fs::read_to_string(entry.unwrap().path()).unwrap())
            .filter(|text| text.contains(&format!("\"repo\":\"{address}\"")))
            .collect()
    }

    fn write_config(&self, name: &str, contents: &str) {
        let path = self.root.join("home/.ssh").join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }
}

struct Session {
    core: Core,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.core.shutdown();
    }
}

impl Session {
    fn state(&self) -> Arc<State> {
        self.core.state().borrow().clone()
    }

    async fn wait_for(&self, condition: impl Fn(&State) -> bool) -> Arc<State> {
        let mut receiver = self.core.state();
        let found = timeout(
            Duration::from_secs(WAIT_SECS),
            receiver.wait_for(|state| condition(state)),
        )
        .await;
        let Ok(state) = found else {
            panic!("not in time: {:?}", self.state());
        };
        let state = state.unwrap();
        Arc::clone(&state)
    }

    // as the window does: it opens what passed its test
    async fn add(&self, source: &Source) {
        self.core.send(UiMsg::AddRemote(remote("~/work/api")));
        self.wait_for(|state| state.remote_check == RemoteCheck::Added(source.clone()))
            .await;
        self.core.send(UiMsg::OpenProject(source.clone()));
    }

    // the project is active, ready and its changes are on screen
    async fn open(&self, source: Source) -> ProjectId {
        self.core.send(UiMsg::OpenProject(source.clone()));
        let state = self.wait_for(|state| shows(state, &source)).await;
        state.active_project_id.unwrap()
    }

    async fn checked(&self) -> RemoteCheck {
        let state = self
            .wait_for(|state| {
                matches!(
                    state.remote_check,
                    RemoteCheck::Tested(_) | RemoteCheck::Failed(..)
                )
            })
            .await;
        state.remote_check.clone()
    }

    async fn hosts(&self, wanted: &[&str]) -> Arc<State> {
        self.core.send(UiMsg::ListSshHosts);
        self.wait_for(|state| {
            state
                .ssh_hosts
                .iter()
                .map(|host| &**host)
                .eq(wanted.iter().copied())
        })
        .await
    }

    async fn draft(&self) {
        let state = self.state();
        let review_id = state
            .reviews
            .values()
            .find(|review| Some(review.project_id) == state.active_project_id)
            .unwrap()
            .review_id;
        let line = LineRef {
            side: LineSide::New,
            line: 1,
        };
        let input = DraftInput {
            draft_id: None,
            anchor: Anchor::Line {
                path: "f.txt".into(),
                start: line,
                end: line,
            },
            quote: "+changed".into(),
            body: "kept".into(),
            at: None,
        };
        self.core.send(UiMsg::SaveDraft(review_id, input));
        self.wait_for(|state| {
            state
                .reviews
                .values()
                .any(|review| review.review_id == review_id && !review.drafts.is_empty())
        })
        .await;
    }
}

fn shows(state: &State, source: &Source) -> bool {
    state.projects.iter().any(|project| {
        Some(project.project_id) == state.active_project_id
            && project.source == *source
            && matches!(project.load, ProjectLoad::Ready(_))
    }) && state.reviews.values().any(|review| {
        Some(review.project_id) == state.active_project_id
            && review.load == Load::Ready
            && review.stored == Stored::Loaded
    })
}

fn remote(path: &str) -> Source {
    Source::Ssh {
        host: HOST.into(),
        path: path.into(),
    }
}

fn remote_at(path: &Path) -> Source {
    remote(path.to_str().unwrap())
}

fn folder(path: &Path) -> Source {
    Source::Local {
        path: path.to_path_buf(),
    }
}

fn address(path: &Path) -> String {
    format!("ssh://devbox{}", path.display())
}

fn line(path: &Path) -> String {
    path.to_str().unwrap().to_string()
}

// E19 AC 30: a test of a remote leaves the open project alone.
// GIVEN a server project in the list and a local one active with its review
// WHEN TestRemote is sent for the server project
// THEN the check is Testing and then Tested
// WHEN ssh fails with "Connection refused" and it is sent again
// THEN the check is Failed with ssh's text
// AND the active project and its review stay
#[tokio::test]
async fn a_remote_is_tested_beside_the_open_project() {
    let sandbox = Sandbox::new();
    let server = remote_at(&sandbox.server_repo("work/api"));
    let local = folder(&sandbox.local_repo());
    let session = sandbox.start();
    session.open(server.clone()).await;
    let active = session.open(local).await;
    let before = session.state();
    let kept = |state: &State| {
        assert_eq!(state.active_project_id, Some(active));
        let ids: Vec<ProjectId> = state.projects.iter().map(|p| p.project_id).collect();
        let were: Vec<ProjectId> = before.projects.iter().map(|p| p.project_id).collect();
        assert_eq!(ids, were);
        assert_eq!(
            state.reviews.keys().collect::<Vec<_>>(),
            before.reviews.keys().collect::<Vec<_>>()
        );
        for (review_id, review) in state.reviews.iter() {
            assert_eq!(review.files, before.reviews[review_id].files);
            assert_eq!(review.load, Load::Ready);
        }
    };

    // the answer waits a second, so Testing can be seen
    sandbox.ssh.set("delay", "1");
    session.core.send(UiMsg::TestRemote(server.clone()));
    let testing = session
        .wait_for(|state| matches!(state.remote_check, RemoteCheck::Testing { .. }))
        .await;
    kept(&testing);
    assert_eq!(session.checked().await, RemoteCheck::Tested(server.clone()));
    kept(&session.state());

    sandbox.ssh.unset("delay");
    sandbox.ssh.fail(255, REFUSED_CONNECTION);
    session.core.send(UiMsg::TestRemote(server.clone()));
    let failed = session
        .wait_for(|state| matches!(state.remote_check, RemoteCheck::Failed(..)))
        .await;

    assert_eq!(
        failed.remote_check,
        RemoteCheck::Failed(server, OFFLINE_TEXT.into())
    );
    kept(&failed);
}

// E19 AC 31: a remote is added once its test has passed.
// GIVEN the host devbox and the folder ~/work/api, and a local project
// WHEN AddRemote is sent
// THEN the project is first in the list, active and in projects.json
#[tokio::test]
async fn an_added_remote_is_first_active_and_saved() {
    let sandbox = Sandbox::new();
    let repo = sandbox.server_repo("work/api");
    let local = sandbox.local_repo();
    let session = sandbox.start();
    session.open(folder(&local)).await;

    let source = remote_at(&repo);
    session.add(&source).await;
    let state = session.wait_for(|state| shows(state, &source)).await;
    assert_eq!(state.projects.len(), 2);
    assert_eq!(state.projects[0].source, source);
    assert_eq!(state.active_project_id, Some(state.projects[0].project_id));
    sandbox.until_saved(&[line(&local), address(&repo)]).await;
}

// E19 AC 31: a remote whose test fails is not added.
// GIVEN a local project, and ssh that fails with "Connection refused"
// WHEN AddRemote is sent
// THEN the check is Failed with ssh's text
// AND the list and projects.json hold the local project only
#[tokio::test]
async fn a_remote_that_fails_its_test_is_not_saved() {
    let sandbox = Sandbox::new();
    let local = sandbox.local_repo();
    let session = sandbox.start();
    let active = session.open(folder(&local)).await;
    sandbox.until_saved(&[line(&local)]).await;
    sandbox.ssh.fail(255, REFUSED_CONNECTION);

    session.core.send(UiMsg::AddRemote(remote("~/work/api")));

    assert_eq!(
        session.checked().await,
        RemoteCheck::Failed(remote("~/work/api"), OFFLINE_TEXT.into())
    );
    let state = session.state();
    assert_eq!(state.projects.len(), 1);
    assert_eq!(state.active_project_id, Some(active));
    assert_eq!(sandbox.saved(), [line(&local)]);
}

// E19 AC 32: a repository that is in the list is not added twice.
// GIVEN devbox:~/work/api added, and a local project opened after it
// WHEN AddRemote is sent for it again
// THEN the same project is opened
// AND projects.json holds it in one line
#[tokio::test]
async fn a_listed_remote_is_opened_again() {
    let sandbox = Sandbox::new();
    let repo = sandbox.server_repo("work/api");
    let local = sandbox.local_repo();
    let session = sandbox.start();
    let source = remote_at(&repo);
    session.add(&source).await;
    let added = session.wait_for(|state| shows(state, &source)).await;
    let added_id = added.active_project_id.unwrap();
    session.open(folder(&local)).await;

    session.add(&source).await;

    let state = session.wait_for(|state| shows(state, &source)).await;
    assert_eq!(state.active_project_id, Some(added_id));
    assert_eq!(state.projects.len(), 2);
    sandbox.until_saved(&[line(&local), address(&repo)]).await;
}

// E19 AC 34: a removed remote keeps its drafts on disk.
// GIVEN two server projects, one with a draft, the other active
// WHEN RemoveRemote is sent for the active one and then for the other
// THEN the other leaves the list and projects.json, and its review file stays
// AND the active one stays
#[tokio::test]
async fn a_removed_remote_keeps_its_review_file() {
    let sandbox = Sandbox::new();
    let first = sandbox.server_repo("work/api");
    let second = sandbox.server_repo("work/web");
    let session = sandbox.start();
    let inactive_id = session.open(remote_at(&first)).await;
    session.draft().await;
    let active_id = session.open(remote_at(&second)).await;
    sandbox
        .until_saved(&[address(&first), address(&second)])
        .await;

    // in this order: once the second is gone, the first has been refused
    session.core.send(UiMsg::RemoveRemote(active_id));
    session.core.send(UiMsg::RemoveRemote(inactive_id));

    let state = session
        .wait_for(|state| {
            state
                .projects
                .iter()
                .all(|project| project.project_id != inactive_id)
        })
        .await;
    assert_eq!(state.projects.len(), 1);
    assert_eq!(state.projects[0].project_id, active_id);
    assert_eq!(state.active_project_id, Some(active_id));
    sandbox.until_saved(&[address(&second)]).await;
    let kept = sandbox.review_files(&address(&first));
    assert!(
        kept.iter().any(|text| text.contains("kept")),
        "no draft in {kept:?}"
    );
}

// E19 AC 35: the hosts of the ssh config, names only.
// GIVEN a config with Host devbox build, Host *, Host !x a?b, Host devbox, Include config.d/*
// AND a file there with Host inner and Host -oProxyCommand=x
// WHEN ListSshHosts is sent
// THEN the hosts are devbox, build, inner
#[tokio::test]
async fn the_hosts_of_the_ssh_config_are_listed() {
    let sandbox = Sandbox::new();
    sandbox.write_config(
        "config",
        "Host devbox build\n  User me\nHost *\nHost !x a?b\nHost devbox\nInclude config.d/*\n",
    );
    sandbox.write_config("config.d/work", "Host inner\nHost -oProxyCommand=x\n");
    let session = sandbox.start();

    session.hosts(&["devbox", "build", "inner"]).await;
}

// E19 AC 36: no config, or one too large, is an empty list and no notice.
// GIVEN no .ssh folder
// WHEN ListSshHosts is sent
// THEN the list is empty
// GIVEN a config of 2 MiB
// WHEN it is sent
// THEN the list is empty, and there is no notice
#[tokio::test]
async fn a_missing_or_huge_config_lists_nothing() {
    let sandbox = Sandbox::new();
    let session = sandbox.start();
    // a list first, so that the empty answer can be told from no answer
    sandbox.write_config("config", "Host devbox\n");
    session.hosts(&["devbox"]).await;

    fs::remove_dir_all(sandbox.root.join("home/.ssh")).unwrap();
    let state = session.hosts(&[]).await;
    assert!(state.notices.is_empty(), "{:?}", state.notices);

    sandbox.write_config("config", "Host devbox\n");
    session.hosts(&["devbox"]).await;
    let padding = "# padding\n".repeat(BIG_CONFIG_BYTES / "# padding\n".len() + 1);
    sandbox.write_config("config", &format!("Host devbox\n{padding}"));
    let state = session.hosts(&[]).await;

    assert!(state.notices.is_empty(), "{:?}", state.notices);
}

fn current_review(state: &State) -> Arc<Review> {
    Arc::clone(
        state
            .reviews
            .values()
            .find(|review| Some(review.project_id) == state.active_project_id)
            .unwrap(),
    )
}

// a child writes it, or a fork of another test can hold it open and exec fails as busy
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

fn head(repo: &Path) -> String {
    let mut command = Command::new("git");
    for (name, _) in env::vars_os() {
        if name.as_encoded_bytes().starts_with(b"GIT_") {
            command.env_remove(name);
        }
    }
    let output = command
        .current_dir(repo)
        .args(["rev-parse", "HEAD"])
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout).unwrap().trim_end().into()
}

impl Sandbox {
    // the one review file of this address, once it holds what is wanted
    async fn until_review_file(&self, address: &str, wanted: impl Fn(&serde_json::Value) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(WAIT_SECS);
        loop {
            let files = self.review_files(address);
            let found = files.iter().any(|text| {
                serde_json::from_str(text).is_ok_and(|value: serde_json::Value| wanted(&value))
            });
            if found {
                return;
            }
            assert!(Instant::now() < deadline, "the review files are {files:?}");
            sleep(Duration::from_millis(POLL_MILLIS)).await;
        }
    }
}

impl Session {
    // the server's review on screen with a draft, then a Refresh that can't reach it
    async fn go_offline(&self, sandbox: &Sandbox) -> (Arc<Review>, Arc<State>) {
        let before = current_review(&self.state());
        sandbox.ssh.fail(255, REFUSED_CONNECTION);
        self.core.send(UiMsg::Refresh(before.review_id));
        let state = self
            .wait_for(|state| {
                let review = current_review(state);
                review.offline.is_some() && review.load == Load::Ready
            })
            .await;
        (before, state)
    }
}

// E19 AC 50, 51: a server that can't be reached takes nothing away, until it is back.
// GIVEN a server's review on screen with a draft
// WHEN ssh fails with "Connection refused" and Refresh is sent
// THEN files, commits, staging and draft stay, and the load is Ready
// AND offline is ssh's text and the refresh is Idle
// WHEN the server is back with a new file and Refresh is sent
// THEN the new file shows and offline is None
#[tokio::test]
async fn a_review_stays_while_the_server_is_away() {
    let sandbox = Sandbox::new();
    let repo = sandbox.server_repo("work/api");
    let session = sandbox.start();
    session.open(remote_at(&repo)).await;
    session.draft().await;

    let (before, state) = session.go_offline(&sandbox).await;

    let review = current_review(&state);
    assert!(!before.files.is_empty());
    assert_eq!(review.files, before.files);
    assert_eq!(review.commits, before.commits);
    assert_eq!(review.staging, before.staging);
    assert_eq!(review.drafts, before.drafts);
    assert_eq!(review.offline.as_deref(), Some(OFFLINE_TEXT));
    assert_eq!(state.refresh, Refresh::Idle);

    sandbox.ssh.unset("fail");
    fs::write(repo.join("added.txt"), "new\n").unwrap();
    session.core.send(UiMsg::Refresh(review.review_id));

    let state = session
        .wait_for(|state| {
            current_review(state)
                .files
                .iter()
                .any(|file| &*file.new_path == "added.txt")
        })
        .await;
    let review = current_review(&state);
    assert_eq!(review.load, Load::Ready);
    assert_eq!(review.offline, None);
}

// E19 AC 52: any other failure is a failure.
// GIVEN a server's review on screen
// WHEN git there fails with "fatal: bad object" and Refresh is sent
// THEN the load is Failed with git's text, and offline is None
#[tokio::test]
async fn a_failure_of_git_on_the_server_is_failed() {
    let sandbox = Sandbox::new();
    let repo = sandbox.server_repo("work/api");
    let session = sandbox.start();
    session.open(remote_at(&repo)).await;
    let review_id = current_review(&session.state()).review_id;
    script(
        &sandbox.ssh.git_dir().join("before-status"),
        &format!("echo '{BAD_OBJECT}' >&2\nexit 128"),
    );

    session.core.send(UiMsg::Refresh(review_id));

    let state = session
        .wait_for(|state| matches!(current_review(state).load, Load::Failed(_)))
        .await;
    let review = current_review(&state);
    let Load::Failed(text) = &review.load else {
        unreachable!()
    };
    assert!(text.contains(BAD_OBJECT), "{text}");
    assert_eq!(review.offline, None);
}

// E19 AC 53: a first load has nothing to keep.
// GIVEN a server's project open, and ssh that fails with "Connection refused"
// WHEN another target is opened
// THEN the load is Failed with ssh's text, and offline is None
#[tokio::test]
async fn another_target_offline_is_failed() {
    let sandbox = Sandbox::new();
    let repo = sandbox.server_repo("work/api");
    let session = sandbox.start();
    let project_id = session.open(remote_at(&repo)).await;
    let target = Target::Commit {
        sha: head(&repo).into(),
    };
    sandbox.ssh.fail(255, REFUSED_CONNECTION);

    session
        .core
        .send(UiMsg::OpenReview(project_id, target.clone()));

    let state = session
        .wait_for(|state| {
            let review = current_review(state);
            review.target == target && !matches!(review.load, Load::Loading { .. })
        })
        .await;
    let review = current_review(&state);
    assert_eq!(review.load, Load::Failed(OFFLINE_TEXT.into()));
    assert_eq!(review.offline, None);
}

// E19 AC 54: what we write ourselves is kept without the server.
// GIVEN an offline review
// WHEN a draft is added, edited and removed, and a file is marked as viewed
// THEN each is in the review file on this computer
#[tokio::test]
async fn drafts_and_viewed_marks_are_saved_offline() {
    let sandbox = Sandbox::new();
    let repo = sandbox.server_repo("work/api");
    let address = address(&repo);
    let session = sandbox.start();
    session.open(remote_at(&repo)).await;
    let (_, state) = session.go_offline(&sandbox).await;
    let review_id = current_review(&state).review_id;
    let line = LineRef {
        side: LineSide::New,
        line: 1,
    };
    let input = |draft_id: Option<DraftId>, body: &str| DraftInput {
        draft_id,
        anchor: Anchor::Line {
            path: "f.txt".into(),
            start: line,
            end: line,
        },
        quote: "+changed".into(),
        body: body.into(),
        at: None,
    };
    let bodies = |wanted: &'static [&'static str]| {
        move |value: &serde_json::Value| {
            let drafts = value["drafts"].as_array().cloned().unwrap_or_default();
            drafts
                .iter()
                .map(|draft| draft["body"].as_str().unwrap_or_default())
                .eq(wanted.iter().copied())
        }
    };

    session
        .core
        .send(UiMsg::SaveDraft(review_id, input(None, "first")));
    sandbox
        .until_review_file(&address, bodies(&["first"]))
        .await;

    let added = session
        .wait_for(|state| !current_review(state).drafts.is_empty())
        .await;
    let draft_id = current_review(&added).drafts[0].draft_id;
    session
        .core
        .send(UiMsg::SaveDraft(review_id, input(Some(draft_id), "second")));
    sandbox
        .until_review_file(&address, bodies(&["second"]))
        .await;

    session.core.send(UiMsg::DeleteDraft(review_id, draft_id));
    sandbox.until_review_file(&address, bodies(&[])).await;

    session
        .core
        .send(UiMsg::MarkViewed(review_id, "f.txt".into(), true));
    sandbox
        .until_review_file(&address, |value| value["viewed"].get("f.txt").is_some())
        .await;
    assert_eq!(
        current_review(&session.state()).offline.as_deref(),
        Some(OFFLINE_TEXT)
    );
}
