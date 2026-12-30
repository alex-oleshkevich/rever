#![cfg(unix)]

use std::{
    env, fs,
    io::Write,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
    time::{Duration, SystemTime},
};

use rever_core::{
    Change, Core, CoreConfig, Files, HunkAction, LineRef, LineSide, Load, NoticeId, Part, Project,
    ProjectLoad, Review, Source, SshConfig, State, Stored, Target, UiMsg, Work,
};
use rever_testkit::{
    FakeSsh, FixtureRepo, SshRun, build_staging_repo, empty_repo, fake_ssh, own_git, remote_pair,
    staging_repo,
};
use tempfile::TempDir;
use tokio::time::{sleep, timeout};

const WAIT_SECS: u64 = 60;
const POLL_MILLIS: u64 = 10;
const GATHER_MILLIS: u64 = 50;
const SLOW_HOOK_SECS: u64 = 3;
const SLOW_MARK_SECS: u64 = 5;
const MARK_WAIT_SECS: u64 = 4;
const LATE_MARK_SECS: u64 = 8;
const PRINTING_TENTHS: u32 = 50;
const HOOK_LINES: u32 = 3000;
const SHOWN_LINES: u32 = 40;
const PADDING: usize = 40;
const ANSWER_OUTPUT: usize = 65536;
// the marks, the codes and the lengths around the output
const ANSWER_FRAME: usize = 1024;
const PAST_SECS: u64 = 1_700_000_000;
const HOST: &str = "devbox";
const CHILD_TEST: &str = "REVER_TEST_CHILD_SSH_WRITE";
const UNKNOWN: &str = "Couldn't reach devbox: the connection was lost. Look whether it went through before you try again";
const MOVED_ON: &str =
    "The branch or the staged changes are no longer the ones on screen. Look again, then retry";

#[derive(Debug, PartialEq)]
enum Answer {
    Done(String),
    Failed(String, String),
    Notice(String),
}

fn done(text: &str) -> Answer {
    Answer::Done(text.into())
}

fn notice(text: &str) -> Answer {
    Answer::Notice(text.into())
}

fn refused(change: &Change) -> Answer {
    match change {
        Change::Commit(_) | Change::Push => Answer::Failed(MOVED_ON.into(), String::new()),
        _ => notice(MOVED_ON),
    }
}

fn stage(path: &str) -> Change {
    Change::Stage(Files::One(path.into()))
}

fn unstage_all() -> Change {
    Change::Unstage(Files::All)
}

fn commit(message: &str) -> Change {
    Change::Commit(message.into())
}

fn hunk(action: HunkAction, path: &str, line: u32) -> Change {
    Change::Hunk(
        action,
        path.into(),
        LineRef {
            side: LineSide::New,
            line,
        },
    )
}

// a child writes it, or a fork of another test can hold it open and exec fails as busy
fn script(path: &Path, body: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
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

fn hook(repo: &Path, name: &str, body: &str) {
    script(&repo.join(".git/hooks").join(name), body);
}

fn alive(pid: u32) -> bool {
    let output = Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    let state = String::from_utf8_lossy(&output.stdout);
    !state.trim().is_empty() && !state.trim().starts_with('Z')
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

// bin/git is this computer's git, server/ is the other machine; tools/git is the test's own
struct Sandbox {
    _dir: TempDir,
    root: PathBuf,
    ssh: FakeSsh,
}

impl Sandbox {
    fn new() -> Sandbox {
        // macOS's own temp folder is too long for a control socket
        let dir = TempDir::new_in("/tmp").unwrap();
        let root = dir.path().canonicalize().unwrap();
        let ssh = fake_ssh(&root.join("bin"), &root.join("server"));
        own_git(&root.join("bin"));
        own_git(&root.join("tools"));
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
            visual: None,
            editor: None,
            keyring: None,
            ssh: SshConfig {
                gather: Duration::from_millis(GATHER_MILLIS),
                ..SshConfig::default()
            },
        }
    }

    fn tool_git(&self) -> PathBuf {
        self.root.join("tools/git")
    }

    fn git(&self, repo: &Path, args: &[&str]) -> String {
        let mut command = Command::new(self.tool_git());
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
        String::from_utf8_lossy(&output.stdout).trim_end().into()
    }

    fn commit_file(&self, repo: &Path, name: &str) {
        fs::write(repo.join(name), "new\n").unwrap();
        self.git(repo, &["add", name]);
        self.git(repo, &["commit", "-q", "-m", name, "--", name]);
    }
}

struct Rig {
    sandbox: Sandbox,
    repo: PathBuf,
    source: Source,
    core: Core,
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.core.shutdown();
    }
}

impl Rig {
    async fn there(sandbox: Sandbox, repo: &Path) -> Rig {
        let config = sandbox.config();
        Rig::start(sandbox, config, there(repo), repo).await
    }

    async fn here(sandbox: Sandbox, repo: &Path) -> Rig {
        let config = sandbox.config();
        let source = Source::Local {
            path: repo.to_path_buf(),
        };
        Rig::start(sandbox, config, source, repo).await
    }

    async fn start(sandbox: Sandbox, config: CoreConfig, source: Source, repo: &Path) -> Rig {
        let core = Core::start(config).unwrap();
        let rig = Rig {
            sandbox,
            repo: repo.to_path_buf(),
            source,
            core,
        };
        rig.load().await;
        rig
    }

    async fn load(&self) {
        self.core.send(UiMsg::OpenProject(self.source.clone()));
        let state = self
            .wait_for(|state| {
                project(state).is_some_and(|project| matches!(project.load, ProjectLoad::Ready(_)))
                    && review(state).is_some()
            })
            .await;
        if review(&state).unwrap().target != Target::WorkingTree {
            self.core.send(UiMsg::OpenReview(
                state.active_project_id.unwrap(),
                Target::WorkingTree,
            ));
        }
        self.wait_for(|state| {
            review(state).is_some_and(|review| {
                review.target == Target::WorkingTree
                    && review.load == Load::Ready
                    && review.stored == Stored::Loaded
            })
        })
        .await;
    }

    async fn restart(&mut self) {
        self.core.shutdown();
        self.core = Core::start(self.sandbox.config()).unwrap();
        self.load().await;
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

    fn state(&self) -> Arc<State> {
        Arc::clone(&self.core.state().borrow())
    }

    fn review(&self) -> Arc<Review> {
        Arc::clone(review(&self.state()).unwrap())
    }

    async fn show(&self, part: Part) {
        self.core
            .send(UiMsg::ShowPart(self.review().review_id, part));
        self.wait_for(|state| {
            review(state).is_some_and(|review| review.part == part && settled(review))
        })
        .await;
    }

    fn start_write(&self, change: Change) {
        let shown = self.review();
        self.core
            .send(UiMsg::Write(shown.review_id, shown.load_id, change));
    }

    // AC 75: every write leaves the server's TMPDIR empty
    async fn write(&self, change: Change) -> Answer {
        let before = self.state();
        let old = project(&before).unwrap().work.clone();
        let seen: Vec<NoticeId> = before.notices.iter().map(|n| n.notice_id).collect();
        self.start_write(change);

        let state = self
            .wait_for(|state| {
                let work = &project(state).unwrap().work;
                let ended = *work != old && matches!(work, Work::Done { .. } | Work::Failed { .. });
                let noticed = state.notices.iter().any(|n| !seen.contains(&n.notice_id));
                (ended || noticed)
                    && !matches!(work, Work::Running { .. })
                    && review(state).is_some_and(|review| settled(review))
            })
            .await;
        self.left_nothing().await;

        if let Some(new) = state.notices.iter().find(|n| !seen.contains(&n.notice_id)) {
            return Answer::Notice(new.text.to_string());
        }
        match &project(&state).unwrap().work {
            Work::Done { text, .. } => Answer::Done(text.to_string()),
            Work::Failed { text, output, .. } => {
                Answer::Failed(text.to_string(), output.to_string())
            }
            other => panic!("the write did not end: {other:?}"),
        }
    }

    async fn left_nothing(&self) {
        let tmp = self.sandbox.ssh.tmp();
        until(|| fs::read_dir(&tmp).unwrap().next().is_none()).await;
    }

    fn git(&self, args: &[&str]) -> String {
        self.sandbox.git(&self.repo, args)
    }

    fn index(&self) -> String {
        self.git(&["ls-files", "-s"])
    }

    fn staged(&self) -> String {
        self.git(&["diff", "--cached", "--name-only"])
    }

    fn commits(&self) -> String {
        self.git(&["rev-list", "--count", "HEAD"])
    }

    // the runs whose script holds this word, which only one kind of write has
    fn runs_with(&self, word: &str) -> Vec<SshRun> {
        let runs = self.sandbox.ssh.runs();
        runs.into_iter()
            .filter(|run| run.script.contains(word))
            .collect()
    }

    fn server_hook(&self, name: &str, body: &str) {
        script(&self.sandbox.ssh.git_dir().join(name), body);
    }

    // a server hook that does `action` in the repository on its `nth` call and then is gone
    fn act_at(&self, name: &str, nth: u32, only: &str, action: &str) {
        let count = self.sandbox.root.join("hook-calls");
        let git = self.sandbox.tool_git();
        self.server_hook(
            name,
            &format!(
                r#"case "$*" in {only}) ;; *) exit 0 ;; esac
printf x >> '{count}'
[ "$(cat '{count}' | wc -c)" -eq {nth} ] || exit 0
rm "$0"
cd '{repo}' || exit
git() {{ '{git}' "$@" </dev/null >/dev/null 2>&1; }}
{action}"#,
                count = count.display(),
                repo = self.repo.display(),
                git = git.display(),
            ),
        );
    }

    fn acted(&self, name: &str) -> bool {
        !self.sandbox.ssh.git_dir().join(name).exists()
    }
}

fn there(repo: &Path) -> Source {
    Source::Ssh {
        host: HOST.into(),
        path: repo.to_str().unwrap().into(),
    }
}

fn project(state: &State) -> Option<&Project> {
    state
        .projects
        .iter()
        .find(|project| Some(project.project_id) == state.active_project_id)
}

fn review(state: &State) -> Option<&Arc<Review>> {
    state
        .reviews
        .values()
        .find(|review| Some(review.project_id) == state.active_project_id)
}

fn settled(review: &Review) -> bool {
    !matches!(review.load, Load::Loading { .. })
}

// a committed file moved by hand and added with intent, a link and two untracked files
fn prepare_every_kind(sandbox: &Sandbox, repo: &Path) {
    let lines: String = (1..=20).map(|line| format!("{line}\n")).collect();
    fs::write(repo.join("long.txt"), lines).unwrap();
    sandbox.git(repo, &["add", "long.txt"]);
    sandbox.git(repo, &["commit", "-q", "-m", "long", "--", "long.txt"]);
    fs::rename(repo.join("long.txt"), repo.join("long-moved.txt")).unwrap();
    sandbox.git(repo, &["add", "-N", "long-moved.txt"]);
    symlink("note1.txt", repo.join("link")).unwrap();
    fs::write(repo.join("it's.txt"), "it\n").unwrap();
}

// E19 AC 60, AC 75: staging on a server leaves the index that staging here leaves.
// GIVEN the same repository twice, one opened as a folder and one through ssh
// WHEN hunks are staged and unstaged, then a file, a deleted one, a renamed one, a link, it's.txt
//      and an untracked one are staged, one and then all are unstaged and all are staged
// THEN after each the answers and `ls-files -s` are the same
#[tokio::test]
async fn the_index_after_each_write_is_the_one_of_a_folder() {
    let (fixture_here, fixture_there) = (staging_repo(), staging_repo());
    let (sandbox_here, sandbox_there) = (Sandbox::new(), Sandbox::new());
    prepare_every_kind(&sandbox_here, fixture_here.path());
    prepare_every_kind(&sandbox_there, fixture_there.path());
    let here = Rig::here(sandbox_here, fixture_here.path()).await;
    let there = Rig::there(sandbox_there, fixture_there.path()).await;
    assert_eq!(there.index(), here.index());
    let steps = [
        (None, hunk(HunkAction::Stage, "f.txt", 22)),
        (Some(Part::Staged), hunk(HunkAction::Unstage, "g.txt", 22)),
        (Some(Part::All), stage("f.txt")),
        (None, stage("gone.txt")),
        (None, stage("long-moved.txt")),
        (None, stage("link")),
        (None, stage("it's.txt")),
        (None, stage("note1.txt")),
        (None, Change::Unstage(Files::One("name.txt".into()))),
        // back.txt differs only from the index, and is seen there
        (Some(Part::Unstaged), Change::Stage(Files::All)),
        (None, unstage_all()),
    ];

    for (part, change) in steps {
        if let Some(part) = part {
            here.show(part).await;
            there.show(part).await;
        }

        let answered = here.write(change.clone()).await;

        assert!(
            matches!(answered, Answer::Done(_)),
            "{change:?}: {answered:?}"
        );
        assert_eq!(there.write(change.clone()).await, answered, "{change:?}");
        assert_eq!(there.index(), here.index(), "{change:?}");
    }
}

// E19 AC 61, AC 75: a commit takes the message as typed.
// GIVEN staged files on feature, and a message with ', $(touch x), é and three lines
// WHEN it is committed
// THEN the commit has the staged tree and the message, and it says "Committed to feature"
// AND no file x appeared
#[tokio::test]
async fn a_commit_takes_the_message_as_typed() {
    let fixture = staging_repo();
    let sandbox = Sandbox::new();
    sandbox.git(fixture.path(), &["switch", "-q", "-c", "feature"]);
    let tree = sandbox.git(fixture.path(), &["write-tree"]);
    let rig = Rig::there(sandbox, fixture.path()).await;
    let message = "it's $(touch x)\né `touch x`\nthird";

    let answer = rig.write(commit(message)).await;

    assert_eq!(answer, done("Committed to feature"));
    assert_eq!(rig.git(&["rev-parse", "HEAD^{tree}"]), tree);
    assert_eq!(rig.git(&["log", "-1", "--format=%B"]), message);
    assert!(!rig.repo.join("x").exists());
    assert!(!rig.sandbox.ssh.home().join("x").exists());
}

// E19 AC 61b, AC 75: a hook that stages more is said.
// GIVEN a pre-commit hook that stages added.txt
// WHEN a commit is made
// THEN it says that the commit differs from what was staged
#[tokio::test]
async fn a_commit_that_a_hook_changed_says_so() {
    let fixture = staging_repo();
    hook(
        fixture.path(),
        "pre-commit",
        "echo more > added.txt; git add added.txt",
    );
    let rig = Rig::there(Sandbox::new(), fixture.path()).await;

    let answer = rig.write(commit("x")).await;

    assert_eq!(answer, done("The commit differs from what was staged"));
}

// E19 AC 61a, AC 75: the first commit of a repository.
// GIVEN an unborn HEAD with a staged file
// WHEN it is committed
// THEN the first commit is there
#[tokio::test]
async fn the_first_commit_is_made_on_a_server() {
    let fixture = empty_repo();
    let rig = Rig::there(Sandbox::new(), fixture.path()).await;

    let answer = rig.write(commit("First")).await;

    assert_eq!(answer, done("Committed to main"));
    assert_eq!(rig.git(&["log", "--format=%s"]), "First");
    assert_eq!(rig.git(&["ls-files"]), "staged.txt");
}

// E19 AC 61a, AC 75: a detached HEAD.
// GIVEN a detached HEAD with staged files
// WHEN it commits
// THEN it says "Committed without a branch"
#[tokio::test]
async fn a_commit_without_a_branch_says_so() {
    let fixture = staging_repo();
    let sandbox = Sandbox::new();
    sandbox.git(fixture.path(), &["checkout", "-q", "--detach"]);
    let rig = Rig::there(sandbox, fixture.path()).await;

    let answer = rig.write(commit("x")).await;

    assert_eq!(answer, done("Committed without a branch"));
    assert_eq!(rig.commits(), "2");
}

// E19 AC 62, AC 75: a push from a server, with an upstream and without one.
// GIVEN a commit to push, on a branch with an upstream and on a branch with none
// WHEN it is pushed
// THEN the origin has it, it says "Pushed to origin/<branch>" and the upstream is set
#[tokio::test]
async fn a_push_reaches_the_origin() {
    for (branch, has_upstream) in [("feature", true), ("plain", false)] {
        let (fixture, origin) = remote_pair();
        let sandbox = Sandbox::new();
        let repo = fixture.path();
        sandbox.git(repo, &["switch", "-q", "-c", branch]);
        if has_upstream {
            sandbox.git(repo, &["push", "-q", "-u", "origin", branch]);
        }
        sandbox.commit_file(repo, "pushed.txt");
        let rig = Rig::there(sandbox, repo).await;

        let answer = rig.write(Change::Push).await;

        assert_eq!(answer, done(&format!("Pushed to origin/{branch}")));
        assert_eq!(
            rig.sandbox.git(&origin, &["rev-parse", branch]),
            rig.git(&["rev-parse", "HEAD"])
        );
        let upstream = format!("{branch}@{{upstream}}");
        assert_eq!(
            rig.git(&["rev-parse", "--abbrev-ref", &upstream]),
            format!("origin/{branch}")
        );
    }
}

// E19 AC 63, AC 75: what changed on the server since it was shown is not staged.
// GIVEN f.txt changed on the server after rever showed it
// WHEN it is staged
// THEN the notice says it changed, and the index is as before
#[tokio::test]
async fn a_file_changed_on_the_server_is_not_staged() {
    let fixture = staging_repo();
    let rig = Rig::there(Sandbox::new(), fixture.path()).await;
    let index = rig.index();
    fs::write(rig.repo.join("f.txt"), "later\n").unwrap();

    let answer = rig.write(stage("f.txt")).await;

    assert_eq!(
        answer,
        notice("f.txt changed since you read it, so nothing was staged")
    );
    assert_eq!(rig.index(), index);
}

const ADD: &str = "git add note1.txt";
const SWITCH: &str = "git switch -q -c other";
const COMMIT: &str = "git commit -q --allow-empty -m other";

// `after-status` runs once the token and the status of a check are done: the change lands
// between the token and the write. `nth` is the check that is the last one before the write.
async fn refused_between(change: Change, nth: u32, action: &str) -> (FixtureRepo, Rig) {
    let fixture = staging_repo();
    let rig = Rig::there(Sandbox::new(), fixture.path()).await;
    rig.act_at("after-status", nth, "*", action);

    let answer = rig.write(change.clone()).await;

    assert!(rig.acted("after-status"), "{change:?}: no check ran");
    assert_eq!(answer, refused(&change), "{change:?}");
    (fixture, rig)
}

// E19 AC 64, AC 75: nothing is written over a file staged between the token and the write.
// GIVEN another file staged on the server after the last check before the write
// WHEN a commit, an unstage, a hunk or a stage is sent
// THEN nothing is written and the text is that the staged changes moved on
#[tokio::test]
async fn a_file_staged_before_the_write_stops_it() {
    let cases = [
        (commit("Message"), 1),
        (unstage_all(), 1),
        (hunk(HunkAction::Stage, "f.txt", 22), 1),
        // a stage checks before and after it hashes
        (stage("f.txt"), 2),
    ];

    for (change, nth) in cases {
        let (_fixture, rig) = refused_between(change.clone(), nth, ADD).await;

        assert_eq!(rig.commits(), "1", "{change:?}");
        let staged = rig.staged();
        let has = |name: &str| staged.lines().any(|line| line == name);
        assert!(has("note1.txt"), "{change:?}: {staged}");
        assert!(has("back.txt"), "{change:?}: {staged}");
        assert!(!has("f.txt"), "{change:?}: {staged}");
    }
}

// E19 AC 64, AC 75: a commit never lands on a branch switched to before the write.
// GIVEN the branch switched on the server after the check
// WHEN a commit is sent
// THEN nothing is committed
#[tokio::test]
async fn a_switched_branch_stops_a_commit() {
    let (_fixture, rig) = refused_between(commit("Message"), 1, SWITCH).await;

    assert_eq!(rig.commits(), "1");
}

// E19 AC 64, AC 75: nor is another branch pushed.
// GIVEN a commit to push, and the branch switched on the server after the check
// WHEN a push is sent
// THEN the origin is as before
#[tokio::test]
async fn a_switched_branch_stops_a_push() {
    let (fixture, origin) = remote_pair();
    let sandbox = Sandbox::new();
    sandbox.commit_file(fixture.path(), "pushed.txt");
    let rig = Rig::there(sandbox, fixture.path()).await;
    let main = rig.sandbox.git(&origin, &["rev-parse", "main"]);
    rig.act_at("after-status", 1, "*", SWITCH);

    let answer = rig.write(Change::Push).await;

    assert!(rig.acted("after-status"));
    assert_eq!(answer, refused(&Change::Push));
    assert_eq!(rig.sandbox.git(&origin, &["rev-parse", "main"]), main);
}

// E19 AC 64, AC 75: a commit made before the write stops it.
// GIVEN a commit made on the server after the check
// WHEN a commit is sent
// THEN it is not made
#[tokio::test]
async fn a_commit_made_before_the_write_stops_a_commit() {
    let (_fixture, rig) = refused_between(commit("Message"), 1, COMMIT).await;

    assert_eq!(rig.commits(), "2");
    assert_eq!(rig.git(&["log", "-1", "--format=%s"]), "other");
}

// E19 AC 64, AC 75: a merge begun before the write stops it.
// GIVEN MERGE_HEAD made when the write makes its token again, after everything was looked at:
//       the hook hangs on the second `rev-parse -q --verify HEAD`, the first one is the check's
// WHEN a commit is sent
// THEN it is not made
#[tokio::test]
async fn a_merge_begun_before_the_write_stops_a_commit() {
    let fixture = staging_repo();
    let rig = Rig::there(Sandbox::new(), fixture.path()).await;
    rig.act_at(
        "before-rev-parse",
        2,
        "*'rev-parse -q --verify HEAD'",
        r#"'GIT' rev-parse HEAD > .git/MERGE_HEAD"#
            .replace("GIT", rig.sandbox.tool_git().to_str().unwrap())
            .as_str(),
    );

    let answer = rig.write(commit("Message")).await;

    assert!(rig.acted("before-rev-parse"));
    assert_eq!(answer, refused(&commit("Message")));
    assert_eq!(rig.commits(), "1");
}

// E19 AC 64a, AC 75: a file staged between the token and the status of one check.
// GIVEN another file staged by `before-status`, which runs after the token of the check
// WHEN a commit or an unstage is sent
// THEN it is refused, and nothing is written
#[tokio::test]
async fn a_file_staged_between_the_token_and_the_status_stops_the_write() {
    for change in [commit("Message"), unstage_all()] {
        let fixture = staging_repo();
        let rig = Rig::there(Sandbox::new(), fixture.path()).await;
        rig.act_at("before-status", 1, "*", ADD);

        let answer = rig.write(change.clone()).await;

        assert!(rig.acted("before-status"), "{change:?}");
        assert_eq!(answer, refused(&change), "{change:?}");
        assert_eq!(rig.commits(), "1");
        assert!(rig.staged().lines().any(|line| line == "back.txt"));
    }
}

// E19 AC 65, AC 75: an agent that edits doesn't stop a commit.
// GIVEN an unstaged file that changes between the check and the write
// WHEN a commit is sent
// THEN it goes through
#[tokio::test]
async fn an_unstaged_edit_does_not_stop_a_commit() {
    let fixture = staging_repo();
    let rig = Rig::there(Sandbox::new(), fixture.path()).await;
    rig.act_at("after-status", 1, "*", "echo later >> f.txt");

    let answer = rig.write(commit("x")).await;

    assert!(rig.acted("after-status"));
    assert_eq!(answer, done("Committed to main"));
    assert_eq!(rig.commits(), "2");
}

// E19 AC 66, AC 75: a failing hook shows the end of its output, in order.
// GIVEN a pre-commit that prints 3,000 numbered lines, odd ones on stderr, and fails
// WHEN a commit is sent
// THEN it is "Commit failed" with the last 40 lines in order
// AND the answer of the write's script holds at most 64 KiB of them, and the message stays
#[tokio::test]
async fn a_long_hook_output_comes_back_as_its_end() {
    let fixture = staging_repo();
    let padding = "-".repeat(PADDING);
    hook(
        fixture.path(),
        "pre-commit",
        &format!(
            r#"i=1
while [ $i -le {HOOK_LINES} ]; do
  if [ $((i % 2)) = 1 ]; then echo "line $i {padding}" >&2; else echo "line $i {padding}"; fi
  i=$((i+1))
done
exit 1"#
        ),
    );
    let rig = Rig::there(Sandbox::new(), fixture.path()).await;
    rig.sandbox.ssh.set("of-write", "'commit'");
    rig.sandbox.ssh.set("write-keep", "");

    let answer = rig.write(commit("x")).await;

    let Answer::Failed(text, output) = answer else {
        panic!("{answer:?}");
    };
    assert_eq!(text, "Commit failed");
    let lines: Vec<&str> = output.trim_end().lines().collect();
    let expected: Vec<String> = (HOOK_LINES - SHOWN_LINES + 1..=HOOK_LINES)
        .map(|line| format!("line {line} {padding}"))
        .collect();
    assert_eq!(lines, expected);
    let runs = rig.runs_with("'commit'");
    assert_eq!(runs.len(), 1);
    let answered = rig.sandbox.ssh.answer(runs[0].pid).len();
    assert!(answered <= ANSWER_OUTPUT + ANSWER_FRAME, "{answered}");
    assert_eq!(&*rig.review().message.text, "x");
    assert_eq!(rig.commits(), "1");
}

// E19 AC 66a, AC 75: a process that a hook leaves behind isn't waited for.
// GIVEN a pre-commit that leaves a process which keeps printing for 5 s
// WHEN a commit is sent
// THEN it says "Committed to feature" before those 5 s are over
#[tokio::test]
async fn a_printing_process_left_by_a_hook_is_not_waited_for() {
    let fixture = staging_repo();
    let sandbox = Sandbox::new();
    sandbox.git(fixture.path(), &["switch", "-q", "-c", "feature"]);
    let over = sandbox.root.join("over");
    hook(
        fixture.path(),
        "pre-commit",
        &format!(
            "(i=0; while [ $i -lt {PRINTING_TENTHS} ]; do echo still; sleep 0.1; i=$((i+1)); done; : > '{}') &",
            over.display()
        ),
    );
    let rig = Rig::there(sandbox, fixture.path()).await;

    let answer = rig.write(commit("x")).await;

    assert_eq!(answer, done("Committed to feature"));
    assert!(!over.exists(), "the answer waited for the process");
    until(|| over.exists()).await;
}

// E19 AC 67, AC 75: quitting after the start doesn't stop a commit.
// GIVEN a pre-commit that takes 3 s
// WHEN rever quits once the hook runs
// THEN the commit is there afterwards
#[tokio::test]
async fn a_commit_on_a_server_outlives_rever() {
    let fixture = staging_repo();
    let sandbox = Sandbox::new();
    let started = sandbox.root.join("started");
    hook(
        fixture.path(),
        "pre-commit",
        &format!(": > '{}'\nsleep {SLOW_HOOK_SECS}", started.display()),
    );
    let rig = Rig::there(sandbox, fixture.path()).await;
    rig.start_write(commit("x"));
    until(|| started.exists()).await;

    rig.core.shutdown();

    until(|| rig.commits() == "2").await;
    assert_eq!(rig.git(&["log", "-1", "--format=%s"]), "x");
    rig.left_nothing().await;
}

// E19 AC 67a, AC 75: a commit that never started is not made, and its message is kept.
// GIVEN a server that takes 5 s before the start mark of the write
// WHEN a commit is sent and rever quits
// THEN there is no commit, and the message is there when rever opens again
#[tokio::test]
async fn quitting_before_the_start_mark_commits_nothing() {
    let fixture = staging_repo();
    let mut rig = Rig::there(Sandbox::new(), fixture.path()).await;
    rig.sandbox.ssh.set("of-write", "'commit'");
    rig.sandbox
        .ssh
        .set("write-delay", &SLOW_MARK_SECS.to_string());
    rig.start_write(commit("Message"));
    until(|| !rig.runs_with("'commit'").is_empty()).await;
    let pid = rig.runs_with("'commit'")[0].pid;

    rig.core.shutdown();
    until(|| !alive(pid)).await;

    assert_eq!(rig.commits(), "1");
    rig.left_nothing().await;
    rig.sandbox.ssh.unset("write-delay");
    rig.restart().await;
    assert_eq!(&*rig.review().message.text, "Message");
}

// E19 AC 68, AC 75: an unknown outcome says so, and the write is never sent again.
// GIVEN a link that ends after the start mark of the write, an answer that can't be read,
//       and a start mark that doesn't come
// WHEN a commit is sent
// THEN it fails with the text of the unknown outcome and no output, until a load shows the commit
// AND the script of the commit was sent once and the hook ran at most once
#[tokio::test]
async fn an_unknown_outcome_is_said_and_not_retried() {
    for (switch, value) in [
        ("write-cut", String::new()),
        ("write-garble", String::new()),
        ("write-delay", LATE_MARK_SECS.to_string()),
    ] {
        let fixture = staging_repo();
        let sandbox = Sandbox::new();
        let ran = sandbox.root.join("ran");
        hook(
            fixture.path(),
            "pre-commit",
            &format!("printf x >> '{}'", ran.display()),
        );
        let mut config = sandbox.config();
        if switch == "write-delay" {
            config.ssh.mark_wait = Duration::from_secs(MARK_WAIT_SECS);
        }
        let repo = fixture.path();
        let rig = Rig::start(sandbox, config, there(repo), repo).await;
        rig.sandbox.ssh.set("of-write", "'commit'");
        rig.sandbox.ssh.set(switch, &value);

        let answer = rig.write(commit("x")).await;

        // the load after it can already show that it went through
        assert!(
            answer == Answer::Failed(UNKNOWN.into(), String::new())
                || answer == done("Committed") && rig.git(&["log", "-1", "--format=%s"]) == "x",
            "{switch}: {answer:?}"
        );
        let runs = rig.runs_with("'commit'");
        assert_eq!(runs.len(), 1, "{switch}");
        until(|| !alive(runs[0].pid)).await;
        rig.left_nothing().await;
        assert!(
            fs::read_to_string(&ran).unwrap_or_default().len() <= 1,
            "{switch}"
        );
    }
}

// E19 AC 69, AC 75: the server's GIT_DIR doesn't move a write.
// GIVEN GIT_DIR=/nope in the server's environment
// WHEN a file is staged and committed
// THEN both go into the right repository
#[tokio::test]
async fn the_git_dir_of_the_server_does_not_move_a_write() {
    let fixture = staging_repo();
    let sandbox = Sandbox::new();
    sandbox.ssh.set("env", "GIT_DIR=/nope");
    let rig = Rig::there(sandbox, fixture.path()).await;

    assert_eq!(rig.write(stage("f.txt")).await, done("Staged f.txt"));
    assert_eq!(rig.write(commit("x")).await, done("Committed to main"));

    assert_eq!(rig.commits(), "2");
    let committed = rig.git(&["show", "--name-only", "--format=", "HEAD"]);
    assert!(committed.lines().any(|line| line == "f.txt"), "{committed}");
}

// The child of the next test: it does nothing when nobody asked for it.
#[tokio::test]
#[ignore = "run by no_script_holds_the_variables_of_this_computer"]
async fn commit_and_push_with_variables_of_its_own() {
    if env::var_os(CHILD_TEST).is_none() {
        return;
    }
    let (fixture, _origin) = remote_pair();
    let sandbox = Sandbox::new();
    fs::write(fixture.path().join("new.txt"), "new\n").unwrap();
    sandbox.git(fixture.path(), &["add", "new.txt"]);
    let rig = Rig::there(sandbox, fixture.path()).await;

    assert_eq!(rig.write(commit("x")).await, done("Committed to main"));
    assert_eq!(rig.write(Change::Push).await, done("Pushed to origin/main"));

    assert_eq!(rig.git(&["log", "-1", "--format=%an"]), "Fixture");
    for run in rig.sandbox.ssh.runs() {
        assert!(!run.script.contains("secret-here"), "{}", run.script);
        assert!(!run.script.contains("Here"), "{}", run.script);
    }
}

// E19 AC 70, AC 75: nothing of this computer's git variables reaches the server.
// GIVEN a process with GIT_SSH_COMMAND=secret-here and GIT_AUTHOR_NAME=Here
// WHEN it commits and pushes on a server
// THEN no script holds either
#[test]
fn no_script_holds_the_variables_of_this_computer() {
    let output = Command::new(env::current_exe().unwrap())
        .args([
            "--exact",
            "commit_and_push_with_variables_of_its_own",
            "--ignored",
        ])
        .env(CHILD_TEST, "1")
        .env("GIT_SSH_COMMAND", "secret-here")
        .env("GIT_AUTHOR_NAME", "Here")
        .output()
        .unwrap();

    let said = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{said}");
    assert!(said.contains("1 passed"), "{said}");
}

// E19 AC 71, AC 75: a hook on the server sees the user's own language.
// GIVEN a pre-commit that prints `env`
// WHEN a commit is sent
// THEN it has no LC_ALL and no GIT_OPTIONAL_LOCKS
// AND the ssh of the commit wasn't started with LC_ALL=C
#[tokio::test]
async fn a_commit_runs_without_a_forced_language() {
    let fixture = staging_repo();
    let sandbox = Sandbox::new();
    let seen = sandbox.root.join("env");
    hook(
        fixture.path(),
        "pre-commit",
        &format!("env > '{}'", seen.display()),
    );
    let rig = Rig::there(sandbox, fixture.path()).await;

    assert_eq!(rig.write(commit("x")).await, done("Committed to main"));

    let seen = fs::read_to_string(seen).unwrap();
    for name in ["LC_ALL=", "GIT_OPTIONAL_LOCKS="] {
        assert!(!seen.lines().any(|line| line.starts_with(name)), "{seen}");
    }
    let runs = rig.runs_with("'commit'");
    assert_eq!(runs.len(), 1);
    assert_ne!(runs[0].lc_all, "C");
}

// E19 AC 72, AC 75: a rejected push reads as it does here.
// GIVEN another clone pushed to main first
// WHEN a push is sent from the server
// THEN the text says origin/main has commits that yours doesn't, and nothing is forced
#[tokio::test]
async fn a_rejected_push_reads_as_here() {
    let (fixture, origin) = remote_pair();
    let sandbox = Sandbox::new();
    let other = sandbox.root.join("other");
    sandbox.git(
        &sandbox.root,
        &[
            "clone",
            "-q",
            origin.to_str().unwrap(),
            other.to_str().unwrap(),
        ],
    );
    sandbox.git(&other, &["config", "user.name", "Other"]);
    sandbox.git(&other, &["config", "user.email", "other@example.com"]);
    sandbox.commit_file(&other, "theirs.txt");
    sandbox.git(&other, &["push", "-q", "origin", "main"]);
    sandbox.commit_file(fixture.path(), "mine.txt");
    let rig = Rig::there(sandbox, fixture.path()).await;
    let theirs = rig.sandbox.git(&origin, &["rev-parse", "main"]);

    let answer = rig.write(Change::Push).await;

    let Answer::Failed(text, _) = answer else {
        panic!("{answer:?}");
    };
    assert_eq!(
        text,
        "origin/main has commits that yours doesn't. Pull them, or force push from a terminal if you rewrote yours"
    );
    assert_eq!(rig.sandbox.git(&origin, &["rev-parse", "main"]), theirs);
}

// E19 AC 72, AC 75: the server's own ssh is named where it fails.
// GIVEN a git on the server that prints, instead of a push, that ssh found no key or no host key
// WHEN a push is sent
// THEN the text is the one of a folder, "in a terminal on devbox"
#[tokio::test]
async fn a_push_without_a_key_names_the_server() {
    let cases = [
        (
            "git@example.com: Permission denied (publickey).",
            "rever can't ask for a password. Push once from a terminal on devbox, or set up ssh-agent or a credential helper",
        ),
        (
            "Host key verification failed.",
            "This server's ssh key isn't trusted yet. Connect once with ssh in a terminal on devbox, then push",
        ),
    ];
    let (fixture, _origin) = remote_pair();
    let sandbox = Sandbox::new();
    sandbox.commit_file(fixture.path(), "pushed.txt");
    let rig = Rig::there(sandbox, fixture.path()).await;

    for (line, expected) in cases {
        let message = rig.sandbox.root.join("message");
        fs::write(&message, format!("{line}\n")).unwrap();
        rig.server_hook(
            "before-push",
            &format!("cat '{}' >&2\nexit 128", message.display()),
        );

        let answer = rig.write(Change::Push).await;

        let Answer::Failed(text, _) = answer else {
            panic!("{answer:?}");
        };
        assert_eq!(text, expected);
    }
}

// E19 AC 73, AC 75: another git's lock on the server is named.
// GIVEN an index.lock in the repository on the server
// WHEN a file is staged
// THEN the text names the lock's path, and the lock is still there
#[tokio::test]
async fn an_index_lock_on_the_server_is_named() {
    let fixture = staging_repo();
    let rig = Rig::there(Sandbox::new(), fixture.path()).await;
    let lock = rig.repo.join(".git/index.lock");
    fs::write(&lock, "").unwrap();
    let index = rig.index();

    let answer = rig.write(stage("f.txt")).await;

    let path = fs::canonicalize(&lock).unwrap();
    assert_eq!(
        answer,
        notice(&format!(
            "Another git command is running here, or a crashed one left {} behind",
            path.display()
        ))
    );
    assert_eq!(rig.index(), index);
    assert!(lock.exists());
}

// E19 AC 76: an input that the server can't write whole writes nothing.
// GIVEN a server whose TMPDIR is full: mktemp gives a folder whose 0.i is a link to /dev/full
// WHEN an unstage or a commit is sent
// THEN nothing is written
#[cfg(target_os = "linux")]
#[tokio::test]
async fn an_input_that_cannot_be_written_writes_nothing() {
    for (change, word) in [(unstage_all(), "'reset'"), (commit("Message"), "'commit'")] {
        let fixture = staging_repo();
        let rig = Rig::there(Sandbox::new(), fixture.path()).await;
        let index = rig.index();
        rig.sandbox.ssh.set("full-input", "");

        let answer = rig.write(change.clone()).await;

        assert!(!matches!(answer, Answer::Done(_)), "{change:?}: {answer:?}");
        assert!(!rig.runs_with(word).is_empty(), "{change:?} was never sent");
        assert_eq!(rig.index(), index, "{change:?}");
        assert_eq!(rig.commits(), "1", "{change:?}");
    }
}

// E19 AC 77, AC 75: an edit within the second of the index's time is staged, as here.
// GIVEN core.trustctime=false, f.txt changed without changing its size or time,
//       and the index's time set to that same second
// WHEN it is loaded through ssh and staged
// THEN it says "Staged f.txt" and the index has the new text
#[tokio::test]
async fn a_change_within_the_index_second_is_staged_on_a_server() {
    let fixture = staging_repo();
    let sandbox = Sandbox::new();
    let repo = fixture.path();
    let target = repo.join("f.txt");
    let second = SystemTime::UNIX_EPOCH + Duration::from_secs(PAST_SECS);
    let set_modified = |path: &Path| {
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(second)
            .unwrap();
    };
    sandbox.git(repo, &["config", "core.trustctime", "false"]);
    // back.txt has HEAD's text with another file time: the load's diff would rewrite the index
    sandbox.git(repo, &["update-index", "back.txt"]);
    let old = format!("{}\n", sandbox.git(repo, &["show", ":f.txt"]).trim_end());
    fs::write(&target, &old).unwrap();
    set_modified(&target);
    sandbox.git(repo, &["update-index", "f.txt"]);
    let new = old.replacen("  x\n", "  z\n", 1);
    fs::write(&target, &new).unwrap();
    set_modified(&target);
    set_modified(&repo.join(".git/index"));
    let rig = Rig::there(sandbox, repo).await;
    let index_time = fs::metadata(rig.repo.join(".git/index"))
        .unwrap()
        .modified()
        .unwrap();
    assert_eq!(index_time, second);

    assert_eq!(rig.write(stage("f.txt")).await, done("Staged f.txt"));

    assert_eq!(rig.git(&["show", ":f.txt"]), new.trim_end());
}

// E19 AC 78, AC 75: a broken repository never commits into the one around it.
// GIVEN a repository inside another one, loaded through ssh, then its .git/HEAD removed
// WHEN a commit is sent
// THEN it fails, and the outer repository has the same HEAD and index
#[tokio::test]
async fn a_broken_repository_on_a_server_commits_nothing_outside() {
    let sandbox = Sandbox::new();
    let outer = sandbox.root.join("outer");
    fs::create_dir_all(&outer).unwrap();
    sandbox.git(&outer, &["init", "-q", "-b", "main"]);
    // with a name of its own, a commit that strayed here would work
    sandbox.git(&outer, &["config", "user.name", "Outer"]);
    sandbox.git(&outer, &["config", "user.email", "outer@example.com"]);
    sandbox.commit_file(&outer, "outer.txt");
    fs::write(outer.join("outer.txt"), "staged\n").unwrap();
    sandbox.git(&outer, &["add", "outer.txt"]);
    let inner = outer.join("repo");
    build_staging_repo(&inner);
    let now = |sandbox: &Sandbox| {
        sandbox.git(&outer, &["rev-parse", "HEAD"]) + &sandbox.git(&outer, &["ls-files", "-s"])
    };
    let before = now(&sandbox);
    let rig = Rig::there(sandbox, &inner).await;
    fs::remove_file(inner.join(".git/HEAD")).unwrap();

    let answer = rig.write(commit("x")).await;

    assert!(matches!(answer, Answer::Failed(..)), "{answer:?}");
    assert_eq!(now(&rig.sandbox), before);
}

// E19 AC 100: a link that breaks without a word, before the mark of a write.
// GIVEN ssh ends a write with 255 and says nothing
// WHEN a commit is made
// THEN it fails with the text of the unknown outcome, and the script was sent once
#[tokio::test]
async fn a_silent_end_of_a_write_is_an_unknown_outcome() {
    let fixture = staging_repo();
    let rig = Rig::there(Sandbox::new(), fixture.path()).await;
    rig.sandbox.ssh.set("of-write", "'commit'");
    rig.sandbox.ssh.set("write-fail", "");

    let answer = rig.write(commit("x")).await;

    assert_eq!(answer, Answer::Failed(UNKNOWN.into(), String::new()));
    assert_eq!(rig.runs_with("'commit'").len(), 1);
}

// E19 AC 102: a failure that says why is that failure.
// GIVEN ssh ends a write with 255 and one of its own texts
// WHEN a commit is made
// THEN it fails with today's text of that failure, not with "look whether it went through"
#[tokio::test]
async fn a_failure_with_words_keeps_its_text() {
    let rows = [
        (
            "me@devbox: Permission denied (publickey).",
            "devbox refused your key: load it with ssh-add, then retry",
        ),
        (
            "ssh: connect to host devbox port 22: Connection refused",
            "Couldn't reach devbox: ssh: connect to host devbox port 22: Connection refused",
        ),
        (
            "ssh: Could not resolve hostname devbox: Name or service not known",
            "Couldn't reach devbox: ssh: Could not resolve hostname devbox: Name or service not known",
        ),
        (
            "Host key verification failed.",
            "The host key of devbox is unknown: connect once with ssh devbox in a terminal",
        ),
    ];
    for (stderr, expected) in rows {
        let fixture = staging_repo();
        let rig = Rig::there(Sandbox::new(), fixture.path()).await;
        rig.sandbox.ssh.set("of-write", "'commit'");
        rig.sandbox.ssh.set("write-fail", &format!("{stderr}\n"));

        let answer = rig.write(commit("x")).await;

        assert_eq!(answer, Answer::Failed(expected.into(), String::new()));
        assert_eq!(rig.commits(), "1", "{stderr}");
    }
}

// E19 AC 106: a project that git is writing to isn't removed.
// GIVEN a commit that waits in a server's hook, and a local project active
// WHEN the server's project is removed
// THEN it stays
// WHEN the commit has ended and it is removed again
// THEN it is gone
#[tokio::test]
async fn a_project_with_a_running_commit_is_not_removed() {
    let fixture = staging_repo();
    let local = staging_repo();
    let sandbox = Sandbox::new();
    let started = sandbox.root.join("started");
    let go = sandbox.root.join("go");
    hook(
        fixture.path(),
        "pre-commit",
        &format!(
            ": > '{}'\nwhile [ ! -f '{}' ]; do sleep 0.1; done",
            started.display(),
            go.display()
        ),
    );
    let rig = Rig::there(sandbox, fixture.path()).await;
    let server_id = rig.state().active_project_id.unwrap();
    rig.start_write(commit("x"));
    until(|| started.exists()).await;
    rig.core.send(UiMsg::OpenProject(Source::Local {
        path: local.path().to_path_buf(),
    }));
    rig.wait_for(|state| {
        state.active_project_id != Some(server_id)
            && review(state).is_some_and(|review| review.load == Load::Ready)
    })
    .await;

    rig.core.send(UiMsg::RemoveRemote(server_id));
    // messages arrive in order: once this one shows, the removal was looked at
    rig.show(Part::Staged).await;

    let kept = |state: &State| {
        state
            .projects
            .iter()
            .any(|project| project.project_id == server_id)
    };
    assert!(kept(&rig.state()));

    fs::write(&go, "").unwrap();
    rig.wait_for(|state| {
        state.projects.iter().any(|project| {
            project.project_id == server_id && matches!(project.work, Work::Done { .. })
        })
    })
    .await;
    rig.core.send(UiMsg::RemoveRemote(server_id));

    rig.wait_for(|state| !kept(state)).await;
}
