use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use rever_core::{
    Anchor, Core, CoreConfig, DraftInput, LineRef, LineSide, Load, ProjectId, ProjectLoad, Review,
    Source, State, Stored, Target, UiMsg,
};
use rever_testkit::sidebar_repo;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::time::{sleep, timeout};

const WAIT_SECS: u64 = 10;
const SETTLE_MS: u64 = 200;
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

async fn loaded_worktree(core: &Core, path: &Path) -> Arc<Review> {
    open(core, path).await;
    review_where(core, |review| {
        review.target == Target::WorkingTree && review.stored == Stored::Loaded
    })
    .await
}

async fn saved_mark(root: &Path, fixture: &Path) -> String {
    let core = Core::start(config(root)).unwrap();
    let review = loaded_worktree(&core, fixture).await;
    core.send(UiMsg::MarkViewed(
        review.review_id,
        "README.md".into(),
        true,
    ));
    review_where(&core, |review| review.viewed.contains_key("README.md")).await;
    let repo = repo_path(&core.state().borrow().clone());
    core.shutdown();
    repo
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

fn review_files(state_dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(state_dir.join("reviews"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect()
}

fn json_file(state_dir: &Path) -> PathBuf {
    review_files(state_dir)
        .into_iter()
        .find(|path| path.extension().is_some_and(|ext| ext == "json"))
        .unwrap()
}

fn bad_file(state_dir: &Path, extension: &str) -> PathBuf {
    review_files(state_dir)
        .into_iter()
        .find(|path| path.extension().is_some_and(|ext| ext == extension))
        .unwrap()
}

fn saved(state_dir: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(json_file(state_dir)).unwrap()).unwrap()
}

fn saved_bodies(state_dir: &Path) -> Vec<String> {
    saved(state_dir)["drafts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|draft| draft["body"].as_str().unwrap().to_string())
        .collect()
}

async fn settle() {
    sleep(Duration::from_millis(SETTLE_MS)).await;
}

fn readme_anchor() -> Anchor {
    Anchor::Line {
        path: "README.md".into(),
        start: LineRef {
            side: LineSide::New,
            line: 2,
        },
        end: LineRef {
            side: LineSide::New,
            line: 2,
        },
    }
}

fn readme_draft(body: &str) -> DraftInput {
    DraftInput {
        draft_id: None,
        anchor: readme_anchor(),
        quote: "+more".into(),
        body: body.into(),
        at: None,
    }
}

// AC 13: a draft is in the file when the core shuts down at once.
// GIVEN sidebar_repo() opened on its WorkingTree review, its state read
// WHEN a draft on README.md new line 2 is saved, and the core shuts down at once
// THEN the file's drafts are the JSON of that draft, with the quote "+more" and the body "Why?"
// AND no draft has a draft_id key
#[tokio::test]
async fn a_draft_is_written_before_shutdown() {
    let fixture = sidebar_repo();
    let root = TempDir::new().unwrap();
    let state_dir = root.path().join("state");
    let core = Core::start(config(root.path())).unwrap();
    let review = loaded_worktree(&core, fixture.path()).await;

    core.send(UiMsg::SaveDraft(review.review_id, readme_draft("Why?")));
    core.shutdown();

    let value = saved(&state_dir);
    assert_eq!(
        value["drafts"],
        json!([{
            "anchor": {"line": {
                "path": "README.md",
                "start": {"side": "new", "line": 2},
                "end": {"side": "new", "line": 2},
            }},
            "quote": "+more",
            "body": "Why?",
        }])
    );
    assert!(value["drafts"][0].get("draft_id").is_none());
}

// AC 14: a draft is loaded again after a restart.
// GIVEN a draft on README.md new line 2, saved and shut down
// WHEN a new core opens the fixture on the same dirs
// THEN the review holds one draft with the same anchor, the quote "+more" and the body "Why?"
#[tokio::test]
async fn a_draft_is_loaded_after_a_restart() {
    let fixture = sidebar_repo();
    let root = TempDir::new().unwrap();
    let core = Core::start(config(root.path())).unwrap();
    let review = loaded_worktree(&core, fixture.path()).await;
    core.send(UiMsg::SaveDraft(review.review_id, readme_draft("Why?")));
    review_where(&core, |review| !review.drafts.is_empty()).await;
    core.shutdown();

    let core = Core::start(config(root.path())).unwrap();
    let review = loaded_worktree(&core, fixture.path()).await;
    review_where(&core, |review| !review.drafts.is_empty()).await;
    assert_eq!(review.drafts.len(), 1);
    assert_eq!(review.drafts[0].anchor, readme_anchor());
    assert_eq!(&*review.drafts[0].quote, "+more");
    assert_eq!(&*review.drafts[0].body, "Why?");
    core.shutdown();
}

// AC 15: a mark and a draft saved in turn keep each other.
// GIVEN README.md marked, then a draft saved, then README.md unmarked
// WHEN the core shuts down
// THEN the file holds the draft
// AND viewed is empty
#[tokio::test]
async fn a_mark_and_a_draft_saved_in_turn_keep_each_other() {
    let fixture = sidebar_repo();
    let root = TempDir::new().unwrap();
    let state_dir = root.path().join("state");
    let core = Core::start(config(root.path())).unwrap();
    let review = loaded_worktree(&core, fixture.path()).await;

    core.send(UiMsg::MarkViewed(
        review.review_id,
        "README.md".into(),
        true,
    ));
    review_where(&core, |review| review.viewed.contains_key("README.md")).await;
    core.send(UiMsg::SaveDraft(review.review_id, readme_draft("Why?")));
    review_where(&core, |review| !review.drafts.is_empty()).await;
    core.send(UiMsg::MarkViewed(
        review.review_id,
        "README.md".into(),
        false,
    ));
    review_where(&core, |review| review.viewed.is_empty()).await;
    core.shutdown();

    assert_eq!(saved_bodies(&state_dir), ["Why?"]);
    assert_eq!(saved(&state_dir)["viewed"], json!({}));
}

// AC 15: a mark and a draft saved in reverse keep each other.
// GIVEN README.md unmarked, then a draft saved, then README.md marked
// WHEN the core shuts down
// THEN the file holds the draft
// AND viewed holds README.md at its blob
#[tokio::test]
async fn a_mark_and_a_draft_saved_in_reverse_keep_each_other() {
    let fixture = sidebar_repo();
    let root = TempDir::new().unwrap();
    let state_dir = root.path().join("state");
    let core = Core::start(config(root.path())).unwrap();
    let review = loaded_worktree(&core, fixture.path()).await;

    core.send(UiMsg::MarkViewed(
        review.review_id,
        "README.md".into(),
        false,
    ));
    core.send(UiMsg::SaveDraft(review.review_id, readme_draft("Why?")));
    review_where(&core, |review| !review.drafts.is_empty()).await;
    core.send(UiMsg::MarkViewed(
        review.review_id,
        "README.md".into(),
        true,
    ));
    review_where(&core, |review| review.viewed.contains_key("README.md")).await;
    core.shutdown();

    assert_eq!(saved_bodies(&state_dir), ["Why?"]);
    assert_eq!(
        saved(&state_dir)["viewed"],
        json!({ "README.md": SIDEBAR_README_BLOB })
    );
}

// AC 16: a file without drafts loads its marks with no notice and no set-aside file.
// GIVEN README.md marked, the core shut down, and the file rewritten with only repo, target and viewed
// WHEN a new core opens the fixture
// THEN viewed is {"README.md": blob}
// AND drafts are empty
// AND notices are empty
// AND every file in reviews/ is a .json file
#[tokio::test]
async fn a_file_without_drafts_loads_its_marks() {
    let fixture = sidebar_repo();
    let root = TempDir::new().unwrap();
    let state_dir = root.path().join("state");
    let repo = saved_mark(root.path(), fixture.path()).await;
    fs::write(
        json_file(&state_dir),
        json!({"repo": repo, "target": "worktree", "viewed": {"README.md": SIDEBAR_README_BLOB}})
            .to_string(),
    )
    .unwrap();

    let core = Core::start(config(root.path())).unwrap();
    let review = loaded_worktree(&core, fixture.path()).await;
    assert_eq!(review.viewed["README.md"].as_ref(), SIDEBAR_README_BLOB);
    assert!(review.drafts.is_empty());
    assert!(core.state().borrow().notices.is_empty());
    assert!(
        review_files(&state_dir)
            .iter()
            .all(|path| path.extension().is_some_and(|ext| ext == "json"))
    );
    core.shutdown();
}

// AC 17: an unreadable file is set aside with a notice, and the review starts empty.
// GIVEN a saved mark, then the file replaced with "{"
// WHEN a new core opens the fixture
// THEN the file is kept as .bad0 holding "{"
// AND one notice reads "Couldn't read this review's saved comments. The file is kept at {that path}"
// AND viewed is empty
#[tokio::test]
async fn an_unreadable_file_is_set_aside_with_a_notice() {
    let fixture = sidebar_repo();
    let root = TempDir::new().unwrap();
    let state_dir = root.path().join("state");
    saved_mark(root.path(), fixture.path()).await;
    fs::write(json_file(&state_dir), "{").unwrap();

    let core = Core::start(config(root.path())).unwrap();
    let review = loaded_worktree(&core, fixture.path()).await;
    let state = wait_for(&core, |state| !state.notices.is_empty()).await;
    let bad = bad_file(&state_dir, "bad0");

    assert_eq!(fs::read_to_string(&bad).unwrap(), "{");
    assert_eq!(state.notices.len(), 1);
    assert_eq!(
        &*state.notices[0].text,
        format!(
            "Couldn't read this review's saved comments. The file is kept at {}",
            bad.display()
        )
    );
    assert!(review.viewed.is_empty());
    core.shutdown();
}

// AC 18: a second unreadable file is set aside as .bad1, and .bad0 stays.
// GIVEN the file of AC 17 set aside as .bad0, and a mark saved in a new file that is then replaced with "{"
// WHEN a new core opens the fixture
// THEN the new file is kept as .bad1 holding "{"
// AND .bad0 still holds "{"
#[tokio::test]
async fn a_second_unreadable_file_is_set_aside_as_bad1() {
    let fixture = sidebar_repo();
    let root = TempDir::new().unwrap();
    let state_dir = root.path().join("state");
    saved_mark(root.path(), fixture.path()).await;
    fs::write(json_file(&state_dir), "{").unwrap();

    let core = Core::start(config(root.path())).unwrap();
    let review = loaded_worktree(&core, fixture.path()).await;
    core.send(UiMsg::MarkViewed(
        review.review_id,
        "README.md".into(),
        true,
    ));
    review_where(&core, |review| review.viewed.contains_key("README.md")).await;
    core.shutdown();
    fs::write(json_file(&state_dir), "{").unwrap();

    let core = Core::start(config(root.path())).unwrap();
    open(&core, fixture.path()).await;
    wait_for(&core, |state| !state.notices.is_empty()).await;
    core.shutdown();

    assert_eq!(
        fs::read_to_string(bad_file(&state_dir, "bad1")).unwrap(),
        "{"
    );
    assert_eq!(
        fs::read_to_string(bad_file(&state_dir, "bad0")).unwrap(),
        "{"
    );
}

// AC 19: keys from a newer rever survive a mark and a draft.
// GIVEN a saved mark, then "future": 1 added to the file
// WHEN a new core opens the fixture, marks notes/todo.txt, and saves a draft on README.md
// THEN the file still holds "future": 1
#[tokio::test]
async fn keys_from_a_newer_rever_survive_a_mark_and_a_draft() {
    let fixture = sidebar_repo();
    let root = TempDir::new().unwrap();
    let state_dir = root.path().join("state");
    saved_mark(root.path(), fixture.path()).await;
    let path = json_file(&state_dir);
    let mut value: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    value["future"] = json!(1);
    fs::write(&path, value.to_string()).unwrap();

    let core = Core::start(config(root.path())).unwrap();
    let review = loaded_worktree(&core, fixture.path()).await;
    core.send(UiMsg::MarkViewed(
        review.review_id,
        "notes/todo.txt".into(),
        true,
    ));
    review_where(&core, |review| review.viewed.contains_key("notes/todo.txt")).await;
    core.send(UiMsg::SaveDraft(review.review_id, readme_draft("Why?")));
    review_where(&core, |review| !review.drafts.is_empty()).await;
    core.shutdown();

    assert_eq!(saved(&state_dir)["future"], json!(1));
}

// AC 20: one bad draft sets the whole file aside, unchanged.
// GIVEN a file with one good draft and one draft whose anchor is {"reply":{}}
// WHEN a new core opens the fixture
// THEN the file is kept as .bad0 with the same bytes
// AND viewed is empty
// AND drafts are empty
#[tokio::test]
async fn one_bad_draft_sets_the_whole_file_aside() {
    let fixture = sidebar_repo();
    let root = TempDir::new().unwrap();
    let state_dir = root.path().join("state");
    let repo = saved_mark(root.path(), fixture.path()).await;
    let good = json!({
        "anchor": {"line": {
            "path": "README.md",
            "start": {"side": "new", "line": 2},
            "end": {"side": "new", "line": 2},
        }},
        "quote": "+more",
        "body": "Why?",
    });
    let unknown_anchor = json!({"anchor": {"reply": {}}, "quote": "+x", "body": "Y"});
    let bytes = json!({
        "repo": repo,
        "target": "worktree",
        "viewed": {},
        "drafts": [good, unknown_anchor],
    })
    .to_string();
    fs::write(json_file(&state_dir), &bytes).unwrap();

    let core = Core::start(config(root.path())).unwrap();
    let review = loaded_worktree(&core, fixture.path()).await;
    wait_for(&core, |state| !state.notices.is_empty()).await;

    assert_eq!(
        fs::read_to_string(bad_file(&state_dir, "bad0")).unwrap(),
        bytes
    );
    assert!(review.viewed.is_empty());
    assert!(review.drafts.is_empty());
    core.shutdown();
}

// AC 21: a file that names another repo is set aside.
// GIVEN a saved mark, then "repo" changed to "/elsewhere"
// WHEN a new core opens the fixture
// THEN the file is kept as .bad0 with the same bytes
// AND viewed is empty
// AND drafts are empty
#[tokio::test]
async fn a_file_for_another_repo_is_set_aside() {
    let fixture = sidebar_repo();
    let root = TempDir::new().unwrap();
    let state_dir = root.path().join("state");
    saved_mark(root.path(), fixture.path()).await;
    let path = json_file(&state_dir);
    let mut value: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    value["repo"] = json!("/elsewhere");
    let bytes = value.to_string();
    fs::write(&path, &bytes).unwrap();

    let core = Core::start(config(root.path())).unwrap();
    let review = loaded_worktree(&core, fixture.path()).await;
    wait_for(&core, |state| !state.notices.is_empty()).await;

    assert_eq!(
        fs::read_to_string(bad_file(&state_dir, "bad0")).unwrap(),
        bytes
    );
    assert!(review.viewed.is_empty());
    assert!(review.drafts.is_empty());
    core.shutdown();
}

// AC 22: a failed save keeps the drafts in memory, and the next save writes them all.
// GIVEN reviews as a plain file, so the state dir cannot hold a reviews/ folder
// WHEN draft "a" is saved, then reviews is made a folder and draft "b" is saved
// THEN the first save raises a notice starting "Couldn't save drafts: "
// AND "a" is still in state
// AND the file holds "a" and "b"
#[tokio::test]
async fn a_failed_save_keeps_drafts_for_the_next_save() {
    let fixture = sidebar_repo();
    let root = TempDir::new().unwrap();
    let state_dir = root.path().join("state");
    let core = Core::start(config(root.path())).unwrap();
    let review = loaded_worktree(&core, fixture.path()).await;
    fs::create_dir_all(&state_dir).unwrap();
    fs::write(state_dir.join("reviews"), "").unwrap();

    core.send(UiMsg::SaveDraft(review.review_id, readme_draft("a")));
    wait_for(&core, |state| {
        state
            .notices
            .iter()
            .any(|notice| notice.text.starts_with("Couldn't save drafts: "))
    })
    .await;
    let review = review_where(&core, |review| review.drafts.len() == 1).await;
    assert_eq!(&*review.drafts[0].body, "a");

    fs::remove_file(state_dir.join("reviews")).unwrap();
    fs::create_dir(state_dir.join("reviews")).unwrap();
    core.send(UiMsg::SaveDraft(review.review_id, readme_draft("b")));
    review_where(&core, |review| review.drafts.len() == 2).await;
    core.shutdown();

    assert_eq!(saved_bodies(&state_dir), ["a", "b"]);
}

// AC 23: a file that turns unreadable while the core runs is set aside at the next save.
// GIVEN draft "a" saved while the core runs, and the file then replaced with "{"
// WHEN draft "b" is saved
// THEN the file "{" is kept as .bad0
// AND the new file holds "a" and "b"
#[tokio::test]
async fn a_file_that_turns_unreadable_while_running_is_set_aside() {
    let fixture = sidebar_repo();
    let root = TempDir::new().unwrap();
    let state_dir = root.path().join("state");
    let core = Core::start(config(root.path())).unwrap();
    let review = loaded_worktree(&core, fixture.path()).await;

    core.send(UiMsg::SaveDraft(review.review_id, readme_draft("a")));
    review_where(&core, |review| review.drafts.len() == 1).await;
    timeout(Duration::from_secs(WAIT_SECS), async {
        while !state_dir.join("reviews").exists()
            || !review_files(&state_dir)
                .iter()
                .any(|path| path.extension().is_some_and(|ext| ext == "json"))
        {
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    fs::write(json_file(&state_dir), "{").unwrap();

    core.send(UiMsg::SaveDraft(review.review_id, readme_draft("b")));
    review_where(&core, |review| review.drafts.len() == 2).await;
    core.shutdown();

    assert_eq!(
        fs::read_to_string(bad_file(&state_dir, "bad0")).unwrap(),
        "{"
    );
    assert_eq!(saved_bodies(&state_dir), ["a", "b"]);
}

// AC 24: Export writes its text to the chosen path.
// GIVEN a running core
// WHEN Export is sent with a scratch path and the text "# Review\n"
// THEN the file holds exactly "# Review\n"
#[tokio::test]
async fn export_writes_the_text_to_the_chosen_path() {
    let root = TempDir::new().unwrap();
    let path = root.path().join("review.md");
    let core = Core::start(config(root.path())).unwrap();

    core.send(UiMsg::Export(path.clone(), "# Review\n".into()));
    settle().await;
    core.shutdown();

    assert_eq!(fs::read_to_string(&path).unwrap(), "# Review\n");
}

// AC 24: Export into a missing folder raises a notice.
// GIVEN a running core
// WHEN Export is sent with a path in a folder that does not exist
// THEN one notice starts with "Couldn't save review.md: "
#[tokio::test]
async fn export_into_a_missing_folder_raises_a_notice() {
    let root = TempDir::new().unwrap();
    let core = Core::start(config(root.path())).unwrap();

    core.send(UiMsg::Export(
        root.path().join("missing").join("review.md"),
        "text".into(),
    ));
    let state = wait_for(&core, |state| !state.notices.is_empty()).await;

    assert_eq!(state.notices.len(), 1);
    assert!(
        state.notices[0]
            .text
            .starts_with("Couldn't save review.md: ")
    );
    core.shutdown();
}
