use std::{path::Path, sync::Arc, time::Duration};

use rever_core::{
    Core, CoreConfig, FileLoad, FileText, Listing, Load, ProjectId, ProjectLoad, Review, ReviewId,
    Source, State, Target, UiMsg,
};
use rever_testkit::{repo_with_changes, sidebar_repo};
use tempfile::TempDir;
use tokio::time::timeout;

const WAIT_SECS: u64 = 10;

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

fn branch() -> Target {
    Target::Branch {
        base: "refs/heads/main".into(),
        head: "refs/heads/feature".into(),
    }
}

async fn listed(core: &Core, review_id: ReviewId) -> Vec<String> {
    core.send(UiMsg::ListFiles(review_id));
    let review = review_where(core, move |review| {
        review.review_id == review_id && matches!(review.listing, Listing::Ready(_))
    })
    .await;
    let Listing::Ready(paths) = &review.listing else {
        unreachable!()
    };
    let mut paths: Vec<String> = paths.iter().map(|path| path.to_string()).collect();
    paths.sort();
    paths
}

async fn opened(core: &Core, review_id: ReviewId, path: &'static str) -> FileLoad {
    core.send(UiMsg::OpenFile(review_id, path.into()));
    let review = review_where(core, move |review| {
        review.review_id == review_id
            && review.open_file.as_ref().is_some_and(|file| {
                &*file.path == path && !matches!(file.load, FileLoad::Loading { .. })
            })
    })
    .await;
    review.open_file.as_ref().unwrap().load.clone()
}

// GIVEN sidebar_repo() opened on its WorkingTree review
// WHEN ListFiles is sent for that review
// THEN the listing is Ready with the nine paths of the working tree, sorted
#[tokio::test]
async fn working_tree_listing_has_every_tracked_and_untracked_file() {
    let fixture = sidebar_repo();
    let root = TempDir::new().unwrap();
    let core = Core::start(config(root.path())).unwrap();
    open(&core, fixture.path()).await;
    let review = review_where(&core, |review| review.target == Target::WorkingTree).await;

    assert_eq!(
        listed(&core, review.review_id).await,
        [
            "README.md",
            "big.txt",
            "docs/guide/intro.md",
            "logo.png",
            "notes/todo.txt",
            "src/a/x.rs",
            "src/a/y.rs",
            "src/b.rs",
            "src/c.rs",
        ]
    );
    core.shutdown();
}

// GIVEN sidebar_repo() opened on the Branch main...feature review
// WHEN ListFiles is sent for that review
// THEN the listing has the same paths as the working tree, without notes/todo.txt
#[tokio::test]
async fn branch_listing_leaves_out_untracked_files() {
    let fixture = sidebar_repo();
    let root = TempDir::new().unwrap();
    let core = Core::start(config(root.path())).unwrap();
    let project_id = open(&core, fixture.path()).await;
    core.send(UiMsg::OpenReview(project_id, branch()));
    let review = review_where(&core, |review| review.target == branch()).await;

    assert_eq!(
        listed(&core, review.review_id).await,
        [
            "README.md",
            "big.txt",
            "docs/guide/intro.md",
            "logo.png",
            "src/a/x.rs",
            "src/a/y.rs",
            "src/b.rs",
            "src/c.rs",
        ]
    );
    core.shutdown();
}

// GIVEN sidebar_repo() opened on its WorkingTree review
// WHEN src/b.rs and then docs/guide/intro.md are opened
// THEN each opens Ready with its text
#[tokio::test]
async fn text_files_open_with_their_content() {
    let fixture = sidebar_repo();
    let root = TempDir::new().unwrap();
    let core = Core::start(config(root.path())).unwrap();
    open(&core, fixture.path()).await;
    let review = review_where(&core, |review| review.target == Target::WorkingTree).await;

    assert_eq!(
        opened(&core, review.review_id, "src/b.rs").await,
        FileLoad::Ready(FileText::Text("b\nb2\n".into()))
    );
    assert_eq!(
        opened(&core, review.review_id, "docs/guide/intro.md").await,
        FileLoad::Ready(FileText::Text("intro\n".into()))
    );
    core.shutdown();
}

// GIVEN sidebar_repo() opened on its WorkingTree review
// WHEN logo.png and then big.txt are opened
// THEN logo.png is Ready Binary
// AND big.txt is Ready TooLarge
#[tokio::test]
async fn binary_and_large_files_are_not_previewed() {
    let fixture = sidebar_repo();
    let root = TempDir::new().unwrap();
    let core = Core::start(config(root.path())).unwrap();
    open(&core, fixture.path()).await;
    let review = review_where(&core, |review| review.target == Target::WorkingTree).await;

    assert_eq!(
        opened(&core, review.review_id, "logo.png").await,
        FileLoad::Ready(FileText::Binary)
    );
    assert_eq!(
        opened(&core, review.review_id, "big.txt").await,
        FileLoad::Ready(FileText::TooLarge)
    );
    core.shutdown();
}

// GIVEN sidebar_repo() opened on its WorkingTree review
// WHEN missing.txt is opened
// THEN the file load is Failed with the git error text
#[tokio::test]
async fn missing_file_fails_with_the_git_error() {
    let fixture = sidebar_repo();
    let root = TempDir::new().unwrap();
    let core = Core::start(config(root.path())).unwrap();
    open(&core, fixture.path()).await;
    let review = review_where(&core, |review| review.target == Target::WorkingTree).await;

    assert_eq!(
        opened(&core, review.review_id, "missing.txt").await,
        FileLoad::Failed("git: fatal: path 'missing.txt' does not exist in 'HEAD'".into())
    );
    core.shutdown();
}

// GIVEN repo_with_changes(), whose worktree holds the nested repository nested/
// WHEN ListFiles is sent for its WorkingTree review
// THEN the listing is Ready
// AND no path ends with "/" and none starts with "nested"
#[tokio::test]
async fn nested_repository_is_not_listed_as_a_file() {
    let fixture = repo_with_changes();
    let root = TempDir::new().unwrap();
    let core = Core::start(config(root.path())).unwrap();
    open(&core, fixture.path()).await;
    let review = review_where(&core, |review| review.target == Target::WorkingTree).await;

    let paths = listed(&core, review.review_id).await;
    assert!(!paths.is_empty());
    assert!(paths.iter().all(|path| !path.ends_with('/')));
    assert!(paths.iter().all(|path| !path.starts_with("nested")));
    core.shutdown();
}

// AC 14: the listing comes in tree order, folders first, names ignoring case.
// GIVEN sidebar_repo() opened on its WorkingTree review
// WHEN ListFiles is sent for that review
// THEN the listing is Ready with the paths in the order docs/guide/intro.md, notes/todo.txt,
// src/a/x.rs, src/a/y.rs, src/b.rs, src/c.rs, big.txt, logo.png, README.md
#[tokio::test]
async fn listing_keeps_the_core_order() {
    let fixture = sidebar_repo();
    let root = TempDir::new().unwrap();
    let core = Core::start(config(root.path())).unwrap();
    open(&core, fixture.path()).await;
    let working = review_where(&core, |review| review.target == Target::WorkingTree).await;
    let review_id = working.review_id;

    core.send(UiMsg::ListFiles(review_id));
    let review = review_where(&core, move |review| {
        review.review_id == review_id && matches!(review.listing, Listing::Ready(_))
    })
    .await;

    let Listing::Ready(paths) = &review.listing else {
        unreachable!()
    };
    assert_eq!(
        paths
            .iter()
            .map(|path| path.to_string())
            .collect::<Vec<_>>(),
        [
            "docs/guide/intro.md",
            "notes/todo.txt",
            "src/a/x.rs",
            "src/a/y.rs",
            "src/b.rs",
            "src/c.rs",
            "big.txt",
            "logo.png",
            "README.md",
        ]
    );
    core.shutdown();
}

// AC 54
// GIVEN sidebar_repo() opened, and its root commit "Base"
// WHEN the review of that commit is opened
// THEN its files are docs/guide/intro.md, src/a/x.rs, src/a/y.rs, src/b.rs, big.txt, logo.png, README.md
#[tokio::test]
async fn commit_files_come_in_tree_order() {
    let fixture = sidebar_repo();
    let root = TempDir::new().unwrap();
    let core = Core::start(config(root.path())).unwrap();
    let project_id = open(&core, fixture.path()).await;
    let working = review_where(&core, |review| review.target == Target::WorkingTree).await;
    let base = working
        .commits
        .iter()
        .find(|commit| &*commit.subject == "Base")
        .unwrap();
    let target = Target::Commit {
        sha: base.sha.clone(),
    };

    core.send(UiMsg::OpenReview(project_id, target.clone()));

    let review = review_where(&core, |review| review.target == target).await;
    assert_eq!(
        review
            .files
            .iter()
            .map(|file| &*file.new_path)
            .collect::<Vec<_>>(),
        [
            "docs/guide/intro.md",
            "src/a/x.rs",
            "src/a/y.rs",
            "src/b.rs",
            "big.txt",
            "logo.png",
            "README.md",
        ]
    );
    core.shutdown();
}
