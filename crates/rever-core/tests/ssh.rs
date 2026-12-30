#![cfg(unix)]

use std::{
    env, fs,
    io::Write,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

use rever_core::{
    Anchor, Commit, Core, CoreConfig, DiffView, DraftInput, FileDiff, FileLoad, FileText, LineRef,
    LineSide, Listing, Load, ProjectId, ProjectLoad, Review, Setting, Source, SshConfig, State,
    Stored, Target, UiMsg,
};
use rever_testkit::{
    FakeGitLab, FakeSsh, SshRun, build_mr_origin, fake_editor, fake_ssh, own_git, tls_ca,
};
use tempfile::TempDir;
use tokio::time::{sleep, timeout};

const WAIT_SECS: u64 = 60;
const POLL_MILLIS: u64 = 10;
const GATHER_MILLIS: u64 = 50;
const OPEN_CHAIN: usize = 2;
const REVIEW_CHAIN: usize = 3;
const REVIEW_RUNS: usize = 4;
const UNTRACKED: usize = 40;
const AT_ONCE: usize = 8;
const CANCEL_SECS: u64 = 2;
const HELD_SECS: u64 = 20;
const MARK_WAIT_SECS: u64 = 4;
const SLOW_GIT_SECS: u64 = 5;
const LONG_DIR: usize = 60;
const NOISE_BYTES: usize = 2 * 1024 * 1024;
const HOST: &str = "devbox";
const TOKEN: &str = "ghp_e19secret";
const UNREADABLE: &str = "devbox sent an answer that rever can't read";
const LOST: &str = "Couldn't reach devbox: the connection was lost";
const ODD_TARGET: &str = "real\n0\n1evil";
// `-`, `%` and `\` mean something to the server's printf
const FORMAT_TARGET: &str = "-n %s\\n\\c";
const FIXED_ARGS: [&str; 16] = [
    "-T",
    "-x",
    "-o",
    "BatchMode=yes",
    "-o",
    "ConnectTimeout=10",
    "-o",
    "ServerAliveInterval=15",
    "-o",
    "ServerAliveCountMax=3",
    "-o",
    "RemoteCommand=none",
    "-o",
    "ClearAllForwardings=yes",
    "-o",
    "Compression=yes",
];

struct Sandbox {
    _dir: TempDir,
    root: PathBuf,
    ssh: FakeSsh,
}

impl Sandbox {
    // bin/git is this computer's git, server/ is the other machine
    fn new() -> Sandbox {
        let sandbox = Sandbox::without_local_git();
        own_git(&sandbox.root.join("bin"));
        sandbox
    }

    fn without_local_git() -> Sandbox {
        // macOS's own temp folder is too long for a control socket
        let dir = TempDir::new_in("/tmp").unwrap();
        let root = dir.path().canonicalize().unwrap();
        let ssh = fake_ssh(&root.join("bin"), &root.join("server"));
        Sandbox {
            _dir: dir,
            root,
            ssh,
        }
    }

    fn config(&self) -> CoreConfig {
        CoreConfig {
            config_dir: self.root.join("config"),
            state_dir: self.root.join("state"),
            search_path: Some(self.root.join("bin").into()),
            home_dir: None,
            visual: Some("fake-visual".into()),
            editor: None,
            keyring: None,
            ssh: SshConfig {
                gather: Duration::from_millis(GATHER_MILLIS),
                ..SshConfig::default()
            },
        }
    }

    fn start(&self) -> Session {
        Session {
            core: Core::start(self.config()).unwrap(),
        }
    }

    fn repo(&self) -> PathBuf {
        let repo = self.root.join("repo");
        mixed_repo(&repo);
        repo
    }

    fn state_file(&self, name: &str) -> String {
        fs::read_to_string(self.root.join("state").join(name)).unwrap_or_default()
    }

    fn local_git_log(&self) -> String {
        fs::read_to_string(self.root.join("bin/log")).unwrap_or_default()
    }

    async fn left_nothing(&self) {
        until(|| fs::read_dir(self.ssh.tmp()).unwrap().next().is_none()).await;
    }

    // the script runs after the server's git has run `before-<sub>` in its folder
    fn server_hook(&self, name: &str, body: &str) {
        script(&self.ssh.git_dir().join(name), body);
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

    // the project is ready and its uncommitted changes are on screen
    async fn open(&self, source: Source) -> Arc<Review> {
        self.core.send(UiMsg::OpenProject(source.clone()));
        let state = self
            .wait_for(|state| {
                let ready = state.projects.iter().any(|project| {
                    Some(project.project_id) == state.active_project_id
                        && project.source == source
                        && matches!(project.load, ProjectLoad::Ready(_))
                });
                ready
                    && current_review(state).is_some_and(|review| {
                        review.target == Target::WorkingTree
                            && review.load == Load::Ready
                            && review.stored == Stored::Loaded
                    })
            })
            .await;
        Arc::clone(current_review(&state).unwrap())
    }

    async fn open_failed(&self, source: Source) -> String {
        self.core.send(UiMsg::OpenProject(source.clone()));
        let failed = |state: &State| {
            state
                .projects
                .iter()
                .find_map(|project| match &project.load {
                    ProjectLoad::Failed(text) if project.source == source => Some(text.to_string()),
                    _ => None,
                })
        };
        let state = self.wait_for(|state| failed(state).is_some()).await;
        failed(&state).unwrap()
    }

    fn project_id(&self) -> ProjectId {
        self.state().active_project_id.unwrap()
    }

    async fn review(&self, target: Target) -> Arc<Review> {
        let before = current_review(&self.state()).map(|review| review.review_id);
        self.core
            .send(UiMsg::OpenReview(self.project_id(), target.clone()));
        let state = self
            .wait_for(|state| {
                current_review(state).is_some_and(|review| {
                    Some(review.review_id) != before
                        && review.target == target
                        && !matches!(review.load, Load::Loading { .. })
                })
            })
            .await;
        Arc::clone(current_review(&state).unwrap())
    }

    async fn failed_review(&self) -> String {
        let review = self.review(Target::WorkingTree).await;
        assert!(review.files.is_empty(), "{:?}", review.files);
        match &review.load {
            Load::Failed(text) => text.to_string(),
            load => panic!("not failed: {load:?}"),
        }
    }

    async fn explorer(&self) -> Arc<[Arc<str>]> {
        let review_id = current_review(&self.state()).unwrap().review_id;
        self.core.send(UiMsg::ListFiles(review_id));
        let state = self
            .wait_for(|state| {
                current_review(state).is_some_and(|review| {
                    matches!(review.listing, Listing::Ready(_) | Listing::Failed(_))
                })
            })
            .await;
        match &current_review(&state).unwrap().listing {
            Listing::Ready(paths) => paths.clone(),
            listing => panic!("not listed: {listing:?}"),
        }
    }

    async fn file_text(&self, path: &str) -> FileText {
        let review_id = current_review(&self.state()).unwrap().review_id;
        self.core.send(UiMsg::OpenFile(review_id, path.into()));
        let found = |state: &State| {
            current_review(state)
                .and_then(|review| review.open_file.as_ref())
                .filter(|file| &*file.path == path)
                .and_then(|file| match &file.load {
                    FileLoad::Ready(text) => Some(text.clone()),
                    FileLoad::Failed(text) => panic!("{path}: {text}"),
                    FileLoad::Loading { .. } => None,
                })
        };
        let state = self.wait_for(|state| found(state).is_some()).await;
        found(&state).unwrap()
    }

    async fn draft(&self, body: &str) {
        let review_id = current_review(&self.state()).unwrap().review_id;
        let line = LineRef {
            side: LineSide::New,
            line: 1,
        };
        let input = DraftInput {
            draft_id: None,
            anchor: Anchor::Line {
                path: "unstaged.txt".into(),
                start: line,
                end: line,
            },
            quote: "+changed".into(),
            body: body.into(),
            at: None,
        };
        self.core.send(UiMsg::SaveDraft(review_id, input));
        self.wait_for(|state| {
            current_review(state).is_some_and(|review| !review.drafts.is_empty())
        })
        .await;
    }
}

fn current_review(state: &State) -> Option<&Arc<Review>> {
    state
        .reviews
        .values()
        .find(|review| Some(review.project_id) == state.active_project_id)
}

fn remote(host: &str, path: &Path) -> Source {
    Source::Ssh {
        host: host.into(),
        path: path.to_str().unwrap().into(),
    }
}

fn folder(path: &Path) -> Source {
    Source::Local {
        path: path.to_path_buf(),
    }
}

async fn until(condition: impl Fn() -> bool) {
    within(WAIT_SECS, condition).await;
}

async fn within(seconds: u64, condition: impl Fn() -> bool) {
    timeout(Duration::from_secs(seconds), async {
        while !condition() {
            sleep(Duration::from_millis(POLL_MILLIS)).await;
        }
    })
    .await
    .expect("in time");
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

fn git(dir: &Path, args: &[&str]) -> String {
    let mut command = Command::new("git");
    for (name, _) in env::vars_os() {
        if name.as_encoded_bytes().starts_with(b"GIT_") {
            command.env_remove(name);
        }
    }
    let output = command
        .current_dir(dir)
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.com",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim_end().into()
}

fn write(dir: &Path, name: &str, contents: impl AsRef<[u8]>) {
    let path = dir.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

fn commit(dir: &Path, message: &str) {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", message]);
}

// on `feature`, one commit ahead of its upstream, with a staged, an unstaged, a renamed,
// a binary and untracked files and links
fn mixed_repo(dir: &Path) {
    let origin = dir.with_extension("origin");
    fs::create_dir_all(dir).unwrap();
    fs::create_dir_all(&origin).unwrap();
    git(&origin, &["init", "-q", "--bare", "-b", "main"]);
    git(dir, &["init", "-q", "-b", "main"]);
    git(dir, &["config", "user.name", "Fixture"]);
    git(dir, &["config", "user.email", "fixture@example.com"]);
    write(dir, "staged.txt", "one\n");
    write(dir, "unstaged.txt", "one\n");
    let long: String = (1..=40).map(|line| format!("{line}\n")).collect();
    write(dir, "moved.txt", long);
    write(dir, "bin.dat", b"a\0b\n");
    write(dir, "it's.txt", "one\n");
    write(dir, "with space.txt", "one\n");
    write(dir, "é.txt", "one\n");
    write(dir, "folder/inner.txt", "one\n");
    commit(dir, "Base");
    git(dir, &["remote", "add", "origin", origin.to_str().unwrap()]);
    git(dir, &["push", "-q", "origin", "main"]);

    git(dir, &["checkout", "-q", "-b", "feature"]);
    write(dir, "folder/inner.txt", "two\n");
    commit(dir, "Change");
    write(dir, "é.txt", "two\n");
    commit(dir, "More");
    git(dir, &["push", "-q", "-u", "origin", "feature"]);
    write(dir, "folder/new.txt", "new\n");
    commit(dir, "Unpushed");

    write(dir, "staged.txt", "changed\n");
    git(dir, &["add", "staged.txt"]);
    git(dir, &["mv", "moved.txt", "renamed.txt"]);
    write(dir, "unstaged.txt", "changed\n");
    write(dir, "bin.dat", b"a\0c\n");
    write(dir, "it's.txt", "changed\n");
    write(dir, "with space.txt", "changed\n");
    write(dir, "é.txt", "changed\n");
    write(dir, "o'k new é.txt", "new\n");
    symlink("unstaged.txt", dir.join("link-file")).unwrap();
    symlink("folder", dir.join("link-folder")).unwrap();
    symlink(ODD_TARGET, dir.join("link-odd")).unwrap();
    symlink(FORMAT_TARGET, dir.join("link-format")).unwrap();
}

fn branch(head: &str) -> Target {
    Target::Branch {
        base: "refs/heads/main".into(),
        head: head.into(),
    }
}

type Shown = (Arc<[Arc<FileDiff>]>, Arc<[Commit]>);

fn shown(review: &Arc<Review>) -> Shown {
    assert_eq!(review.load, Load::Ready);
    (review.files.clone(), review.commits.clone())
}

// the uncommitted changes of the folder and of the same repository through ssh
async fn assert_equal_to_the_folder(session: &Session, repo: &Path) {
    let here = shown(&session.open(folder(repo)).await);
    let there = shown(&session.open(remote(HOST, repo)).await);

    assert!(!here.0.is_empty());
    assert_eq!(there, here);
}

fn assert_no_git_here(sandbox: &Sandbox) {
    let ran = sandbox.local_git_log();
    assert!(
        ran.lines().all(|line| line.contains("--version")),
        "git ran here: {ran}"
    );
}

fn has_arg(run: &SshRun, text: &str) -> bool {
    run.args.iter().any(|arg| arg.contains(text))
}

fn alive(pid: u32) -> bool {
    let output = Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    let stat = String::from_utf8_lossy(&output.stdout);
    !stat.trim().is_empty() && !stat.trim().starts_with('Z')
}

// E19 AC 4: a host that projects.json made up never reaches ssh.
// GIVEN projects.json with ssh://-oProxyCommand=x/srv and a local folder
// WHEN rever starts
// THEN there is one project, the folder
// AND no ssh was started
#[test]
fn a_bad_host_in_the_saved_list_is_left_out() {
    let sandbox = Sandbox::new();
    let local = sandbox.root.join("local");
    let saved = serde_json::to_string(&["ssh://-oProxyCommand=x/srv", local.to_str().unwrap()]);
    write(&sandbox.root, "state/projects.json", saved.unwrap());

    let session = sandbox.start();

    let state = session.state();
    let sources: Vec<&Source> = state
        .projects
        .iter()
        .map(|project| &project.source)
        .collect();
    assert_eq!(sources, [&folder(&local)]);
    assert!(sandbox.ssh.runs().is_empty());
    assert!(sandbox.ssh.controls("resolve").is_empty());
}

// E19 AC 5, 19: the uncommitted changes are the same through ssh.
// GIVEN a staged, unstaged, renamed, binary and untracked file, untracked links to a file, to a
// folder and to "real\n0\n1evil", names with ', a space and é
// WHEN the repository is opened as a folder and through ssh
// THEN files and commits are equal
// AND the server's TMPDIR is empty
#[tokio::test]
async fn uncommitted_changes_are_the_same_through_ssh() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo();
    let session = sandbox.start();

    assert_equal_to_the_folder(&session, &repo).await;

    sandbox.left_nothing().await;
}

// E19 AC 6, 19: and so are the other views.
// GIVEN the repository of AC 5
// WHEN a branch, a commit, a range, the Explorer and a file's text are read both ways
// THEN each is equal
// AND the server's TMPDIR is empty
#[tokio::test]
async fn every_view_is_the_same_through_ssh() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo();
    let session = sandbox.start();
    let newest: Arc<str> = git(&repo, &["rev-parse", "HEAD"]).into();
    let older: Arc<str> = git(&repo, &["rev-parse", "HEAD~1"]).into();
    let targets = [
        branch("refs/heads/feature"),
        Target::Commit { sha: older.clone() },
        Target::Range {
            from: older,
            to: newest,
        },
    ];

    let mut seen = Vec::new();
    for source in [folder(&repo), remote(HOST, &repo)] {
        session.open(source).await;
        let changed_list = session.explorer().await;
        let mut views = Vec::new();
        for target in &targets {
            views.push(shown(&session.review(target.clone()).await));
        }
        let commit_list = session.explorer().await;
        let text = session.file_text("folder/inner.txt").await;
        seen.push((changed_list, views, commit_list, text));
    }

    assert_eq!(seen[0].3, FileText::Text("two\n".into()));
    assert_eq!(seen[1], seen[0]);
    sandbox.left_nothing().await;
}

// E19 AC 7: the number of round trips is the longest chain of calls, not their number.
// GIVEN the repository of AC 5 and an existing <state>/worktrees
// WHEN the project opens
// THEN its chain is at most 2
// WHEN the review loads
// THEN its chain is at most 3, in at most 4 runs
// AND no script looks for old checkouts, which are only this computer's
#[tokio::test]
async fn a_load_takes_few_round_trips() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo();
    fs::create_dir_all(sandbox.root.join("state/worktrees")).unwrap();
    let session = sandbox.start();

    session.open(remote(HOST, &repo)).await;

    let runs = sandbox.ssh.runs();
    let first_diff = runs
        .iter()
        .position(|run| run.script.contains("--raw"))
        .unwrap();
    let opening = sandbox.ssh.chain(0..first_diff);
    assert!((1..=OPEN_CHAIN).contains(&opening), "{opening}");

    session.review(Target::WorkingTree).await;

    let loading = sandbox.ssh.chain(runs.len()..usize::MAX);
    assert!((1..=REVIEW_CHAIN).contains(&loading), "{loading}");
    let all = sandbox.ssh.runs();
    assert!(all.len() - runs.len() <= REVIEW_RUNS, "{}", all.len());
    for run in all {
        assert!(!run.script.contains("'worktree'"), "{}", run.script);
    }
}

// E19 AC 7a: something that the login script left running doesn't hold a load up.
// GIVEN a login script that starts a program which keeps the output open for 20 s
// WHEN a review loads
// THEN it is ready within 10 s
#[tokio::test]
async fn a_program_of_the_login_script_holds_nothing_up() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo();
    let session = sandbox.start();
    session.open(remote(HOST, &repo)).await;
    sandbox.ssh.set("hold", &HELD_SECS.to_string());
    let started = Instant::now();

    let review = session.review(Target::WorkingTree).await;

    assert_eq!(review.load, Load::Ready);
    assert!(started.elapsed() < Duration::from_secs(HELD_SECS / 2));
}

// E19 AC 5: an unfinished merge there is named as one here.
// GIVEN a repository in the middle of a merge without a conflict
// WHEN it is opened as a folder and through ssh
// THEN both say "merge"
#[tokio::test]
async fn an_unfinished_merge_on_the_server_is_named() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo();
    let head = git(&repo, &["rev-parse", "HEAD"]);
    write(&repo, ".git/MERGE_HEAD", format!("{head}\n"));
    let session = sandbox.start();

    for source in [folder(&repo), remote(HOST, &repo)] {
        let review = session.open(source).await;

        assert_eq!(review.staging.unfinished, Some("merge"));
    }
}

// E19 AC 8: two machines, the same path, nothing shared.
// GIVEN the same repository opened here and through ssh
// WHEN a draft and a project setting are saved in each
// THEN each has its own draft
// AND its own key in project-settings.json
// AND its own line in projects.json
#[tokio::test]
async fn the_server_and_this_computer_keep_their_own_files() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo();
    let session = sandbox.start();
    let address = format!("ssh://devbox{}", repo.display());
    let keys = [repo.to_str().unwrap().to_string(), address];

    for (source, key, body) in [
        (folder(&repo), &keys[0], "here"),
        (remote(HOST, &repo), &keys[1], "there"),
    ] {
        let review = session.open(source).await;
        assert!(review.drafts.is_empty(), "{:?}", review.drafts);
        session.draft(body).await;
        session.core.send(UiMsg::SetProjectSetting(
            key.clone(),
            Setting::DiffView(DiffView::Split),
        ));
    }
    let back = session.open(folder(&repo)).await;

    let bodies: Vec<&str> = back.drafts.iter().map(|draft| &*draft.body).collect();
    assert_eq!(bodies, ["here"]);
    let mut wanted = keys.to_vec();
    wanted.sort();
    until(|| {
        let settings: serde_json::Value =
            serde_json::from_str(&sandbox.state_file("project-settings.json")).unwrap_or_default();
        let mut found: Vec<String> = settings
            .as_object()
            .map(|map| map.keys().cloned().collect())
            .unwrap_or_default();
        found.sort();
        let mut lines: Vec<String> =
            serde_json::from_str(&sandbox.state_file("projects.json")).unwrap_or_default();
        lines.sort();
        found == wanted && lines == wanted
    })
    .await;
}

// E19 AC 9, 19: what a login script prints is dropped.
// GIVEN a login script that prints hello
// WHEN a review loads
// THEN it equals the folder's
#[tokio::test]
async fn a_login_script_that_prints_is_ignored() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo();
    sandbox.ssh.set("noise", "hello\n");
    let session = sandbox.start();

    assert_equal_to_the_folder(&session, &repo).await;

    sandbox.left_nothing().await;
}

// E19 AC 9: an old end mark is not taken for this one.
// GIVEN a login script that prints a whole earlier answer with its end mark
// WHEN a review loads
// THEN it equals the folder's
#[tokio::test]
async fn a_login_script_with_an_end_mark_of_its_own_is_ignored() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo();
    sandbox.ssh.set("replay", "");
    let session = sandbox.start();

    assert_equal_to_the_folder(&session, &repo).await;
    let again = shown(&session.review(Target::WorkingTree).await);

    assert_eq!(again, shown(&session.open(folder(&repo)).await));
    sandbox.left_nothing().await;
}

// E19 AC 9: a login script can't fill the memory.
// GIVEN a login script that prints 2 MiB
// WHEN the project opens
// THEN it fails with "The login script of devbox prints too much"
#[tokio::test]
async fn a_login_script_that_prints_too_much_fails() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo();
    sandbox.ssh.set("noise", &"x".repeat(NOISE_BYTES));
    let session = sandbox.start();

    let text = session.open_failed(remote(HOST, &repo)).await;

    assert_eq!(text, "The login script of devbox prints too much");
    sandbox.left_nothing().await;
}

// E19 AC 10: the script runs in any POSIX shell.
// GIVEN the server's sh is dash, bash --posix, busybox sh
// WHEN the repository of AC 5 is opened both ways
// THEN they are equal, and a shell that isn't installed is printed
#[tokio::test]
async fn every_shell_gives_the_same_review() {
    let shells = [("dash", ""), ("bash", " --posix"), ("busybox", " sh")];
    let path = env::var_os("PATH").unwrap();

    for (shell, flag) in shells {
        let Some(program) = env::split_paths(&path)
            .map(|entry| entry.join(shell))
            .find(|candidate| candidate.is_file())
        else {
            println!("skipped: {shell} isn't installed");
            continue;
        };
        let sandbox = Sandbox::new();
        let repo = sandbox.repo();
        sandbox
            .ssh
            .set("shell", &format!("{}{flag}", program.display()));
        let session = sandbox.start();

        assert_equal_to_the_folder(&session, &repo).await;
    }
}

// E19 AC 11: each way ssh fails has its own text.
// GIVEN ssh ends with code 255 and the stderr of rows 3, 4, 6 to 9, or a firewall's refusal
// WHEN the project opens
// THEN it fails with the text of the row
#[tokio::test]
async fn each_failure_of_ssh_has_its_text() {
    let rows = [
        (
            "@@@@@@@@\nWARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!\nHost key verification failed.",
            "The host key of devbox has changed. Find out why before you connect again; if it is right, run ssh-keygen -R devbox",
        ),
        (
            "Host key verification failed.",
            "The host key of devbox is unknown: connect once with ssh devbox in a terminal",
        ),
        (
            "me@devbox: Permission denied (publickey,password).",
            "devbox refused your key: load it with ssh-add, then retry",
        ),
        (
            "Received disconnect from 10.0.0.1 port 22:2: Too many authentication failures",
            "devbox refused too many keys: name the right one with IdentityFile and IdentitiesOnly in your ssh config",
        ),
        (
            "ssh: Could not resolve hostname devbox: Name or service not known",
            "Couldn't reach devbox: ssh: Could not resolve hostname devbox: Name or service not known",
        ),
        (
            "ssh: connect to host devbox port 22: Connection refused",
            "Couldn't reach devbox: ssh: connect to host devbox port 22: Connection refused",
        ),
        (
            "Connection to devbox closed by remote host.",
            "Couldn't reach devbox: Connection to devbox closed by remote host.",
        ),
        (
            "Unable to negotiate with 10.0.0.1 port 22: no matching host key type found.",
            "Couldn't connect to devbox: Unable to negotiate with 10.0.0.1 port 22: no matching host key type found.",
        ),
        (
            "ssh: connect to host devbox port 22: Permission denied",
            "Couldn't reach devbox: ssh: connect to host devbox port 22: Permission denied",
        ),
    ];

    for (stderr, expected) in rows {
        let sandbox = Sandbox::new();
        sandbox.ssh.fail(255, stderr);
        let session = sandbox.start();

        let text = session
            .open_failed(remote(HOST, &sandbox.root.join("repo")))
            .await;

        assert_eq!(text, expected, "{stderr}");
    }
}

// E19 AC 11: a server that wants a code is told how to open a session.
// GIVEN ssh ends with 255 and "Permission denied (keyboard-interactive)."
// WHEN the project opens
// THEN the text gives ssh -fNM -S with rever's own socket, and the host
#[tokio::test]
async fn a_server_that_wants_a_code_names_the_socket() {
    let sandbox = Sandbox::new();
    sandbox
        .ssh
        .fail(255, "me@devbox: Permission denied (keyboard-interactive).");
    let session = sandbox.start();

    let text = session
        .open_failed(remote(HOST, &sandbox.root.join("repo")))
        .await;

    let socket = text
        .strip_prefix(
            "devbox asks for a password or a code. Open a session that rever can use: ssh -fNM -S ",
        )
        .and_then(|rest| rest.strip_suffix(" devbox"));
    assert!(socket.is_some_and(|socket| socket.contains("%C")), "{text}");
}

// E19 AC 11a: a server that failed is remembered.
// GIVEN a project of devbox that failed
// WHEN a local project opens
// THEN both are in projects.json
#[tokio::test]
async fn a_failed_server_project_is_still_saved() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo();
    let session = sandbox.start();
    session.open(remote(HOST, &repo)).await;
    sandbox.ssh.fail(
        255,
        "ssh: connect to host devbox port 22: Connection refused",
    );
    session.open_failed(remote(HOST, &repo)).await;

    session.open(folder(&repo)).await;

    let address = format!("ssh://devbox{}", repo.display());
    until(|| {
        let lines: Vec<String> =
            serde_json::from_str(&sandbox.state_file("projects.json")).unwrap_or_default();
        lines.contains(&address) && lines.contains(&repo.display().to_string())
    })
    .await;
}

// E19 AC 11b: no temporary folder on the server.
// GIVEN mktemp there fails with "Permission denied", so the script ends with 97
// WHEN a review loads
// THEN it fails with row 1
#[tokio::test]
async fn a_server_without_a_temporary_folder_says_so() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo();
    let session = sandbox.start();
    session.open(remote(HOST, &repo)).await;
    sandbox.ssh.set("no-mktemp", "");

    let text = session.failed_review().await;

    assert_eq!(
        text,
        "devbox can't make a temporary folder: mktemp: failed to create directory via template '/x': Permission denied"
    );
}

// E19 AC 11b: the connection drops.
// GIVEN the connection ends right after the start mark
// WHEN a review loads
// THEN it fails with "Couldn't reach devbox: the connection was lost"
#[tokio::test]
async fn a_connection_lost_after_the_mark_is_offline() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo();
    let session = sandbox.start();
    session.open(remote(HOST, &repo)).await;
    sandbox.ssh.set("cut", "mark");

    let text = session.failed_review().await;

    assert_eq!(text, LOST);
}

// E19 AC 11c: rows 12, 13 and 16 of the failures.
// GIVEN a login shell that refuses every command
// AND a folder that isn't there
// AND git there, which doesn't trust /srv/it's
// WHEN each project opens
// THEN each fails with the text of its row
#[tokio::test]
async fn a_refusal_of_the_server_has_its_text() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo();
    let session = sandbox.start();

    let gone = session
        .open_failed(remote(HOST, &repo.join("nowhere")))
        .await;
    assert_eq!(gone, "The folder doesn't exist");

    sandbox
        .ssh
        .fail(1, "This account is currently not available.");
    let refused = session.open_failed(remote(HOST, &repo)).await;
    assert_eq!(
        refused,
        "devbox doesn't run commands: This account is currently not available."
    );
    sandbox.ssh.unset("fail");

    sandbox.ssh.distrust("/srv/it's");
    let distrusted = session.open_failed(remote("other", &repo)).await;
    assert_eq!(
        distrusted,
        "other doesn't trust this folder, which belongs to another user. If you do, run there: git config --global --add safe.directory \"/srv/it's\""
    );

    // E19 AC 123: `*` would trust every folder there
    sandbox.ssh.distrust("*");
    let distrusted = session.open_failed(remote("third", &repo)).await;
    assert!(!distrusted.contains("safe.directory"), "{distrusted}");
}

// E19 AC 26: a session that the user opens after a failure is found.
// GIVEN devbox failed for want of a password
// WHEN the user has opened a session of their own and the project is opened again
// THEN rever joins it
#[tokio::test]
async fn a_session_opened_after_a_failure_is_joined() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo();
    let theirs = sandbox.root.join("their-master").display().to_string();
    sandbox.ssh.set("controlpath", &theirs);
    sandbox
        .ssh
        .fail(255, "me@devbox: Permission denied (password).");
    let session = sandbox.start();
    session.open_failed(remote(HOST, &repo)).await;
    let failed = sandbox.ssh.runs().len();
    sandbox.ssh.set("master-alive", "");
    sandbox.ssh.unset("fail");

    session.open(remote(HOST, &repo)).await;

    for run in &sandbox.ssh.runs()[failed..] {
        assert!(has_arg(run, &theirs), "{:?}", run.args);
    }
}

// E19 AC 11b: there is no ssh.
// GIVEN no ssh on PATH
// WHEN a review loads
// THEN it fails with "No ssh found on PATH"
#[tokio::test]
async fn a_computer_without_ssh_says_so() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo();
    let session = sandbox.start();
    session.open(remote(HOST, &repo)).await;
    fs::remove_file(sandbox.root.join("bin/ssh")).unwrap();

    let text = session.failed_review().await;

    assert_eq!(text, "No ssh found on PATH");
}

// E19 AC 12: never half an answer.
// GIVEN an answer that stops in the middle, one with a length one too long or too short, one of 2 GiB
// WHEN a review loads
// THEN it fails with row 2, or "devbox sent an answer that rever can't read"
// AND no files show
#[tokio::test]
async fn a_broken_answer_shows_no_files() {
    let cases = [
        ("cut", "middle", LOST),
        ("first-length", "+1", UNREADABLE),
        ("first-length", "-1", UNREADABLE),
        ("first-length", "2147483648", UNREADABLE),
    ];
    let sandbox = Sandbox::new();
    let repo = sandbox.repo();
    let session = sandbox.start();
    session.open(remote(HOST, &repo)).await;

    for (switch, value, expected) in cases {
        sandbox.ssh.set(switch, value);

        let text = session.failed_review().await;

        assert_eq!(text, expected, "{switch} {value}");
        sandbox.ssh.unset(switch);
    }

    // refused before the bytes come, not at the end of the output
    sandbox.ssh.set("hold", &HELD_SECS.to_string());
    sandbox.ssh.set("first-length", "2147483648");
    let started = Instant::now();
    assert_eq!(session.failed_review().await, UNREADABLE);
    assert!(started.elapsed() < Duration::from_secs(HELD_SECS / 2));
}

// E19 AC 12a: a broken repository on a server doesn't show the one around it.
// GIVEN a repository inside another one that has a changed file
// WHEN its .git/HEAD is removed and the review loads again
// THEN it fails and shows no files
#[tokio::test]
async fn a_broken_repository_shows_nothing_of_the_outer_one() {
    let sandbox = Sandbox::new();
    let outer = sandbox.repo();
    let inner = outer.join("inner");
    mixed_repo(&inner);
    let session = sandbox.start();
    session.open(remote(HOST, &inner)).await;
    fs::remove_file(inner.join(".git/HEAD")).unwrap();

    let text = session.failed_review().await;

    assert!(text.contains("not a git repository"), "{text}");
}

// E19 AC 13: the server's git is too old for rever.
// GIVEN git 2.29.2 on the server
// WHEN the project opens
// THEN it fails with "devbox has git 2.29.2; rever needs 2.30 or newer"
// WHEN it is upgraded to 2.41.0 and the project is opened again
// THEN it opens (AC 13a)
#[tokio::test]
async fn an_old_git_on_the_server_is_named_until_upgraded() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo();
    sandbox.ssh.set("git-version", "2.29.2");
    let session = sandbox.start();

    let text = session.open_failed(remote(HOST, &repo)).await;

    assert_eq!(text, "devbox has git 2.29.2; rever needs 2.30 or newer");
    sandbox.ssh.set("git-version", "2.41.0");
    session.open(remote(HOST, &repo)).await;
}

// E19 AC 13, 19: git 2.34 knows no --source and no --deduplicate.
// GIVEN git 2.34.1 on the server, which refuses --source, --deduplicate and worktree list -z
// WHEN the project opens, then a branch
// THEN the branch and the Explorer show
#[tokio::test]
async fn an_older_git_still_shows_a_branch_and_the_explorer() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo();
    sandbox.ssh.set("git-version", "2.34.1");
    let session = sandbox.start();
    session.open(remote(HOST, &repo)).await;

    assert!(!session.explorer().await.is_empty());
    let review = session.review(branch("refs/heads/feature")).await;

    assert_eq!(review.load, Load::Ready);
    assert!(!review.files.is_empty());
    assert!(!session.explorer().await.is_empty());
    sandbox.left_nothing().await;
}

// E19 AC 13: no git on the server.
// GIVEN no git on the server's PATH
// WHEN the project opens
// THEN it fails with "devbox has no git on its PATH"
#[tokio::test]
async fn a_server_without_git_says_so() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo();
    sandbox.ssh.remove_git();
    let session = sandbox.start();

    let text = session.open_failed(remote(HOST, &repo)).await;

    assert_eq!(text, "devbox has no git on its PATH");
}

// E19 AC 14: the server's own GIT_* variables change nothing.
// GIVEN GIT_DIR=/nope in the environment there
// WHEN the repository of AC 5 is opened both ways
// THEN they are equal
#[tokio::test]
async fn a_git_dir_on_the_server_is_ignored() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo();
    sandbox.ssh.set("env", "GIT_DIR=/nope");
    let session = sandbox.start();

    assert_equal_to_the_folder(&session, &repo).await;
}

// E19 AC 15: leaving a slow review ends its ssh.
// GIVEN a branch review that loads for long
// WHEN another target is opened
// THEN the first ssh has ended within 2 s
// AND the second review loads
#[tokio::test]
async fn another_target_ends_the_slow_ssh() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo();
    let held = sandbox.root.join("held");
    sandbox.server_hook(
        "before-diff",
        &format!(
            "case \"$*\" in *main...*) : > '{}'; sleep {HELD_SECS} ;; esac",
            held.display()
        ),
    );
    let session = sandbox.start();
    session.open(remote(HOST, &repo)).await;
    session.core.send(UiMsg::OpenReview(
        session.project_id(),
        branch("refs/heads/feature"),
    ));
    until(|| held.exists()).await;
    let slow: Vec<u32> = sandbox
        .ssh
        .runs()
        .iter()
        .filter(|run| !run.ended && run.script.contains("main..."))
        .map(|run| run.pid)
        .collect();
    assert!(!slow.is_empty());

    session
        .core
        .send(UiMsg::OpenReview(session.project_id(), Target::WorkingTree));

    within(CANCEL_SECS, || slow.iter().all(|&pid| !alive(pid))).await;
    session
        .wait_for(|state| {
            current_review(state).is_some_and(|review| {
                review.target == Target::WorkingTree && review.load == Load::Ready
            })
        })
        .await;
}

// E19 AC 16: 40 untracked files cost no extra round trips.
// GIVEN 40 untracked files
// WHEN the review loads
// THEN its chain is at most 3
// AND at most 8 git ran at once
#[tokio::test]
async fn many_untracked_files_go_in_one_batch() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo();
    for number in 0..UNTRACKED {
        write(&repo, &format!("untracked-{number}.txt"), "u\n");
    }
    let marks = sandbox.root.join("marks");
    for (hook, mark) in [("before-diff", "+"), ("after-diff", "-")] {
        sandbox.server_hook(
            hook,
            &format!(
                "case \"$*\" in *--no-index*) echo {mark} >> '{}'; sleep 0.1 ;; esac",
                marks.display()
            ),
        );
    }
    let session = sandbox.start();
    session.open(remote(HOST, &repo)).await;
    let from = sandbox.ssh.runs().len();
    fs::remove_file(&marks).unwrap();

    let review = session.review(Target::WorkingTree).await;

    let untracked = review
        .files
        .iter()
        .filter(|file| file.new_path.starts_with("untracked-"))
        .count();
    assert_eq!(untracked, UNTRACKED);
    let chain = sandbox.ssh.chain(from..usize::MAX);
    assert!((1..=REVIEW_CHAIN).contains(&chain), "{chain}");
    let (mut running, mut most) = (0_usize, 0);
    for mark in fs::read_to_string(&marks).unwrap().lines() {
        if mark == "+" {
            running += 1;
            most = most.max(running);
        } else {
            running -= 1;
        }
    }
    assert!((1..=AT_ONCE).contains(&most), "{most}");
}

// E19 AC 17: a server's project needs no git here.
// GIVEN no git on this computer
// WHEN the ssh project opens
// THEN it loads
#[tokio::test]
async fn a_server_project_needs_no_git_here() {
    let sandbox = Sandbox::without_local_git();
    let repo = sandbox.repo();
    let session = sandbox.start();

    let review = session.open(remote(HOST, &repo)).await;

    assert!(!review.files.is_empty());
}

// E19 AC 18: a name is never a command.
// GIVEN a file $(touch x), a branch a;touch${IFS}y and a folder with a newline
// WHEN the repository is read both ways
// THEN the reviews are equal
// AND neither x nor y exists
#[tokio::test]
async fn hostile_names_run_nothing() {
    let sandbox = Sandbox::new();
    let repo = sandbox.root.join("odd\nfolder");
    mixed_repo(&repo);
    write(&repo, "$(touch x)", "one\n");
    git(&repo, &["branch", "a;touch${IFS}y"]);
    let session = sandbox.start();
    let odd = branch("refs/heads/a;touch${IFS}y");

    assert_equal_to_the_folder(&session, &repo).await;
    let there = shown(&session.review(odd.clone()).await);
    let there_text = session.file_text("folder/inner.txt").await;
    session.open(folder(&repo)).await;
    let here = shown(&session.review(odd).await);
    let here_text = session.file_text("folder/inner.txt").await;

    assert_eq!((there, there_text), (here, here_text));
    let mut folders = vec![sandbox.root.clone()];
    while let Some(dir) = folders.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            assert!(
                entry.file_name() != "x" && entry.file_name() != "y",
                "{:?}",
                entry.path()
            );
            if entry.file_type().unwrap().is_dir() {
                folders.push(entry.path());
            }
        }
    }
}

// E19 AC 21: the account's token stays on this computer.
// GIVEN the token ghp_e19secret for the account of the project's GitHub remote
// WHEN the project opens, its list loads and an MR is opened
// THEN the list shows and the MR opens
// AND no script and no argument holds the token
#[tokio::test]
async fn the_token_never_reaches_the_server() {
    let sandbox = Sandbox::new();
    let origin = build_mr_origin(&sandbox.root.join("forge"));
    let server = FakeGitLab::start_on(0, true, origin.github_answer(TOKEN));
    let url = &server.url;
    origin.use_ssh();
    write(
        &sandbox.root,
        "config/settings.toml",
        format!(
            "[[accounts]]\nurl = \"{url}\"\nforge = \"github\"\nca = \"{}\"\n",
            tls_ca().display()
        ),
    );
    write(
        &sandbox.root,
        "state/tokens.json",
        format!("{{\"{url}\":\"{TOKEN}\"}}"),
    );
    let session = sandbox.start();
    session.open(remote(HOST, &origin.repo)).await;
    let project_id = session.project_id();

    session.core.send(UiMsg::ListMrs(project_id));
    session
        .wait_for(|state| {
            state
                .mr_lists
                .get(&project_id)
                .is_some_and(|list| list.load == Load::Ready)
        })
        .await;
    session.core.send(UiMsg::OpenMr(project_id, "#482".into()));

    session
        .wait_for(|state| {
            current_review(state).is_some_and(|review| {
                matches!(review.target, Target::Mr { number: 482, .. })
                    && review.load == Load::Ready
            })
        })
        .await;
    let runs = sandbox.ssh.runs();
    assert!(!runs.is_empty());
    for run in runs {
        assert!(!run.script.contains(TOKEN), "{}", run.script);
        assert!(!has_arg(&run, TOKEN), "{:?}", run.args);
    }
    assert!(!sandbox.ssh.git_log().contains(TOKEN));
    assert!(!sandbox.local_git_log().contains("fetch"));
}

// E19 AC 22: the exact arguments of ssh.
// GIVEN the hosts me@devbox:2222 and [::1]
// WHEN the project opens
// THEN each run has the fixed options, only Control options besides, and ends in
// "-p 2222 … -- me@devbox sh -s" or "-- ::1 sh -s"
// AND SSH_ASKPASS_REQUIRE is never
#[tokio::test]
async fn the_arguments_of_ssh_are_exact() {
    let cases: [(&str, &[&str], &[&str]); 2] = [
        (
            "me@devbox:2222",
            &["-p", "2222"],
            &["--", "me@devbox", "sh", "-s"],
        ),
        ("[::1]", &[], &["--", "::1", "sh", "-s"]),
    ];

    for (host, port, end) in cases {
        let sandbox = Sandbox::new();
        let repo = sandbox.repo();
        let session = sandbox.start();

        session.open(remote(host, &repo)).await;

        let runs = sandbox.ssh.runs();
        assert!(!runs.is_empty());
        for run in runs {
            let start: Vec<&str> = FIXED_ARGS.iter().chain(port).copied().collect();
            let args: Vec<&str> = run.args.iter().map(String::as_str).collect();
            assert!(args.starts_with(&start), "{args:?}");
            assert!(args.ends_with(end), "{args:?}");
            let sharing = &args[start.len()..args.len() - end.len()];
            assert!(
                sharing.chunks(2).all(|pair| pair.len() == 2
                    && pair[0] == "-o"
                    && pair[1].starts_with("Control")),
                "{args:?}"
            );
            assert_eq!(run.askpass, "never");
        }
    }
}

// E19 AC 74: the editor is still refused for a server.
// Superseded 2026-12-30 (E19, step 6): the editor opens the server's file
// GIVEN an ssh project
// WHEN open in editor is sent
// THEN zed gets the file's ssh address
// AND no git ran here
#[tokio::test]
async fn the_editor_opens_a_file_of_a_server() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo();
    let opened = sandbox.root.join("editor.txt");
    fake_editor(&sandbox.root.join("bin"), "zed", &opened, 0);
    let mut config = sandbox.config();
    config.visual = Some("zed".into());
    let session = Session {
        core: Core::start(config).unwrap(),
    };
    session.open(remote(HOST, &repo)).await;
    let review_id = current_review(&session.state()).unwrap().review_id;

    session
        .core
        .send(UiMsg::OpenInEditor(review_id, "unstaged.txt".into(), 1));

    let expected = format!("zed\nssh://devbox{}/unstaged.txt:1\n", repo.display());
    until(|| fs::read_to_string(&opened).is_ok_and(|text| text == expected)).await;
    assert_no_git_here(&sandbox);
}

// E19 AC 24: a slow git isn't a dead server.
// GIVEN a git call that takes longer than the wait for the start mark
// WHEN a review loads
// THEN it loads
#[tokio::test]
async fn a_slow_git_after_the_mark_still_loads() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo();
    let mut config = sandbox.config();
    config.ssh.mark_wait = Duration::from_secs(MARK_WAIT_SECS);
    let session = Session {
        core: Core::start(config).unwrap(),
    };
    session.open(remote(HOST, &repo)).await;
    sandbox.server_hook("before-status", &format!("sleep {SLOW_GIT_SECS}"));

    let review = session.review(Target::WorkingTree).await;

    assert_eq!(review.load, Load::Ready);
}

// E19 AC 24: a server that says nothing is given up.
// GIVEN a server that doesn't start the script within the wait for the start mark
// WHEN the project opens
// THEN it fails with "Couldn't reach devbox: no answer in 1 s"
#[tokio::test]
async fn a_silent_server_is_given_up() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo();
    sandbox.ssh.set("delay", &HELD_SECS.to_string());
    let mut config = sandbox.config();
    config.ssh.mark_wait = Duration::from_secs(1);
    let session = Session {
        core: Core::start(config).unwrap(),
    };

    let text = session.open_failed(remote(HOST, &repo)).await;

    assert_eq!(text, "Couldn't reach devbox: no answer in 1 s");
}

// E19 AC 25: a socket path that is too long for the system is not used.
// GIVEN a runtime folder of 60 characters
// WHEN the project opens
// THEN each run has ControlPath=none and no other Control option
#[tokio::test]
async fn a_long_runtime_folder_shares_nothing() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo();
    let mut config = sandbox.config();
    config.ssh.runtime_dir = Some(sandbox.root.join("r".repeat(LONG_DIR)));
    let session = Session {
        core: Core::start(config).unwrap(),
    };

    session.open(remote(HOST, &repo)).await;

    for run in sandbox.ssh.runs() {
        let control: Vec<&String> = run
            .args
            .iter()
            .filter(|arg| arg.contains("Control"))
            .collect();
        assert_eq!(control, ["ControlPath=none"]);
    }
}

// E19 AC 26: a living session of the user's is joined, never taken over.
// GIVEN ssh -G names a controlpath and ssh -O check on it says yes
// WHEN the project opens
// THEN every run has that path with ControlMaster=no
#[tokio::test]
async fn a_living_master_of_the_user_is_joined() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo();
    let theirs = sandbox.root.join("their-master").display().to_string();
    sandbox.ssh.set("controlpath", &theirs);
    sandbox.ssh.set("master-alive", "");
    let session = sandbox.start();

    session.open(remote(HOST, &repo)).await;

    assert!(!sandbox.ssh.controls("check").is_empty());
    for run in sandbox.ssh.runs() {
        assert!(has_arg(&run, &theirs), "{:?}", run.args);
        assert!(has_arg(&run, "ControlMaster=no"), "{:?}", run.args);
    }
}

// E19 AC 26: without a living session rever uses its own.
// GIVEN ssh -G names a controlpath and ssh -O check on it says no
// WHEN the project opens
// THEN every run has rever's own path with ControlMaster=auto and ControlPersist=10m
#[tokio::test]
async fn a_dead_master_of_the_user_is_left_alone() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo();
    let theirs = sandbox.root.join("their-master").display().to_string();
    sandbox.ssh.set("controlpath", &theirs);
    let session = sandbox.start();

    session.open(remote(HOST, &repo)).await;

    assert!(!sandbox.ssh.controls("check").is_empty());
    for run in sandbox.ssh.runs() {
        assert!(!has_arg(&run, &theirs), "{:?}", run.args);
        assert!(has_arg(&run, "ControlMaster=auto"), "{:?}", run.args);
        assert!(has_arg(&run, "ControlPersist=10m"), "{:?}", run.args);
        assert!(has_arg(&run, "%C"), "{:?}", run.args);
    }
}

// E19 AC 27: quitting closes rever's sessions and no others.
// GIVEN one rever with its own socket, one that joined the user's session
// WHEN each quits
// THEN the first sends one ssh -O stop for its own socket
// AND the second sends none
#[tokio::test]
async fn quitting_stops_only_its_own_master() {
    let joined = Sandbox::new();
    let theirs = joined.root.join("their-master").display().to_string();
    joined.ssh.set("controlpath", &theirs);
    joined.ssh.set("master-alive", "");
    let own = Sandbox::new();

    for sandbox in [&joined, &own] {
        let repo = sandbox.repo();
        let session = sandbox.start();
        session.open(remote(HOST, &repo)).await;
    }

    until(|| !own.ssh.controls("stop").is_empty()).await;
    let stops = own.ssh.controls("stop");
    assert_eq!(stops.len(), 1);
    assert!(has_arg(&stops[0], "%C"), "{:?}", stops[0].args);
    assert!(joined.ssh.controls("stop").is_empty());
}

// E19 AC 28: an export of a server's review is written here.
// GIVEN a draft in an ssh project
// WHEN Export is sent
// THEN the file is written on this computer
#[tokio::test]
async fn a_server_review_is_exported_here() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo();
    let session = sandbox.start();
    session.open(remote(HOST, &repo)).await;
    session.draft("Why?").await;
    let path = sandbox.root.join("review.md");

    session
        .core
        .send(UiMsg::Export(path.clone(), "# Review\n".into()));

    until(|| fs::read_to_string(&path).is_ok_and(|text| text == "# Review\n")).await;
}

// E19 AC 101: a link that breaks without a word takes nothing from the screen.
// GIVEN a loaded review of a server's uncommitted changes
// WHEN ssh ends with 255 and says nothing, and Refresh is sent
// THEN the diff stays and offline says that the connection was lost
#[tokio::test]
async fn a_silent_end_of_ssh_is_offline() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo();
    let session = sandbox.start();
    session.open(remote(HOST, &repo)).await;
    let before = current_review(&session.state()).unwrap().clone();
    sandbox.ssh.set("fail", "255\n");

    session.core.send(UiMsg::Refresh(before.review_id));

    let state = session
        .wait_for(|state| current_review(state).is_some_and(|review| review.offline.is_some()))
        .await;
    let review = current_review(&state).unwrap();
    assert_eq!(review.offline.as_deref(), Some(LOST));
    assert_eq!(review.load, Load::Ready);
    assert!(!before.files.is_empty());
    assert_eq!(review.files, before.files);
}
