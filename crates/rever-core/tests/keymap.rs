use std::{fs, path::Path, time::Duration};

use rever_core::{Binding, Core, CoreConfig, NoticeSource, State, UiMsg};
use tempfile::TempDir;
use tokio::time::timeout;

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

fn keymap_file(config_dir: &Path, text: &str) {
    fs::create_dir_all(config_dir).unwrap();
    fs::write(config_dir.join("keymap.toml"), text).unwrap();
}

async fn wait_for(core: &Core, condition: impl Fn(&State) -> bool) {
    let mut state = core.state();
    timeout(
        Duration::from_secs(10),
        state.wait_for(|state| condition(state)),
    )
    .await
    .unwrap()
    .unwrap();
}

fn binding(context: &str, keystrokes: &str, action: &str) -> Binding {
    Binding {
        context: context.into(),
        keystrokes: keystrokes.into(),
        action: action.into(),
    }
}

// GIVEN no keymap.toml in the config dir
// WHEN the core starts
// THEN the keymap is empty
// AND no notices are shown
#[test]
fn no_keymap_file_gives_no_bindings() {
    let (_root, config) = dirs();

    let core = Core::start(config).unwrap();

    let state = core.state().borrow().clone();
    assert!(state.keymap.is_empty());
    assert!(state.notices.is_empty());
    core.shutdown();
}

// GIVEN keymap.toml with a Workspace table binding ctrl-alt-b to rever::ToggleSidebar
// AND a "Workspace && !Input" table binding ? to rever::ShowKeyboardShortcuts
// WHEN the core starts
// THEN the keymap is those two bindings, in table order
// AND no notices are shown
#[test]
fn keymap_file_is_read_at_start() {
    let (_root, config) = dirs();
    keymap_file(
        &config.config_dir,
        "[Workspace]\n\"ctrl-alt-b\" = \"rever::ToggleSidebar\"\n\n[\"Workspace && !Input\"]\n\"?\" = \"rever::ShowKeyboardShortcuts\"\n",
    );

    let core = Core::start(config).unwrap();

    let state = core.state().borrow().clone();
    assert_eq!(
        *state.keymap,
        [
            binding("Workspace", "ctrl-alt-b", "rever::ToggleSidebar"),
            binding("Workspace && !Input", "?", "rever::ShowKeyboardShortcuts"),
        ]
    );
    assert!(state.notices.is_empty());
    core.shutdown();
}

// GIVEN keymap.toml containing "[Workspace\n"
// WHEN the core starts
// THEN the keymap is empty
// AND exactly one keymap notice says "keymap.toml line 1: ..."
#[test]
fn broken_keymap_shows_a_notice() {
    let (_root, config) = dirs();
    keymap_file(&config.config_dir, "[Workspace\n");

    let core = Core::start(config).unwrap();

    let state = core.state().borrow().clone();
    assert!(state.keymap.is_empty());
    assert_eq!(state.notices.len(), 1);
    assert_eq!(state.notices[0].source, NoticeSource::Keymap);
    assert!(state.notices[0].text.starts_with("keymap.toml line 1: "));
    core.shutdown();
}

// GIVEN keymap.toml containing "[Workspace]\n\"ctrl-b\" = 1\n"
// WHEN the core starts
// THEN exactly one keymap notice says "keymap.toml line 2: ..."
#[test]
fn non_string_action_shows_a_notice() {
    let (_root, config) = dirs();
    keymap_file(&config.config_dir, "[Workspace]\n\"ctrl-b\" = 1\n");

    let core = Core::start(config).unwrap();

    let state = core.state().borrow().clone();
    assert_eq!(state.notices.len(), 1);
    assert_eq!(state.notices[0].source, NoticeSource::Keymap);
    assert!(state.notices[0].text.starts_with("keymap.toml line 2: "));
    core.shutdown();
}

// GIVEN keymap.toml is a directory
// WHEN the core starts
// THEN exactly one keymap notice says "keymap.toml: ..."
#[test]
fn unreadable_keymap_shows_a_notice() {
    let (_root, config) = dirs();
    fs::create_dir_all(config.config_dir.join("keymap.toml")).unwrap();

    let core = Core::start(config).unwrap();

    let state = core.state().borrow().clone();
    assert_eq!(state.notices.len(), 1);
    assert_eq!(state.notices[0].source, NoticeSource::Keymap);
    assert!(state.notices[0].text.starts_with("keymap.toml: "));
    core.shutdown();
}

// GIVEN a started core with no keymap file
// WHEN keymap.toml is written with a Workspace table binding ctrl-alt-b to rever::ToggleSidebar
// AND ReloadKeymap is sent
// THEN the keymap has one binding
#[tokio::test]
async fn reload_reads_the_new_keymap() {
    let (_root, config) = dirs();
    let config_dir = config.config_dir.clone();
    let core = Core::start(config).unwrap();

    keymap_file(
        &config_dir,
        "[Workspace]\n\"ctrl-alt-b\" = \"rever::ToggleSidebar\"\n",
    );
    core.send(UiMsg::ReloadKeymap);

    wait_for(&core, |state| state.keymap.len() == 1).await;
    core.shutdown();
}

// GIVEN a core started on keymap.toml containing "[Workspace\n"
// WHEN the file is replaced with a Workspace table binding ctrl-alt-b and a Workspace && !Input table binding ?
// AND ReloadKeymap is sent
// THEN the notices become empty
// AND the keymap has two bindings
#[tokio::test]
async fn fixed_keymap_clears_the_notice() {
    let (_root, config) = dirs();
    let config_dir = config.config_dir.clone();
    keymap_file(&config_dir, "[Workspace\n");
    let core = Core::start(config).unwrap();

    keymap_file(
        &config_dir,
        "[Workspace]\n\"ctrl-alt-b\" = \"rever::ToggleSidebar\"\n\n[\"Workspace && !Input\"]\n\"?\" = \"rever::ShowKeyboardShortcuts\"\n",
    );
    core.send(UiMsg::ReloadKeymap);

    wait_for(&core, |state| {
        state.notices.is_empty() && state.keymap.len() == 2
    })
    .await;
    core.shutdown();
}
