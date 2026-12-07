use gpui_kit::TestAppContext;
use rever_core::{Core, CoreConfig, Settings};
use tempfile::TempDir;

fn dirs() -> (TempDir, CoreConfig) {
    let root = TempDir::new().unwrap();
    let config = CoreConfig {
        config_dir: root.path().join("config"),
        state_dir: root.path().join("state"),
    };
    (root, config)
}

// GIVEN a core started on empty temp dirs
// WHEN the state is read
// THEN the settings are the defaults
// WHEN the core shuts down
// THEN the state receiver's changed() returns an error
#[gpui_kit::test]
async fn core_publishes_settings_and_shuts_down(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (_root, config) = dirs();
    let core = Core::start(config).unwrap();
    let mut state = core.state();
    assert_eq!(*state.borrow().settings, Settings::default());

    core.shutdown();
    assert!(state.changed().await.is_err());
}

// GIVEN a core started on empty temp dirs
// WHEN the core shuts down at once
// THEN the state receiver's changed() returns an error
#[gpui_kit::test]
async fn shutdown_right_after_start_joins_cleanly(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (_root, config) = dirs();
    let core = Core::start(config).unwrap();
    core.shutdown();
    assert!(core.state().changed().await.is_err());
}
