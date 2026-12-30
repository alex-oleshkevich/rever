#![cfg(unix)]

use std::{
    collections::BTreeMap,
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};

use rever_core::{
    Anchor, Core, CoreConfig, DraftInput, Load, ProjectId, Refresh, Review, ReviewId, Source,
    State, Stored, SubmitInput, Target, UiMsg, Verdict,
};
use rever_testkit::{FakeGitLab, MrOrigin, build_mr_origin, clean_repo, fake_editor, own_git};
use serde_json::Value;
use tempfile::TempDir;
use tokio::time::{sleep, timeout};

const WAIT_SECS: u64 = 90;
const REMOVAL_SECS: u64 = 5;
const POLL_MILLIS: u64 = 10;
const TOKEN: &str = "glpat-e30-secret";
const HEAD_LOG: &str = "pub fn refreshed() {}\n";
const NEXT_LOG: &str = "pub fn refreshed() { log(); }\n";
const CANT_CHECK_OUT: &str = "Couldn't check out !482: ";
const HOOK_EVENTS: [&str; 3] = [
    "post-checkout",
    "post-index-change",
    "reference-transaction",
];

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
        Session::start_serving(origin, server).await
    }

    async fn start_serving(origin: &MrOrigin, server: FakeGitLab) -> Session {
        Session::start_forge(origin, server, "").await
    }

    async fn start_forge(origin: &MrOrigin, server: FakeGitLab, forge: &str) -> Session {
        let sandbox = TempDir::new().unwrap();
        let bin = sandbox.path().join("bin");
        own_git(&bin);
        own_git(&sandbox.path().join("tools"));
        fake_editor(&bin, "fake-visual", &sandbox.path().join("editor.txt"), 0);
        origin.set_origin(&format!("{}/acme/api.git", server.url));
        account(sandbox.path(), &server.url, forge);
        let core = Core::start(config(sandbox.path())).unwrap();
        let state = open(&core, &origin.repo).await;
        let session = Session {
            server,
            sandbox,
            repo: origin.repo.clone(),
            core,
            project: state.active_project_id.unwrap(),
        };
        session.git(&["config", "user.name", "Dan Hale"]);
        session.git(&["config", "user.email", "dan@example.com"]);
        session
    }

    // Notices are collected from before the project opens, so none slips by.
    async fn restart(
        &mut self,
        path: &Path,
        between: impl FnOnce(&Session),
    ) -> Arc<Mutex<Vec<String>>> {
        self.core.shutdown();
        between(self);
        self.core = Core::start(config(self.sandbox.path())).unwrap();
        let seen: Arc<Mutex<Vec<String>>> = Arc::default();
        let collected = Arc::clone(&seen);
        let mut receiver = self.core.state();
        tokio::spawn(async move {
            while receiver.changed().await.is_ok() {
                let state = receiver.borrow_and_update().clone();
                let mut collected = collected.lock().unwrap();
                collected.extend(state.notices.iter().map(|notice| notice.text.to_string()));
            }
        });
        let state = open(&self.core, path).await;
        self.project = state.active_project_id.unwrap();
        seen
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

    fn edit(&self, path: &str, line: u32) {
        fs::remove_file(self.editor_file()).ok();
        let review_id = current_review(&self.state()).unwrap().review_id;
        self.core
            .send(UiMsg::OpenInEditor(review_id, path.into(), line));
    }

    fn editor_file(&self) -> PathBuf {
        self.sandbox.path().join("editor.txt")
    }

    fn editor_ran(&self) -> bool {
        self.editor_file().exists()
    }

    async fn editor_text(&self) -> String {
        let read = || fs::read_to_string(self.editor_file()).unwrap_or_default();
        self.until(|| read().ends_with('\n') && read().lines().count() == 3)
            .await;
        read()
    }

    async fn open_file(&self, path: &str, line: u32) -> PathBuf {
        self.edit(path, line);
        let written = self.editor_text().await;
        let dir = self.checkout();
        assert_eq!(written, opened(&dir, path, line));
        dir
    }

    async fn checked_out(origin: &MrOrigin) -> (Session, PathBuf) {
        let session = Session::start(origin).await;
        session.open_mr(482).await;
        let dir = session.open_file("src/log.rs", 1).await;
        (session, dir)
    }

    fn leave(&self) {
        self.core
            .send(UiMsg::OpenReview(self.project, Target::WorkingTree));
    }

    // every worktree but the repository itself
    fn checkouts(&self) -> Vec<PathBuf> {
        let repo = self.repo.canonicalize().unwrap();
        self.git(&["worktree", "list", "--porcelain"])
            .lines()
            .filter_map(|line| line.strip_prefix("worktree "))
            .map(PathBuf::from)
            .filter(|path| path.canonicalize().ok().as_ref() != Some(&repo))
            .collect()
    }

    fn checkout(&self) -> PathBuf {
        let mut checkouts = self.checkouts();
        assert_eq!(checkouts.len(), 1, "{checkouts:?}");
        checkouts.remove(0)
    }

    async fn gone(&self, dir: &Path) {
        within(REMOVAL_SECS, || {
            !dir.exists() && self.checkouts().is_empty()
        })
        .await;
    }

    async fn until(&self, condition: impl Fn() -> bool) {
        within(WAIT_SECS, condition).await;
    }

    fn notices(&self) -> Vec<String> {
        self.state()
            .notices
            .iter()
            .map(|notice| notice.text.to_string())
            .collect()
    }

    async fn notice(&self, matches: impl Fn(&str) -> bool) -> String {
        let state = wait_for(&self.core, |state| {
            state.notices.iter().any(|notice| matches(&notice.text))
        })
        .await;
        state
            .notices
            .iter()
            .find(|notice| matches(&notice.text))
            .unwrap()
            .text
            .to_string()
    }

    async fn kept_notice(&self, dir: &Path) {
        let kept = format!(
            "Kept the checkout of !482 with your changes: {}",
            dir.display()
        );
        self.notice(|text| text == kept).await;
    }

    async fn dismiss_notices(&self) {
        for notice in self.state().notices.iter() {
            self.core.send(UiMsg::DismissNotice(notice.notice_id));
        }
        wait_for(&self.core, |state| state.notices.is_empty()).await;
    }

    async fn push_and_refresh(&self, origin: &MrOrigin, pushes: usize, head: &str) {
        for _ in 0..pushes {
            origin.push();
        }
        let review_id = current_review(&self.state()).unwrap().review_id;
        self.core.send(UiMsg::Refresh(review_id));
        wait_for(&self.core, |state| {
            !matches!(state.refresh, Refresh::Running(_))
                && current_review(state).is_some_and(|review| {
                    review.load == Load::Ready
                        && review.threads.load == Load::Ready
                        && review
                            .diff_refs
                            .as_ref()
                            .is_some_and(|refs| &*refs.head_sha == head)
                })
        })
        .await;
    }

    fn command(&self, dir: &Path, args: &[&str]) -> Command {
        let mut command = Command::new(self.sandbox.path().join("tools/git"));
        for (name, _) in env::vars_os() {
            if name.as_encoded_bytes().starts_with(b"GIT_") {
                command.env_remove(name);
            }
        }
        command.current_dir(dir).args(args);
        command
    }

    fn git_in(&self, dir: &Path, args: &[&str]) -> String {
        let output = self.command(dir, args).output().unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim_end().into()
    }

    fn git(&self, args: &[&str]) -> String {
        self.git_in(&self.repo, args)
    }

    fn head_of(&self, dir: &Path) -> String {
        self.git_in(dir, &["rev-parse", "HEAD"])
    }

    fn git_dir(&self, dir: &Path) -> PathBuf {
        self.git_in(dir, &["rev-parse", "--absolute-git-dir"])
            .into()
    }

    fn exclude(&self, pattern: &str) {
        let info = self.repo.join(".git/info");
        fs::create_dir_all(&info).unwrap();
        fs::write(info.join("exclude"), format!("{pattern}\n")).unwrap();
    }

    fn git_log(&self) -> String {
        fs::read_to_string(self.sandbox.path().join("bin/log")).unwrap()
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
        visual: Some("fake-visual".into()),
        editor: None,
        keyring: None,
        ssh: rever_core::SshConfig::default(),
    }
}

fn account(sandbox: &Path, url: &str, forge: &str) {
    fs::create_dir_all(sandbox.join("config")).unwrap();
    fs::write(
        sandbox.join("config/settings.toml"),
        format!("[[accounts]]\nurl = \"{url}\"\n{forge}"),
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

async fn within(seconds: u64, condition: impl Fn() -> bool) {
    timeout(Duration::from_secs(seconds), async {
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

fn opened(dir: &Path, path: &str, line: u32) -> String {
    format!("fake-visual\n+{line}\n{}\n", dir.join(path).display())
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

// every file below the folder, with its bytes
fn snapshot(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut folders = vec![dir.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                let bytes = fs::read(&path).unwrap();
                files.insert(path, bytes);
            }
        }
    }
    files
}

fn read(path: PathBuf) -> String {
    fs::read_to_string(path).unwrap()
}

// AC 11
// GIVEN !482 open
// WHEN nothing else happens
// THEN git worktree list has no checkout
// WHEN src/log.rs is opened at 1
// THEN DIR/src/log.rs opens, its text is the head's, HEAD in DIR is head
// AND no branch is checked out there
// AND DIR ends in /482 and is below state/worktrees/
#[tokio::test]
async fn the_file_opens_in_a_checkout_of_the_mr() {
    let (_dir, origin) = fixture();
    let s = Session::start(&origin).await;
    s.open_mr(482).await;
    assert_eq!(s.checkouts(), Vec::<PathBuf>::new());

    let dir = s.open_file("src/log.rs", 1).await;

    assert_eq!(read(dir.join("src/log.rs")), HEAD_LOG);
    assert_eq!(s.head_of(&dir), origin.head);
    assert_eq!(s.git_in(&dir, &["branch", "--show-current"]), "");
    assert_eq!(dir.file_name().unwrap(), "482");
    let worktrees = s.sandbox.path().join("state/worktrees");
    assert!(
        dir.canonicalize()
            .unwrap()
            .starts_with(worktrees.canonicalize().unwrap()),
        "{dir:?}"
    );
}

// AC 12
// GIVEN the checkout of AC 11
// THEN git status, .git/index, .git/config and for-each-ref of your checkout are as before
// WHEN a second file is opened
// THEN the log has no second worktree add and no status
#[tokio::test]
async fn your_checkout_is_left_alone() {
    let (_dir, origin) = fixture();
    let s = Session::start(&origin).await;
    s.open_mr(482).await;
    let yours = |s: &Session| {
        (
            fs::read(s.repo.join(".git/index")).unwrap(),
            fs::read(s.repo.join(".git/config")).unwrap(),
            s.git(&["for-each-ref"]),
        )
    };
    let status = s.git(&["status", "--porcelain"]);
    let before = yours(&s);

    s.open_file("src/log.rs", 1).await;

    assert!(yours(&s) == before, "your checkout changed");
    assert_eq!(s.git(&["status", "--porcelain"]), status);

    let logged = s.git_log().len();
    s.open_file("src/token.rs", 1).await;

    let log = s.git_log();
    let after = &log[logged..];
    assert!(!after.contains("worktree add"), "{after}");
    assert!(
        !after
            .lines()
            .any(|line| line.split_whitespace().any(|word| word == "status")),
        "{after}"
    );
}

// AC 13
// GIVEN core.hooksPath=.husky, core.fsmonitor, a smudge and a clean filter, and a hook
//       in the config for each of three events, all writing into ran/
// WHEN !495 is opened, src/evil.rs opened in the editor and the MR left
// THEN the editor opened it and ran/ is empty
// AND every line of the log with worktree holds core.hooksPath=/dev/null
#[tokio::test]
async fn nothing_of_a_hostile_mr_runs() {
    let (_dir, origin) = fixture();
    let s = Session::start(&origin).await;
    let touch = |name: &str| format!("touch '{}/{name}'", origin.ran.display());
    let monitor = s.sandbox.path().join("fsmonitor");
    script(&monitor, &touch("fsmonitor"));
    let mut settings = vec![
        ("core.hooksPath".to_string(), ".husky".to_string()),
        ("core.fsmonitor".into(), monitor.display().to_string()),
        (
            "filter.evil.smudge".into(),
            format!("{}; cat", touch("smudge")),
        ),
        (
            "filter.evil.clean".into(),
            format!("{}; cat", touch("clean")),
        ),
    ];
    for event in HOOK_EVENTS {
        let hook = format!("hook.config-{event}");
        settings.push((format!("{hook}.command"), touch(&format!("config-{event}"))));
        settings.push((format!("{hook}.event"), event.into()));
        settings.push((format!("hook.{event}.enabled"), "true".into()));
    }
    for (key, value) in &settings {
        s.git(&["config", key, value]);
    }

    s.open_mr(495).await;
    let dir = s.open_file("src/evil.rs", 1).await;
    let other = clean_repo();
    s.core.send(UiMsg::OpenProject(Source::Local {
        path: other.path().to_path_buf(),
    }));
    s.gone(&dir).await;

    let ran: Vec<PathBuf> = fs::read_dir(&origin.ran)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(ran, Vec::<PathBuf>::new());
    let log = s.git_log();
    let lines: Vec<&str> = log
        .lines()
        .filter(|line| line.contains("worktree"))
        .collect();
    assert!(!lines.is_empty());
    for line in lines {
        assert!(line.contains("core.hooksPath=/dev/null"), "{line}");
    }
}

// AC 14
// GIVEN !495
// WHEN notes.md, a link that leads outside, is opened
// THEN the notice "Couldn't open in editor: notes.md leads out of the checkout"
// AND the editor didn't run
// WHEN inside.rs, a link that stays inside, is opened
// THEN it opens
#[tokio::test]
async fn a_link_that_leads_out_is_not_opened() {
    let (_dir, origin) = fixture();
    let s = Session::start(&origin).await;
    s.open_mr(495).await;

    s.edit("notes.md", 1);

    s.notice(|text| text == "Couldn't open in editor: notes.md leads out of the checkout")
        .await;
    assert!(!s.editor_ran());

    s.open_file("inside.rs", 1).await;
}

// AC 15
// GIVEN the checkout of AC 11, also with an ignored file in it
// WHEN the uncommitted changes are opened, or rever shuts down
// THEN within 5 s DIR is gone and git worktree list has no checkout
// AND refs/rever/mr/482/head is still there and there is no notice
#[tokio::test]
async fn an_untouched_checkout_goes_with_the_mr() {
    for case in ["left", "shutdown", "ignored file"] {
        let (_dir, origin) = fixture();
        let (s, dir) = Session::checked_out(&origin).await;
        if case == "ignored file" {
            s.exclude("ignored.txt");
            fs::write(dir.join("ignored.txt"), "built\n").unwrap();
        }

        if case == "shutdown" {
            s.core.shutdown();
        } else {
            s.leave();
        }

        s.gone(&dir).await;
        assert_eq!(
            s.git(&[
                "for-each-ref",
                "--format=%(refname)",
                "refs/rever/mr/482/head"
            ]),
            "refs/rever/mr/482/head",
            "{case}"
        );
        assert_eq!(s.notices(), Vec::<String>::new(), "{case}");
    }
}

type Work = fn(&Session, &Path);

fn changed_file(_: &Session, dir: &Path) {
    fs::write(dir.join("src/log.rs"), "mine\n").unwrap();
}

fn new_file_hidden_from_status(s: &Session, dir: &Path) {
    s.git(&["config", "status.showUntrackedFiles", "no"]);
    fs::write(dir.join("n.txt"), "mine\n").unwrap();
}

fn committed(s: &Session, dir: &Path) {
    s.git_in(dir, &["commit", "-q", "--allow-empty", "-m", "Mine"]);
}

fn committed_and_back(s: &Session, dir: &Path) {
    let head = s.head_of(dir);
    committed(s, dir);
    s.git_in(dir, &["checkout", "-q", "--detach", &head]);
}

fn committed_without_reflog(s: &Session, dir: &Path) {
    let args = [
        "-c",
        "core.logAllRefUpdates=false",
        "commit",
        "-q",
        "--allow-empty",
        "-m",
        "Mine",
    ];
    s.git_in(dir, &args);
}

fn rebase_stopped(s: &Session, dir: &Path) {
    let args = [
        "-c",
        "sequence.editor=sed -i 1ibreak",
        "rebase",
        "-q",
        "-i",
        "HEAD~1",
    ];
    s.git_in(dir, &args);
}

fn locked(s: &Session, dir: &Path) {
    s.git(&["worktree", "lock", &dir.display().to_string()]);
}

fn submodule_initialized(s: &Session, dir: &Path) {
    fs::create_dir(s.git_dir(dir).join("modules")).unwrap();
}

// AC 16
// GIVEN the checkout of AC 11 and one of: a changed file, a new file that status hides,
//       a commit, a commit and back, a commit without a reflog, a rebase stopped at break,
//       a locked worktree, an initialized submodule
// WHEN the MR is left
// THEN DIR, what is in it and HEAD are the same
// AND the notice is "Kept the checkout of !482 with your changes: DIR"
// WHEN rever restarts and the project opens
// THEN it is still there, without a notice
#[tokio::test]
async fn a_checkout_you_worked_in_is_kept() {
    let cases: [(&str, Work); 8] = [
        ("changed file", changed_file),
        ("new file", new_file_hidden_from_status),
        ("commit", committed),
        ("commit and back", committed_and_back),
        ("commit without a reflog", committed_without_reflog),
        ("rebase", rebase_stopped),
        ("locked", locked),
        ("submodule", submodule_initialized),
    ];
    for (case, work) in cases {
        let (_dir, origin) = fixture();
        let (mut s, dir) = Session::checked_out(&origin).await;
        work(&s, &dir);
        let files = snapshot(&dir);
        let head = s.head_of(&dir);

        s.leave();

        s.kept_notice(&dir).await;
        assert!(snapshot(&dir) == files, "{case}");
        assert_eq!(s.head_of(&dir), head, "{case}");

        let repo = s.repo.clone();
        let seen = s.restart(&repo, |_| {}).await;
        // the checkout waits for the sweep, so an opened file proves that the sweep is over
        s.open_mr(482).await;
        s.edit("src/token.rs", 1);
        s.editor_text().await;

        assert_eq!(*seen.lock().unwrap(), Vec::<String>::new(), "{case}");
        assert!(snapshot(&dir) == files, "{case}");
        assert_eq!(s.head_of(&dir), head, "{case}");
    }
}

// AC 17
// GIVEN a kept checkout with your change in src/log.rs
// WHEN !482 is opened again and the file too
// THEN DIR/src/log.rs opens with your text
#[tokio::test]
async fn a_kept_checkout_is_used_again() {
    let (_dir, origin) = fixture();
    let (s, dir) = Session::checked_out(&origin).await;
    changed_file(&s, &dir);
    s.leave();
    s.kept_notice(&dir).await;

    s.open_mr(482).await;
    let again = s.open_file("src/log.rs", 1).await;

    assert_eq!(again, dir);
    assert_eq!(read(dir.join("src/log.rs")), "mine\n");
}

// AC 18
// GIVEN the checkout of AC 11 with an ignored file, a push and a refresh
// WHEN src/log.rs is opened
// THEN HEAD in DIR is next_head, the text is the new one and the ignored file is there
// WHEN the MR is left
// THEN DIR is gone
#[tokio::test]
async fn an_untouched_checkout_moves_with_a_push() {
    let (_dir, origin) = fixture();
    let (s, dir) = Session::checked_out(&origin).await;
    s.exclude("ignored.txt");
    fs::write(dir.join("ignored.txt"), "built\n").unwrap();
    s.push_and_refresh(&origin, 1, &origin.next_head).await;

    s.open_file("src/log.rs", 1).await;

    assert_eq!(s.head_of(&dir), origin.next_head);
    assert_eq!(read(dir.join("src/log.rs")), NEXT_LOG);
    assert_eq!(read(dir.join("ignored.txt")), "built\n");

    s.leave();
    s.gone(&dir).await;
}

// AC 18a
// GIVEN the checkout moved to a push, and the mark still at the old head, as after a quit
// WHEN a file is opened and the MR is left
// THEN DIR is gone
#[tokio::test]
async fn a_move_without_its_mark_is_finished() {
    let (_dir, origin) = fixture();
    let (s, dir) = Session::checked_out(&origin).await;
    s.push_and_refresh(&origin, 1, &origin.next_head).await;
    s.open_file("src/log.rs", 1).await;
    s.git_in(&dir, &["update-ref", "refs/worktree/rever", &origin.head]);

    s.open_file("src/log.rs", 1).await;
    s.leave();

    s.gone(&dir).await;
}

// AC 19
// GIVEN the checkout of AC 11 with n.txt, a push and a refresh
// WHEN src/log.rs is opened
// THEN it opens, HEAD is still head and n.txt is there
// AND the notice says that the checkout stays at the first 7 of head
#[tokio::test]
async fn a_touched_checkout_does_not_move() {
    let (_dir, origin) = fixture();
    let (s, dir) = Session::checked_out(&origin).await;
    fs::write(dir.join("n.txt"), "mine\n").unwrap();
    s.push_and_refresh(&origin, 1, &origin.next_head).await;

    s.open_file("src/log.rs", 1).await;

    assert_eq!(s.head_of(&dir), origin.head);
    assert_eq!(read(dir.join("n.txt")), "mine\n");
    let stays = format!(
        "The checkout of !482 has your changes, so it stays at {}",
        &origin.head[..7]
    );
    s.notice(|text| text == stays).await;
}

// AC 20
// GIVEN the checkout of AC 11 with your ignored later.txt, two pushes and a refresh
// WHEN src/log.rs is opened
// THEN your later.txt is unchanged
// AND the notice is that of AC 19
#[tokio::test]
async fn your_ignored_file_is_not_overwritten() {
    let (_dir, origin) = fixture();
    let (s, dir) = Session::checked_out(&origin).await;
    s.exclude("later.txt");
    fs::write(dir.join("later.txt"), "mine\n").unwrap();
    s.push_and_refresh(&origin, 2, &origin.third_head).await;

    s.open_file("src/log.rs", 1).await;

    assert_eq!(read(dir.join("later.txt")), "mine\n");
    let stays = format!(
        "The checkout of !482 has your changes, so it stays at {}",
        &origin.head[..7]
    );
    s.notice(|text| text == stays).await;
}

// A checkout as a crash leaves it, made with quiet git's options.
fn leftover(s: &Session, dir: &Path, marked: bool) {
    let quiet = [
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "core.logAllRefUpdates=false",
    ];
    let folder = dir.display().to_string();
    let add = ["worktree", "add", "--quiet", "--detach", &folder, "HEAD"];
    s.git(&[&quiet[..], &add].concat());
    if marked {
        let mark = ["update-ref", "refs/worktree/rever", "HEAD"];
        s.git_in(dir, &[&quiet[..], &mark].concat());
    }
}

// AC 21
// GIVEN a leftover checkout, one without the mark, one with a change and your own worktree
// WHEN the project opens
// THEN within 5 s the first two are gone, the last two are there and there is no notice
// WHEN the one with a change is opened as a project
// THEN all of them stay
#[tokio::test]
async fn the_next_open_sweeps_what_a_crash_left() {
    let (_dir, origin) = fixture();
    let mut s = Session::start(&origin).await;
    let below = s.sandbox.path().join("state/worktrees/left");
    let changed = below.join("1");
    let untouched = below.join("2");
    let unfinished = below.join("3");
    let yours = s.sandbox.path().join("yours");
    let repo = s.repo.clone();

    let seen = s
        .restart(&repo, |s| {
            leftover(s, &changed, true);
            fs::write(changed.join("n.txt"), "mine\n").unwrap();
            leftover(s, &untouched, true);
            leftover(s, &unfinished, false);
            leftover(s, &yours, false);
        })
        .await;

    within(REMOVAL_SECS, || !untouched.exists() && !unfinished.exists()).await;
    s.open_mr(482).await;
    s.edit("src/log.rs", 1);
    s.editor_text().await;
    assert!(changed.join("n.txt").exists());
    assert!(yours.exists());
    assert_eq!(*seen.lock().unwrap(), Vec::<String>::new());

    s.leave();
    let seen = s
        .restart(&changed, |s| {
            leftover(s, &untouched, true);
            leftover(s, &unfinished, false);
        })
        .await;
    s.open_mr(482).await;
    s.edit("src/log.rs", 1);
    s.editor_text().await;

    for dir in [&changed, &untouched, &unfinished, &yours] {
        assert!(dir.join("src/token.rs").exists(), "{dir:?}");
    }
    assert_eq!(*seen.lock().unwrap(), Vec::<String>::new());
}

// AC 22
// GIVEN the checkout of AC 11, DIR deleted by hand
// WHEN a file is opened
// THEN it opens
#[tokio::test]
async fn a_deleted_folder_is_made_again() {
    let (_dir, origin) = fixture();
    let (s, dir) = Session::checked_out(&origin).await;
    fs::remove_dir_all(&dir).unwrap();

    s.open_file("src/log.rs", 1).await;

    assert_eq!(read(dir.join("src/log.rs")), HEAD_LOG);
}

// AC 21a
// GIVEN in rever's folder, without a mark: a worktree of yours on a branch with a new file, one
//       of yours whose only commit is on no branch, and an add that was cut off
// WHEN the project opens
// THEN within 5 s the last one is gone, and both of yours are there with what is in them
#[tokio::test]
async fn your_own_worktrees_in_the_folder_stay() {
    let (_dir, origin) = fixture();
    let mut s = Session::start(&origin).await;
    let below = s.sandbox.path().join("state/worktrees/left");
    let branch = below.join("482-fix");
    let detached = below.join("483");
    let cut_off = below.join("484");
    let repo = s.repo.clone();

    s.restart(&repo, |s| {
        let folder = branch.display().to_string();
        s.git(&["worktree", "add", "--quiet", "-b", "fix", &folder]);
        fs::write(branch.join("n.txt"), "mine\n").unwrap();
        let folder = detached.display().to_string();
        s.git(&["worktree", "add", "--quiet", "--detach", &folder]);
        s.git_in(
            &detached,
            &["commit", "--quiet", "--allow-empty", "-m", "Mine"],
        );
        leftover(s, &cut_off, false);
        let lock = s.git_in(&cut_off, &["rev-parse", "--git-path", "locked"]);
        fs::write(cut_off.join(lock.trim()), "initializing").unwrap();
        fs::remove_file(cut_off.join("src/token.rs")).unwrap();
    })
    .await;

    within(REMOVAL_SECS, || !cut_off.exists()).await;
    assert_eq!(read(branch.join("n.txt")), "mine\n");
    let subject = s.git_in(&detached, &["log", "-1", "--format=%s"]);
    assert_eq!(subject.trim(), "Mine");
}

async fn refused_over_a_folder(s: &Session, dir: &Path) {
    s.open_mr(482).await;
    s.edit("src/log.rs", 1);

    let start = format!("{CANT_CHECK_OUT}git: fatal: '");
    s.notice(|text| text.starts_with(&start) && text.ends_with("' already exists"))
        .await;

    assert_eq!(read(dir.join("late.txt")), "late\n");
    assert!(!s.editor_ran());
}

// AC 23
// GIVEN the MR was left and DIR/late.txt was written afterwards
// WHEN !482 is opened and a file too, also after a restart
// THEN the notice starts with "Couldn't check out !482: git: fatal: '" and ends with
//      "' already exists", and late.txt is there
#[tokio::test]
async fn a_folder_that_git_does_not_know_stays() {
    let (_dir, origin) = fixture();
    let (mut s, dir) = Session::checked_out(&origin).await;
    s.leave();
    s.gone(&dir).await;
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("late.txt"), "late\n").unwrap();

    refused_over_a_folder(&s, &dir).await;

    let repo = s.repo.clone();
    s.restart(&repo, |_| {}).await;
    refused_over_a_folder(&s, &dir).await;
}

async fn kept_with_an_unreadable_mark(s: &Session, dir: &Path) {
    let cant = |text: &str| text.starts_with(CANT_CHECK_OUT);

    s.edit("src/log.rs", 1);
    s.notice(cant).await;
    assert_eq!(read(dir.join("src/log.rs")), "mine\n");

    s.leave();
    s.kept_notice(dir).await;
    assert_eq!(read(dir.join("src/log.rs")), "mine\n");
    s.open_mr(482).await;
    s.dismiss_notices().await;
    s.edit("src/log.rs", 1);
    s.notice(cant).await;

    assert_eq!(read(dir.join("src/log.rs")), "mine\n");
    assert!(!s.editor_ran());
}

// AC 24
// GIVEN for-each-ref of the mark fails and DIR has a change
// WHEN a file is opened, and when the MR is left
// THEN the change is there
#[tokio::test]
async fn a_mark_that_cannot_be_read_keeps_the_checkout() {
    let (_dir, origin) = fixture();
    let (s, dir) = Session::checked_out(&origin).await;
    changed_file(&s, &dir);
    script(
        &s.sandbox.path().join("bin/before-for-each-ref"),
        "case \"$*\" in *refs/worktree/rever*) exit 128 ;; esac",
    );

    kept_with_an_unreadable_mark(&s, &dir).await;
}

// AC 24
// GIVEN the mark's file was emptied and DIR has a change
// WHEN a file is opened, and when the MR is left
// THEN the change is there
#[tokio::test]
async fn an_empty_mark_keeps_the_checkout() {
    let (_dir, origin) = fixture();
    let (s, dir) = Session::checked_out(&origin).await;
    changed_file(&s, &dir);
    let mark = s.git_dir(&dir).join("refs/worktree/rever");
    assert!(mark.is_file(), "{mark:?}");
    fs::write(mark, "").unwrap();

    kept_with_an_unreadable_mark(&s, &dir).await;
}

// AC 25
// GIVEN git worktree add waits for a file
// WHEN a file is opened, the MR is left and then the wait ends
// THEN no editor runs
// AND within 5 s DIR is gone
#[tokio::test]
async fn a_checkout_that_is_left_while_it_is_made_goes() {
    let (_dir, origin) = fixture();
    let s = Session::start(&origin).await;
    s.open_mr(482).await;
    let waiting = s.sandbox.path().join("waiting");
    let gate = s.sandbox.path().join("gate");
    let body = format!(
        "case \"$*\" in *'worktree add'*) ;; *) exit 0 ;; esac\n\
         : > '{}'\n\
         i=0\n\
         while [ ! -e '{}' ] && [ $i -lt 1000 ]; do sleep 0.01; i=$((i+1)); done",
        waiting.display(),
        gate.display()
    );
    script(&s.sandbox.path().join("bin/before-worktree"), &body);

    s.edit("src/log.rs", 1);
    s.until(|| waiting.exists()).await;
    s.leave();
    wait_for(&s.core, |state| {
        current_review(state).is_some_and(|review| review.target == Target::WorkingTree)
    })
    .await;
    fs::write(&gate, "").unwrap();

    within(REMOVAL_SECS, || {
        s.git_log().contains("worktree remove") && s.checkouts().is_empty()
    })
    .await;
    let below = s.sandbox.path().join("state/worktrees");
    for project in fs::read_dir(below).unwrap() {
        assert!(!project.unwrap().path().join("482").exists());
    }
    assert!(!s.editor_ran());
    assert_eq!(s.notices(), Vec::<String>::new());
}

// AC 26
// GIVEN a submit of !482 whose publish waits, and a checkout
// WHEN the MR is left
// THEN the checkout goes while the submit still runs
// AND the submit ends as for a review that was left: no draft stays, the head is saved
#[tokio::test]
async fn leaving_does_not_stop_a_submit() {
    let (_dir, origin) = fixture();
    let (release, released) = mpsc::channel::<()>();
    let released = Mutex::new(released);
    let held = AtomicBool::new(false);
    let publishing = Arc::new(AtomicBool::new(false));
    let arrived = Arc::clone(&publishing);
    let answer = origin.answer(TOKEN);
    let server = FakeGitLab::start(move |request| {
        if request.path.ends_with("/draft_notes/bulk_publish") && !held.swap(true, Ordering::SeqCst)
        {
            arrived.store(true, Ordering::SeqCst);
            released.lock().unwrap().recv().ok();
        }
        answer(request)
    });
    let s = Session::start_serving(&origin, server).await;
    let review_id = s.open_mr(482).await;
    let dir = s.open_file("src/log.rs", 1).await;
    let input = DraftInput {
        draft_id: None,
        anchor: Anchor::General,
        quote: "".into(),
        body: "Why?".into(),
        at: None,
    };
    s.core.send(UiMsg::SaveDraft(review_id, input));
    wait_for(&s.core, |state| {
        current_review(state).is_some_and(|review| !review.drafts.is_empty())
    })
    .await;
    s.core.send(UiMsg::CheckSubmit(review_id));
    let state = wait_for(&s.core, |state| {
        state.submission.load == Some(Load::Ready)
            && current_review(state).is_some_and(|review| review.threads.load == Load::Ready)
    })
    .await;
    let draft_ids = current_review(&state)
        .unwrap()
        .drafts
        .iter()
        .map(|draft| draft.draft_id)
        .collect();
    let input = SubmitInput {
        draft_ids,
        browser: Vec::new(),
        summary: "".into(),
        verdict: Verdict::Comment,
    };
    s.core.send(UiMsg::Submit(review_id, input));
    s.until(|| publishing.load(Ordering::SeqCst)).await;

    s.leave();
    s.gone(&dir).await;
    assert!(!s.state().posts.is_empty());
    release.send(()).unwrap();

    wait_for(&s.core, |state| state.posts.is_empty()).await;
    let reviews = s.sandbox.path().join("state/reviews");
    let saved = || -> Value {
        fs::read_dir(&reviews)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| fs::read(entry.path()).ok())
            .filter_map(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .find(|file| {
                file["target"]
                    .as_str()
                    .is_some_and(|target| target.starts_with("mr "))
            })
            .unwrap_or_default()
    };
    s.until(|| {
        saved()["reviewed"] == origin.head.as_str()
            && saved()["drafts"].as_array().is_none_or(Vec::is_empty)
    })
    .await;
    assert_eq!(origin.draft_notes(), Vec::<String>::new());
    assert_eq!(
        s.server
            .requests()
            .iter()
            .filter(|request| request.path.ends_with("/draft_notes/bulk_publish"))
            .count(),
        1
    );
    assert_eq!(s.notices(), Vec::<String>::new());
}

// E29 AC 60: the kept checkout of a pull request is named with #.
// GIVEN a GitHub pull request checked out, with your change in src/log.rs
// WHEN the uncommitted changes are opened
// THEN the notice is "Kept the checkout of #482 with your changes: DIR"
#[tokio::test]
async fn a_kept_checkout_of_a_pull_request_is_named() {
    let (_dir, origin) = fixture();
    let server = FakeGitLab::start(origin.github_answer(TOKEN));
    let s = Session::start_forge(&origin, server, "forge = \"github\"\n").await;
    s.open_mr(482).await;
    let dir = s.open_file("src/log.rs", 1).await;
    changed_file(&s, &dir);

    s.leave();

    let kept = format!(
        "Kept the checkout of #482 with your changes: {}",
        dir.display()
    );
    s.notice(|text| text == kept).await;
}
