use std::{fs, path::Path, time::Duration};

use rever_core::{
    Core, CoreConfig, DiffView, NoticeSource, Setting, Settings, State, Theme, UiMsg,
};
use tempfile::TempDir;
use tokio::time::timeout;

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

fn settings_file(config: &CoreConfig, text: &str) {
    fs::create_dir_all(&config.config_dir).unwrap();
    fs::write(config.config_dir.join("settings.toml"), text).unwrap();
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

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

// GIVEN settings.toml containing "theme = \n"
// WHEN the core starts
// THEN the settings are the defaults
// AND exactly one settings notice says "settings.toml line 1: ..."
#[test]
fn broken_file_keeps_defaults_with_a_notice() {
    let (_root, config) = dirs();
    settings_file(&config, "theme = \n");

    let core = Core::start(config).unwrap();

    let state = core.state().borrow().clone();
    assert_eq!(*state.settings, Settings::default());
    assert_eq!(state.notices.len(), 1);
    assert_eq!(state.notices[0].source, NoticeSource::Settings);
    assert!(state.notices[0].text.starts_with("settings.toml line 1: "));
    core.shutdown();
}

// GIVEN settings.toml with a header comment, a trailing comment and a font size
// WHEN the theme is set to light
// AND the core shuts down
// THEN only the theme value changed in the file
#[test]
fn set_setting_keeps_comments() {
    let (_root, config) = dirs();
    let path = config.config_dir.join("settings.toml");
    settings_file(
        &config,
        "# my settings\ntheme = \"dark\" # trailing\nui_font_size = 15\n",
    );
    let core = Core::start(config).unwrap();

    core.send(UiMsg::SetSetting(Setting::Theme(Theme::Light)));
    core.shutdown();

    assert_eq!(
        read(&path),
        "# my settings\ntheme = \"light\" # trailing\nui_font_size = 15\n"
    );
}

// GIVEN no config dir
// WHEN the UI font size is set to 16
// AND the core shuts down
// THEN settings.toml is exactly "ui_font_size = 16\n"
#[test]
fn set_setting_creates_missing_file() {
    let (_root, config) = dirs();
    let path = config.config_dir.join("settings.toml");
    let core = Core::start(config).unwrap();

    core.send(UiMsg::SetSetting(Setting::UiFontSize(16)));
    core.shutdown();

    assert_eq!(read(&path), "ui_font_size = 16\n");
}

// AC 3
// GIVEN settings.toml containing "theme = \"dark\"\n"
// WHEN the theme is set to system
// AND the core shuts down
// THEN settings.toml is exactly "theme = \"system\"\n"
#[test]
fn set_theme_system_writes_system() {
    let (_root, config) = dirs();
    let path = config.config_dir.join("settings.toml");
    settings_file(&config, "theme = \"dark\"\n");
    let core = Core::start(config).unwrap();

    core.send(UiMsg::SetSetting(Setting::Theme(Theme::System)));
    core.shutdown();

    assert_eq!(read(&path), "theme = \"system\"\n");
}

// AC 4
// GIVEN no config dir
// WHEN the code font is set to "JetBrains Mono"
// AND the core shuts down
// THEN settings.toml is exactly "code_font = \"JetBrains Mono\"\n"
#[test]
fn set_code_font_creates_missing_file() {
    let (_root, config) = dirs();
    let path = config.config_dir.join("settings.toml");
    let core = Core::start(config).unwrap();

    core.send(UiMsg::SetSetting(Setting::CodeFont(
        "JetBrains Mono".to_string(),
    )));
    core.shutdown();

    assert_eq!(read(&path), "code_font = \"JetBrains Mono\"\n");
}

// GIVEN no settings file
// WHEN the theme is set to dark, which is the default
// AND the core shuts down
// THEN no settings.toml exists
// Superseded 2026-12-23 (E27, Changed): WHEN the theme is set to system, which is the default
#[test]
fn set_same_value_writes_nothing() {
    let (_root, config) = dirs();
    let path = config.config_dir.join("settings.toml");
    let core = Core::start(config).unwrap();

    core.send(UiMsg::SetSetting(Setting::Theme(Theme::System)));
    core.shutdown();

    assert!(!path.exists());
}

// GIVEN settings.toml containing "theme = \n"
// WHEN the theme is set to light
// AND the core shuts down
// THEN the file bytes are unchanged
#[test]
fn write_leaves_a_broken_file_alone() {
    let (_root, config) = dirs();
    let path = config.config_dir.join("settings.toml");
    settings_file(&config, "theme = \n");
    let core = Core::start(config).unwrap();

    core.send(UiMsg::SetSetting(Setting::Theme(Theme::Light)));
    core.shutdown();

    assert_eq!(read(&path), "theme = \n");
}

// GIVEN a started core with no file
// WHEN the file is written with theme light
// AND ReloadSettings is sent
// THEN the state reaches theme light
#[tokio::test]
async fn reload_reads_hand_edits() {
    let (_root, config) = dirs();
    let config_dir = config.config_dir.clone();
    let core = Core::start(config).unwrap();

    fs::create_dir_all(&config_dir).unwrap();
    fs::write(config_dir.join("settings.toml"), "theme = \"light\"\n").unwrap();
    core.send(UiMsg::ReloadSettings);

    wait_for(&core, |state| state.settings.theme == Theme::Light).await;
    core.shutdown();
}

// GIVEN a core started on a broken file
// WHEN the file is fixed to theme light
// AND ReloadSettings is sent
// THEN the notices become empty
// AND the theme is light
#[tokio::test]
async fn fixing_the_file_clears_the_notice() {
    let (_root, config) = dirs();
    settings_file(&config, "theme = \n");
    let path = config.config_dir.join("settings.toml");
    let core = Core::start(config).unwrap();

    fs::write(path, "theme = \"light\"\n").unwrap();
    core.send(UiMsg::ReloadSettings);

    wait_for(&core, |state| {
        state.notices.is_empty() && state.settings.theme == Theme::Light
    })
    .await;
    core.shutdown();
}

// GIVEN settings.toml is a symlink to other.toml
// WHEN the theme is set to light
// AND the core shuts down
// THEN other.toml holds theme = "light"
// AND settings.toml is still a symlink
#[cfg(unix)]
#[test]
fn writes_through_a_symlink() {
    let (_root, config) = dirs();
    fs::create_dir_all(&config.config_dir).unwrap();
    let link = config.config_dir.join("settings.toml");
    let other = config.config_dir.join("other.toml");
    fs::write(&other, "").unwrap();
    std::os::unix::fs::symlink(&other, &link).unwrap();
    let core = Core::start(config).unwrap();

    core.send(UiMsg::SetSetting(Setting::Theme(Theme::Light)));
    core.shutdown();

    assert_eq!(read(&other), "theme = \"light\"\n");
    assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
}

// GIVEN settings.toml containing "single_key_shortcuts = false\n"
// WHEN the core starts
// THEN single key shortcuts are off
// AND no notices are shown
#[test]
fn single_key_shortcuts_read_from_settings() {
    let (_root, config) = dirs();
    settings_file(&config, "single_key_shortcuts = false\n");

    let core = Core::start(config).unwrap();

    let state = core.state().borrow().clone();
    assert!(!state.settings.single_key_shortcuts);
    assert!(state.notices.is_empty());
    core.shutdown();
}

// GIVEN settings.toml with status_bar false, diff_view split, hide_whitespace true, context_lines 5 and collapse_generated false
// WHEN the core starts
// THEN those five values are in the settings
// AND no notice is shown
#[test]
fn new_keys_load() {
    let (_root, config) = dirs();
    settings_file(
        &config,
        "status_bar = false\ndiff_view = \"split\"\nhide_whitespace = true\ncontext_lines = 5\ncollapse_generated = false\n",
    );

    let core = Core::start(config).unwrap();

    let state = core.state().borrow().clone();
    assert_eq!(
        *state.settings,
        Settings {
            status_bar: false,
            diff_view: DiffView::Split,
            hide_whitespace: true,
            context_lines: CONTEXT_LINES,
            collapse_generated: false,
            ..Settings::default()
        }
    );
    assert!(state.notices.is_empty());
    core.shutdown();
}

// GIVEN settings.toml containing "# mine\ndiff_view = \"unified\" # keep\n"
// WHEN diff view is set to split
// AND context lines are set to 5
// AND status bar is set to false
// AND the core shuts down
// THEN settings.toml is "# mine\ndiff_view = \"split\" # keep\ncontext_lines = 5\nstatus_bar = false\n"
#[test]
fn new_keys_write_in_place() {
    let (_root, config) = dirs();
    let path = config.config_dir.join("settings.toml");
    settings_file(&config, "# mine\ndiff_view = \"unified\" # keep\n");
    let core = Core::start(config).unwrap();

    core.send(UiMsg::SetSetting(Setting::DiffView(DiffView::Split)));
    core.send(UiMsg::SetSetting(Setting::ContextLines(CONTEXT_LINES)));
    core.send(UiMsg::SetSetting(Setting::StatusBar(false)));
    core.shutdown();

    assert_eq!(
        read(&path),
        "# mine\ndiff_view = \"split\" # keep\ncontext_lines = 5\nstatus_bar = false\n"
    );
}
