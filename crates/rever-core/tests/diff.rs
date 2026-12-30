use std::{fs, path::Path, sync::Arc, time::Duration};

use rever_core::{
    Core, CoreConfig, FileDiff, Load, Project, ProjectLoad, Review, Setting, Source, State, Target,
    UiMsg,
};
use rever_testkit::{diff_repo, repo_with_changes};
use tempfile::TempDir;
use tokio::time::timeout;

const WAIT_SECS: u64 = 10;

fn start(root: &Path) -> Core {
    Core::start(CoreConfig {
        config_dir: root.join("config"),
        state_dir: root.join("state"),
        search_path: std::env::var_os("PATH"),
        home_dir: None,
        visual: None,
        editor: None,
        keyring: None,
        ssh: rever_core::SshConfig::default(),
    })
    .unwrap()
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

fn open(core: &Core, path: &Path) {
    core.send(UiMsg::OpenProject(Source::Local {
        path: path.to_path_buf(),
    }));
}

fn branch(base: &str, head: &str) -> Target {
    Target::Branch {
        base: base.into(),
        head: head.into(),
    }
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

fn flags(review: &Review, flag: impl Fn(&FileDiff) -> bool) -> Vec<bool> {
    review.files.iter().map(|file| flag(file)).collect()
}

fn file<'a>(review: &'a Review, path: &str) -> &'a FileDiff {
    review
        .files
        .iter()
        .find(|file| &*file.new_path == path)
        .map(|file| &**file)
        .unwrap()
}

// GIVEN diff_repo() opened on its default working-tree review
// WHEN the review is loaded
// THEN the paths are [".gitattributes", "gen.js"]
// AND generated is [false, false]
// AND full_context is [true, true]
// AND the gen.js patch contains "+G6\n"
#[tokio::test]
async fn working_tree_reads_worktree_attributes() {
    let repo = diff_repo();
    let root = TempDir::new().unwrap();
    let core = start(root.path());

    open(&core, repo.path());
    let review = loaded_review(&core, &Target::WorkingTree).await;

    assert_eq!(new_paths(&review), [".gitattributes", "gen.js"]);
    assert_eq!(flags(&review, |file| file.generated), [false, false]);
    assert_eq!(flags(&review, |file| file.full_context), [true, true]);
    assert!(file(&review, "gen.js").patch.contains("+G6\n"));
    core.shutdown();
}

// GIVEN diff_repo() with its working-tree review loaded
// WHEN OpenReview(project, Branch main..feature) is sent
// THEN the paths are the eight changed files in order
// AND generated is [false, false, true, false, true, false, false, false]
// AND full_context is [false, true, false, false, false, true, true, true]
// AND huge.txt has 2600 added and 2600 removed lines
// AND the patches hold their hunk headers, and ws.txt has the line "+a \n"
// AND every patch starts with "diff --git "
// AND the commit subjects are ["Change"]
#[tokio::test]
async fn branch_target_marks_generated_and_context() {
    let repo = diff_repo();
    let root = TempDir::new().unwrap();
    let core = start(root.path());

    open(&core, repo.path());
    let project = loaded_project(&core).await;
    loaded_review(&core, &Target::WorkingTree).await;
    core.send(UiMsg::OpenReview(
        project.project_id,
        branch("refs/heads/main", "refs/heads/feature"),
    ));
    let review = loaded_review(&core, &branch("refs/heads/main", "refs/heads/feature")).await;

    assert_eq!(
        new_paths(&review),
        [
            "Cargo.lock",
            "far.txt",
            "gen.js",
            "huge.txt",
            "lab.js",
            "new.txt",
            "plain.js",
            "ws.txt",
        ]
    );
    assert_eq!(
        flags(&review, |file| file.generated),
        [false, false, true, false, true, false, false, false]
    );
    assert_eq!(
        flags(&review, |file| file.full_context),
        [false, true, false, false, false, true, true, true]
    );
    assert_eq!(file(&review, "huge.txt").added, 2600);
    assert_eq!(file(&review, "huge.txt").removed, 2600);
    assert!(
        file(&review, "Cargo.lock")
            .patch
            .contains("@@ -2,7 +2,7 @@")
    );
    assert!(file(&review, "far.txt").patch.contains("@@ -1,40 +1,40 @@"));
    assert_eq!(file(&review, "far.txt").patch.matches("\n@@ ").count(), 1);
    assert!(file(&review, "gen.js").patch.contains("@@ -2,7 +2,7 @@"));
    assert!(
        file(&review, "huge.txt")
            .patch
            .contains("@@ -1,2603 +1,2603 @@")
    );
    assert!(file(&review, "lab.js").patch.contains("@@ -2,7 +2,7 @@"));
    assert!(file(&review, "new.txt").patch.contains("@@ -0,0 +1,3 @@"));
    assert!(
        file(&review, "plain.js")
            .patch
            .contains("@@ -1,10 +1,10 @@")
    );
    assert!(file(&review, "ws.txt").patch.contains("@@ -1,3 +1,3 @@"));
    assert!(file(&review, "ws.txt").patch.contains("+a \n"));
    assert!(
        review
            .files
            .iter()
            .all(|file| file.patch.starts_with("diff --git "))
    );
    assert_eq!(subjects(&review), ["Change"]);
    core.shutdown();
}

// GIVEN diff_repo() with the feature branch review of 20 loaded
// WHEN HideWhitespace(true) and then HideWhitespace(false) are sent
// THEN the same review turns Ready without ws.txt, with the seven other paths
// AND then Ready again with the eight paths of 20
#[tokio::test]
async fn hidden_whitespace_drops_whitespace_only_files() {
    let repo = diff_repo();
    let root = TempDir::new().unwrap();
    let core = start(root.path());

    open(&core, repo.path());
    let project = loaded_project(&core).await;
    loaded_review(&core, &Target::WorkingTree).await;
    core.send(UiMsg::OpenReview(
        project.project_id,
        branch("refs/heads/main", "refs/heads/feature"),
    ));
    let before = loaded_review(&core, &branch("refs/heads/main", "refs/heads/feature")).await;
    let review_id = before.review_id;

    core.send(UiMsg::HideWhitespace(true));
    let state = wait_for(&core, |state| {
        active_review(state).is_some_and(|review| {
            matches!(review.load, Load::Ready) && !new_paths(review).contains(&"ws.txt")
        })
    })
    .await;
    let hidden = active_review(&state).unwrap();
    assert_eq!(hidden.review_id, review_id);
    assert_eq!(
        new_paths(hidden),
        [
            "Cargo.lock",
            "far.txt",
            "gen.js",
            "huge.txt",
            "lab.js",
            "new.txt",
            "plain.js",
        ]
    );

    core.send(UiMsg::HideWhitespace(false));
    let state = wait_for(&core, |state| {
        active_review(state).is_some_and(|review| {
            matches!(review.load, Load::Ready) && new_paths(review).contains(&"ws.txt")
        })
    })
    .await;
    let shown = active_review(&state).unwrap();
    assert_eq!(shown.review_id, review_id);
    assert_eq!(new_paths(shown).len(), 8);
    core.shutdown();
}

// GIVEN diff_repo() with the feature branch review of 20 loaded
// WHEN ExpandFile(review, "Cargo.lock") is sent
// THEN the review is Ready with Cargo.lock at full context
// AND its patch contains "@@ -1,10 +1,10 @@"
// AND huge.txt stays at -U3 with "@@ -1,2603 +1,2603 @@"
#[tokio::test]
async fn expand_fetches_full_context() {
    let repo = diff_repo();
    let root = TempDir::new().unwrap();
    let core = start(root.path());

    open(&core, repo.path());
    let project = loaded_project(&core).await;
    loaded_review(&core, &Target::WorkingTree).await;
    core.send(UiMsg::OpenReview(
        project.project_id,
        branch("refs/heads/main", "refs/heads/feature"),
    ));
    let before = loaded_review(&core, &branch("refs/heads/main", "refs/heads/feature")).await;

    core.send(UiMsg::ExpandFile(before.review_id, "Cargo.lock".into()));
    let state = wait_for(&core, |state| {
        active_review(state).is_some_and(|review| {
            matches!(review.load, Load::Ready) && file(review, "Cargo.lock").full_context
        })
    })
    .await;
    let review = active_review(&state).unwrap();

    assert!(
        file(review, "Cargo.lock")
            .patch
            .contains("@@ -1,10 +1,10 @@")
    );
    assert!(!file(review, "huge.txt").full_context);
    assert!(
        file(review, "huge.txt")
            .patch
            .contains("@@ -1,2603 +1,2603 @@")
    );
    core.shutdown();
}

// GIVEN diff_repo() with SetSetting(CollapseGenerated(false)) sent after its working-tree review loads
// WHEN OpenReview(project, Branch main..feature) is sent
// THEN gen.js and lab.js have full context with "@@ -1,10 +1,10 @@"
// AND Cargo.lock keeps -U3 with "@@ -2,7 +2,7 @@"
#[tokio::test]
async fn collapse_generated_off_fetches_generated_context() {
    let repo = diff_repo();
    let root = TempDir::new().unwrap();
    let core = start(root.path());

    open(&core, repo.path());
    let project = loaded_project(&core).await;
    loaded_review(&core, &Target::WorkingTree).await;
    core.send(UiMsg::SetSetting(Setting::CollapseGenerated(false)));
    core.send(UiMsg::OpenReview(
        project.project_id,
        branch("refs/heads/main", "refs/heads/feature"),
    ));
    let review = loaded_review(&core, &branch("refs/heads/main", "refs/heads/feature")).await;

    assert!(file(&review, "gen.js").full_context);
    assert!(file(&review, "lab.js").full_context);
    assert!(file(&review, "gen.js").patch.contains("@@ -1,10 +1,10 @@"));
    assert!(file(&review, "lab.js").patch.contains("@@ -1,10 +1,10 @@"));
    assert!(!file(&review, "Cargo.lock").full_context);
    assert!(
        file(&review, "Cargo.lock")
            .patch
            .contains("@@ -2,7 +2,7 @@")
    );
    core.shutdown();
}

// GIVEN diff_repo() with the feature branch review of 20 loaded
// WHEN OpenReview(project, Commit { sha }) is sent with the sha of commits[0]
// THEN the paths are the eight paths of 20
// AND gen.js and lab.js are generated, by the attributes at that commit
#[tokio::test]
async fn commit_target_reads_attributes_at_the_commit() {
    let repo = diff_repo();
    let root = TempDir::new().unwrap();
    let core = start(root.path());

    open(&core, repo.path());
    let project = loaded_project(&core).await;
    loaded_review(&core, &Target::WorkingTree).await;
    core.send(UiMsg::OpenReview(
        project.project_id,
        branch("refs/heads/main", "refs/heads/feature"),
    ));
    let branch_review =
        loaded_review(&core, &branch("refs/heads/main", "refs/heads/feature")).await;
    let sha = Arc::clone(&branch_review.commits[0].sha);

    core.send(UiMsg::OpenReview(
        project.project_id,
        Target::Commit { sha: sha.clone() },
    ));
    let review = loaded_review(&core, &Target::Commit { sha }).await;

    assert_eq!(
        new_paths(&review),
        [
            "Cargo.lock",
            "far.txt",
            "gen.js",
            "huge.txt",
            "lab.js",
            "new.txt",
            "plain.js",
            "ws.txt",
        ]
    );
    assert!(file(&review, "gen.js").generated);
    assert!(file(&review, "lab.js").generated);
    core.shutdown();
}

// GIVEN repo_with_changes() with the feature branch review of origin/main..feature
// WHEN the review is loaded
// THEN every file has full context and is not generated
// AND kind.txt's patch holds two "diff --git " headers
#[tokio::test]
async fn special_kinds_get_full_context() {
    let repo = repo_with_changes();
    let root = TempDir::new().unwrap();
    let core = start(root.path());

    open(&core, repo.path());
    let project = loaded_project(&core).await;
    loaded_review(&core, &Target::WorkingTree).await;
    core.send(UiMsg::OpenReview(
        project.project_id,
        branch("refs/remotes/origin/main", "refs/heads/feature"),
    ));
    let review = loaded_review(
        &core,
        &branch("refs/remotes/origin/main", "refs/heads/feature"),
    )
    .await;

    assert!(review.files.iter().all(|file| file.full_context));
    assert!(review.files.iter().all(|file| !file.generated));
    assert_eq!(
        file(&review, "kind.txt")
            .patch
            .matches("diff --git ")
            .count(),
        2
    );
    core.shutdown();
}

// GIVEN repo_with_changes() with its default working-tree review
// WHEN the review is loaded
// THEN the untracked notes/todo.txt has full context and is not generated
// AND its patch contains "+todo\n"
#[tokio::test]
async fn untracked_files_get_full_context() {
    let repo = repo_with_changes();
    let root = TempDir::new().unwrap();
    let core = start(root.path());

    open(&core, repo.path());
    let review = loaded_review(&core, &Target::WorkingTree).await;

    let todo = file(&review, "notes/todo.txt");
    assert!(todo.full_context);
    assert!(!todo.generated);
    assert!(todo.patch.contains("+todo\n"));
    core.shutdown();
}

// GIVEN a config dir whose settings.toml has hide_whitespace = true
// WHEN Core::start runs
// THEN state.hide_whitespace is true before any message
#[tokio::test]
async fn hide_whitespace_starts_from_settings() {
    let root = TempDir::new().unwrap();
    let config = root.path().join("config");
    fs::create_dir_all(&config).unwrap();
    fs::write(config.join("settings.toml"), "hide_whitespace = true\n").unwrap();
    let core = start(root.path());

    let state = core.state();
    assert!(state.borrow().hide_whitespace);
    core.shutdown();
}
