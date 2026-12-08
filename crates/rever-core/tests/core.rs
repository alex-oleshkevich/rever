use std::{path::PathBuf, time::Duration};

use rever_core::{Core, CoreConfig, Settings, StartError};
use tempfile::TempDir;
use tokio::time::timeout;

fn dirs() -> (TempDir, CoreConfig) {
    let root = TempDir::new().unwrap();
    let config = CoreConfig {
        config_dir: root.path().join("config"),
        state_dir: root.path().join("state"),
        search_path: None,
        home_dir: None,
    };
    (root, config)
}

fn config_again(config: &CoreConfig) -> CoreConfig {
    CoreConfig {
        config_dir: config.config_dir.clone(),
        state_dir: config.state_dir.clone(),
        search_path: None,
        home_dir: None,
    }
}

// GIVEN empty config and state dirs
// WHEN the core starts
// THEN the settings are the defaults
// AND there are no notices
// AND rever.lock exists in the state dir
// AND settings.toml was not created
#[test]
fn starts_with_defaults_when_no_file() {
    let (_root, config) = dirs();
    let state_dir = config.state_dir.clone();
    let config_dir = config.config_dir.clone();

    let core = Core::start(config).unwrap();

    let state = core.state().borrow().clone();
    assert_eq!(*state.settings, Settings::default());
    assert!(state.notices.is_empty());
    assert!(state_dir.join("rever.lock").exists());
    assert!(!config_dir.join("settings.toml").exists());
    core.shutdown();
}

// GIVEN a running core
// WHEN the core starts again with the same dirs
// THEN it is refused naming the lock path
// AND after shutdown a third start succeeds
#[test]
fn second_start_is_refused_until_shutdown() {
    let (_root, config) = dirs();
    let lock_path: PathBuf = config.state_dir.join("rever.lock");
    let core = Core::start(config_again(&config)).unwrap();

    let refused = Core::start(config_again(&config)).err().unwrap();

    assert!(matches!(&refused, StartError::AlreadyRunning(path) if *path == lock_path));
    assert_eq!(
        refused.to_string(),
        format!(
            "another rever is already running (lock held on {})",
            lock_path.display()
        )
    );

    core.shutdown();
    let third = Core::start(config).unwrap();
    third.shutdown();
}

// Receivers learn the core is gone.
// WHEN the core shuts down
// THEN a state receiver's changed() returns an error
// AND shutting down again is fine
#[tokio::test]
async fn shutdown_closes_state() {
    let (_root, config) = dirs();
    let core = Core::start(config).unwrap();
    let mut state = core.state();

    core.shutdown();
    core.shutdown();

    let closed = timeout(Duration::from_secs(10), state.changed())
        .await
        .unwrap();
    assert!(closed.is_err());
}
