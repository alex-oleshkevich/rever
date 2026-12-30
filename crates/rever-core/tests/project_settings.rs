use std::{fs, path::Path, time::Duration};

use rever_core::{Core, CoreConfig, DiffView, NoticeSource, Setting, SettingKey, State, UiMsg};
use tempfile::TempDir;
use tokio::time::timeout;

const WAIT_SECS: u64 = 10;
const CONTEXT_LINES: u16 = 5;

fn dirs() -> (TempDir, CoreConfig) {
    let root = TempDir::new().unwrap();
    let config = CoreConfig {
        config_dir: root.path().join("config"),
        state_dir: root.path().join("state"),
        search_path: None,
        home_dir: None,
        visual: None,
        editor: None,
        keyring: None,
        ssh: rever_core::SshConfig::default(),
    };
    (root, config)
}

fn config_again(config: &CoreConfig) -> CoreConfig {
    CoreConfig {
        config_dir: config.config_dir.clone(),
        state_dir: config.state_dir.clone(),
        search_path: None,
        home_dir: None,
        visual: None,
        editor: None,
        keyring: None,
        ssh: rever_core::SshConfig::default(),
    }
}

async fn wait_for(core: &Core, condition: impl Fn(&State) -> bool) {
    let mut state = core.state();
    timeout(
        Duration::from_secs(WAIT_SECS),
        state.wait_for(|state| condition(state)),
    )
    .await
    .unwrap()
    .unwrap();
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

// GIVEN empty config and state dirs
// WHEN diff view is set to split for "/repo"
// AND the core shuts down
// AND a new core starts on the same dirs
// THEN project-settings.json is {"/repo":[{"diff_view":"split"}]}
// AND the new core has diff view split for "/repo"
#[test]
fn project_settings_survive_restart() {
    let (_root, config) = dirs();
    let path = config.state_dir.join("project-settings.json");
    let again = config_again(&config);
    let core = Core::start(config).unwrap();

    core.send(UiMsg::SetProjectSetting(
        "/repo".into(),
        Setting::DiffView(DiffView::Split),
    ));
    core.shutdown();

    assert_eq!(read(&path), r#"{"/repo":[{"diff_view":"split"}]}"#);
    let core = Core::start(again).unwrap();
    let state = core.state().borrow().clone();
    assert_eq!(
        state.project_settings["/repo"],
        vec![Setting::DiffView(DiffView::Split)]
    );
    core.shutdown();
}

// GIVEN diff view split saved for "/repo" and a core restarted on the same dirs
// WHEN diff view is reset for "/repo"
// AND the core shuts down
// THEN project-settings.json is {}
#[test]
fn reset_writes_an_empty_map() {
    let (_root, config) = dirs();
    let path = config.state_dir.join("project-settings.json");
    let again = config_again(&config);
    let core = Core::start(config).unwrap();
    core.send(UiMsg::SetProjectSetting(
        "/repo".into(),
        Setting::DiffView(DiffView::Split),
    ));
    core.shutdown();

    let core = Core::start(again).unwrap();
    core.send(UiMsg::ResetProjectSetting(
        "/repo".into(),
        SettingKey::DiffView,
    ));
    core.shutdown();

    assert_eq!(read(&path), "{}");
}

// GIVEN project-settings.json holding "not json"
// WHEN the core starts
// THEN the start succeeds
// AND the project settings are empty
// AND no notice is shown
#[test]
fn broken_project_settings_give_none() {
    let (_root, config) = dirs();
    fs::create_dir_all(&config.state_dir).unwrap();
    fs::write(config.state_dir.join("project-settings.json"), "not json").unwrap();

    let core = Core::start(config).unwrap();

    let state = core.state().borrow().clone();
    assert!(state.project_settings.is_empty());
    assert!(state.notices.is_empty());
    core.shutdown();
}

// GIVEN a directory at project-settings.json in the state dir
// WHEN diff view is set to split for "/repo"
// THEN within 10 s one action notice says "Couldn't save project settings: ..."
#[tokio::test]
async fn project_settings_write_failure_shows_a_notice() {
    let (_root, config) = dirs();
    fs::create_dir_all(config.state_dir.join("project-settings.json")).unwrap();
    let core = Core::start(config).unwrap();

    core.send(UiMsg::SetProjectSetting(
        "/repo".into(),
        Setting::DiffView(DiffView::Split),
    ));

    wait_for(&core, |state| {
        state
            .notices
            .iter()
            .any(|notice| notice.source == NoticeSource::Action)
    })
    .await;
    let state = core.state().borrow().clone();
    assert_eq!(state.notices.len(), 1);
    assert!(
        state.notices[0]
            .text
            .starts_with("Couldn't save project settings: ")
    );
    core.shutdown();
}

// GIVEN project-settings.json with an unknown entry under "/a" and a known entry under "/b"
// WHEN the core starts
// THEN "/a" holds diff view split
// AND "/b" holds context lines 5
#[test]
fn unknown_entry_keeps_the_rest() {
    let (_root, config) = dirs();
    fs::create_dir_all(&config.state_dir).unwrap();
    fs::write(
        config.state_dir.join("project-settings.json"),
        r#"{"/a":[{"diff_view":"split"},{"future_key":1}],"/b":[{"context_lines":5}]}"#,
    )
    .unwrap();

    let core = Core::start(config).unwrap();

    let state = core.state().borrow().clone();
    assert_eq!(
        state.project_settings["/a"],
        vec![Setting::DiffView(DiffView::Split)]
    );
    assert_eq!(
        state.project_settings["/b"],
        vec![Setting::ContextLines(CONTEXT_LINES)]
    );
    core.shutdown();
}
