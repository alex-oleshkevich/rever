use std::{fs, time::Duration};

use rever_core::{Appearance, Core, CoreConfig, Layout, PanelLayout, State, UiMsg, WindowLayout};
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
        Duration::from_secs(10),
        state.wait_for(|state| condition(state)),
    )
    .await
    .unwrap()
    .unwrap();
}

// GIVEN empty config and state dirs
// WHEN the core starts
// THEN the layout is the default
#[test]
fn layout_defaults_when_no_file() {
    let (_root, config) = dirs();

    let core = Core::start(config).unwrap();

    assert_eq!(core.state().borrow().layout, Layout::default());
    core.shutdown();
}

// GIVEN a running core with the default layout
// WHEN SetLayout is sent with a layout that differs in every panel
// AND the core shuts down
// AND a new core starts on the same dirs
// THEN layout.json exists in the state dir
// AND the new core's layout is the sent one
#[tokio::test]
async fn layout_survives_restart() {
    let (_root, config) = dirs();
    let layout_path = config.state_dir.join("layout.json");
    let layout = Layout {
        sidebar: PanelLayout {
            open: false,
            size: 300,
        },
        terminal: PanelLayout {
            open: true,
            size: 200,
        },
        assistant: PanelLayout {
            open: true,
            size: 420,
        },
        window: None,
        appearance: None,
    };
    let core = Core::start(config_again(&config)).unwrap();

    core.send(UiMsg::SetLayout(layout));
    wait_for(&core, |state| state.layout == layout).await;
    core.shutdown();

    assert!(layout_path.exists());
    let again = Core::start(config).unwrap();
    assert_eq!(again.state().borrow().layout, layout);
    again.shutdown();
}

// GIVEN layout.json holding "not json"
// WHEN the core starts
// THEN the core starts without error
// AND the layout is the default
// AND there are no notices
#[test]
fn broken_layout_file_gives_defaults() {
    let (_root, config) = dirs();
    fs::create_dir_all(&config.state_dir).unwrap();
    fs::write(config.state_dir.join("layout.json"), "not json").unwrap();

    let core = Core::start(config).unwrap();

    let state = core.state().borrow().clone();
    assert_eq!(state.layout, Layout::default());
    assert!(state.notices.is_empty());
    core.shutdown();
}

// GIVEN layout.json saved before the window was stored
// WHEN the core starts
// THEN the sidebar is closed at 300 px
// AND the window is not set
#[test]
fn layout_without_window_loads() {
    let (_root, config) = dirs();
    fs::create_dir_all(&config.state_dir).unwrap();
    fs::write(
        config.state_dir.join("layout.json"),
        r#"{"sidebar":{"open":false,"size":300},"terminal":{"open":true,"size":200},"assistant":{"open":false,"size":400}}"#,
    )
    .unwrap();

    let core = Core::start(config).unwrap();

    let state = core.state().borrow().clone();
    assert_eq!(
        state.layout.sidebar,
        PanelLayout {
            open: false,
            size: 300,
        }
    );
    assert_eq!(state.layout.window, None);
    core.shutdown();
}

// AC 6
// GIVEN layout.json saved before the window and the appearance were stored
// WHEN the core starts
// THEN the appearance is not set
// AND the sidebar is closed at 300 px, the terminal open at 200 px, the assistant closed at 400 px
// WHEN SetAppearance(Dark) is sent
// AND the core shuts down
// AND a new core starts on the same dirs
// THEN the new core's appearance is dark
// AND the sizes are the saved ones
#[tokio::test]
async fn appearance_survives_restart_with_old_layout() {
    let (_root, config) = dirs();
    fs::create_dir_all(&config.state_dir).unwrap();
    fs::write(
        config.state_dir.join("layout.json"),
        r#"{"sidebar":{"open":false,"size":300},"terminal":{"open":true,"size":200},"assistant":{"open":false,"size":400}}"#,
    )
    .unwrap();
    let core = Core::start(config_again(&config)).unwrap();

    let state = core.state().borrow().clone();
    assert_eq!(state.layout.appearance, None);
    assert_eq!(state.layout.sidebar.size, 300);
    core.send(UiMsg::SetAppearance(Appearance::Dark));
    wait_for(&core, |state| {
        state.layout.appearance == Some(Appearance::Dark)
    })
    .await;
    core.shutdown();

    let again = Core::start(config).unwrap();
    let state = again.state().borrow().clone();
    assert_eq!(state.layout.appearance, Some(Appearance::Dark));
    assert_eq!(state.layout.sidebar.size, 300);
    assert_eq!(
        state.layout.terminal,
        PanelLayout {
            open: true,
            size: 200,
        }
    );
    assert_eq!(
        state.layout.assistant,
        PanelLayout {
            open: false,
            size: 400,
        }
    );
    again.shutdown();
}

// GIVEN a running core with no window saved
// WHEN SetWindow is sent with x 0, y 0, 1500 by 950, not maximized
// AND the core shuts down
// AND a new core starts on the same dirs
// THEN the new core's window is the sent one
#[tokio::test]
async fn window_survives_restart() {
    let (_root, config) = dirs();
    let window = WindowLayout {
        x: 0,
        y: 0,
        width: 1500,
        height: 950,
        maximized: false,
    };
    let core = Core::start(config_again(&config)).unwrap();

    core.send(UiMsg::SetWindow(window));
    wait_for(&core, |state| state.layout.window == Some(window)).await;
    core.shutdown();

    let again = Core::start(config).unwrap();
    assert_eq!(again.state().borrow().layout.window, Some(window));
    again.shutdown();
}
