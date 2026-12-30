use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::Duration,
};

use rever_core::{
    Core, CoreConfig, FileDiff, Load, ProjectId, ProjectLoad, Review, Source, State, Stored,
    Target, UiMsg, is_viewed,
};
use rever_testkit::{repo_with_changes, sidebar_repo};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::time::{sleep, timeout};

const WAIT_SECS: u64 = 10;
const SETTLE_MS: u64 = 200;
const LONG_SUBJECT_CHARS: usize = 2_000;
const SIDEBAR_README_BLOB: &str = "bceaad7eb74d81add1c32af46f82014e8659c5ea";

fn config(root: &Path) -> CoreConfig {
    CoreConfig {
        config_dir: root.join("config"),
        state_dir: root.join("state"),
        search_path: std::env::var_os("PATH"),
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

async fn review_where(core: &Core, pred: impl Fn(&Review) -> bool) -> Arc<Review> {
    let state = wait_for(core, |state| {
        state
            .reviews
            .values()
            .any(|review| matches!(review.load, Load::Ready) && pred(review))
    })
    .await;
    Arc::clone(
        state
            .reviews
            .values()
            .find(|review| matches!(review.load, Load::Ready) && pred(review))
            .unwrap(),
    )
}

async fn open(core: &Core, path: &Path) -> ProjectId {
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
    state
        .projects
        .iter()
        .find(|project| matches!(project.load, ProjectLoad::Ready(_)))
        .unwrap()
        .project_id
}

fn repo_path(state: &State) -> String {
    state
        .projects
        .iter()
        .find_map(|project| match &project.load {
            ProjectLoad::Ready(repo) => Some(repo.path.to_string_lossy().into_owned()),
            _ => None,
        })
        .unwrap()
}

fn branch() -> Target {
    Target::Branch {
        base: "refs/heads/main".into(),
        head: "refs/heads/feature".into(),
    }
}

fn file<'a>(review: &'a Review, path: &str) -> &'a FileDiff {
    review
        .files
        .iter()
        .find(|file| &*file.new_path == path)
        .map(|file| &**file)
        .unwrap()
}

fn review_files(state_dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(state_dir.join("reviews"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect()
}

fn saved(state_dir: &Path) -> Vec<Value> {
    review_files(state_dir)
        .iter()
        .map(|path| serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap())
        .collect()
}

async fn settle() {
    sleep(Duration::from_millis(SETTLE_MS)).await;
}

// GIVEN sidebar_repo() opened on its WorkingTree review
// WHEN the review is loaded
// THEN README.md is Modified with blob bceaad7eb74d81add1c32af46f82014e8659c5ea
// AND notes/todo.txt is Added with blob 258cd5725da9a125878490703e64117560b11872
// AND README.md's patch contains the index line for 8178c76d...bceaad7e... 100644
#[tokio::test]
async fn working_tree_files_carry_blobs_and_index_line() {
    let fixture = sidebar_repo();
    let root = TempDir::new().unwrap();
    let core = Core::start(config(root.path())).unwrap();
    open(&core, fixture.path()).await;

    let review = review_where(&core, |review| review.target == Target::WorkingTree).await;

    let readme = file(&review, "README.md");
    assert_eq!(&*readme.blob, SIDEBAR_README_BLOB);
    assert_eq!(
        &*file(&review, "notes/todo.txt").blob,
        "258cd5725da9a125878490703e64117560b11872"
    );
    assert!(readme.patch.contains(
        "index 8178c76d627cade75005b40711b92f4177bc6cfc..bceaad7eb74d81add1c32af46f82014e8659c5ea 100644"
    ));
    core.shutdown();
}

// GIVEN sidebar_repo() opened on its WorkingTree review
// WHEN OpenReview is sent with Branch main...feature and loaded
// THEN src/a/x.rs, src/b.rs and src/c.rs have the blobs 23a2420d..., b89df23d... and dffa247e...
// AND the commit subjects are "Edit x", "Edit b", "Add c"
#[tokio::test]
async fn branch_files_carry_blobs_and_commit_subjects() {
    let fixture = sidebar_repo();
    let root = TempDir::new().unwrap();
    let core = Core::start(config(root.path())).unwrap();
    let project_id = open(&core, fixture.path()).await;

    core.send(UiMsg::OpenReview(project_id, branch()));

    let review = review_where(&core, |review| review.target == branch()).await;
    assert_eq!(
        &*file(&review, "src/a/x.rs").blob,
        "23a2420de6edae1f61f8f59f87998e260898e429"
    );
    assert_eq!(
        &*file(&review, "src/b.rs").blob,
        "b89df23defe5ae95cfb2ff7408d90afd689b8c43"
    );
    assert_eq!(
        &*file(&review, "src/c.rs").blob,
        "dffa247e9cdefbec789b12998428052054d8b9ad"
    );
    let subjects: Vec<&str> = review
        .commits
        .iter()
        .map(|commit| &*commit.subject)
        .collect();
    assert_eq!(subjects, ["Edit x", "Edit b", "Add c"]);
    core.shutdown();
}

// AC 114
// GIVEN sidebar_repo() with a commit whose subject has 2,000 characters
// WHEN the core opens it and git log is parsed
// THEN that commit's subject has chars().count() == 500
#[tokio::test]
async fn a_long_commit_subject_is_cut_to_500_characters() {
    let fixture = sidebar_repo();
    let no_config = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let status = Command::new("git")
        .arg("-C")
        .arg(fixture.path())
        .args(["commit", "--allow-empty", "-q", "-m"])
        .arg("\u{e9}".repeat(LONG_SUBJECT_CHARS))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", no_config)
        .status()
        .unwrap();
    assert!(status.success());
    let root = TempDir::new().unwrap();
    let core = Core::start(config(root.path())).unwrap();
    open(&core, fixture.path()).await;

    let review = review_where(&core, |review| !review.commits.is_empty()).await;

    let subject = review
        .commits
        .iter()
        .map(|commit| &commit.subject)
        .find(|subject| subject.starts_with('\u{e9}'))
        .unwrap();
    assert_eq!(subject.chars().count(), 500);
    core.shutdown();
}

// GIVEN repo_with_changes() opened
// WHEN OpenReview is sent with Branch base refs/remotes/origin/main, head refs/heads/feature
// THEN gone.txt is Deleted with the zero blob
// AND kind.txt is TypeChanged with the blob 27fa3491... of its second segment
#[tokio::test]
async fn deleted_and_type_changed_files_carry_blobs() {
    let fixture = repo_with_changes();
    let root = TempDir::new().unwrap();
    let core = Core::start(config(root.path())).unwrap();
    let project_id = open(&core, fixture.path()).await;

    core.send(UiMsg::OpenReview(
        project_id,
        Target::Branch {
            base: "refs/remotes/origin/main".into(),
            head: "refs/heads/feature".into(),
        },
    ));

    let review = review_where(&core, |review| {
        matches!(&review.target, Target::Branch { base, .. } if &**base == "refs/remotes/origin/main")
    })
    .await;
    assert_eq!(
        &*file(&review, "gone.txt").blob,
        "0000000000000000000000000000000000000000"
    );
    assert_eq!(
        &*file(&review, "kind.txt").blob,
        "27fa34919ae70aa0d7eaccdfbf393cfc440e7d25"
    );
    core.shutdown();
}

// GIVEN sidebar_repo() with README.md marked viewed on its WorkingTree review
// WHEN the core shuts down
// THEN reviews/ holds one file named 16 lowercase hex digits and .json
// AND its JSON has repo = the project's Repo.path, target "worktree" and viewed {"README.md": blob}
#[tokio::test]
async fn mark_writes_one_review_file_keyed_by_history() {
    let fixture = sidebar_repo();
    let root = TempDir::new().unwrap();
    let state_dir = root.path().join("state");
    let core = Core::start(config(root.path())).unwrap();
    open(&core, fixture.path()).await;
    let review = review_where(&core, |review| {
        review.target == Target::WorkingTree && review.stored == Stored::Loaded
    })
    .await;

    core.send(UiMsg::MarkViewed(
        review.review_id,
        "README.md".into(),
        true,
    ));
    review_where(&core, |review| review.viewed.contains_key("README.md")).await;
    let repo = repo_path(&core.state().borrow().clone());
    core.shutdown();

    let files = review_files(&state_dir);
    assert_eq!(files.len(), 1);
    let stem = files[0]
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .strip_suffix(".json")
        .unwrap();
    assert_eq!(stem.len(), 16);
    assert!(
        stem.bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    );
    let value = saved(&state_dir).remove(0);
    assert_eq!(value["repo"], repo.as_str());
    assert_eq!(value["target"], "worktree");
    assert_eq!(value["viewed"], json!({ "README.md": SIDEBAR_README_BLOB }));
}

// GIVEN the mark of AC 28 saved
// WHEN a new core opens the fixture on the same dirs
// THEN the review's viewed is {"README.md": bceaad7e...} and is_viewed is true for README.md
#[tokio::test]
async fn mark_survives_restart() {
    let fixture = sidebar_repo();
    let root = TempDir::new().unwrap();
    let core = Core::start(config(root.path())).unwrap();
    open(&core, fixture.path()).await;
    let review = review_where(&core, |review| {
        review.target == Target::WorkingTree && review.stored == Stored::Loaded
    })
    .await;
    core.send(UiMsg::MarkViewed(
        review.review_id,
        "README.md".into(),
        true,
    ));
    review_where(&core, |review| review.viewed.contains_key("README.md")).await;
    core.shutdown();

    let core = Core::start(config(root.path())).unwrap();
    open(&core, fixture.path()).await;
    let review = review_where(&core, |review| review.viewed.contains_key("README.md")).await;
    assert_eq!(review.viewed["README.md"].as_ref(), SIDEBAR_README_BLOB);
    assert!(is_viewed(&review, file(&review, "README.md")));
    core.shutdown();
}

// GIVEN README.md marked viewed and saved, then README.md rewritten before the restart
// WHEN a new core opens the fixture
// THEN README.md's blob is 2a3d83a2... and is_viewed is false
// AND viewed still holds the old entry
#[tokio::test]
async fn edited_file_is_not_viewed_after_restart() {
    let fixture = sidebar_repo();
    let root = TempDir::new().unwrap();
    let core = Core::start(config(root.path())).unwrap();
    open(&core, fixture.path()).await;
    let review = review_where(&core, |review| {
        review.target == Target::WorkingTree && review.stored == Stored::Loaded
    })
    .await;
    core.send(UiMsg::MarkViewed(
        review.review_id,
        "README.md".into(),
        true,
    ));
    review_where(&core, |review| review.viewed.contains_key("README.md")).await;
    core.shutdown();
    fs::write(fixture.path().join("README.md"), "readme\nmore\nagain\n").unwrap();

    let core = Core::start(config(root.path())).unwrap();
    open(&core, fixture.path()).await;
    let review = review_where(&core, |review| review.viewed.contains_key("README.md")).await;
    let readme = file(&review, "README.md");
    assert_eq!(&*readme.blob, "2a3d83a23a8c47e7a47587490cdb8b020bcdeb5f");
    assert!(!is_viewed(&review, readme));
    assert_eq!(review.viewed["README.md"].as_ref(), SIDEBAR_README_BLOB);
    core.shutdown();
}

// GIVEN a saved mark, then the state file replaced with "{"
// WHEN a new core opens the fixture
// THEN viewed is empty
// AND notices is empty
// Superseded 2026-12-23 (E11): AND notices holds one notice, and the file is kept as .bad0 (AC 17)
#[tokio::test]
async fn unreadable_review_file_is_set_aside_with_a_notice() {
    let fixture = sidebar_repo();
    let root = TempDir::new().unwrap();
    let state_dir = root.path().join("state");
    let core = Core::start(config(root.path())).unwrap();
    open(&core, fixture.path()).await;
    let review = review_where(&core, |review| {
        review.target == Target::WorkingTree && review.stored == Stored::Loaded
    })
    .await;
    core.send(UiMsg::MarkViewed(
        review.review_id,
        "README.md".into(),
        true,
    ));
    review_where(&core, |review| review.viewed.contains_key("README.md")).await;
    core.shutdown();
    fs::write(&review_files(&state_dir)[0], "{").unwrap();

    let core = Core::start(config(root.path())).unwrap();
    open(&core, fixture.path()).await;
    let review = review_where(&core, |review| review.target == Target::WorkingTree).await;
    let state = wait_for(&core, |state| !state.notices.is_empty()).await;
    assert!(review.viewed.is_empty());
    assert_eq!(state.notices.len(), 1);
    core.shutdown();
}

// GIVEN a saved mark, then the JSON's "repo" changed to "/elsewhere"
// WHEN a new core opens the fixture
// THEN viewed is empty
#[tokio::test]
async fn review_file_for_another_repo_loads_empty() {
    let fixture = sidebar_repo();
    let root = TempDir::new().unwrap();
    let state_dir = root.path().join("state");
    let core = Core::start(config(root.path())).unwrap();
    open(&core, fixture.path()).await;
    let review = review_where(&core, |review| {
        review.target == Target::WorkingTree && review.stored == Stored::Loaded
    })
    .await;
    core.send(UiMsg::MarkViewed(
        review.review_id,
        "README.md".into(),
        true,
    ));
    review_where(&core, |review| review.viewed.contains_key("README.md")).await;
    core.shutdown();
    let path = review_files(&state_dir).remove(0);
    let mut value: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    value["repo"] = json!("/elsewhere");
    fs::write(&path, value.to_string()).unwrap();

    let core = Core::start(config(root.path())).unwrap();
    open(&core, fixture.path()).await;
    let review = review_where(&core, |review| review.target == Target::WorkingTree).await;
    settle().await;
    assert!(review.viewed.is_empty());
    core.shutdown();
}

// GIVEN reviews as a plain file, so the state dir cannot hold a reviews/ folder
// WHEN README.md is marked viewed
// THEN one notice starts with "Couldn't save viewed files: "
// AND viewed still holds the mark
#[tokio::test]
async fn failed_save_raises_one_notice_and_keeps_the_mark() {
    let fixture = sidebar_repo();
    let root = TempDir::new().unwrap();
    let core = Core::start(config(root.path())).unwrap();
    open(&core, fixture.path()).await;
    let review = review_where(&core, |review| {
        review.target == Target::WorkingTree && review.stored == Stored::Loaded
    })
    .await;
    fs::create_dir_all(root.path().join("state")).unwrap();
    fs::write(root.path().join("state").join("reviews"), "").unwrap();

    core.send(UiMsg::MarkViewed(
        review.review_id,
        "README.md".into(),
        true,
    ));
    let state = wait_for(&core, |state| !state.notices.is_empty()).await;
    assert_eq!(state.notices.len(), 1);
    assert!(
        state.notices[0]
            .text
            .starts_with("Couldn't save viewed files: ")
    );
    let review = review_where(&core, |review| review.viewed.contains_key("README.md")).await;
    assert!(review.viewed.contains_key("README.md"));
    core.shutdown();
}

// GIVEN README.md marked on the WorkingTree review and src/b.rs marked on the branch review
// WHEN CheckCommit unchecks "Add c" on the branch review and src/a/x.rs is marked in the new review
// THEN reviews/ holds two files, targeted "worktree" and "branch refs/heads/main...refs/heads/feature"
// AND the branch file's viewed holds src/b.rs and src/a/x.rs
#[tokio::test]
async fn branch_history_keeps_marks_when_checking_commits() {
    let fixture = sidebar_repo();
    let root = TempDir::new().unwrap();
    let state_dir = root.path().join("state");
    let core = Core::start(config(root.path())).unwrap();
    let project_id = open(&core, fixture.path()).await;
    let worktree = review_where(&core, |review| {
        review.target == Target::WorkingTree && review.stored == Stored::Loaded
    })
    .await;
    core.send(UiMsg::MarkViewed(
        worktree.review_id,
        "README.md".into(),
        true,
    ));
    review_where(&core, |review| review.viewed.contains_key("README.md")).await;

    core.send(UiMsg::OpenReview(project_id, branch()));
    let on_branch = review_where(&core, |review| {
        review.target == branch() && review.stored == Stored::Loaded
    })
    .await;
    core.send(UiMsg::MarkViewed(
        on_branch.review_id,
        "src/b.rs".into(),
        true,
    ));
    review_where(&core, |review| review.viewed.contains_key("src/b.rs")).await;
    let add_c = on_branch
        .commits
        .iter()
        .find(|commit| &*commit.subject == "Add c")
        .unwrap()
        .sha
        .clone();

    core.send(UiMsg::CheckCommit(on_branch.review_id, add_c, false));
    let range = review_where(&core, |review| {
        review.history == branch()
            && matches!(review.target, Target::Range { .. })
            && review.stored == Stored::Loaded
    })
    .await;
    core.send(UiMsg::MarkViewed(
        range.review_id,
        "src/a/x.rs".into(),
        true,
    ));
    review_where(&core, |review| {
        review.history == branch() && review.viewed.contains_key("src/a/x.rs")
    })
    .await;
    core.shutdown();

    let files = saved(&state_dir);
    assert_eq!(files.len(), 2);
    let branch_file = files
        .iter()
        .find(|value| value["target"] == "branch refs/heads/main...refs/heads/feature")
        .unwrap();
    assert!(files.iter().any(|value| value["target"] == "worktree"));
    assert!(branch_file["viewed"].get("src/b.rs").is_some());
    assert!(branch_file["viewed"].get("src/a/x.rs").is_some());
}
