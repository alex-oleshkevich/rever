#![cfg(unix)]

use std::{
    collections::BTreeMap,
    env,
    ffi::OsStr,
    fs,
    io::Write,
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::{PermissionsExt, symlink},
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

use rever_core::{
    Change, Core, CoreConfig, Entry, FileDiff, FileStatus, Files, Listing, Load, NoticeId, Part,
    Project, ProjectLoad, PushTo, Review, Source, State, Stored, Target, UiMsg, Work,
};
use rever_testkit::{
    build_staging_repo, clean_repo, empty_repo, own_git, remote_pair, staging_repo,
};
use serde_json::Value;
use tempfile::TempDir;
use tokio::time::{sleep, timeout};

const WAIT_SECS: u64 = 15;
const POLL_MS: u64 = 10;
const SHUTDOWN_LIMIT: Duration = Duration::from_secs(5);
const UNTRACKED_OVER_LIMIT: usize = 501;
const PAST_SECS: u64 = 1_700_000_000;
const CHILD_REPO: &str = "REVER_TEST_CHILD_REPO";

const F0: &str = "b13cfac0e9b23a3222c773d0857aa2723045875e";
const F1: &str = "297e9d943c91ca46e6aa594b86df70f58566dcc7";
const G1: &str = "554588d880ba2d55882e1ca56db5342243c42146";

// Waits in a hook or a fake git for a file, and gives up after about 10 s so nothing is left running.
const AWAIT: &str = r#"await() {
  n=0
  while [ ! -e "$1" ]; do
    n=$((n+1))
    [ $n -gt 200 ] && exit 1
    sleep 0.05
  done
}
"#;

fn moved_on() -> &'static str {
    "The branch or the staged changes are no longer the ones on screen. Look again, then retry"
}

fn changed_since(name: &str) -> Answer {
    Answer::Notice(format!(
        "{name} changed since you read it, so nothing was staged"
    ))
}

fn refused_push() -> &'static str {
    "origin/main has commits that yours doesn't. Pull them, or force push from a terminal if you rewrote yours"
}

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

fn stage(path: &str) -> Change {
    Change::Stage(Files::One(path.into()))
}

fn unstage(path: &str) -> Change {
    Change::Unstage(Files::One(path.into()))
}

fn commit(message: &str) -> Change {
    Change::Commit(message.into())
}

fn script(path: &Path, body: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    // a child writes it, or a fork of another test can hold it open and exec fails as busy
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

// bin/git is the one rever runs; tools/git is the test's own, so it trips no script and no log.
fn sandbox() -> TempDir {
    let dir = TempDir::new().unwrap();
    own_git(&dir.path().join("bin"));
    own_git(&dir.path().join("tools"));
    dir
}

fn git_bytes(sandbox: &Path, repo: &Path, args: &[&str]) -> Vec<u8> {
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
    output.stdout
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
            sleep(Duration::from_millis(POLL_MS)).await;
        }
    })
    .await
    .unwrap();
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

struct Rig {
    sandbox: TempDir,
    repo: PathBuf,
    core: Core,
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.core.shutdown();
    }
}

impl Rig {
    async fn open(repo: &Path) -> Rig {
        Rig::open_in(sandbox(), repo).await
    }

    async fn open_in(sandbox: TempDir, repo: &Path) -> Rig {
        let core = Core::start(config(sandbox.path())).unwrap();
        let rig = Rig {
            sandbox,
            repo: repo.to_path_buf(),
            core,
        };
        rig.load().await;
        rig
    }

    async fn load(&self) {
        self.core.send(UiMsg::OpenProject(Source::Local {
            path: self.repo.clone(),
        }));
        let state = wait_for(&self.core, |state| {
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
        wait_for(&self.core, |state| {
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
        self.core = Core::start(config(self.sandbox.path())).unwrap();
        self.load().await;
    }

    async fn reload(&self) -> Arc<Review> {
        let old = self.review();
        self.core
            .send(UiMsg::OpenReview(old.project_id, Target::WorkingTree));
        let state = wait_for(&self.core, |state| {
            review(state).is_some_and(|review| review.review_id != old.review_id && settled(review))
        })
        .await;
        Arc::clone(review(&state).unwrap())
    }

    async fn show(&self, part: Part) -> Arc<Review> {
        self.core
            .send(UiMsg::ShowPart(self.review().review_id, part));
        let state = wait_for(&self.core, |state| {
            review(state).is_some_and(|review| review.part == part && settled(review))
        })
        .await;
        Arc::clone(review(&state).unwrap())
    }

    fn state(&self) -> Arc<State> {
        Arc::clone(&self.core.state().borrow())
    }

    fn review(&self) -> Arc<Review> {
        Arc::clone(review(&self.state()).unwrap())
    }

    async fn send(&self, change: Change) -> Answer {
        let before = self.state();
        let shown = self.review();
        let old = project(&before).unwrap().work.clone();
        let seen: Vec<NoticeId> = before.notices.iter().map(|n| n.notice_id).collect();
        self.core
            .send(UiMsg::Write(shown.review_id, shown.load_id, change));

        let state = wait_for(&self.core, |state| {
            let work = &project(state).unwrap().work;
            let ended = *work != old && matches!(work, Work::Done { .. } | Work::Failed { .. });
            let noticed = state.notices.iter().any(|n| !seen.contains(&n.notice_id));
            (ended || noticed)
                && !matches!(work, Work::Running { .. })
                && review(state).is_some_and(|review| settled(review))
        })
        .await;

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

    // AC 11c, and the files on disk never change.
    // GIVEN any write of these tests
    // WHEN it has ended
    // THEN the state directory holds no folder but `reviews`, and the worktree's bytes are the same
    async fn write(&self, change: Change) -> Answer {
        let before = snapshot(&self.repo);
        let answer = self.send(change).await;
        assert_eq!(snapshot(&self.repo), before, "a file on disk changed");
        self.assert_only_reviews();
        answer
    }

    fn assert_only_reviews(&self) {
        for entry in fs::read_dir(self.sandbox.path().join("state")).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_dir() {
                assert_eq!(entry.file_name(), "reviews");
            }
        }
    }

    fn git(&self, args: &[&str]) -> String {
        let out = git_bytes(self.sandbox.path(), &self.repo, args);
        String::from_utf8_lossy(&out).trim_end().to_string()
    }

    fn index_files(&self) -> Vec<String> {
        self.git(&["ls-files"]).lines().map(String::from).collect()
    }

    fn commits(&self, rev: &str) -> String {
        self.git(&["rev-list", "--count", rev])
    }

    fn saved_message(&self) -> Value {
        let dir = self.sandbox.path().join("state/reviews");
        fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension() == Some(OsStr::new("json")))
            .filter_map(|path| {
                let value: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
                value.get("message").cloned()
            })
            .next()
            .unwrap()
    }
}

fn snapshot(dir: &Path) -> BTreeMap<PathBuf, (u32, Vec<u8>)> {
    let mut files = BTreeMap::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.file_name() == Some(OsStr::new(".git")) {
            continue;
        }
        let meta = fs::symlink_metadata(&path).unwrap();
        if meta.is_dir() {
            files.extend(snapshot(&path));
            continue;
        }
        let bytes = if meta.is_symlink() {
            fs::read_link(&path).unwrap().into_os_string().into_vec()
        } else {
            fs::read(&path).unwrap_or_default()
        };
        files.insert(path, (meta.permissions().mode(), bytes));
    }
    files
}

fn append(path: &Path, text: &str) {
    let mut file = fs::OpenOptions::new().append(true).open(path).unwrap();
    file.write_all(text.as_bytes()).unwrap();
}

fn make_executable(path: &Path) {
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn file<'a>(review: &'a Review, path: &str) -> &'a FileDiff {
    review
        .files
        .iter()
        .find(|file| &*file.new_path == path)
        .map(|file| &**file)
        .unwrap()
}

fn files(review: &Review) -> Vec<(&str, FileStatus)> {
    review
        .files
        .iter()
        .map(|file| (&*file.new_path, file.status))
        .collect()
}

fn paths(entries: &[Entry]) -> Vec<&str> {
    entries.iter().map(|entry| &*entry.path).collect()
}

fn replace_gone_with_folder(repo: &Path) {
    fs::create_dir(repo.join("gone.txt")).unwrap();
    fs::write(repo.join("gone.txt/new"), "new\n").unwrap();
}

// AC 11: a name with brackets is a name, not a pattern.
// GIVEN S in Unstaged, with note1.txt and note[1].txt untracked
// WHEN Stage(note[1].txt) is sent
// THEN the text is "Staged note[1].txt"
// AND the index holds note[1].txt and not note1.txt
// AND f.txt in the index is still F0
#[tokio::test]
async fn a_bracket_name_stages_only_itself() {
    let fixture = staging_repo();
    let rig = Rig::open(fixture.path()).await;
    rig.show(Part::Unstaged).await;

    assert_eq!(
        rig.write(stage("note[1].txt")).await,
        done("Staged note[1].txt")
    );

    let index = rig.index_files();
    assert!(index.contains(&"note[1].txt".to_string()));
    assert!(!index.contains(&"note1.txt".to_string()));
    assert_eq!(rig.git(&["rev-parse", ":f.txt"]), F0);
}

// AC 11: "stage all" takes every file that can be taken, and only those.
// GIVEN S in Unstaged, with a nested repository and an untracked file whose name is not UTF-8
// WHEN Stage(All) is sent
// THEN the text is "Staged all files"
// AND nothing tracked differs from the index
// AND only the nested repository and that file are still untracked
#[cfg(target_os = "linux")]
#[tokio::test]
async fn stage_all_leaves_the_nested_repository_and_the_bad_name() {
    let fixture = staging_repo();
    let sandbox = sandbox();
    git_bytes(sandbox.path(), fixture.path(), &["init", "-q", "nested"]);
    fs::write(fixture.path().join("nested/n.txt"), "n\n").unwrap();
    fs::write(fixture.path().join(OsStr::from_bytes(b"lat\xe9")), "l\n").unwrap();
    let rig = Rig::open_in(sandbox, fixture.path()).await;
    rig.show(Part::Unstaged).await;

    assert_eq!(
        rig.write(Change::Stage(Files::All)).await,
        done("Staged all files")
    );

    assert_eq!(rig.git(&["diff", "--name-only"]), "");
    let untracked = git_bytes(
        rig.sandbox.path(),
        &rig.repo,
        &[
            "ls-files",
            "-z",
            "--others",
            "--exclude-standard",
            "--directory",
        ],
    );
    assert_eq!(untracked, b"lat\xe9\0nested/\0");
    let index = rig.index_files();
    assert!(index.contains(&"note1.txt".to_string()));
    assert!(!index.contains(&"gone.txt".to_string()));
}

// AC 11: a mode change alone is staged.
// GIVEN S with g.txt made executable
// WHEN Stage(g.txt) is sent in All
// THEN the index has g.txt as 100755 with the text G1
#[tokio::test]
async fn stage_takes_a_mode_change() {
    let fixture = staging_repo();
    make_executable(&fixture.path().join("g.txt"));
    let rig = Rig::open(fixture.path()).await;

    assert_eq!(rig.write(stage("g.txt")).await, done("Staged g.txt"));

    assert_eq!(
        rig.git(&["ls-files", "-s", "g.txt"]),
        format!("100755 {G1} 0\tg.txt")
    );
}

// AC 11: a deleted file that became a folder stages only the deletion.
// GIVEN S with gone.txt replaced by a folder that holds "new"
// WHEN Stage(gone.txt) is sent
// THEN the index has no gone.txt and nothing under it
// AND gone.txt/new is still untracked
#[tokio::test]
async fn stage_of_a_file_turned_folder_takes_only_the_deletion() {
    let fixture = staging_repo();
    replace_gone_with_folder(fixture.path());
    let rig = Rig::open(fixture.path()).await;

    assert_eq!(rig.write(stage("gone.txt")).await, done("Staged gone.txt"));

    assert_eq!(rig.git(&["ls-files", "gone.txt"]), "");
    let status = rig.git(&["status", "--porcelain=v2", "--untracked-files=all"]);
    assert!(status.lines().any(|line| line == "? gone.txt/new"));
}

// AC 11a: files and folders that swapped places are staged together.
// GIVEN S with gone.txt replaced by a folder holding "new", and the tracked d/x by a symlink d
// WHEN Stage(All) is sent in Unstaged
// THEN the text is "Staged all files"
// AND the index has gone.txt/new and the symlink d, and neither gone.txt nor d/x
#[tokio::test]
async fn stage_all_swaps_files_and_folders() {
    let fixture = staging_repo();
    let repo = fixture.path();
    let sandbox = sandbox();
    fs::create_dir(repo.join("d")).unwrap();
    fs::write(repo.join("d/x"), "x\n").unwrap();
    git_bytes(sandbox.path(), repo, &["add", "d/x"]);
    fs::remove_dir_all(repo.join("d")).unwrap();
    symlink("back.txt", repo.join("d")).unwrap();
    replace_gone_with_folder(repo);
    let rig = Rig::open_in(sandbox, repo).await;
    rig.show(Part::Unstaged).await;

    assert_eq!(
        rig.write(Change::Stage(Files::All)).await,
        done("Staged all files")
    );

    let index = rig.index_files();
    assert!(index.contains(&"gone.txt/new".to_string()));
    assert!(index.contains(&"d".to_string()));
    assert!(!index.contains(&"gone.txt".to_string()));
    assert!(!index.contains(&"d/x".to_string()));
    assert!(rig.git(&["ls-files", "-s", "d"]).starts_with("120000 "));
}

// AC 11b: a move by hand, the new name added with intent, stages as a rename.
// GIVEN clean_repo() with a.txt moved to moved.txt and `git add -N moved.txt`
// WHEN Stage(moved.txt) is sent
// THEN the text is "Staged moved.txt"
// AND `git status --short` is "R  a.txt -> moved.txt"
#[tokio::test]
async fn stage_of_the_new_name_takes_both_names() {
    let fixture = clean_repo();
    let sandbox = sandbox();
    fs::rename(
        fixture.path().join("a.txt"),
        fixture.path().join("moved.txt"),
    )
    .unwrap();
    git_bytes(sandbox.path(), fixture.path(), &["add", "-N", "moved.txt"]);
    let rig = Rig::open_in(sandbox, fixture.path()).await;

    assert_eq!(
        rig.write(stage("moved.txt")).await,
        done("Staged moved.txt")
    );

    assert_eq!(rig.git(&["status", "--short"]), "R  a.txt -> moved.txt");
}

// AC 11b: the old name of a pair is on screen through the rename.
// GIVEN clean_repo() with a.txt moved to moved.txt and `git add moved.txt`
// WHEN Stage(a.txt) is sent in All
// THEN the text is "Staged a.txt"
// AND `git status --short` is "R  a.txt -> moved.txt"
#[tokio::test]
async fn stage_of_the_old_name_completes_the_rename() {
    let fixture = clean_repo();
    let sandbox = sandbox();
    fs::rename(
        fixture.path().join("a.txt"),
        fixture.path().join("moved.txt"),
    )
    .unwrap();
    git_bytes(sandbox.path(), fixture.path(), &["add", "moved.txt"]);
    let rig = Rig::open_in(sandbox, fixture.path()).await;

    assert_eq!(rig.write(stage("a.txt")).await, done("Staged a.txt"));

    assert_eq!(rig.git(&["status", "--short"]), "R  a.txt -> moved.txt");
}

// AC 11d: a staged file is not read again by every later status.
// GIVEN S
// WHEN Stage(f.txt) is sent
// THEN `git diff-files --name-only` doesn't list f.txt
#[tokio::test]
async fn a_staged_file_has_its_file_times() {
    let fixture = staging_repo();
    let sandbox = sandbox();
    let root = sandbox.path().display().to_string();
    script(
        &sandbox.path().join("bin/after-update-index"),
        &format!(r#"case " $* " in *" --index-info "*) touch '{root}/written' ;; esac"#),
    );
    // the reload's own `git diff` refreshes the index too, so git is asked before it
    script(
        &sandbox.path().join("bin/before-status"),
        &format!(
            r#"[ -e '{root}/written' ] && [ ! -e '{root}/dirty' ] && git diff-files --name-only > '{root}/dirty'
exit 0"#
        ),
    );
    let rig = Rig::open_in(sandbox, fixture.path()).await;

    assert_eq!(rig.write(stage("f.txt")).await, done("Staged f.txt"));

    let dirty = fs::read_to_string(rig.sandbox.path().join("dirty")).unwrap();
    assert!(dirty.lines().any(|line| line == "both.txt"), "{dirty}");
    assert!(!dirty.lines().any(|line| line == "f.txt"), "{dirty}");
}

// AC 11e: with core.fileMode=false an executable untracked file is staged as git stages it.
// GIVEN S with core.fileMode=false and an untracked run.sh of mode 755
// WHEN Stage(run.sh) is sent
// THEN the text is "Staged run.sh" and the index has run.sh as 100644
#[tokio::test]
async fn an_executable_bit_git_ignores_is_not_a_change() {
    let fixture = staging_repo();
    let sandbox = sandbox();
    git_bytes(
        sandbox.path(),
        fixture.path(),
        &["config", "core.fileMode", "false"],
    );
    let run = fixture.path().join("run.sh");
    fs::write(&run, "echo hi\n").unwrap();
    make_executable(&run);
    let rig = Rig::open_in(sandbox, fixture.path()).await;
    assert_eq!(file(&rig.review(), "run.sh").new_mode, 0o100755);

    assert_eq!(rig.write(stage("run.sh")).await, done("Staged run.sh"));

    assert!(
        rig.git(&["ls-files", "-s", "run.sh"])
            .starts_with("100644 ")
    );
}

// AC 12: unstaging a rename takes both names back.
// GIVEN S
// WHEN Unstage(name.txt) is sent
// THEN the text is "Unstaged name.txt"
// AND old.txt is in the index and name.txt is untracked
// AND All has old.txt Deleted and name.txt Added
// AND the rest is still staged
#[tokio::test]
async fn unstage_of_a_rename_takes_both_names_back() {
    let fixture = staging_repo();
    let rig = Rig::open(fixture.path()).await;

    assert_eq!(
        rig.write(unstage("name.txt")).await,
        done("Unstaged name.txt")
    );

    assert!(rig.index_files().contains(&"old.txt".to_string()));
    let status = rig.git(&["status", "--porcelain=v2"]);
    assert!(status.lines().any(|line| line == "? name.txt"));
    let review = rig.review();
    let shown = files(&review);
    assert!(shown.contains(&("old.txt", FileStatus::Deleted)));
    assert!(shown.contains(&("name.txt", FileStatus::Added)));
    assert_eq!(
        rig.git(&["diff", "--cached", "--name-only"]),
        "back.txt\nboth.txt\ng.txt\nnew.txt"
    );
}

// AC 12: unstaging keeps the file on disk and restores only the index.
// GIVEN S, where back.txt is staged with a line that the disk no longer has
// WHEN Unstage(back.txt) is sent
// THEN the text is "Unstaged back.txt"
// AND the index of back.txt is "back\n"
// AND the rest is still staged
#[tokio::test]
async fn unstage_puts_head_back_into_the_index() {
    let fixture = staging_repo();
    let rig = Rig::open(fixture.path()).await;

    assert_eq!(
        rig.write(unstage("back.txt")).await,
        done("Unstaged back.txt")
    );

    let back = git_bytes(rig.sandbox.path(), &rig.repo, &["show", ":back.txt"]);
    assert_eq!(back, b"back\n");
    assert_eq!(
        rig.git(&["diff", "--cached", "--name-status", "--no-renames"]),
        "M\tboth.txt\nM\tg.txt\nA\tname.txt\nA\tnew.txt\nD\told.txt"
    );
}

// AC 12a: unstaging a name with brackets leaves its look-alike staged.
// GIVEN S with note1.txt and note[1].txt staged
// WHEN Unstage(note[1].txt) is sent
// THEN note[1].txt is untracked again and note1.txt is still staged
#[tokio::test]
async fn unstage_of_a_bracket_name_takes_only_itself() {
    let fixture = staging_repo();
    let sandbox = sandbox();
    git_bytes(
        sandbox.path(),
        fixture.path(),
        &["add", "note1.txt", "note[1].txt"],
    );
    let rig = Rig::open_in(sandbox, fixture.path()).await;

    assert_eq!(
        rig.write(unstage("note[1].txt")).await,
        done("Unstaged note[1].txt")
    );

    let staged = rig.git(&["diff", "--cached", "--name-only"]);
    assert!(staged.lines().any(|line| line == "note1.txt"), "{staged}");
    assert!(
        !staged.lines().any(|line| line == "note[1].txt"),
        "{staged}"
    );
}

async fn refused_stage(change: impl Fn(&Path)) -> (rever_testkit::FixtureRepo, Rig, Answer) {
    let fixture = staging_repo();
    let rig = Rig::open(fixture.path()).await;
    change(fixture.path());
    let index = rig.git(&["ls-files", "-s"]);
    let answer = rig.write(stage("f.txt")).await;
    assert_eq!(rig.git(&["ls-files", "-s"]), index);
    (fixture, rig, answer)
}

// AC 13: a line added after the load is never staged unseen.
// GIVEN S loaded, then a line added to f.txt outside
// WHEN Stage(f.txt) is sent
// THEN the notice says f.txt changed, the index is unchanged
// AND the review then has the new line
#[tokio::test]
async fn a_line_added_outside_refuses_the_stage() {
    let (_fixture, rig, answer) =
        refused_stage(|repo| append(&repo.join("f.txt"), "outside\n")).await;

    assert_eq!(answer, changed_since("f.txt"));
    assert!(file(&rig.review(), "f.txt").patch.contains("+outside\n"));
}

// AC 13: a mode changed after the load is a change too.
// GIVEN S loaded, then f.txt made executable outside
// WHEN Stage(f.txt) is sent
// THEN the notice says f.txt changed, the index is unchanged
// AND the review then has the new mode
#[tokio::test]
async fn a_mode_changed_outside_refuses_the_stage() {
    let (_fixture, rig, answer) = refused_stage(|repo| make_executable(&repo.join("f.txt"))).await;

    assert_eq!(answer, changed_since("f.txt"));
    assert_eq!(file(&rig.review(), "f.txt").new_mode, 0o100755);
}

// AC 13: the index changed by someone else stops a stage.
// GIVEN S loaded, then `git add gone.txt` outside
// WHEN Stage(f.txt) is sent
// THEN the notice is that the staged changes moved on
// AND the index of f.txt is F0
#[tokio::test]
async fn an_add_outside_refuses_the_stage() {
    let fixture = staging_repo();
    let rig = Rig::open(fixture.path()).await;
    rig.git(&["add", "gone.txt"]);
    let index = rig.git(&["ls-files", "-s"]);

    assert_eq!(rig.write(stage("f.txt")).await, notice(moved_on()));

    assert_eq!(rig.git(&["ls-files", "-s"]), index);
    assert_eq!(rig.git(&["rev-parse", ":f.txt"]), F0);
}

// AC 13: a symlink is compared by its target.
// GIVEN S with two untracked symlinks to "one", loaded, then "link" pointed at "two" outside
// WHEN Stage(link) is sent
// THEN the notice says link changed, the index is unchanged
// AND the review then has the new target
// AND Stage(same), the link nobody touched, works
#[tokio::test]
async fn a_symlink_retargeted_outside_refuses_the_stage() {
    let fixture = staging_repo();
    let link = fixture.path().join("link");
    symlink("one", &link).unwrap();
    symlink("one", fixture.path().join("same")).unwrap();
    let rig = Rig::open(fixture.path()).await;
    fs::remove_file(&link).unwrap();
    symlink("two", &link).unwrap();
    let index = rig.git(&["ls-files", "-s"]);

    assert_eq!(rig.write(stage("link")).await, changed_since("link"));

    assert_eq!(rig.git(&["ls-files", "-s"]), index);
    assert!(file(&rig.review(), "link").patch.contains("+two\n"));
    assert_eq!(rig.write(stage("same")).await, done("Staged same"));
    assert_eq!(rig.git(&["show", ":same"]), "one");
}

fn add_line_before(rig: &Rig, subcommand: &str) {
    let flag = rig.sandbox.path().join("raced");
    script(
        &rig.sandbox.path().join(format!("bin/before-{subcommand}")),
        &format!(
            "[ -e '{flag}' ] && exit 0\ntouch '{flag}'\necho raced >> '{file}'",
            flag = flag.display(),
            file = rig.repo.join("f.txt").display()
        ),
    );
}

// AC 13: a line that lands while git hashes the file is caught.
// GIVEN S loaded, and a line added to f.txt right before the first update-index
// WHEN Stage(f.txt) is sent
// THEN the notice says f.txt changed
// AND the index of f.txt is F0
#[tokio::test]
async fn a_line_added_before_hashing_refuses_the_stage() {
    let fixture = staging_repo();
    let rig = Rig::open(fixture.path()).await;
    add_line_before(&rig, "update-index");

    assert_eq!(rig.send(stage("f.txt")).await, changed_since("f.txt"));

    assert!(
        fs::read_to_string(rig.repo.join("f.txt"))
            .unwrap()
            .ends_with("raced\n")
    );
    assert_eq!(rig.git(&["rev-parse", ":f.txt"]), F0);
    rig.assert_only_reviews();
}

// AC 13: what was hashed and checked is what gets staged, not what the disk says later.
// GIVEN S loaded, and a line added to f.txt right before ls-files
// WHEN Stage(f.txt) is sent
// THEN the text is "Staged f.txt" and the index of f.txt is F1
// AND f.txt is also unstaged
#[tokio::test]
async fn a_line_added_after_hashing_stays_unstaged() {
    let fixture = staging_repo();
    let rig = Rig::open(fixture.path()).await;
    add_line_before(&rig, "ls-files");

    assert_eq!(rig.send(stage("f.txt")).await, done("Staged f.txt"));

    assert_eq!(rig.git(&["rev-parse", ":f.txt"]), F1);
    assert!(paths(&rig.review().staging.unstaged).contains(&"f.txt"));
    rig.assert_only_reviews();
}

// AC 13: unstaging doesn't drop what someone else staged since.
// GIVEN S loaded, then `git add back.txt` outside
// WHEN Unstage(back.txt) is sent
// THEN the notice is that the staged changes moved on
// AND the index is unchanged
#[tokio::test]
async fn an_add_outside_refuses_the_unstage() {
    let fixture = staging_repo();
    let rig = Rig::open(fixture.path()).await;
    rig.git(&["add", "back.txt"]);
    let index = rig.git(&["ls-files", "-s"]);

    assert_eq!(rig.write(unstage("back.txt")).await, notice(moved_on()));

    assert_eq!(rig.git(&["ls-files", "-s"]), index);
}

// AC 13b: a deletion is not staged once the file is back.
// GIVEN S loaded, then gone.txt put back outside
// WHEN Stage(gone.txt) is sent
// THEN the notice says gone.txt changed, and the index is unchanged
#[tokio::test]
async fn a_deleted_file_put_back_refuses_the_stage() {
    let fixture = staging_repo();
    let rig = Rig::open(fixture.path()).await;
    assert_eq!(file(&rig.review(), "gone.txt").status, FileStatus::Deleted);
    fs::write(rig.repo.join("gone.txt"), "here again\n").unwrap();
    let index = rig.git(&["ls-files", "-s"]);

    assert_eq!(
        rig.write(stage("gone.txt")).await,
        changed_since("gone.txt")
    );

    assert_eq!(rig.git(&["ls-files", "-s"]), index);
}

// AC 13b: the old name of a rename is not removed once it is back.
// GIVEN clean_repo() with a.txt moved to moved.txt and `git add -N moved.txt`, then a.txt put back
// WHEN Stage(moved.txt) is sent
// THEN the notice says moved.txt changed, and the index is unchanged
#[tokio::test]
async fn an_old_name_put_back_refuses_the_stage() {
    let fixture = clean_repo();
    let sandbox = sandbox();
    fs::rename(
        fixture.path().join("a.txt"),
        fixture.path().join("moved.txt"),
    )
    .unwrap();
    git_bytes(sandbox.path(), fixture.path(), &["add", "-N", "moved.txt"]);
    let rig = Rig::open_in(sandbox, fixture.path()).await;
    assert_eq!(&*file(&rig.review(), "moved.txt").old_path, "a.txt");
    fs::write(rig.repo.join("a.txt"), "a\n").unwrap();
    let index = rig.git(&["ls-files", "-s"]);

    assert_eq!(
        rig.write(stage("moved.txt")).await,
        changed_since("moved.txt")
    );

    assert_eq!(rig.git(&["ls-files", "-s"]), index);
}

// AC 13d: a file deleted since the load is not staged.
// GIVEN S loaded, then f.txt deleted outside
// WHEN Stage(f.txt) is sent
// THEN the notice says f.txt changed, and the index is unchanged
#[tokio::test]
async fn a_file_deleted_outside_refuses_the_stage() {
    let (_fixture, _rig, answer) =
        refused_stage(|repo| fs::remove_file(repo.join("f.txt")).unwrap()).await;

    assert_eq!(answer, changed_since("f.txt"));
}

// AC 13e: what another process stages while git hashes the file stops the stage.
// GIVEN S loaded, then a clean filter on f.txt that stages a changed g.txt whenever it runs
// WHEN Stage(f.txt) is sent
// THEN the notice is that the staged changes moved on, and f.txt isn't staged
#[tokio::test]
async fn an_add_while_hashing_refuses_the_stage() {
    let fixture = staging_repo();
    let sandbox = sandbox();
    let root = sandbox.path().display().to_string();
    let filter = sandbox.path().join("filter");
    script(
        &filter,
        &format!(
            "[ -e '{root}/loaded' ] && env -u GIT_INDEX_FILE '{root}/tools/git' add g.txt\ncat"
        ),
    );
    git_bytes(
        sandbox.path(),
        fixture.path(),
        &["config", "filter.race.clean", filter.to_str().unwrap()],
    );
    fs::write(
        fixture.path().join(".git/info/attributes"),
        "f.txt filter=race\n",
    )
    .unwrap();
    let rig = Rig::open_in(sandbox, fixture.path()).await;
    append(&rig.repo.join("g.txt"), "outside\n");
    fs::write(rig.sandbox.path().join("loaded"), "").unwrap();

    assert_eq!(rig.write(stage("f.txt")).await, notice(moved_on()));

    assert_ne!(rig.git(&["rev-parse", ":g.txt"]), G1);
    assert_eq!(rig.git(&["rev-parse", ":f.txt"]), F0);
}

fn set_modified(path: &Path, time: SystemTime) {
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(time)
        .unwrap();
}

// AC 13c: an edit of the same size in the same second as the index is still staged.
// GIVEN S with core.trustctime=false, f.txt changed without changing its size or time,
//       and the index's time set to that same second
// WHEN it is loaded and Stage(f.txt) is sent
// THEN the text is "Staged f.txt" and the index has the new text
#[tokio::test]
async fn a_change_within_the_index_second_is_staged() {
    let fixture = staging_repo();
    let sandbox = sandbox();
    let repo = fixture.path();
    let target = repo.join("f.txt");
    let second = SystemTime::UNIX_EPOCH + Duration::from_secs(PAST_SECS);
    let git = |args: &[&str]| git_bytes(sandbox.path(), repo, args);
    git(&["config", "core.trustctime", "false"]);
    // back.txt has HEAD's text with another file time: the load's diff would rewrite the index
    git(&["update-index", "back.txt"]);
    let old = String::from_utf8(git(&["show", ":f.txt"])).unwrap();
    fs::write(&target, &old).unwrap();
    set_modified(&target, second);
    git(&["update-index", "f.txt"]);
    let new = old.replacen("  x\n", "  z\n", 1);
    fs::write(&target, &new).unwrap();
    set_modified(&target, second);
    set_modified(&repo.join(".git/index"), second);
    let rig = Rig::open_in(sandbox, repo).await;
    let index_time = fs::metadata(repo.join(".git/index")).unwrap().modified();
    assert_eq!(index_time.unwrap(), second);

    assert_eq!(rig.write(stage("f.txt")).await, done("Staged f.txt"));

    let staged = git_bytes(rig.sandbox.path(), repo, &["show", ":f.txt"]);
    assert_eq!(String::from_utf8(staged).unwrap(), new);
}

// AC 13a: a file's blob and its patch come from the same read.
// GIVEN S, where the 3-context diff waits for the full one to end and then adds a line to f.txt
// WHEN S is loaded
// THEN f.txt's blob is the new blob of the `index` line in its own patch, F1
#[tokio::test]
async fn blob_and_patch_are_of_one_read() {
    let fixture = staging_repo();
    let sandbox = sandbox();
    let root = sandbox.path().display().to_string();
    let target = fixture.path().join("f.txt");
    script(
        &sandbox.path().join("bin/before-diff"),
        &format!(
            r#"{AWAIT}case " $* " in *" --no-index "*) exit 0 ;; *" -U3 "*) ;; *) exit 0 ;; esac
[ -e '{root}/appended' ] && exit 0
await '{root}/full'
echo raced >> '{file}'
touch '{root}/appended'"#,
            file = target.display()
        ),
    );
    script(
        &sandbox.path().join("bin/after-diff"),
        &format!(r#"case " $* " in *" -U1000000000 "*) touch '{root}/full' ;; esac"#),
    );

    let rig = Rig::open_in(sandbox, fixture.path()).await;

    assert!(rig.sandbox.path().join("appended").exists());
    let review = rig.review();
    let f = file(&review, "f.txt");
    let new_blob = f
        .patch
        .lines()
        .find_map(|line| line.strip_prefix("index "))
        .and_then(|line| line.split_once(".."))
        .and_then(|(_, rest)| rest.split_whitespace().next())
        .unwrap();
    assert_eq!(&*f.blob, new_blob);
    assert_eq!(new_blob, F1);
}

fn locked_text(lock: &Path) -> String {
    format!(
        "Another git command is running here, or a crashed one left {} behind",
        fs::canonicalize(lock).unwrap().display()
    )
}

// AC 14: a lock stops every write and is never removed.
// GIVEN S loaded, then an empty .git/index.lock
// WHEN Stage(f.txt), Unstage(All) and Commit("x") are sent
// THEN a notice, a notice and "Commit failed" name the lock's real path
// AND there is no commit, the message stays, the lock is still there
#[tokio::test]
async fn an_index_lock_stops_every_write() {
    let fixture = staging_repo();
    let rig = Rig::open(fixture.path()).await;
    let lock = rig.repo.join(".git/index.lock");
    fs::write(&lock, "").unwrap();
    let left = locked_text(&lock);
    let index = rig.git(&["ls-files", "-s"]);

    assert_eq!(rig.write(stage("f.txt")).await, notice(&left));
    assert_eq!(rig.write(Change::Unstage(Files::All)).await, notice(&left));
    assert_eq!(
        rig.write(commit("x")).await,
        Answer::Failed("Commit failed".into(), left.clone())
    );

    assert_eq!(rig.commits("HEAD"), "1");
    assert_eq!(&*rig.review().message.text, "x");
    assert_eq!(rig.git(&["ls-files", "-s"]), index);
    assert!(lock.exists());
}

// AC 14: a linked worktree has its own lock, and the text names that one.
// GIVEN a linked worktree of S with an untracked w.txt and its own index.lock
// WHEN Stage(w.txt) is sent in it
// THEN the notice names the worktree's lock, which is still there
#[tokio::test]
async fn a_worktree_lock_is_named() {
    let fixture = staging_repo();
    let sandbox = sandbox();
    let worktree = sandbox.path().join("wt");
    git_bytes(
        sandbox.path(),
        fixture.path(),
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "wt",
            worktree.to_str().unwrap(),
        ],
    );
    fs::write(worktree.join("w.txt"), "w\n").unwrap();
    let rig = Rig::open_in(sandbox, &worktree).await;
    let lock = fixture.path().join(".git/worktrees/wt/index.lock");
    fs::write(&lock, "").unwrap();

    assert_eq!(rig.write(stage("w.txt")).await, notice(&locked_text(&lock)));

    assert!(lock.exists());
    assert!(!rig.index_files().contains(&"w.txt".to_string()));
}

// AC 14: a file git can't read says why.
// GIVEN S loaded, then f.txt made unreadable (not as root)
// WHEN Stage(f.txt) is sent
// THEN the notice is git's own line after "Couldn't stage: "
// AND the reload is Failed
#[tokio::test]
async fn an_unreadable_file_is_not_staged() {
    let fixture = staging_repo();
    let rig = Rig::open(fixture.path()).await;
    let target = rig.repo.join("f.txt");
    fs::set_permissions(&target, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read(&target).is_ok() {
        return;
    }

    assert_eq!(
        rig.write(stage("f.txt")).await,
        notice(r#"Couldn't stage: git: error: open("f.txt"): Permission denied"#)
    );

    assert!(matches!(rig.review().load, Load::Failed(_)));
    assert_eq!(rig.git(&["rev-parse", ":f.txt"]), F0);
}

// AC 14b: a hook that only quotes git's lock error keeps its own output.
// GIVEN a pre-commit that prints "mine", then git's line about another repository's lock, and exits 1
// WHEN Commit("x") is sent
// THEN it is "Commit failed" and the output holds "mine"
#[tokio::test]
async fn a_hook_that_quotes_a_lock_keeps_its_output() {
    let fixture = staging_repo();
    hook(
        fixture.path(),
        "pre-commit",
        "echo mine\necho \"fatal: Unable to create '/other/.git/index.lock': File exists.\"\nexit 1",
    );
    let rig = Rig::open(fixture.path()).await;

    let answer = rig.write(commit("x")).await;

    let Answer::Failed(text, output) = answer else {
        panic!("{answer:?}");
    };
    assert_eq!(text, "Commit failed");
    assert!(output.contains("mine"), "{output}");
}

fn inside_another() -> (TempDir, TempDir, PathBuf, String) {
    let outer = TempDir::new().unwrap();
    let sandbox = sandbox();
    let tools = sandbox.path().to_path_buf();
    let outer_git =
        |args: &[&str]| String::from_utf8(git_bytes(&tools, outer.path(), args)).unwrap();
    outer_git(&["init", "-q", "-b", "main"]);
    // with a name of its own, a commit that strayed here would work
    outer_git(&["config", "user.name", "Outer"]);
    outer_git(&["config", "user.email", "outer@example.com"]);
    fs::write(outer.path().join("outer.txt"), "outer\n").unwrap();
    outer_git(&["add", "outer.txt"]);
    outer_git(&["commit", "-q", "-m", "Outer"]);
    fs::write(outer.path().join("outer.txt"), "staged\n").unwrap();
    outer_git(&["add", "outer.txt"]);
    let before = outer_git(&["rev-parse", "HEAD"]) + &outer_git(&["ls-files", "-s"]);
    let inner = outer.path().join("repo");
    build_staging_repo(&inner);
    (outer, sandbox, inner, before)
}

async fn broken_inside_another() -> (TempDir, Rig, String) {
    let (outer, sandbox, inner, before) = inside_another();
    let rig = Rig::open_in(sandbox, &inner).await;
    fs::remove_file(inner.join(".git/HEAD")).unwrap();
    (outer, rig, before)
}

fn outer_now(rig: &Rig, outer: &Path) -> String {
    let run =
        |args: &[&str]| String::from_utf8(git_bytes(rig.sandbox.path(), outer, args)).unwrap();
    run(&["rev-parse", "HEAD"]) + &run(&["ls-files", "-s"])
}

// AC 14a: a broken repository never stages into the one around it.
// GIVEN S inside another repository, loaded, then S's .git/HEAD removed
// WHEN Stage(f.txt) is sent
// THEN the notice says it is not a git repository
// AND the outer repository has the same HEAD and index
#[tokio::test]
async fn a_broken_repository_stages_nothing_outside() {
    let (outer, rig, before) = broken_inside_another().await;

    assert_eq!(
        rig.write(stage("f.txt")).await,
        notice(
            "Couldn't stage: git: fatal: not a git repository (or any of the parent directories): .git"
        )
    );

    assert_eq!(outer_now(&rig, outer.path()), before);
}

// AC 14a: a broken repository never commits into the one around it.
// GIVEN S inside another repository, loaded, then S's .git/HEAD removed
// WHEN Commit("x") is sent
// THEN it is "Commit failed" and the output says it is not a git repository
// AND the outer repository has the same HEAD and index
#[tokio::test]
async fn a_broken_repository_commits_nothing_outside() {
    let (outer, rig, before) = broken_inside_another().await;

    let answer = rig.write(commit("x")).await;

    let Answer::Failed(text, output) = answer else {
        panic!("{answer:?}");
    };
    assert_eq!(text, "Commit failed");
    assert!(output.contains("not a git repository"), "{output}");
    assert_eq!(outer_now(&rig, outer.path()), before);
}

// AC 15: a repository without commits can be unstaged, staged and committed.
// GIVEN empty_repo() with staged.txt staged
// WHEN Unstage(All), Stage(staged.txt) and Commit("First") are sent
// THEN the texts are "Unstaged all files", "Staged staged.txt" and "Committed to main"
// AND staged.txt is untracked in between, and `git log --format=%s` is "First"
#[tokio::test]
async fn the_first_commit() {
    let fixture = empty_repo();
    let rig = Rig::open(fixture.path()).await;

    assert_eq!(
        rig.write(Change::Unstage(Files::All)).await,
        done("Unstaged all files")
    );
    assert_eq!(
        rig.git(&["status", "--porcelain=v2"]),
        "? staged.txt\n? untracked.txt"
    );
    assert_eq!(
        rig.write(stage("staged.txt")).await,
        done("Staged staged.txt")
    );
    assert_eq!(rig.write(commit("First")).await, done("Committed to main"));

    assert_eq!(rig.git(&["log", "--format=%s"]), "First");
    assert_eq!(rig.git(&["ls-files"]), "staged.txt");
}

// AC 16: a failing hook shows the end of its output, and the message is committed as typed.
// GIVEN S with a pre-commit that prints 70 KB, then "no", and exits 1
// WHEN Commit("#1 fix\n\nbody") is sent
// THEN it is "Commit failed", the last line of the output is "no", and the message stays
// AND without the hook the same commit works, with the message "#1 fix\n\nbody"
#[tokio::test]
async fn a_failing_hook_shows_its_last_lines() {
    let fixture = staging_repo();
    hook(
        fixture.path(),
        "pre-commit",
        "yes 'a line of hook output' | head -n 3300\necho no\nexit 1",
    );
    let rig = Rig::open(fixture.path()).await;

    let answer = rig.write(commit("#1 fix\n\nbody")).await;

    let Answer::Failed(text, output) = answer else {
        panic!("{answer:?}");
    };
    assert_eq!(text, "Commit failed");
    assert_eq!(output.trim_end().lines().last(), Some("no"));
    assert!(output.lines().count() <= 40);
    assert_eq!(rig.commits("HEAD"), "1");
    assert_eq!(&*rig.review().message.text, "#1 fix\n\nbody");

    fs::remove_file(rig.repo.join(".git/hooks/pre-commit")).unwrap();
    assert_eq!(
        rig.write(commit("#1 fix\n\nbody")).await,
        done("Committed to main")
    );
    assert_eq!(rig.git(&["log", "-1", "--format=%B"]), "#1 fix\n\nbody");
}

// AC 16: without a name and address git's own advice is shown.
// GIVEN S with no identity and user.useConfigOnly=true
// WHEN Commit("x") is sent
// THEN it is "Commit failed" and the output holds `git config --global user.email`
#[tokio::test]
async fn no_identity_shows_git_advice() {
    let fixture = staging_repo();
    let rig = Rig::open(fixture.path()).await;
    rig.git(&["config", "--unset", "user.name"]);
    rig.git(&["config", "--unset", "user.email"]);
    rig.git(&["config", "user.useConfigOnly", "true"]);

    let answer = rig.write(commit("x")).await;

    let Answer::Failed(text, output) = answer else {
        panic!("{answer:?}");
    };
    assert_eq!(text, "Commit failed");
    assert!(
        output.contains("git config --global user.email"),
        "{output}"
    );
    assert_eq!(rig.commits("HEAD"), "1");
}

// AC 17: a commit never takes what someone else staged.
// GIVEN S loaded, then `git add f.txt` outside
// WHEN Commit("x") is sent
// THEN it fails because the staged changes moved on, and there is no commit
#[tokio::test]
async fn an_add_outside_refuses_the_commit() {
    let fixture = staging_repo();
    let rig = Rig::open(fixture.path()).await;
    rig.git(&["add", "f.txt"]);

    assert_eq!(
        rig.write(commit("x")).await,
        Answer::Failed(moved_on().into(), String::new())
    );

    assert_eq!(rig.commits("HEAD"), "1");
}

// AC 17: a commit never lands on a branch the user didn't see.
// GIVEN S loaded, then `git switch -c other` outside
// WHEN Commit("x") is sent
// THEN it fails because the branch moved on, and there is no commit
#[tokio::test]
async fn a_switch_outside_refuses_the_commit() {
    let fixture = staging_repo();
    let rig = Rig::open(fixture.path()).await;
    rig.git(&["switch", "-q", "-c", "other"]);

    assert_eq!(
        rig.write(commit("x")).await,
        Answer::Failed(moved_on().into(), String::new())
    );

    assert_eq!(rig.commits("--all"), "1");
}

// AC 17: a hook that changes the commit is reported.
// GIVEN S with a pre-commit that runs `git add f.txt`
// WHEN Commit("x") is sent
// THEN there is a commit, with f.txt, and the text is "The commit differs from what was staged"
// AND there is no notice
#[tokio::test]
async fn a_hook_that_stages_is_reported() {
    let fixture = staging_repo();
    hook(fixture.path(), "pre-commit", "git add f.txt");
    let rig = Rig::open(fixture.path()).await;

    assert_eq!(
        rig.write(commit("x")).await,
        done("The commit differs from what was staged")
    );

    assert_eq!(rig.commits("HEAD"), "2");
    assert_eq!(rig.git(&["rev-parse", "HEAD:f.txt"]), F1);
}

// AC 17: the text names the branch the commit is on.
// GIVEN S with a pre-commit that runs `git switch -c other`
// WHEN Commit("x") is sent
// THEN the text is "Committed to other", and main has no new commit
#[tokio::test]
async fn a_hook_that_switches_is_named() {
    let fixture = staging_repo();
    hook(fixture.path(), "pre-commit", "git switch -q -c other");
    let rig = Rig::open(fixture.path()).await;

    assert_eq!(rig.write(commit("x")).await, done("Committed to other"));

    assert_eq!(rig.commits("other"), "2");
    assert_eq!(rig.commits("main"), "1");
}

// AC 17: a commit that worked never reads as failed.
// GIVEN S with a post-commit that makes every later `status` of rever fail
// WHEN Commit("x") is sent
// THEN the commit exists and the text is "Committed"
#[tokio::test]
async fn a_commit_without_a_status_after_it_is_done() {
    let fixture = staging_repo();
    let sandbox = sandbox();
    let flag = sandbox.path().join("no-status");
    script(
        &sandbox.path().join("bin/before-status"),
        &format!("[ ! -e '{}' ]", flag.display()),
    );
    hook(
        fixture.path(),
        "post-commit",
        &format!("touch '{}'", flag.display()),
    );
    let rig = Rig::open_in(sandbox, fixture.path()).await;

    assert_eq!(rig.write(commit("x")).await, done("Committed"));

    assert_eq!(rig.commits("HEAD"), "2");
}

// AC 17a: something staged while the tree is taken is not committed.
// GIVEN S, where `git add f.txt` runs right before write-tree
// WHEN Commit("x") is sent
// THEN it fails because the staged changes moved on, and there is no commit
#[tokio::test]
async fn an_add_before_write_tree_refuses_the_commit() {
    let fixture = staging_repo();
    let rig = Rig::open(fixture.path()).await;
    script(
        &rig.sandbox.path().join("bin/before-write-tree"),
        "git add f.txt",
    );

    assert_eq!(
        rig.write(commit("x")).await,
        Answer::Failed(moved_on().into(), String::new())
    );

    assert_eq!(rig.git(&["rev-parse", ":f.txt"]), F1);
    assert_eq!(rig.commits("HEAD"), "1");
}

// AC 17b: a repository that breaks right before the commit takes nothing around it along.
// GIVEN S inside another repository with a staged file, S's .git/HEAD removed right before commit
// WHEN Commit("x") is sent
// THEN it is Failed, and the outer repository has the same HEAD and index
#[tokio::test]
async fn a_repository_broken_before_commit_commits_nothing_outside() {
    let (outer, sandbox, inner, before) = inside_another();
    script(&sandbox.path().join("bin/before-commit"), "rm .git/HEAD");
    let rig = Rig::open_in(sandbox, &inner).await;

    let answer = rig.write(commit("x")).await;

    assert!(matches!(answer, Answer::Failed(..)), "{answer:?}");
    assert_eq!(outer_now(&rig, outer.path()), before);
}

// AC 17c: neither a commit nor a push can ask on a terminal, and push speaks English.
// GIVEN remote_pair() with a staged file, and a git that notes two variables before commit and push
// WHEN Commit("x") and then Push are sent
// THEN GIT_TERMINAL_PROMPT is "0" both times, and LC_ALL is "C" for push
#[tokio::test]
async fn commit_and_push_get_their_variables() {
    let (fixture, _origin) = remote_pair();
    let sandbox = sandbox();
    let root = sandbox.path().display().to_string();
    for name in ["commit", "push"] {
        script(
            &sandbox.path().join(format!("bin/before-{name}")),
            &format!(r#"printf '%s|%s' "$GIT_TERMINAL_PROMPT" "$LC_ALL" > '{root}/env-{name}'"#),
        );
    }
    fs::write(fixture.path().join("c.txt"), "c\n").unwrap();
    git_bytes(sandbox.path(), fixture.path(), &["add", "c.txt"]);
    let rig = Rig::open_in(sandbox, fixture.path()).await;

    assert_eq!(rig.write(commit("x")).await, done("Committed to main"));
    assert_eq!(rig.write(Change::Push).await, done("Pushed to origin/main"));

    let seen = |name: &str| fs::read_to_string(rig.sandbox.path().join(name)).unwrap();
    assert_eq!(seen("env-commit").split('|').next(), Some("0"));
    assert_eq!(seen("env-push"), "0|C");
}

// AC 18: an unfinished operation is named after a load.
// GIVEN S with MERGE_HEAD, CHERRY_PICK_HEAD, REVERT_HEAD, rebase-merge/ and rebase-apply/ one at a time
// WHEN it is loaded
// THEN `unfinished` is "merge", "cherry-pick", "revert", "rebase" and "rebase"
#[tokio::test]
async fn unfinished_operations_are_named() {
    let fixture = staging_repo();
    let rig = Rig::open(fixture.path()).await;
    let head = rig.git(&["rev-parse", "HEAD"]) + "\n";
    assert_eq!(rig.review().staging.unfinished, None);

    for (marker, name) in [
        ("MERGE_HEAD", "merge"),
        ("CHERRY_PICK_HEAD", "cherry-pick"),
        ("REVERT_HEAD", "revert"),
    ] {
        let path = rig.repo.join(".git").join(marker);
        fs::write(&path, &head).unwrap();
        assert_eq!(
            rig.reload().await.staging.unfinished,
            Some(name),
            "{marker}"
        );
        fs::remove_file(path).unwrap();
    }
    for marker in ["rebase-merge", "rebase-apply"] {
        let path = rig.repo.join(".git").join(marker);
        fs::create_dir(&path).unwrap();
        assert_eq!(
            rig.reload().await.staging.unfinished,
            Some("rebase"),
            "{marker}"
        );
        fs::remove_dir(path).unwrap();
    }
}

// AC 18: a merge begun since the load stops the commit.
// GIVEN S loaded, then MERGE_HEAD made outside
// WHEN Commit("x") is sent
// THEN it fails with "Finish the merge in a terminal first", and there is no commit
#[tokio::test]
async fn a_merge_begun_outside_refuses_the_commit() {
    let fixture = staging_repo();
    let rig = Rig::open(fixture.path()).await;
    let head = rig.git(&["rev-parse", "HEAD"]) + "\n";
    fs::write(rig.repo.join(".git/MERGE_HEAD"), head).unwrap();

    assert_eq!(
        rig.write(commit("x")).await,
        Answer::Failed("Finish the merge in a terminal first".into(), String::new())
    );

    assert_eq!(rig.commits("HEAD"), "1");
}

// AC 19: reading goes on while a commit runs, and leaving the review doesn't stop it.
// GIVEN S with a pre-commit that waits for a file
// WHEN Commit("x") is sent, then a branch review is opened
// THEN the branch loads while the work is Running
// AND once the file appears the commit exists
#[tokio::test]
async fn a_commit_runs_while_another_review_loads() {
    let fixture = staging_repo();
    let sandbox = sandbox();
    let go = sandbox.path().join("go");
    hook(
        fixture.path(),
        "pre-commit",
        &format!("{AWAIT}await '{}'", go.display()),
    );
    git_bytes(sandbox.path(), fixture.path(), &["branch", "side"]);
    let rig = Rig::open_in(sandbox, fixture.path()).await;
    let shown = rig.review();
    let branch = Target::Branch {
        base: "refs/heads/main".into(),
        head: "refs/heads/side".into(),
    };

    rig.core
        .send(UiMsg::Write(shown.review_id, shown.load_id, commit("x")));
    rig.core
        .send(UiMsg::OpenReview(shown.project_id, branch.clone()));

    let state = wait_for(&rig.core, |state| {
        review(state).is_some_and(|review| review.target == branch && review.load == Load::Ready)
    })
    .await;
    assert!(matches!(
        project(&state).unwrap().work,
        Work::Running { .. }
    ));
    fs::write(go, "").unwrap();
    let state = wait_for(&rig.core, |state| {
        !matches!(project(state).unwrap().work, Work::Running { .. })
    })
    .await;
    assert!(
        matches!(&project(&state).unwrap().work, Work::Done { text, .. } if &**text == "Committed to main")
    );
    assert_eq!(rig.commits("main"), "2");
}

fn commit_file(sandbox: &Path, repo: &Path, name: &str) {
    fs::write(repo.join(name), "more\n").unwrap();
    git_bytes(sandbox, repo, &["add", name]);
    git_bytes(sandbox, repo, &["commit", "-q", "-m", name]);
}

fn origin_rev(rig: &Rig, origin: &Path, rev: &str) -> String {
    let out = git_bytes(rig.sandbox.path(), origin, &["rev-parse", rev]);
    String::from_utf8_lossy(&out).trim_end().to_string()
}

// AC 20: a new branch is pushed to origin under its name and gets an upstream.
// GIVEN remote_pair() on a new branch topic2 with a commit
// WHEN Push is sent
// THEN origin has topic2 at it, branch.topic2.remote is "origin"
// AND the text is "Pushed to origin/topic2" and there is then nothing to push
#[tokio::test]
async fn push_of_a_new_branch_sets_the_upstream() {
    let (fixture, origin) = remote_pair();
    let sandbox = sandbox();
    git_bytes(
        sandbox.path(),
        fixture.path(),
        &["switch", "-q", "-c", "topic2"],
    );
    commit_file(sandbox.path(), fixture.path(), "c.txt");
    let rig = Rig::open_in(sandbox, fixture.path()).await;
    assert_eq!(
        rig.review().staging.push,
        Some(PushTo {
            remote: "origin".into(),
            upstream: None
        })
    );

    assert_eq!(
        rig.write(Change::Push).await,
        done("Pushed to origin/topic2")
    );

    assert_eq!(
        origin_rev(&rig, &origin, "topic2"),
        rig.git(&["rev-parse", "HEAD"])
    );
    assert_eq!(rig.git(&["config", "branch.topic2.remote"]), "origin");
    assert_eq!(rig.review().staging.push, None);
}

async fn push_of(repo: &Path, sandbox: TempDir) -> Option<PushTo> {
    let rig = Rig::open_in(sandbox, repo).await;
    rig.review().staging.push.clone()
}

// AC 20a: the only remote is taken, whatever its name.
// GIVEN S with the only remote `upstream`
// WHEN it is loaded
// THEN the remote to push to is "upstream"
#[tokio::test]
async fn the_only_remote_is_taken() {
    let fixture = staging_repo();
    let sandbox = sandbox();
    git_bytes(
        sandbox.path(),
        fixture.path(),
        &["remote", "add", "upstream", "../upstream.git"],
    );

    let push = push_of(fixture.path(), sandbox).await.unwrap();

    assert_eq!(&*push.remote, "upstream");
}

// AC 20a: between two remotes without `origin` rever doesn't pick.
// GIVEN S with the remotes `one` and `two`
// WHEN it is loaded
// THEN `push` is None
#[tokio::test]
async fn two_remotes_without_origin_are_not_pushable() {
    let fixture = staging_repo();
    let sandbox = sandbox();
    for name in ["one", "two"] {
        git_bytes(
            sandbox.path(),
            fixture.path(),
            &["remote", "add", name, "../nowhere.git"],
        );
    }

    assert_eq!(push_of(fixture.path(), sandbox).await, None);
}

// AC 21: with nothing new there is nothing to push.
// GIVEN remote_pair() with nothing new
// WHEN it is loaded
// THEN `push` is None
#[tokio::test]
async fn nothing_new_is_not_pushable() {
    let (fixture, _origin) = remote_pair();

    assert_eq!(push_of(fixture.path(), sandbox()).await, None);
}

// AC 21: without a remote there is nothing to push.
// GIVEN clean_repo(), which has no remote
// WHEN it is loaded
// THEN `push` is None
#[tokio::test]
async fn no_remote_is_not_pushable() {
    let fixture = clean_repo();

    assert_eq!(push_of(fixture.path(), sandbox()).await, None);
}

// AC 21: a configured remote that is only a path is never replaced by another one.
// GIVEN remote_pair() and a commit on pr whose branch.pr.remote is a path, with origin there too
// WHEN it is loaded
// THEN `push` is None
#[tokio::test]
async fn a_remote_that_is_a_path_is_not_pushable() {
    let (fixture, origin) = remote_pair();
    let sandbox = sandbox();
    let repo = fixture.path();
    git_bytes(sandbox.path(), repo, &["switch", "-q", "-c", "pr"]);
    git_bytes(
        sandbox.path(),
        repo,
        &["config", "branch.pr.remote", origin.to_str().unwrap()],
    );
    git_bytes(
        sandbox.path(),
        repo,
        &["config", "branch.pr.merge", "refs/heads/pr"],
    );
    commit_file(sandbox.path(), repo, "c.txt");

    assert_eq!(push_of(repo, sandbox).await, None);
}

// AC 21: remote.pushDefault is the configured remote.
// GIVEN remote_pair() with remote.pushDefault=mine, a second bare remote, and a commit
// WHEN it is loaded
// THEN the remote to push to is "mine"
#[tokio::test]
async fn push_default_picks_the_remote() {
    let (fixture, origin) = remote_pair();
    let sandbox = sandbox();
    let repo = fixture.path();
    let mine = origin.with_file_name("mine.git");
    let mine = mine.to_str().unwrap();
    git_bytes(sandbox.path(), repo, &["init", "-q", "--bare", mine]);
    git_bytes(sandbox.path(), repo, &["remote", "add", "mine", mine]);
    git_bytes(
        sandbox.path(),
        repo,
        &["config", "remote.pushDefault", "mine"],
    );
    commit_file(sandbox.path(), repo, "c.txt");

    let push = push_of(repo, sandbox).await.unwrap();

    assert_eq!(&*push.remote, "mine");
}

// AC 21: a branch that tracks a local branch pushes to origin.
// GIVEN remote_pair() on a branch that tracks the local main, with a commit
// WHEN it is loaded
// THEN the remote to push to is "origin"
#[tokio::test]
async fn a_local_upstream_pushes_to_origin() {
    let (fixture, _origin) = remote_pair();
    let sandbox = sandbox();
    git_bytes(
        sandbox.path(),
        fixture.path(),
        &["switch", "-q", "-c", "local", "--track", "main"],
    );
    commit_file(sandbox.path(), fixture.path(), "c.txt");

    let push = push_of(fixture.path(), sandbox).await.unwrap();

    assert_eq!(&*push.remote, "origin");
}

// AC 22: a branch is pushed to its own name, never to the upstream's.
// GIVEN remote_pair() on feature, created with upstream origin/main, and one commit
// WHEN Push is sent
// THEN origin's main is unchanged and feature exists there
// AND the upstream is still origin/main
#[tokio::test]
async fn push_never_goes_to_another_name() {
    let (fixture, origin) = remote_pair();
    let sandbox = sandbox();
    git_bytes(
        sandbox.path(),
        fixture.path(),
        &["switch", "-q", "-c", "feature", "--track", "origin/main"],
    );
    commit_file(sandbox.path(), fixture.path(), "c.txt");
    let rig = Rig::open_in(sandbox, fixture.path()).await;
    let main = origin_rev(&rig, &origin, "main");
    assert_eq!(
        rig.review().staging.push,
        Some(PushTo {
            remote: "origin".into(),
            upstream: Some("refs/remotes/origin/main".into())
        })
    );

    assert_eq!(
        rig.write(Change::Push).await,
        done("Pushed to origin/feature")
    );

    assert_eq!(origin_rev(&rig, &origin, "main"), main);
    assert_eq!(
        origin_rev(&rig, &origin, "feature"),
        rig.git(&["rev-parse", "HEAD"])
    );
    assert_eq!(
        rig.git(&["rev-parse", "--abbrev-ref", "feature@{upstream}"]),
        "origin/main"
    );
}

fn assert_never_forced(rig: &Rig) {
    let log = fs::read_to_string(rig.sandbox.path().join("bin/log")).unwrap();
    assert!(log.lines().any(|line| line.split(' ').any(|a| a == "push")));
    for arg in log.split_whitespace() {
        assert!(
            !arg.starts_with("--force") && !arg.starts_with('+'),
            "{arg}"
        );
    }
}

// AC 23: a push that would lose commits says what to do, and nothing is forced.
// GIVEN remote_pair() where another clone pushed to main first, and a commit here
// WHEN Push is sent
// THEN it fails with the text about commits yours doesn't have, and origin is unchanged
// AND no argument rever gave git is --force or starts with +
#[tokio::test]
async fn push_behind_another_clone_is_refused() {
    let (fixture, origin) = remote_pair();
    let sandbox = sandbox();
    let other = sandbox.path().join("other");
    git_bytes(
        sandbox.path(),
        sandbox.path(),
        &[
            "clone",
            "-q",
            origin.to_str().unwrap(),
            other.to_str().unwrap(),
        ],
    );
    git_bytes(sandbox.path(), &other, &["config", "user.name", "Other"]);
    git_bytes(
        sandbox.path(),
        &other,
        &["config", "user.email", "other@example.com"],
    );
    commit_file(sandbox.path(), &other, "theirs.txt");
    git_bytes(sandbox.path(), &other, &["push", "-q", "origin", "main"]);
    commit_file(sandbox.path(), fixture.path(), "c.txt");
    let rig = Rig::open_in(sandbox, fixture.path()).await;
    let main = origin_rev(&rig, &origin, "main");

    let answer = rig.write(Change::Push).await;

    let Answer::Failed(text, _) = answer else {
        panic!("{answer:?}");
    };
    assert_eq!(text, refused_push());
    assert_eq!(origin_rev(&rig, &origin, "main"), main);
    assert_never_forced(&rig);
}

// AC 23: a rewritten commit is not forced over the pushed one.
// GIVEN remote_pair() with main pushed, then `commit --amend` outside and a reload
// WHEN Push is sent
// THEN it fails with the same text, and origin is unchanged
// AND no argument rever gave git is --force or starts with +
#[tokio::test]
async fn push_after_an_amend_is_refused() {
    let (fixture, origin) = remote_pair();
    let rig = Rig::open(fixture.path()).await;
    let main = origin_rev(&rig, &origin, "main");
    rig.git(&["commit", "-q", "--amend", "-m", "Rewritten"]);
    rig.reload().await;

    let answer = rig.write(Change::Push).await;

    let Answer::Failed(text, _) = answer else {
        panic!("{answer:?}");
    };
    assert_eq!(text, refused_push());
    assert_eq!(origin_rev(&rig, &origin, "main"), main);
    assert_never_forced(&rig);
}

async fn pushable_pair() -> (rever_testkit::FixtureRepo, PathBuf, Rig) {
    let (fixture, origin) = remote_pair();
    let sandbox = sandbox();
    commit_file(sandbox.path(), fixture.path(), "c.txt");
    let rig = Rig::open_in(sandbox, fixture.path()).await;
    (fixture, origin, rig)
}

// AC 24: a commit nobody saw is not pushed.
// GIVEN remote_pair() with a commit, loaded, then one more commit made outside
// WHEN Push is sent
// THEN it fails because the branch moved on, and origin is unchanged
#[tokio::test]
async fn an_unseen_commit_is_not_pushed() {
    let (_fixture, origin, rig) = pushable_pair().await;
    let main = origin_rev(&rig, &origin, "main");
    commit_file(rig.sandbox.path(), &rig.repo, "unseen.txt");

    assert_eq!(
        rig.write(Change::Push).await,
        Answer::Failed(moved_on().into(), String::new())
    );

    assert_eq!(origin_rev(&rig, &origin, "main"), main);
}

// AC 24: a server's refusal is named with its reason.
// GIVEN a pre-receive on origin that prints "closed" and exits 1
// WHEN Push is sent
// THEN it fails with "origin refused main: pre-receive hook declined" and the output holds "closed"
#[tokio::test]
async fn a_server_hook_refusal_is_named() {
    let (_fixture, origin, rig) = pushable_pair().await;
    script(&origin.join("hooks/pre-receive"), "echo closed\nexit 1");

    let answer = rig.write(Change::Push).await;

    let Answer::Failed(text, output) = answer else {
        panic!("{answer:?}");
    };
    assert_eq!(text, "origin refused main: pre-receive hook declined");
    assert!(output.contains("closed"), "{output}");
}

// AC 24: a pre-push hook's words on stdout are shown.
// GIVEN a pre-push that prints "tests failed" on stdout and exits 1
// WHEN Push is sent
// THEN it is "Push failed" and the output holds "tests failed"
#[tokio::test]
async fn a_pre_push_failure_shows_its_output() {
    let (_fixture, origin, rig) = pushable_pair().await;
    let main = origin_rev(&rig, &origin, "main");
    hook(&rig.repo, "pre-push", "echo tests failed\nexit 1");

    let answer = rig.write(Change::Push).await;

    let Answer::Failed(text, output) = answer else {
        panic!("{answer:?}");
    };
    assert_eq!(text, "Push failed");
    assert!(output.contains("tests failed"), "{output}");
    assert_eq!(origin_rev(&rig, &origin, "main"), main);
}

async fn push_text(rig: &Rig) -> String {
    let answer = rig.write(Change::Push).await;
    let Answer::Failed(text, _) = answer else {
        panic!("{answer:?}");
    };
    text
}

// AC 25: ssh is run so that it can't ask, and its two refusals are explained.
// GIVEN core.sshCommand is a script named ssh that logs its arguments and exits 255
// WHEN Push is sent with "Permission denied (publickey)." and with "Host key verification failed."
// THEN the texts are the ones for a password and for an untrusted key
// AND the script was given `-o BatchMode=yes`
// Added 2026-12-24 (E14): when ssh warns that the host's key has changed, the text says that instead
#[tokio::test]
async fn ssh_refusals_are_explained() {
    assert!(
        env::var_os("GIT_SSH_COMMAND").is_none() && env::var_os("GIT_SSH").is_none(),
        "run the tests through just"
    );
    let (_fixture, _origin, rig) = pushable_pair().await;
    let message = rig.sandbox.path().join("message");
    let log = rig.sandbox.path().join("ssh.log");
    let ssh = rig.sandbox.path().join("fake/ssh");
    script(
        &ssh,
        &format!(
            "echo \"$@\" >> '{}'\ncat '{}' >&2\nexit 255",
            log.display(),
            message.display()
        ),
    );
    rig.git(&["config", "core.sshCommand", ssh.to_str().unwrap()]);
    rig.git(&["remote", "set-url", "origin", "ssh://h.invalid/r"]);

    fs::write(&message, "Permission denied (publickey).\n").unwrap();
    assert_eq!(
        push_text(&rig).await,
        "rever can't ask for a password. Push once from a terminal, or set up ssh-agent or a credential helper"
    );
    fs::write(&message, "Host key verification failed.\n").unwrap();
    assert_eq!(
        push_text(&rig).await,
        "This server's ssh key isn't trusted yet. Connect once with ssh in a terminal, then push"
    );
    fs::write(
        &message,
        "@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @\nHost key verification failed.\n",
    )
    .unwrap();
    assert_eq!(
        push_text(&rig).await,
        "This server's ssh key has changed. Find out why before you connect again"
    );

    assert!(
        fs::read_to_string(log)
            .unwrap()
            .contains("-o BatchMode=yes")
    );
}

// AC 25: git's own refusals to ask for a password read the same.
// GIVEN a git that prints, instead of a push, that it could not read a username or password
// WHEN Push is sent for each, and for "Authentication failed"
// THEN each time the text says rever can't ask for a password
#[tokio::test]
async fn https_refusals_are_explained() {
    let (_fixture, _origin, rig) = pushable_pair().await;
    let message = rig.sandbox.path().join("message");
    script(
        &rig.sandbox.path().join("bin/before-push"),
        &format!("cat '{}' >&2\nexit 128", message.display()),
    );

    for line in [
        "fatal: could not read Username for 'https://h.invalid': terminal prompts disabled",
        "fatal: could not read Password for 'https://h.invalid': terminal prompts disabled",
        "fatal: Authentication failed for 'https://h.invalid/r'",
    ] {
        fs::write(&message, format!("{line}\n")).unwrap();
        assert_eq!(
            push_text(&rig).await,
            "rever can't ask for a password. Push once from a terminal, or set up ssh-agent or a credential helper",
            "{line}"
        );
    }
}

async fn quit_during_hook(hook_end: &str) -> (rever_testkit::FixtureRepo, Rig) {
    let fixture = staging_repo();
    let sandbox = sandbox();
    let root = sandbox.path().display().to_string();
    hook(
        fixture.path(),
        "pre-commit",
        &format!(
            "set -e\n{AWAIT}echo first\ntouch '{root}/started'\nawait '{root}/go'\necho second\ntouch '{root}/ended'\n{hook_end}"
        ),
    );
    let rig = Rig::open_in(sandbox, fixture.path()).await;
    let shown = rig.review();

    rig.core
        .send(UiMsg::Write(shown.review_id, shown.load_id, commit("x")));
    until(|| rig.sandbox.path().join("started").exists()).await;
    let quit = Instant::now();
    rig.core.shutdown();
    assert!(quit.elapsed() < SHUTDOWN_LIMIT);

    fs::write(rig.sandbox.path().join("go"), "").unwrap();
    (fixture, rig)
}

// AC 26: quitting doesn't stop a commit, and its message is not offered again.
// GIVEN a pre-commit with `set -e` that prints, waits for a file and prints again
// WHEN Commit("x") is sent, the core shuts down, and then the file appears
// THEN shutdown returns within 5 s, the commit exists and no index.lock stays
// AND a new core on the same folders has the message ""
#[tokio::test]
async fn a_commit_outlives_rever() {
    let (_fixture, mut rig) = quit_during_hook("").await;
    let lock = rig.repo.join(".git/index.lock");

    until(|| rig.commits("HEAD") == "2" && !lock.exists()).await;
    assert_eq!(rig.git(&["log", "-1", "--format=%s"]), "x");
    assert_eq!(rig.saved_message()["text"], "x");

    rig.restart().await;
    assert_eq!(&*rig.review().message.text, "");
    rig.core.shutdown();
    assert_eq!(rig.saved_message()["text"], "");
}

// AC 26: a commit that failed after rever quit keeps its message.
// GIVEN the same hook, failing at the end
// WHEN Commit("x") is sent, the core shuts down, and then the file appears
// THEN there is no commit, and a new core on the same folders has the message "x"
#[tokio::test]
async fn a_failed_commit_outlives_rever_with_its_message() {
    let (_fixture, mut rig) = quit_during_hook("exit 1").await;
    let lock = rig.repo.join(".git/index.lock");
    let ended = rig.sandbox.path().join("ended");

    until(|| ended.exists() && !lock.exists()).await;
    assert_eq!(rig.commits("HEAD"), "1");

    rig.restart().await;
    assert_eq!(&*rig.review().message.text, "x");
}

// AC 26: quitting before git commit has started still commits.
// GIVEN a git that is 1 s slow in write-tree
// WHEN Commit("x") is sent and the core shuts down at once
// THEN shutdown returns within 5 s and the commit exists
#[tokio::test]
async fn a_quit_before_the_start_still_commits() {
    let fixture = staging_repo();
    let rig = Rig::open(fixture.path()).await;
    script(&rig.sandbox.path().join("bin/before-write-tree"), "sleep 1");
    let shown = rig.review();

    rig.core
        .send(UiMsg::Write(shown.review_id, shown.load_id, commit("x")));
    let quit = Instant::now();
    rig.core.shutdown();
    assert!(quit.elapsed() < SHUTDOWN_LIMIT);

    let lock = rig.repo.join(".git/index.lock");
    until(|| rig.commits("HEAD") == "2" && !lock.exists()).await;
    assert_eq!(rig.git(&["log", "-1", "--format=%s"]), "x");
}

// AC 27: a message that can't be saved says so and is kept.
// GIVEN `reviews` in the state directory is a plain file
// WHEN SetMessage("x") is sent
// THEN a notice starts "Couldn't save the commit message: " and the text is still in state
#[tokio::test]
async fn a_message_that_cannot_be_saved_is_kept() {
    let fixture = staging_repo();
    let sandbox = sandbox();
    fs::create_dir(sandbox.path().join("state")).unwrap();
    fs::write(sandbox.path().join("state/reviews"), "").unwrap();
    let rig = Rig::open_in(sandbox, fixture.path()).await;

    rig.core
        .send(UiMsg::SetMessage(rig.review().review_id, "x".into()));

    let state = wait_for(&rig.core, |state| {
        state
            .notices
            .iter()
            .any(|n| n.text.starts_with("Couldn't save the commit message: "))
    })
    .await;
    assert_eq!(&*review(&state).unwrap().message.text, "x");
}

// AC 28: the Staged view loads no untracked file and ignores their limit.
// GIVEN S loaded, then 501 untracked files made outside
// WHEN ShowPart(Staged) is sent
// THEN the review is Ready with the 5 staged files
#[tokio::test]
async fn the_staged_view_ignores_untracked_files() {
    let fixture = staging_repo();
    let rig = Rig::open(fixture.path()).await;
    for i in 0..UNTRACKED_OVER_LIMIT {
        fs::write(fixture.path().join(format!("u{i:03}.txt")), "u\n").unwrap();
    }

    let review = rig.show(Part::Staged).await;

    assert_eq!(review.load, Load::Ready);
    assert_eq!(
        files(&review),
        [
            ("back.txt", FileStatus::Modified),
            ("both.txt", FileStatus::Modified),
            ("g.txt", FileStatus::Modified),
            ("name.txt", FileStatus::Renamed),
            ("new.txt", FileStatus::Added),
        ]
    );
}

// AC 28a: with conflicts every view is the full one.
// GIVEN S in the Staged view, then a merge outside that leaves a conflict
// WHEN the review reloads
// THEN `part` is All and the files are those a fresh load of All gives
// Added 2026-12-30 (E19): AND the Explorer lists the conflicted file once
#[tokio::test]
async fn a_conflict_shows_the_full_view() {
    let fixture = staging_repo();
    let rig = Rig::open(fixture.path()).await;
    rig.show(Part::Staged).await;
    rig.git(&["commit", "-q", "-a", "-m", "Mine"]);
    rig.git(&["switch", "-q", "-c", "side", "HEAD~1"]);
    fs::write(rig.repo.join("f.txt"), "theirs\n").unwrap();
    rig.git(&["commit", "-q", "-a", "-m", "Theirs"]);
    rig.git(&["switch", "-q", "main"]);
    let merge = Command::new(rig.sandbox.path().join("tools/git"))
        .current_dir(&rig.repo)
        .args(["merge", "-q", "side"])
        .output()
        .unwrap();
    assert_eq!(merge.status.code(), Some(1));

    let review_id = rig.review().review_id;
    rig.core.send(UiMsg::ExpandFile(review_id, "f.txt".into()));
    let state = wait_for(&rig.core, |state| {
        review(state).is_some_and(|review| !review.expanded.is_empty() && settled(review))
    })
    .await;
    let shown = Arc::clone(review(&state).unwrap());

    assert_eq!(shown.review_id, review_id);
    assert_eq!(shown.part, Part::All);
    let full = rig.reload().await;
    assert!(files(&full).contains(&("note1.txt", FileStatus::Added)));
    assert_eq!(shown.files, full.files);

    rig.core.send(UiMsg::ListFiles(full.review_id));
    let state = wait_for(&rig.core, |state| {
        review(state).is_some_and(|review| matches!(review.listing, Listing::Ready(_)))
    })
    .await;
    let Listing::Ready(paths) = &review(&state).unwrap().listing else {
        unreachable!()
    };
    assert_eq!(paths.iter().filter(|path| &***path == "f.txt").count(), 1);
}

// AC 28b: a rename stays a rename when the user's status shows none.
// GIVEN S with status.renames=false
// WHEN it is loaded
// THEN name.txt is staged as Renamed from old.txt
#[tokio::test]
async fn a_rename_is_found_whatever_status_renames_says() {
    let fixture = staging_repo();
    let sandbox = sandbox();
    git_bytes(
        sandbox.path(),
        fixture.path(),
        &["config", "status.renames", "false"],
    );
    let rig = Rig::open_in(sandbox, fixture.path()).await;

    let review = rig.review();
    let entry = review
        .staging
        .staged
        .iter()
        .find(|entry| &*entry.path == "name.txt")
        .unwrap();
    assert_eq!(entry.status, FileStatus::Renamed);
    assert_eq!(entry.old_path.as_deref(), Some("old.txt"));
}

// The child of the next test: it does nothing when nobody names a repository.
#[tokio::test]
#[ignore = "run by a_write_ignores_the_git_variables_of_its_parent"]
async fn stage_and_commit_in_the_named_repository() {
    let Some(repo) = env::var_os(CHILD_REPO) else {
        return;
    };
    let rig = Rig::open(Path::new(&repo)).await;

    assert_eq!(rig.write(stage("f.txt")).await, done("Staged f.txt"));
    assert_eq!(rig.write(commit("x")).await, done("Committed to main"));
}

// AC 25a: variables that point git at another repository don't move a write there.
// GIVEN a process whose GIT_INDEX_FILE and GIT_DIR are those of another repository with a staged file
// WHEN it sends Stage(f.txt) and Commit("x") for S
// THEN the commit lands in S with S's staged files
// AND the other repository has the same HEAD and index
#[test]
fn a_write_ignores_the_git_variables_of_its_parent() {
    let fixture = staging_repo();
    let other = staging_repo();
    let sandbox = sandbox();
    let git = |repo: &Path, args: &[&str]| {
        String::from_utf8(git_bytes(sandbox.path(), repo, args)).unwrap()
    };
    let now =
        || git(other.path(), &["rev-parse", "HEAD"]) + &git(other.path(), &["ls-files", "-s"]);
    let before = now();

    let status = Command::new(env::current_exe().unwrap())
        .args([
            "--exact",
            "stage_and_commit_in_the_named_repository",
            "--ignored",
        ])
        .env(CHILD_REPO, fixture.path())
        .env("GIT_DIR", other.path().join(".git"))
        .env("GIT_INDEX_FILE", other.path().join(".git/index"))
        .env_remove("GIT_CONFIG_GLOBAL")
        .status()
        .unwrap();

    assert!(status.success());
    assert_eq!(git(fixture.path(), &["log", "-1", "--format=%s"]), "x\n");
    assert_eq!(
        git(
            fixture.path(),
            &["show", "--no-renames", "--name-only", "--format=", "HEAD"]
        ),
        "back.txt\nboth.txt\nf.txt\ng.txt\nname.txt\nnew.txt\nold.txt\n"
    );
    assert_eq!(now(), before);
}
