#![allow(clippy::disallowed_methods)]

use std::fs;
use std::time::Duration;

use gpui_kit::base::test_support::texts;
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Role, TestAppContext, VisualTestContext, px, size,
};
use rever::workspace::{Workspace, apply_settings, bind_keys, set_system_appearance};
use rever_core::{Appearance, Core, CoreConfig, Settings, Theme};
use rever_ui::{Metrics, Palette};
use tempfile::TempDir;

const PORTAL_WAIT: Duration = Duration::from_secs(1);

const METRICS: Metrics = Metrics {
    title_bar: px(34.),
    status_bar: px(30.),
    panel_head: px(32.),
    control: px(28.),
    window_control_width: px(46.),
    window_min: size(px(800.), px(500.)),
    window_initial: size(px(1280.), px(800.)),
};

async fn harness<R>(
    cx: &mut TestAppContext,
    settings: Option<&str>,
    keymap: Option<&str>,
    receiver: fn(&Core) -> R,
) -> (TempDir, AnyWindowHandle, R) {
    harness_with_layout(cx, settings, keymap, None, receiver).await
}

async fn harness_with_layout<R>(
    cx: &mut TestAppContext,
    settings: Option<&str>,
    keymap: Option<&str>,
    layout: Option<&str>,
    receiver: fn(&Core) -> R,
) -> (TempDir, AnyWindowHandle, R) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        rever_ui::init(METRICS, cx);
        apply_settings(&Settings::default(), cx);
        bind_keys(cx);
    });

    let root = TempDir::new().unwrap();
    let config = CoreConfig {
        config_dir: root.path().join("config"),
        state_dir: root.path().join("state"),
        search_path: std::env::var_os("PATH"),
        home_dir: None,
        visual: None,
        editor: None,
        keyring: None,
        ssh: rever_core::SshConfig::default(),
    };
    fs::create_dir_all(&config.config_dir).unwrap();
    if let Some(text) = settings {
        fs::write(config.config_dir.join("settings.toml"), text).unwrap();
    }
    if let Some(text) = keymap {
        fs::write(config.config_dir.join("keymap.toml"), text).unwrap();
    }
    if let Some(text) = layout {
        fs::create_dir_all(&config.state_dir).unwrap();
        fs::write(config.state_dir.join("layout.json"), text).unwrap();
    }
    let core = Core::start(config).unwrap();
    let state = receiver(&core);

    let (window, _) = cx
        .update(|cx| {
            let options = rever_ui::window_options("rever", "rever", cx);
            gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| Workspace::new(core, window, cx))
            })
        })
        .await
        .unwrap();
    settle(cx, window);

    (root, window, state)
}

fn config_dir(root: &TempDir) -> std::path::PathBuf {
    root.path().join("config")
}

fn settle(cx: &mut TestAppContext, window: AnyWindowHandle) {
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| window.render_frame(cx))
        .unwrap();
}

fn press(cx: &mut TestAppContext, window: AnyWindowHandle, key: &str) {
    cx.update_window(window, |_, window, cx| window.press(key, cx))
        .unwrap();
    settle(cx, window);
}

fn input(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) {
    cx.update_window(window, |_, window, cx| window.input(text, cx))
        .unwrap();
    settle(cx, window);
}

fn refocus(cx: &mut TestAppContext, window: AnyWindowHandle) {
    VisualTestContext::from_window(window, cx).deactivate_window();
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
    settle(cx, window);
}

fn is_open(cx: &mut TestAppContext, window: AnyWindowHandle) -> bool {
    cx.update_window(window, |_, window, _| window.try_find("palette").is_some())
        .unwrap()
}

fn has_row(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str) -> bool {
    cx.update_window(window, |_, window, _| {
        window.within("palette").try_find_by_label(label).is_some()
    })
    .unwrap()
}

fn has_label(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str) -> bool {
    cx.update_window(window, |_, window, _| {
        window.try_find_by_label(label).is_some()
    })
    .unwrap()
}

fn has_id(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> bool {
    cx.update_window(window, |_, window, _| window.try_find(id).is_some())
        .unwrap()
}

// the list is virtual: a row below the fold is painted only once a search brings it up
fn assert_found(cx: &mut TestAppContext, window: AnyWindowHandle, labels: &[&str]) {
    for label in labels {
        press(cx, window, "secondary-a");
        input(cx, window, label);
        assert!(has_row(cx, window, label), "missing row {label:?}");
    }
}

fn assert_rows(cx: &mut TestAppContext, window: AnyWindowHandle, labels: &[&str]) {
    for label in labels {
        assert!(has_row(cx, window, label), "missing row {label:?}");
    }
}

fn palette_rows(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<String> {
    cx.update_window(window, |_, window, _| {
        window
            .within("palette")
            .find_all_by_role(Role::ListBoxOption)
            .into_iter()
            .filter_map(|row| row.label().map(str::to_string))
            .collect()
    })
    .unwrap()
}

fn texts_in_row(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str) -> Vec<String> {
    cx.update_window(window, |_, window, _| {
        let row = window.within("palette").find_by_label(label).bounds();
        texts(window)
            .iter()
            .filter(|shown| shown.visible() && row.contains(&shown.bounds().center()))
            .map(|shown| shown.text().to_string())
            .collect()
    })
    .unwrap()
}

// GIVEN a rever window on empty settings and keymap files
// WHEN secondary-shift-p is pressed
// THEN the palette holds the rows "Toggle files panel", "Toggle assistant panel",
// "Toggle terminal panel", "Toggle zen mode" and "Keyboard shortcuts"
#[gpui_kit::test]
async fn palette_lists_the_actions(cx: &mut TestAppContext) {
    let (_root, window, _state) = harness(cx, None, None, Core::state).await;
    assert!(!is_open(cx, window));

    press(cx, window, "secondary-shift-p");

    assert!(is_open(cx, window));
    assert_rows(
        cx,
        window,
        &[
            "Toggle files panel",
            "Toggle assistant panel",
            "Toggle terminal panel",
            "Toggle zen mode",
            "Keyboard shortcuts",
        ],
    );
}

// GIVEN a rever window with the palette open
// WHEN "zen" is typed and enter is pressed
// THEN the palette is gone
// AND the status bar's "toggle-sidebar" button is gone (zen hid the status bar)
#[gpui_kit::test]
async fn palette_runs_the_chosen_action(cx: &mut TestAppContext) {
    let (_root, window, _state) = harness(cx, None, None, Core::state).await;
    assert!(has_id(cx, window, "toggle-sidebar"));
    press(cx, window, "secondary-shift-p");
    assert!(is_open(cx, window));

    input(cx, window, "zen");
    press(cx, window, "enter");

    assert!(!is_open(cx, window));
    assert!(!has_id(cx, window, "toggle-sidebar"));
}

// GIVEN a rever window with the palette open
// WHEN "files" is typed and escape is pressed once
// THEN the palette is gone
#[gpui_kit::test]
async fn escape_closes_the_palette_at_once(cx: &mut TestAppContext) {
    let (_root, window, _state) = harness(cx, None, None, Core::state).await;
    press(cx, window, "secondary-shift-p");
    assert!(is_open(cx, window));

    input(cx, window, "files");
    press(cx, window, "escape");

    assert!(!is_open(cx, window));
}

// GIVEN a rever window with the palette open, "files" typed and escape pressed
// WHEN secondary-b is pressed
// THEN the core's state shows the sidebar closed
#[gpui_kit::test]
async fn focus_returns_after_escape(cx: &mut TestAppContext) {
    let (_root, window, mut state) = harness(cx, None, None, Core::state).await;
    assert!(state.borrow().layout.sidebar.open);
    press(cx, window, "secondary-shift-p");
    input(cx, window, "files");
    press(cx, window, "escape");

    press(cx, window, "secondary-b");

    state.wait_for(|s| !s.layout.sidebar.open).await.unwrap();
}

// GIVEN a rever window on empty settings and keymap files
// WHEN ? is pressed
// THEN the list holds the rows "Command palette", "Files panel", "Assistant panel",
// "Terminal panel", "Zen mode" and "Keyboard shortcuts"
#[gpui_kit::test]
async fn question_mark_opens_the_shortcut_list(cx: &mut TestAppContext) {
    let (_root, window, _state) = harness(cx, None, None, Core::state).await;
    assert!(!is_open(cx, window));

    press(cx, window, "?");

    assert!(is_open(cx, window));
    assert_found(
        cx,
        window,
        &[
            "Command palette",
            "Files panel",
            "Assistant panel",
            "Terminal panel",
            "Zen mode",
            "Keyboard shortcuts",
        ],
    );
}

// GIVEN a rever window with the palette open
// WHEN "keyboard" is typed and enter is pressed
// THEN the palette holds the row "Files panel" (the shortcut list stayed open)
// Superseded 2026-12-23 (E11): with the comment rows the list is longer than the window, so "files" is typed first
#[gpui_kit::test]
async fn palette_opens_the_shortcut_list(cx: &mut TestAppContext) {
    let (_root, window, _state) = harness(cx, None, None, Core::state).await;
    press(cx, window, "secondary-shift-p");
    assert!(!has_row(cx, window, "Files panel"));

    input(cx, window, "keyboard");
    press(cx, window, "enter");
    assert!(is_open(cx, window));
    input(cx, window, "files");

    assert!(has_row(cx, window, "Files panel"));
}

// GIVEN a rever window with the palette open and focus in its search field
// WHEN ? is pressed
// THEN the palette is still open
// AND no "Files panel" label exists
// AND the palette holds no "Toggle files panel" row (the ? filtered every row out)
#[gpui_kit::test]
async fn question_mark_stays_in_the_palette(cx: &mut TestAppContext) {
    let (_root, window, _state) = harness(cx, None, None, Core::state).await;
    press(cx, window, "secondary-shift-p");
    assert!(has_row(cx, window, "Toggle files panel"));

    press(cx, window, "?");

    assert!(is_open(cx, window));
    assert!(!has_label(cx, window, "Files panel"));
    assert!(!has_row(cx, window, "Toggle files panel"));
}

// GIVEN settings.toml is "single_key_shortcuts = false\n" before the core starts
// WHEN ? is pressed
// THEN the palette is not open
// WHEN secondary-shift-p is pressed
// THEN the palette holds the row "Keyboard shortcuts"
#[gpui_kit::test]
async fn single_keys_off_disables_question_mark(cx: &mut TestAppContext) {
    let (_root, window, _state) = harness(
        cx,
        Some("single_key_shortcuts = false\n"),
        None,
        Core::state,
    )
    .await;

    press(cx, window, "?");

    assert!(!is_open(cx, window));

    press(cx, window, "secondary-shift-p");

    assert!(has_row(cx, window, "Keyboard shortcuts"));
}

// GIVEN keymap.toml is "[Workspace]\n\"ctrl-alt-n\" = \"rever::Nope\"\n" before the core starts
// WHEN the core's state holds a notice and the window has taken it
// THEN the label "keymap.toml: unknown action \"rever::Nope\"" exists
#[gpui_kit::test]
async fn keymap_error_shows_in_the_status_bar(cx: &mut TestAppContext) {
    let (_root, window, mut state) = harness(
        cx,
        None,
        Some("[Workspace]\n\"ctrl-alt-n\" = \"rever::Nope\"\n"),
        Core::state,
    )
    .await;

    state.wait_for(|s| !s.notices.is_empty()).await.unwrap();
    settle(cx, window);

    assert!(has_label(
        cx,
        window,
        "keymap.toml: unknown action \"rever::Nope\""
    ));
}

// GIVEN keymap.toml is "[Workspace]\n\"ctrl-alt-b\" = \"rever::ToggleSidebar\"\n" before the core starts
// WHEN ctrl-alt-b is pressed
// THEN the core's state shows the sidebar closed
#[gpui_kit::test]
async fn user_keymap_toggles_the_sidebar(cx: &mut TestAppContext) {
    let (_root, window, mut state) = harness(
        cx,
        None,
        Some("[Workspace]\n\"ctrl-alt-b\" = \"rever::ToggleSidebar\"\n"),
        Core::state,
    )
    .await;
    assert!(state.borrow().layout.sidebar.open);

    press(cx, window, "ctrl-alt-b");

    state.wait_for(|s| !s.layout.sidebar.open).await.unwrap();
}

// GIVEN a rever window with no settings or keymap file
// AND ? is pressed and the list opens, then escape is pressed
// WHEN settings.toml becomes "single_key_shortcuts = false\n"
// AND the window is deactivated, then activated
// AND the core's state shows single_key_shortcuts false
// AND ? is pressed
// THEN no "Files panel" label exists
#[gpui_kit::test]
async fn refocus_applies_the_single_key_setting(cx: &mut TestAppContext) {
    let (root, window, mut state) = harness(cx, None, None, Core::state).await;
    press(cx, window, "?");
    assert!(is_open(cx, window));
    press(cx, window, "escape");
    assert!(!is_open(cx, window));

    fs::write(
        config_dir(&root).join("settings.toml"),
        "single_key_shortcuts = false\n",
    )
    .unwrap();
    refocus(cx, window);
    state
        .wait_for(|s| !s.settings.single_key_shortcuts)
        .await
        .unwrap();
    settle(cx, window);
    press(cx, window, "?");

    assert!(!has_label(cx, window, "Files panel"));
}

// GIVEN a rever window with no settings or keymap file
// WHEN keymap.toml becomes "[Workspace]\n\"ctrl-alt-b\" = \"rever::ToggleSidebar\"\n"
// AND the window is deactivated, then activated
// AND the core's state holds one binding
// AND ctrl-alt-b is pressed
// THEN the core's state shows the sidebar closed
#[gpui_kit::test]
async fn refocus_applies_a_new_keymap(cx: &mut TestAppContext) {
    let (root, window, mut state) = harness(cx, None, None, Core::state).await;
    assert!(state.borrow().layout.sidebar.open);

    fs::write(
        config_dir(&root).join("keymap.toml"),
        "[Workspace]\n\"ctrl-alt-b\" = \"rever::ToggleSidebar\"\n",
    )
    .unwrap();
    refocus(cx, window);
    state.wait_for(|s| s.keymap.len() == 1).await.unwrap();
    settle(cx, window);
    press(cx, window, "ctrl-alt-b");

    state.wait_for(|s| !s.layout.sidebar.open).await.unwrap();
}

// GIVEN keymap.toml is "[Workspace]\n\"t\" = \"rever::ToggleTerminal\"\n" before the core starts
// WHEN secondary-shift-p, t, escape and secondary-b are pressed in that order
// THEN the core's state shows the sidebar closed
// AND the terminal panel is still closed
#[gpui_kit::test]
async fn user_single_key_stays_out_of_text_fields(cx: &mut TestAppContext) {
    let (_root, window, mut state) = harness(
        cx,
        None,
        Some("[Workspace]\n\"t\" = \"rever::ToggleTerminal\"\n"),
        Core::state,
    )
    .await;
    assert!(state.borrow().layout.sidebar.open);
    assert!(!state.borrow().layout.terminal.open);

    press(cx, window, "secondary-shift-p");
    press(cx, window, "t");
    press(cx, window, "escape");
    press(cx, window, "secondary-b");

    state.wait_for(|s| !s.layout.sidebar.open).await.unwrap();
    assert!(!state.borrow().layout.terminal.open);
}

// GIVEN a rever window on empty settings and keymap files
// WHEN ? is pressed
// THEN the list holds the row "Settings"
#[gpui_kit::test]
async fn shortcut_list_has_settings(cx: &mut TestAppContext) {
    let (_root, window, _state) = harness(cx, None, None, Core::state).await;
    assert!(!is_open(cx, window));

    press(cx, window, "?");

    assert!(is_open(cx, window));
    assert_found(cx, window, &["Settings"]);
}

// AC 16
// GIVEN a rever window on empty settings and keymap files, in the dark theme
// WHEN secondary-shift-p is pressed
// THEN the palette holds "Toggle theme" with "Open folder…" before it and "Open settings" after it
// AND the row "Toggle theme" shows no key text
// WHEN "theme" is typed and enter is pressed
// THEN settings.theme is Light within 10 s
// WHEN secondary-shift-p, "theme" and enter are pressed again
// THEN settings.theme is Dark within 10 s
// Superseded 2026-12-23 (E26, Changed): the key text is checked after "theme" is typed; unfiltered, the row lies over the start screen's text
// Superseded 2026-12-23 (E27, Changed): the row after "Toggle theme" is "Settings"; the theme starts System, so the first toggle gives Dark and the second Light
#[gpui_kit::test]
async fn toggle_theme_row_flips_the_theme(cx: &mut TestAppContext) {
    let (_root, window, mut state) = harness(cx, None, None, Core::state).await;

    press(cx, window, "secondary-shift-p");

    let rows = palette_rows(cx, window);
    let at = rows
        .iter()
        .position(|row| row.as_str() == "Toggle theme")
        .unwrap();
    assert_eq!(rows[at - 1], "Open folder…");
    assert_eq!(rows[at + 1], "Settings");

    input(cx, window, "theme");
    assert!(
        texts_in_row(cx, window, "Toggle theme")
            .iter()
            .all(|text| text.as_str() == "Toggle theme")
    );
    press(cx, window, "enter");
    state
        .wait_for(|s| s.settings.theme == Theme::Dark)
        .await
        .unwrap();

    press(cx, window, "secondary-shift-p");
    input(cx, window, "theme");
    press(cx, window, "enter");
    state
        .wait_for(|s| s.settings.theme == Theme::Light)
        .await
        .unwrap();
}

fn start_app(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        rever_ui::init(METRICS, cx);
    });
}

fn font_family(cx: &mut TestAppContext) -> String {
    cx.update(|cx| {
        gpui_kit::component::theme::ActiveTheme::theme(cx)
            .font_family
            .to_string()
    })
}

// AC 27
// GIVEN the system appearance is Dark
// WHEN apply_settings runs with theme System
// THEN the Palette global is dark
// WHEN apply_settings runs with theme Light
// THEN the Palette global is light
// WHEN the system appearance is Light, and apply_settings runs with theme Dark
// THEN the Palette global is dark
#[gpui_kit::test]
fn the_system_theme_follows_the_system_appearance(cx: &mut TestAppContext) {
    start_app(cx);

    cx.update(|cx| {
        set_system_appearance(Appearance::Dark, cx);
        apply_settings(
            &Settings {
                theme: Theme::System,
                ..Settings::default()
            },
            cx,
        );
        assert_eq!(*cx.global::<Palette>(), Palette::dark());

        apply_settings(
            &Settings {
                theme: Theme::Light,
                ..Settings::default()
            },
            cx,
        );
        assert_eq!(*cx.global::<Palette>(), Palette::light());

        set_system_appearance(Appearance::Light, cx);
        apply_settings(
            &Settings {
                theme: Theme::Dark,
                ..Settings::default()
            },
            cx,
        );
        assert_eq!(*cx.global::<Palette>(), Palette::dark());
    });
}

// AC 28
// GIVEN the app is started with the default settings
// WHEN apply_settings runs with ui_font "X"
// THEN the UI font family is "X"
// WHEN apply_settings runs with the default settings again
// THEN the UI font family is as it was before "X"
#[gpui_kit::test]
fn the_ui_font_setting_sets_the_family(cx: &mut TestAppContext) {
    start_app(cx);
    cx.update(|cx| apply_settings(&Settings::default(), cx));
    let before = font_family(cx);

    cx.update(|cx| {
        apply_settings(
            &Settings {
                ui_font: "X".into(),
                ..Settings::default()
            },
            cx,
        )
    });
    assert_eq!(font_family(cx), "X");

    cx.update(|cx| apply_settings(&Settings::default(), cx));
    assert_eq!(font_family(cx), before);
}

// AC 42
// GIVEN layout.json with "appearance":"dark", and the system appearance set to Dark
// AND the theme System
// WHEN the window opens on a test platform that reports light
// THEN layout.appearance is still Some(Dark)
// AND the Palette global is dark
// WHEN a second has passed and the platform still reports light
// THEN layout.appearance is Some(Light) and the Palette global is light
#[gpui_kit::test]
async fn a_stored_appearance_survives_the_first_light_report(cx: &mut TestAppContext) {
    cx.update(|cx| set_system_appearance(Appearance::Dark, cx));
    let (_root, _window, mut state) = harness_with_layout(
        cx,
        None,
        None,
        Some(
            r#"{"sidebar":{"open":true,"size":264},"terminal":{"open":false,"size":210},"assistant":{"open":false,"size":360},"appearance":"dark"}"#,
        ),
        Core::state,
    )
    .await;

    assert_eq!(state.borrow().layout.appearance, Some(Appearance::Dark));
    assert_eq!(cx.update(|cx| *cx.global::<Palette>()), Palette::dark());

    cx.executor().advance_clock(PORTAL_WAIT);
    cx.run_until_parked();

    state
        .wait_for(|s| s.layout.appearance == Some(Appearance::Light))
        .await
        .unwrap();
    assert_eq!(cx.update(|cx| *cx.global::<Palette>()), Palette::light());
}
