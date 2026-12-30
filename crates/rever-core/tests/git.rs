use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

#[cfg(unix)]
use std::os::unix::fs::{PermissionsExt, symlink};

use rever_core::{
    Core, CoreConfig, FileDiff, FileKind, FileStatus, GitCheck, Load, Project, ProjectId,
    ProjectLoad, Repo, Review, Source, State, Target, UiMsg,
};
#[cfg(unix)]
use rever_testkit::fake_git;
#[cfg(target_os = "linux")]
use rever_testkit::slow_git;
use rever_testkit::{empty_repo, repo_with_changes};
use tempfile::TempDir;
use tokio::time::{sleep, timeout};

const WAIT_SECS: u64 = 10;
const PID_WAIT_SECS: u64 = 5;
const POLL_MS: u64 = 10;

fn real_path() -> Option<OsString> {
    std::env::var_os("PATH")
}

fn start_in(root: &Path, search_path: Option<OsString>, home_dir: Option<PathBuf>) -> Core {
    Core::start(CoreConfig {
        config_dir: root.join("config"),
        state_dir: root.join("state"),
        search_path,
        home_dir,
        visual: None,
        editor: None,
        keyring: None,
        ssh: rever_core::SshConfig::default(),
    })
    .unwrap()
}

fn start(search_path: Option<OsString>, home_dir: Option<PathBuf>) -> (TempDir, Core) {
    let root = TempDir::new().unwrap();
    let core = start_in(root.path(), search_path, home_dir);
    (root, core)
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

async fn until(secs: u64, condition: impl Fn() -> bool) {
    timeout(Duration::from_secs(secs), async {
        while !condition() {
            sleep(Duration::from_millis(POLL_MS)).await;
        }
    })
    .await
    .unwrap();
}

fn active_project(state: &State) -> Option<&Project> {
    state
        .projects
        .iter()
        .find(|project| Some(project.project_id) == state.active_project_id)
}

fn active_review(state: &State) -> Option<&Arc<Review>> {
    state
        .reviews
        .values()
        .find(|review| Some(review.project_id) == state.active_project_id)
}

async fn loaded_project(core: &Core) -> Project {
    let state = wait_for(core, |state| {
        active_project(state)
            .is_some_and(|project| !matches!(project.load, ProjectLoad::Loading { .. }))
    })
    .await;
    active_project(&state).unwrap().clone()
}

async fn loaded_review(core: &Core, target: &Target) -> Arc<Review> {
    let state = wait_for(core, |state| {
        active_review(state).is_some_and(|review| {
            review.target == *target && !matches!(review.load, Load::Loading { .. })
        })
    })
    .await;
    Arc::clone(active_review(&state).unwrap())
}

fn ready(project: &Project) -> Arc<Repo> {
    match &project.load {
        ProjectLoad::Ready(repo) => Arc::clone(repo),
        other => panic!("project is not ready: {other:?}"),
    }
}

fn open(core: &Core, path: &Path) {
    core.send(UiMsg::OpenProject(Source::Local {
        path: path.to_path_buf(),
    }));
}

fn new_paths(review: &Review) -> Vec<&str> {
    review.files.iter().map(|file| &*file.new_path).collect()
}

fn subjects(review: &Review) -> Vec<&str> {
    review
        .commits
        .iter()
        .map(|commit| &*commit.subject)
        .collect()
}

fn file<'a>(review: &'a Review, path: &str) -> &'a FileDiff {
    review
        .files
        .iter()
        .find(|file| &*file.new_path == path)
        .map(|file| &**file)
        .unwrap()
}

fn feature_branch() -> Target {
    Target::Branch {
        base: "refs/remotes/origin/main".into(),
        head: "refs/heads/feature".into(),
    }
}

fn feature_files() -> [&'static str; 11] {
    [
        "b.bin",
        "big.psd",
        "crlf.txt",
        "gone.txt",
        "kind.txt",
        "link",
        "mode.sh",
        "new.txt",
        "renamed.txt",
        "sm",
        "with space.txt",
    ]
}

async fn open_changes() -> (TempDir, rever_testkit::FixtureRepo, Core, ProjectId) {
    let fixture = repo_with_changes();
    let (root, core) = start(real_path(), None);
    open(&core, fixture.path());
    let project = loaded_project(&core).await;
    loaded_review(&core, &Target::WorkingTree).await;
    (root, fixture, core, project.project_id)
}

// GIVEN the real PATH
// WHEN the core starts
// THEN state.git is Ready
#[test]
fn real_git_is_ready() {
    let (_root, core) = start(real_path(), None);

    assert_eq!(core.state().borrow().git, GitCheck::Ready);
    core.shutdown();
}

// GIVEN a search path of one empty temp dir
// WHEN the core starts
// THEN state.git is Missing
#[test]
fn no_git_on_path_is_missing() {
    let bin = TempDir::new().unwrap();

    let (_root, core) = start(Some(bin.path().into()), None);

    assert_eq!(core.state().borrow().git, GitCheck::Missing);
    core.shutdown();
}

// GIVEN a fake git 2.34.1 in a temp dir that is the search path
// WHEN the core starts
// THEN state.git is TooOld with version "2.34.1" and the path of that git
#[cfg(unix)]
#[test]
fn old_git_is_too_old() {
    let bin = TempDir::new().unwrap();
    fake_git(bin.path(), "2.34.1");

    let (_root, core) = start(Some(bin.path().into()), None);

    assert_eq!(
        core.state().borrow().git,
        GitCheck::TooOld {
            version: "2.34.1".into(),
            path: bin.path().join("git").into(),
        }
    );
    core.shutdown();
}

// GIVEN a core started on an empty search path dir, so git is Missing
// WHEN a fake git 2.45.0 is written there
// AND UiMsg::CheckGit is sent
// THEN state.git becomes Ready
#[cfg(unix)]
#[tokio::test]
async fn retry_finds_new_git() {
    let bin = TempDir::new().unwrap();
    let (_root, core) = start(Some(bin.path().into()), None);
    assert_eq!(core.state().borrow().git, GitCheck::Missing);

    fake_git(bin.path(), "2.45.0");
    core.send(UiMsg::CheckGit);

    wait_for(&core, |state| state.git == GitCheck::Ready).await;
    core.shutdown();
}

// GIVEN the fixture repository with changes
// WHEN OpenProject is sent for it
// THEN the project becomes Ready with head refs/heads/feature, dirty, base refs/remotes/origin/main
// AND the branch names are main, feature, origin/only-remote with their refnames
// AND the repo path has the fixture's directory name and the name is the path
// AND the review targets WorkingTree and becomes Ready
// AND its new_paths are fresh.txt, notes/todo.txt, renamed.txt, with statuses Renamed, Added, Modified
// AND fresh.txt has old_path new.txt
// AND no path starts with nested
// AND the commit subjects are "Change every kind", "Rename and chmod", "Base"
// Superseded 2026-12-23 (E26, Changed): the new_paths are notes/todo.txt, fresh.txt, renamed.txt, with statuses Added, Renamed, Modified
#[tokio::test]
async fn opens_fixture_with_uncommitted_changes() {
    let fixture = repo_with_changes();
    let (_root, core) = start(real_path(), None);

    open(&core, fixture.path());

    let repo = ready(&loaded_project(&core).await);
    assert_eq!(repo.head.as_deref(), Some("refs/heads/feature"));
    assert!(repo.dirty);
    assert_eq!(repo.base.as_deref(), Some("refs/remotes/origin/main"));
    assert_eq!(
        repo.branches
            .iter()
            .map(|branch| &*branch.name)
            .collect::<Vec<_>>(),
        ["main", "feature", "origin/only-remote"]
    );
    assert_eq!(
        repo.branches
            .iter()
            .map(|branch| &*branch.refname)
            .collect::<Vec<_>>(),
        [
            "refs/heads/main",
            "refs/heads/feature",
            "refs/remotes/origin/only-remote"
        ]
    );
    assert_eq!(repo.path.file_name(), fixture.path().file_name());
    assert_eq!(&*repo.name, repo.path.display().to_string());

    let review = loaded_review(&core, &Target::WorkingTree).await;
    assert_eq!(review.load, Load::Ready);
    assert_eq!(
        new_paths(&review),
        ["notes/todo.txt", "fresh.txt", "renamed.txt"]
    );
    assert_eq!(
        review
            .files
            .iter()
            .map(|file| file.status)
            .collect::<Vec<_>>(),
        [FileStatus::Added, FileStatus::Renamed, FileStatus::Modified]
    );
    assert_eq!(&*file(&review, "fresh.txt").old_path, "new.txt");
    assert!(
        review
            .files
            .iter()
            .all(|file| !file.new_path.starts_with("nested"))
    );
    assert_eq!(
        subjects(&review),
        ["Change every kind", "Rename and chmod", "Base"]
    );
    core.shutdown();
}

// GIVEN the fixture opened on its WorkingTree review
// WHEN OpenReview is sent with Branch { base: refs/remotes/origin/main, head: refs/heads/feature }
// THEN the new_paths are the 11 branch files
// AND b.bin is Modified and Binary with "Binary files a/b.bin and b/b.bin differ" in its patch
// AND big.psd is Modified and Lfs
// AND crlf.txt is Modified, Text, added 1, removed 1, with "+two changed\r\n" in its patch
// AND gone.txt is Deleted, old_mode 0o100644, new_mode 0
// AND kind.txt is TypeChanged, Symlink, 0o100644 to 0o120000, with 2 "diff --git " segments
// AND link is Modified and Symlink with new_mode 0o120000
// AND mode.sh is Modified, Text, 0o100644 to 0o100755, added 0, removed 0
// AND new.txt is Added with new_mode 0o100644
// AND renamed.txt is Renamed from moved.txt, added 1, removed 0
// AND sm is Modified and Submodule
// AND with space.txt is Added
// AND every patch starts with "diff --git "
// AND the commit subjects are "Change every kind", "Rename and chmod"
// AND the shas are f02df8afc71b4dd4e9fad676cb0f75abf11ee7b7 and 22bd04fe6376001700c65dd5756d9df8bc2f8e6e
#[tokio::test]
async fn branch_target_has_every_kind() {
    let (_root, _fixture, core, project_id) = open_changes().await;

    core.send(UiMsg::OpenReview(project_id, feature_branch()));

    let review = loaded_review(&core, &feature_branch()).await;
    assert_eq!(review.load, Load::Ready);
    assert_eq!(new_paths(&review), feature_files());

    let bin = file(&review, "b.bin");
    assert_eq!(bin.status, FileStatus::Modified);
    assert_eq!(bin.kind, FileKind::Binary);
    assert!(
        bin.patch
            .contains("Binary files a/b.bin and b/b.bin differ")
    );

    let psd = file(&review, "big.psd");
    assert_eq!(psd.status, FileStatus::Modified);
    assert_eq!(psd.kind, FileKind::Lfs);

    let crlf = file(&review, "crlf.txt");
    assert_eq!(crlf.status, FileStatus::Modified);
    assert_eq!(crlf.kind, FileKind::Text);
    assert_eq!((crlf.added, crlf.removed), (1, 1));
    assert!(crlf.patch.contains("+two changed\r\n"));

    let gone = file(&review, "gone.txt");
    assert_eq!(gone.status, FileStatus::Deleted);
    assert_eq!(gone.old_mode, 0o100644);
    assert_eq!(gone.new_mode, 0);

    let kind = file(&review, "kind.txt");
    assert_eq!(kind.status, FileStatus::TypeChanged);
    assert_eq!(kind.kind, FileKind::Symlink);
    assert_eq!(kind.old_mode, 0o100644);
    assert_eq!(kind.new_mode, 0o120000);
    assert_eq!(kind.patch.matches("diff --git ").count(), 2);

    let link = file(&review, "link");
    assert_eq!(link.status, FileStatus::Modified);
    assert_eq!(link.kind, FileKind::Symlink);
    assert_eq!(link.new_mode, 0o120000);

    let mode = file(&review, "mode.sh");
    assert_eq!(mode.status, FileStatus::Modified);
    assert_eq!(mode.kind, FileKind::Text);
    assert_eq!(mode.old_mode, 0o100644);
    assert_eq!(mode.new_mode, 0o100755);
    assert_eq!((mode.added, mode.removed), (0, 0));

    let new = file(&review, "new.txt");
    assert_eq!(new.status, FileStatus::Added);
    assert_eq!(new.new_mode, 0o100644);

    let renamed = file(&review, "renamed.txt");
    assert_eq!(renamed.status, FileStatus::Renamed);
    assert_eq!(&*renamed.old_path, "moved.txt");
    assert_eq!((renamed.added, renamed.removed), (1, 0));

    let sm = file(&review, "sm");
    assert_eq!(sm.status, FileStatus::Modified);
    assert_eq!(sm.kind, FileKind::Submodule);

    assert_eq!(file(&review, "with space.txt").status, FileStatus::Added);

    assert!(
        review
            .files
            .iter()
            .all(|file| file.patch.starts_with("diff --git "))
    );
    assert_eq!(subjects(&review), ["Change every kind", "Rename and chmod"]);
    assert_eq!(
        review
            .commits
            .iter()
            .map(|commit| &*commit.sha)
            .collect::<Vec<_>>(),
        [
            "f02df8afc71b4dd4e9fad676cb0f75abf11ee7b7",
            "22bd04fe6376001700c65dd5756d9df8bc2f8e6e"
        ]
    );
    core.shutdown();
}

// GIVEN the fixture with the feature branch review loaded
// WHEN OpenReview is sent with Commit { sha: 22bd04fe6376001700c65dd5756d9df8bc2f8e6e }
// THEN the new_paths are mode.sh, renamed.txt
// AND the commits are unchanged: 2 subjects
#[tokio::test]
async fn commit_target_diffs_one_commit() {
    let (_root, _fixture, core, project_id) = open_changes().await;
    core.send(UiMsg::OpenReview(project_id, feature_branch()));
    loaded_review(&core, &feature_branch()).await;
    let target = Target::Commit {
        sha: "22bd04fe6376001700c65dd5756d9df8bc2f8e6e".into(),
    };

    core.send(UiMsg::OpenReview(project_id, target.clone()));

    let review = loaded_review(&core, &target).await;
    assert_eq!(review.load, Load::Ready);
    assert_eq!(new_paths(&review), ["mode.sh", "renamed.txt"]);
    assert_eq!(subjects(&review), ["Change every kind", "Rename and chmod"]);
    core.shutdown();
}

// GIVEN the fixture with the feature branch review loaded
// WHEN OpenReview is sent with Range from 22bd04fe6376001700c65dd5756d9df8bc2f8e6e to f02df8afc71b4dd4e9fad676cb0f75abf11ee7b7
// THEN the new_paths are the 11 branch files
#[tokio::test]
async fn range_target_diffs_from_parent() {
    let (_root, _fixture, core, project_id) = open_changes().await;
    core.send(UiMsg::OpenReview(project_id, feature_branch()));
    loaded_review(&core, &feature_branch()).await;
    let target = Target::Range {
        from: "22bd04fe6376001700c65dd5756d9df8bc2f8e6e".into(),
        to: "f02df8afc71b4dd4e9fad676cb0f75abf11ee7b7".into(),
    };

    core.send(UiMsg::OpenReview(project_id, target.clone()));

    let review = loaded_review(&core, &target).await;
    assert_eq!(review.load, Load::Ready);
    assert_eq!(new_paths(&review), feature_files());
    core.shutdown();
}

// GIVEN the fixture opened on its WorkingTree review
// WHEN OpenReview is sent with Commit { sha: 8fa8e19b2a97c5229b08fd8d0ab2bf892c0f345b }, the root commit "Base"
// THEN the new_paths are b.bin, big.psd, crlf.txt, gone.txt, kind.txt, link, mode.sh, moved.txt, sm
// AND every file is Added
#[tokio::test]
async fn root_commit_diffs_against_empty_tree() {
    let (_root, _fixture, core, project_id) = open_changes().await;
    let target = Target::Commit {
        sha: "8fa8e19b2a97c5229b08fd8d0ab2bf892c0f345b".into(),
    };

    core.send(UiMsg::OpenReview(project_id, target.clone()));

    let review = loaded_review(&core, &target).await;
    assert_eq!(review.load, Load::Ready);
    assert_eq!(
        new_paths(&review),
        [
            "b.bin",
            "big.psd",
            "crlf.txt",
            "gone.txt",
            "kind.txt",
            "link",
            "mode.sh",
            "moved.txt",
            "sm"
        ]
    );
    assert!(
        review
            .files
            .iter()
            .all(|file| file.status == FileStatus::Added)
    );
    core.shutdown();
}

// GIVEN a repository with no commits, a staged file and an untracked file
// WHEN OpenProject is sent for it
// THEN the repo head is refs/heads/main, dirty, with base None and no branches
// AND the WorkingTree review is Ready with new_paths staged.txt, untracked.txt, both Added
// AND there are no commits
#[tokio::test]
async fn repo_without_commits() {
    let fixture = empty_repo();
    let (_root, core) = start(real_path(), None);

    open(&core, fixture.path());

    let repo = ready(&loaded_project(&core).await);
    assert_eq!(repo.head.as_deref(), Some("refs/heads/main"));
    assert!(repo.dirty);
    assert_eq!(repo.base, None);
    assert!(repo.branches.is_empty());

    let review = loaded_review(&core, &Target::WorkingTree).await;
    assert_eq!(review.load, Load::Ready);
    assert_eq!(new_paths(&review), ["staged.txt", "untracked.txt"]);
    assert!(
        review
            .files
            .iter()
            .all(|file| file.status == FileStatus::Added)
    );
    assert!(review.commits.is_empty());
    core.shutdown();
}

// GIVEN an empty repository with 499 more untracked files, 500 untracked in all
// WHEN OpenProject is sent for it
// THEN the review is Ready with 501 new_paths
// AND after u499.txt is written and OpenReview(WorkingTree) is sent
// THEN the review load is Failed("More than 500 untracked files. Add them to .gitignore or stage them, then retry.")
#[tokio::test]
async fn untracked_cap() {
    let fixture = empty_repo();
    for i in 0..499 {
        fs::write(fixture.path().join(format!("u{i:03}.txt")), "u\n").unwrap();
    }
    let (_root, core) = start(real_path(), None);

    open(&core, fixture.path());

    let project = loaded_project(&core).await;
    let review = loaded_review(&core, &Target::WorkingTree).await;
    assert_eq!(review.load, Load::Ready);
    assert_eq!(review.files.len(), 501);

    fs::write(fixture.path().join("u499.txt"), "u\n").unwrap();
    core.send(UiMsg::OpenReview(project.project_id, Target::WorkingTree));

    let state = wait_for(&core, |state| {
        active_review(state).is_some_and(|review| matches!(review.load, Load::Failed(_)))
    })
    .await;
    assert_eq!(
        active_review(&state).unwrap().load,
        Load::Failed(
            "More than 500 untracked files. Add them to .gitignore or stage them, then retry."
                .into()
        )
    );
    core.shutdown();
}

// GIVEN a repository with an untracked symlink link-dir to the directory some-dir
// WHEN the WorkingTree review loads
// THEN link-dir is listed as Added with kind Symlink
// AND its patch has "new file mode 120000" and one added line holding the link target
// AND the patch ends with "\ No newline at end of file"
// AND nothing under the target is in the patch
#[cfg(unix)]
#[tokio::test]
async fn untracked_symlink_is_a_symlink_file() {
    let fixture = empty_repo();
    fs::create_dir(fixture.path().join("some-dir")).unwrap();
    fs::write(fixture.path().join("some-dir/inner.txt"), "inner\n").unwrap();
    symlink("some-dir", fixture.path().join("link-dir")).unwrap();
    let (_root, core) = start(real_path(), None);

    open(&core, fixture.path());

    let review = loaded_review(&core, &Target::WorkingTree).await;
    assert_eq!(review.load, Load::Ready);
    let link = file(&review, "link-dir");
    assert_eq!(link.status, FileStatus::Added);
    assert_eq!(link.kind, FileKind::Symlink);
    assert!(link.patch.contains("new file mode 120000"));
    assert!(
        link.patch
            .ends_with("+some-dir\n\\ No newline at end of file\n")
    );
    assert!(!link.patch.contains("inner"));
    core.shutdown();
}

// GIVEN a repository with an untracked file secret.txt made unreadable with chmod 000
// WHEN the WorkingTree review loads
// THEN the review load is Failed with git's error line prefixed "git: "
#[cfg(unix)]
#[tokio::test]
async fn untracked_diff_error_fails_the_review() {
    let fixture = empty_repo();
    let secret = fixture.path().join("secret.txt");
    fs::write(&secret, "secret\n").unwrap();
    fs::set_permissions(&secret, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read(&secret).is_ok() {
        return;
    }
    let (_root, core) = start(real_path(), None);

    open(&core, fixture.path());

    let state = wait_for(&core, |state| {
        active_review(state).is_some_and(|review| !matches!(review.load, Load::Loading { .. }))
    })
    .await;
    assert_eq!(
        active_review(&state).unwrap().load,
        Load::Failed("git: error: open(\"secret.txt\"): Permission denied".into())
    );
    core.shutdown();
}

// GIVEN the fixture with repo-local diff.external, core.fsmonitor and diff.evil.textconv scripts
// AND "* diff=evil" in .git/info/attributes
// AND each script creates a marker file in the scratch dir
// WHEN the core opens the repo and loads the WorkingTree and Branch reviews
// THEN no marker file exists
// AND renamed.txt's patch is git's plain patch with "diff --git a/renamed.txt b/renamed.txt"
// AND it does not hold the script's output
#[cfg(unix)]
#[tokio::test]
async fn hostile_repo_config_does_not_run() {
    let fixture = repo_with_changes();
    let scratch = TempDir::new().unwrap();
    let mut markers = Vec::new();
    for (key, name) in [
        ("diff.external", "external"),
        ("core.fsmonitor", "fsmonitor"),
        ("diff.evil.textconv", "textconv"),
    ] {
        let marker = scratch.path().join(format!("{name}.marker"));
        let script = scratch.path().join(format!("{name}.sh"));
        fs::write(
            &script,
            format!("touch '{}'\necho junk\n", marker.display()),
        )
        .unwrap();
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(fixture.path())
            .args(["config", key])
            .arg(format!("sh {}", script.display()))
            .status()
            .unwrap();
        assert!(status.success());
        markers.push(marker);
    }
    let info = fixture.path().join(".git/info");
    fs::create_dir_all(&info).unwrap();
    fs::write(info.join("attributes"), "* diff=evil\n").unwrap();
    let (_root, core) = start(real_path(), None);

    open(&core, fixture.path());

    let project = loaded_project(&core).await;
    let working = loaded_review(&core, &Target::WorkingTree).await;
    assert_eq!(working.load, Load::Ready);
    core.send(UiMsg::OpenReview(project.project_id, feature_branch()));
    let branch = loaded_review(&core, &feature_branch()).await;
    assert_eq!(branch.load, Load::Ready);
    for marker in &markers {
        assert!(!marker.exists(), "{} was created", marker.display());
    }
    let patch = &file(&working, "renamed.txt").patch;
    assert!(patch.contains("diff --git a/renamed.txt b/renamed.txt"));
    assert!(!patch.contains("junk"));
    core.shutdown();
}

// GIVEN a plain temp dir that is not a repository
// WHEN OpenProject is sent for it
// THEN the project load is Failed with a text starting "git: fatal: not a git repository"
#[tokio::test]
async fn plain_folder_fails() {
    let plain = TempDir::new().unwrap();
    let (_root, core) = start(real_path(), None);

    open(&core, plain.path());

    match loaded_project(&core).await.load {
        ProjectLoad::Failed(text) => {
            assert!(
                text.starts_with("git: fatal: not a git repository"),
                "{text}"
            );
        }
        other => panic!("expected Failed, got {other:?}"),
    }
    core.shutdown();
}

// GIVEN a search path of one empty temp dir, so git is Missing
// WHEN OpenProject is sent for the fixture
// THEN the project load is Failed("git not found")
#[tokio::test]
async fn job_without_git_fails() {
    let bin = TempDir::new().unwrap();
    let fixture = repo_with_changes();
    let (_root, core) = start(Some(bin.path().into()), None);
    assert_eq!(core.state().borrow().git, GitCheck::Missing);

    open(&core, fixture.path());

    assert_eq!(
        loaded_project(&core).await.load,
        ProjectLoad::Failed("git not found".into())
    );
    core.shutdown();
}

// GIVEN a home dir that is the canonicalized parent of the fixture
// WHEN OpenProject is sent for the fixture
// THEN the repo name is ~ joined with the fixture's directory name
#[cfg(unix)]
#[tokio::test]
async fn name_uses_tilde() {
    let fixture = repo_with_changes();
    let home = fixture
        .path()
        .canonicalize()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let (_root, core) = start(real_path(), Some(home));

    open(&core, fixture.path());

    let repo = ready(&loaded_project(&core).await);
    let expected = Path::new("~")
        .join(fixture.path().file_name().unwrap())
        .display()
        .to_string();
    assert_eq!(&*repo.name, expected);
    core.shutdown();
}

#[cfg(target_os = "linux")]
fn read_pids(path: &Path) -> Vec<u32> {
    fs::read_to_string(path)
        .map(|text| {
            text.lines()
                .filter_map(|line| line.trim().parse().ok())
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(target_os = "linux")]
fn is_gone(pid: u32) -> bool {
    match fs::read_to_string(format!("/proc/{pid}/stat")) {
        Err(_) => true,
        Ok(stat) => stat
            .rsplit_once(") ")
            .is_some_and(|(_, rest)| rest.starts_with('Z')),
    }
}

#[cfg(target_os = "linux")]
async fn running_slow_git() -> (TempDir, Core, ProjectId, Vec<u32>) {
    let root = TempDir::new().unwrap();
    let bin = root.path().join("bin");
    let work = root.path().join("work");
    let pids = root.path().join("pids");
    fs::create_dir(&bin).unwrap();
    fs::create_dir(&work).unwrap();
    slow_git(&bin, &pids);
    let core = start_in(root.path(), Some(bin.into_os_string()), None);

    open(&core, &work);
    let project = loaded_project(&core).await;
    until(WAIT_SECS, || read_pids(&pids).len() == 3).await;

    let pids = read_pids(&pids);
    (root, core, project.project_id, pids)
}

// GIVEN a slow git whose diff and log run for 30 s, and a project opened on it
// WHEN both git processes are running
// AND OpenReview(WorkingTree) is sent
// THEN within 5 s both processes are gone or zombies
#[cfg(target_os = "linux")]
#[tokio::test]
async fn new_target_kills_running_git() {
    let (_root, core, project_id, pids) = running_slow_git().await;

    core.send(UiMsg::OpenReview(project_id, Target::WorkingTree));

    until(PID_WAIT_SECS, || pids.iter().all(|&pid| is_gone(pid))).await;
    core.shutdown();
}

// GIVEN a slow git whose diff and log run for 30 s, and a project opened on it
// WHEN both git processes are running
// AND the core shuts down
// THEN shutdown returns
// AND within 5 s both processes are gone or zombies
#[cfg(target_os = "linux")]
#[tokio::test]
async fn shutdown_kills_running_git() {
    let (_root, core, _project_id, pids) = running_slow_git().await;

    core.shutdown();

    until(PID_WAIT_SECS, || pids.iter().all(|&pid| is_gone(pid))).await;
}
