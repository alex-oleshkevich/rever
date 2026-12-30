use std::{fs, path::Path, sync::Arc, time::Duration};

use rever_core::{Core, CoreConfig, Load, ProjectLoad, Source, State, Target, UiMsg};
#[cfg(unix)]
use rever_testkit::editor_bin;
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

fn open(core: &Core, path: &Path) {
    core.send(UiMsg::OpenProject(Source::Local {
        path: path.to_path_buf(),
    }));
}

fn ready(state: &State) -> bool {
    state
        .projects
        .iter()
        .any(|project| matches!(project.load, ProjectLoad::Ready(_)))
}

fn failed(state: &State) -> bool {
    state
        .projects
        .iter()
        .any(|project| matches!(project.load, ProjectLoad::Failed(_)))
}

fn review_ready(state: &State) -> bool {
    state
        .reviews
        .values()
        .any(|review| review.load == Load::Ready)
}

fn review_failed(state: &State) -> bool {
    state
        .reviews
        .values()
        .any(|review| matches!(review.load, Load::Failed(_)))
}

fn project_failure(state: &State) -> String {
    match &state.projects[0].load {
        ProjectLoad::Failed(text) => text.to_string(),
        other => panic!("expected Failed, got {other:?}"),
    }
}

fn review_failure(state: &State) -> String {
    state
        .reviews
        .values()
        .find_map(|review| match &review.load {
            Load::Failed(text) => Some(text.to_string()),
            _ => None,
        })
        .unwrap()
}

// AC 11: a saved project is listed after a restart, not opened.
// GIVEN a repository opened and ready, then the core shut down
// WHEN the core starts again on the same dirs, with the repository's parent as home
// THEN projects.json is a list of the canonical repository root
// AND there is one project, NotOpened, named ~/<folder>
// AND no review exists
#[cfg(unix)]
#[tokio::test]
async fn saved_project_is_listed_after_restart() {
    let fixture = repo_with_changes();
    let root = TempDir::new().unwrap();
    let core = Core::start(config(root.path())).unwrap();
    open(&core, fixture.path());
    wait_for(&core, ready).await;
    core.shutdown();

    let repo_root = fixture.path().canonicalize().unwrap();
    let saved = fs::read_to_string(root.path().join("state/projects.json")).unwrap();
    let saved: Vec<String> = serde_json::from_str(&saved).unwrap();
    assert_eq!(saved, [repo_root.display().to_string()]);

    let core = Core::start(CoreConfig {
        home_dir: repo_root.parent().map(Path::to_path_buf),
        ..config(root.path())
    })
    .unwrap();
    let state = core.state().borrow().clone();
    assert_eq!(state.projects.len(), 1);
    assert_eq!(state.projects[0].load, ProjectLoad::NotOpened);
    assert_eq!(
        &*state.projects[0].name,
        Path::new("~")
            .join(fixture.path().file_name().unwrap())
            .display()
            .to_string()
    );
    assert!(state.reviews.is_empty());
    core.shutdown();
}

// AC 12: a broken projects.json gives no projects and no notices.
// GIVEN projects.json holding "not json"
// WHEN the core starts
// THEN the core starts without error
// AND there are no projects
// AND there are no notices
#[test]
fn broken_projects_file_gives_no_projects() {
    let root = TempDir::new().unwrap();
    fs::create_dir_all(root.path().join("state")).unwrap();
    fs::write(root.path().join("state/projects.json"), "not json").unwrap();

    let core = Core::start(config(root.path())).unwrap();

    let state = core.state().borrow().clone();
    assert!(state.projects.is_empty());
    assert!(state.notices.is_empty());
    core.shutdown();
}

// AC 13: a folder that does not exist fails with a plain text.
// GIVEN a path under a temp dir that does not exist
// WHEN OpenProject is sent for it
// THEN the project load is Failed("The folder doesn't exist")
#[tokio::test]
async fn missing_folder_fails_in_plain_words() {
    let root = TempDir::new().unwrap();
    let core = Core::start(config(root.path())).unwrap();

    open(&core, &root.path().join("gone"));

    let state = wait_for(&core, failed).await;
    assert_eq!(
        state.projects[0].load,
        ProjectLoad::Failed("The folder doesn't exist".into())
    );
    core.shutdown();
}

// AC 49: a file is no project, and git isn't blamed for it.
// GIVEN a plain file
// WHEN OpenProject is sent for it
// THEN the project load is Failed("The folder doesn't exist")
#[tokio::test]
async fn plain_file_is_no_project() {
    let root = TempDir::new().unwrap();
    let file = root.path().join("notes.txt");
    fs::write(&file, "notes").unwrap();
    let core = Core::start(config(root.path())).unwrap();

    open(&core, &file);

    let state = wait_for(&core, failed).await;
    assert_eq!(project_failure(&state), "The folder doesn't exist");
    core.shutdown();
}

// AC 36: a broken repository inside another one is not the outer one.
// GIVEN repo_with_changes(), whose nested repository has .git/objects renamed to .git/gone
// WHEN OpenProject is sent for the nested repository
// THEN the project load is Failed, with text containing "not a git repository"
// AND no review exists
#[cfg(unix)]
#[tokio::test]
async fn broken_inner_repository_does_not_open_the_outer_one() {
    let fixture = repo_with_changes();
    let inner = fixture.path().join("nested");
    fs::rename(inner.join(".git/objects"), inner.join(".git/gone")).unwrap();
    let root = TempDir::new().unwrap();
    let core = Core::start(config(root.path())).unwrap();

    open(&core, &inner);

    let state = wait_for(&core, failed).await;
    let text = project_failure(&state);
    assert!(text.contains("not a git repository"), "{text}");
    assert!(state.reviews.is_empty());
    core.shutdown();
}

// AC 37: a nested repository that breaks shows none of its outer repository's files.
// GIVEN repo_with_changes(), whose nested repository is opened and its review ready
// WHEN its .git/objects is renamed to .git/gone
// AND OpenReview is sent for its WorkingTree
// THEN the review load is Failed, with text containing "not a git repository"
// AND no file of the outer repository is in files
#[cfg(unix)]
#[tokio::test]
async fn broken_inner_review_shows_no_outer_files() {
    let fixture = repo_with_changes();
    let inner = fixture.path().join("nested");
    let root = TempDir::new().unwrap();
    let core = Core::start(config(root.path())).unwrap();
    open(&core, &inner);
    let state = wait_for(&core, review_ready).await;
    let project_id = state.projects[0].project_id;
    fs::rename(inner.join(".git/objects"), inner.join(".git/gone")).unwrap();

    core.send(UiMsg::OpenReview(project_id, Target::WorkingTree));

    let state = wait_for(&core, review_failed).await;
    let text = review_failure(&state);
    assert!(text.contains("not a git repository"), "{text}");
    let outer = ["fresh.txt", "notes/todo.txt", "renamed.txt"];
    assert!(state.reviews.values().all(|review| {
        review
            .files
            .iter()
            .all(|file| !outer.contains(&&*file.new_path))
    }));
    core.shutdown();
}

// AC 38: a subfolder opens its repository root.
// GIVEN the fixture sidebar_repo()
// WHEN OpenProject is sent for its subfolder docs
// THEN the project is ready
// AND the project's source is the repository root
#[tokio::test]
async fn subfolder_opens_the_repository_root() {
    let fixture = sidebar_repo();
    let root = TempDir::new().unwrap();
    let core = Core::start(config(root.path())).unwrap();

    open(&core, &fixture.path().join("docs"));

    let state = wait_for(&core, ready).await;
    assert_eq!(
        state.projects[0].source,
        Source::Local {
            path: fixture.path().canonicalize().unwrap(),
        }
    );
    core.shutdown();
}

// AC 39: a git program that vanished names its path.
// GIVEN git reached through a symlink in a bin dir, and a repository opened through it, ready
// WHEN the symlink is removed
// AND the repository is opened again
// THEN the project load is Failed
// AND the text starts with "Couldn't run "
// AND the text holds the symlink's path
#[cfg(unix)]
#[tokio::test]
async fn vanished_git_program_names_its_path() {
    let fixture = repo_with_changes();
    let root = TempDir::new().unwrap();
    let bin = editor_bin(&root.path().join("bin"));
    let link = bin.join("git");
    let core = Core::start(CoreConfig {
        search_path: Some(bin.into_os_string()),
        ..config(root.path())
    })
    .unwrap();
    open(&core, fixture.path());
    wait_for(&core, ready).await;
    fs::remove_file(&link).unwrap();

    open(&core, fixture.path());

    let state = wait_for(&core, failed).await;
    let text = project_failure(&state);
    assert!(text.starts_with("Couldn't run "), "{text}");
    assert!(text.contains(&link.display().to_string()), "{text}");
    core.shutdown();
}

// AC 40: a review whose folder was removed fails with the folder text.
// GIVEN a repository opened, its review ready
// WHEN its folder is removed
// AND its WorkingTree review is opened again
// THEN the review load is Failed("The folder doesn't exist")
#[tokio::test]
async fn removed_folder_fails_the_review() {
    let fixture = repo_with_changes();
    let root = TempDir::new().unwrap();
    let core = Core::start(config(root.path())).unwrap();
    open(&core, fixture.path());
    let state = wait_for(&core, ready).await;
    let project_id = state.projects[0].project_id;
    wait_for(&core, review_ready).await;
    fs::remove_dir_all(fixture.path()).unwrap();

    core.send(UiMsg::OpenReview(project_id, Target::WorkingTree));

    let state = wait_for(&core, review_failed).await;
    assert_eq!(review_failure(&state), "The folder doesn't exist");
    core.shutdown();
}
