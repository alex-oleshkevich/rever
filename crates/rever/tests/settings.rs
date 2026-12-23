#![allow(clippy::disallowed_methods)]

use std::ffi::OsString;
use std::fs;
use std::future::Future;
use std::time::Duration;

use gpui_kit::test::{TestAppContextExt, TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::{
    Action as _, AnyWindowHandle, AppContext as _, ElementId, FutureExt as _, MouseButton,
    TestAppContext, VisualTestContext, Window, px, size,
};
use rever::settings::{CloseSettings, OpenSettings};
use rever::workspace::{Workspace, apply_settings, bind_keys};
use rever_core::{
    Core, CoreConfig, DiffView, Load, ProjectLoad, Setting, Settings, Source, State, UiMsg,
};
use rever_testkit::{FixtureRepo, repo_with_changes};
use rever_ui::{Metrics, kit_rem};
use tempfile::TempDir;

const TIMEOUT_SECS: u64 = 10;
const SETTINGS_WIDTH: f32 = 820.;
const SETTINGS_HEIGHT: f32 = 560.;
const SETTINGS_BAR_HEIGHT: f32 = 49.;
const TOLERANCE: f32 = 1.;

const METRICS: Metrics = Metrics {
    title_bar: px(34.),
    status_bar: px(30.),
    panel_head: px(32.),
    control: px(28.),
    window_control_width: px(46.),
    window_min: size(px(800.), px(500.)),
    window_initial: size(px(1280.), px(800.)),
};

fn timeout() -> Duration {
    Duration::from_secs(TIMEOUT_SECS)
}

async fn within<T>(cx: &TestAppContext, future: impl Future<Output = T>) -> T {
    future
        .with_timeout(timeout(), &cx.executor())
        .await
        .unwrap()
}

async fn start(cx: &mut TestAppContext, search_path: Option<OsString>) -> (TempDir, Core) {
    start_with(cx, search_path, None).await
}

async fn start_with(
    cx: &mut TestAppContext,
    search_path: Option<OsString>,
    settings_toml: Option<&str>,
) -> (TempDir, Core) {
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
        search_path,
        home_dir: None,
        visual: None,
        editor: None,
    };
    fs::create_dir_all(&config.config_dir).unwrap();
    if let Some(text) = settings_toml {
        fs::write(config.config_dir.join("settings.toml"), text).unwrap();
    }
    let core = Core::start(config).unwrap();
    (root, core)
}

async fn with_project(cx: &mut TestAppContext) -> (TempDir, FixtureRepo, Core, String) {
    let (root, core) = start(cx, std::env::var_os("PATH")).await;
    let fixture = repo_with_changes();
    let mut state = core.state();
    core.send(UiMsg::OpenProject(Source::Local {
        path: fixture.path().to_path_buf(),
    }));
    within(
        cx,
        state.wait_for(|s| {
            s.projects
                .iter()
                .all(|project| matches!(project.load, ProjectLoad::Ready(_)))
                && s.reviews.values().any(|review| review.load == Load::Ready)
        }),
    )
    .await
    .unwrap();

    let key = project_key(&state.borrow());
    core.send(UiMsg::SetProjectSetting(
        key.clone(),
        Setting::DiffView(DiffView::Split),
    ));
    within(
        cx,
        state.wait_for(|s| {
            s.project_settings
                .get(&key)
                .is_some_and(|settings| settings == &vec![Setting::DiffView(DiffView::Split)])
        }),
    )
    .await
    .unwrap();
    (root, fixture, core, key)
}

fn project_key(state: &State) -> String {
    state
        .projects
        .iter()
        .find_map(|project| match &project.load {
            ProjectLoad::Ready(repo) => Some(repo.path.to_string_lossy().into_owned()),
            _ => None,
        })
        .unwrap()
}

async fn open_main(cx: &mut TestAppContext, core: Core) -> AnyWindowHandle {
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
    window
}

fn open_settings(cx: &mut TestAppContext, main: AnyWindowHandle) -> AnyWindowHandle {
    cx.dispatch_action(main, OpenSettings);
    let settings = settings_window(cx, main);
    settle(cx, settings);
    settle(cx, settings);
    settings
}

fn settings_window(cx: &TestAppContext, main: AnyWindowHandle) -> AnyWindowHandle {
    cx.windows()
        .into_iter()
        .find(|window| *window != main)
        .unwrap()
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

fn click(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<ElementId>) {
    cx.update_window(window, |_, window, cx| window.click(id, cx))
        .unwrap();
    settle(cx, window);
}

fn click_within(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    scope: &'static str,
    id: impl Into<ElementId>,
) {
    cx.update_window(window, |_, window, cx| window.within(scope).click(id, cx))
        .unwrap();
    settle(cx, window);
}

fn click_label_within(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    scope: &'static str,
    label: &str,
) {
    cx.update_window(window, |_, window, cx| {
        let at = window.within(scope).find_by_label(label).bounds().center();
        window.pointer_move(at, None, cx);
        window.pointer_down(at, MouseButton::Left, cx);
        window.pointer_up(at, MouseButton::Left, cx);
    })
    .unwrap();
    settle(cx, window);
}

fn height_of(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> f32 {
    cx.update_window(window, |_, window, _| {
        f32::from(window.find(id).bounds().size.height)
    })
    .unwrap()
}

fn drawn(window: &Window, item: &'static str) -> bool {
    let item = ElementId::from(item);
    window
        .elements()
        .iter()
        .any(|element| element.path().contains(&item))
}

fn any_item(window: &Window) -> bool {
    window.elements().iter().any(|element| {
        element.path().iter().any(|id| {
            matches!(id, ElementId::Name(name) if name
                .strip_prefix("setting-")
                .is_some_and(|key| key.starts_with(|c: char| c.is_ascii_uppercase())))
        })
    })
}

fn is_drawn(cx: &mut TestAppContext, window: AnyWindowHandle, item: &'static str) -> bool {
    cx.update_window(window, |_, window, _| drawn(window, item))
        .unwrap()
}

fn has(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<ElementId>) -> bool {
    cx.update_window(window, |_, window, _| window.try_find(id).is_some())
        .unwrap()
}

// GIVEN a Workspace window on a scratch core, with the keys bound
// WHEN OpenSettings is dispatched twice with no park between
// AND the dispatches are parked
// AND OpenSettings is dispatched a third time and parked
// THEN there are exactly 2 windows
#[gpui_kit::test]
async fn open_settings_twice_opens_one_window(cx: &mut TestAppContext) {
    let (_root, core) = start(cx, std::env::var_os("PATH")).await;
    let main = open_main(cx, core).await;

    cx.update_window(main, |_, window, cx| {
        window.dispatch_action(OpenSettings.boxed_clone(), cx);
        window.dispatch_action(OpenSettings.boxed_clone(), cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.dispatch_action(main, OpenSettings);

    assert_eq!(cx.windows().len(), 2);
}

// GIVEN the settings window is open
// WHEN escape is pressed in it
// THEN there is exactly 1 window
#[gpui_kit::test]
async fn escape_closes_settings(cx: &mut TestAppContext) {
    let (_root, core) = start(cx, std::env::var_os("PATH")).await;
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);

    cx.simulate_keystrokes(settings, "escape");

    assert_eq!(cx.windows().len(), 1);
}

// GIVEN the settings window is open and escape has closed it
// WHEN OpenSettings is dispatched again in the main window
// THEN there are 2 windows within 10 s
#[gpui_kit::test]
async fn settings_reopens_after_escape(cx: &mut TestAppContext) {
    let (_root, core) = start(cx, std::env::var_os("PATH")).await;
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);
    cx.simulate_keystrokes(settings, "escape");
    cx.wait_for(main, timeout(), |_, cx| cx.windows().len() == 1)
        .await;

    cx.dispatch_action(main, OpenSettings);

    cx.wait_for(main, timeout(), |_, cx| cx.windows().len() == 2)
        .await;
}

// GIVEN the settings window is open
// THEN the items "setting-Theme", "setting-UiFontSize", "setting-CodeFontSize" and "setting-StatusBar" exist
// AND the item "setting-DiffView" does not
#[gpui_kit::test]
async fn opens_on_appearance(cx: &mut TestAppContext) {
    let (_root, core) = start(cx, std::env::var_os("PATH")).await;
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);

    assert!(is_drawn(cx, settings, "setting-Theme"));
    assert!(is_drawn(cx, settings, "setting-UiFontSize"));
    assert!(is_drawn(cx, settings, "setting-CodeFontSize"));
    assert!(is_drawn(cx, settings, "setting-StatusBar"));
    assert!(!is_drawn(cx, settings, "setting-DiffView"));
}

// GIVEN the settings window is open and the search has focus
// WHEN "font" is typed
// THEN "setting-UiFontSize" and "setting-CodeFontSize" exist
// AND "setting-Theme" does not
// WHEN secondary-a is pressed and "zzz" is typed
// THEN the bounds of "settings-no-results" are Some
// AND no "setting-..." item exists
// WHEN escape is pressed
// THEN the window stays open
// AND "setting-Theme" is back
#[gpui_kit::test]
async fn search_filters_rows(cx: &mut TestAppContext) {
    let (_root, core) = start(cx, std::env::var_os("PATH")).await;
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);

    input(cx, settings, "font");
    cx.wait_for(settings, timeout(), |window, _| {
        !drawn(window, "setting-Theme")
    })
    .await;
    assert!(is_drawn(cx, settings, "setting-UiFontSize"));
    assert!(is_drawn(cx, settings, "setting-CodeFontSize"));

    press(cx, settings, "secondary-a");
    input(cx, settings, "zzz");
    cx.wait_for(settings, timeout(), |window, _| !any_item(window))
        .await;
    let no_results =
        VisualTestContext::from_window(settings, cx).debug_bounds("settings-no-results");
    assert!(no_results.is_some());

    press(cx, settings, "escape");
    assert_eq!(cx.windows().len(), 2);
    cx.wait_for(settings, timeout(), |window, _| {
        drawn(window, "setting-Theme")
    })
    .await;
}

// GIVEN the settings window is open
// WHEN "whitespace" is typed
// AND "check" is clicked within "setting-HideWhitespace"
// THEN the core's settings.hide_whitespace becomes true within 10 s
#[gpui_kit::test]
async fn user_toggle_writes_the_setting(cx: &mut TestAppContext) {
    let (_root, core) = start(cx, std::env::var_os("PATH")).await;
    let mut state = core.state();
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);

    input(cx, settings, "whitespace");
    cx.wait_for(settings, timeout(), |window, _| {
        drawn(window, "setting-HideWhitespace")
    })
    .await;
    click_within(cx, settings, "setting-HideWhitespace", "check");

    within(cx, state.wait_for(|s| s.settings.hide_whitespace))
        .await
        .unwrap();
}

// GIVEN the settings window is open
// WHEN "increment" is clicked within "setting-UiFontSize"
// THEN the core's settings.ui_font_size is 15 within 10 s
#[gpui_kit::test]
async fn number_stepper_writes_the_setting(cx: &mut TestAppContext) {
    let (_root, core) = start(cx, std::env::var_os("PATH")).await;
    let mut state = core.state();
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);

    click_within(cx, settings, "setting-UiFontSize", "increment");

    within(cx, state.wait_for(|s| s.settings.ui_font_size == 15))
        .await
        .unwrap();
}

// GIVEN a project open on a real PATH, with the override DiffView(Split) set before the window opens
// AND the settings window is open
// WHEN the project tab (index 1) is clicked within "scope"
// THEN "setting-DiffView" exists
// AND "setting-SingleKeyShortcuts" and "setting-Theme" do not
// AND "reset" exists
// WHEN "reset" is clicked
// THEN the project's overrides are empty within 10 s
// AND "reset" is gone
// Superseded 2026-12-23 (E27, Changed): the project tab is clicked by its id "scope-project"
#[gpui_kit::test]
async fn project_scope_resets_overrides(cx: &mut TestAppContext) {
    let (_root, _fixture, core, key) = with_project(cx).await;
    let mut state = core.state();
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);

    click(cx, settings, "scope-project");

    assert!(is_drawn(cx, settings, "setting-DiffView"));
    assert!(!is_drawn(cx, settings, "setting-SingleKeyShortcuts"));
    assert!(!is_drawn(cx, settings, "setting-Theme"));
    assert!(has(cx, settings, "reset"));

    click(cx, settings, "reset");

    within(
        cx,
        state.wait_for(|s| s.project_settings.get(&key).is_none_or(Vec::is_empty)),
    )
    .await
    .unwrap();
    cx.wait_for(settings, timeout(), |window, _| {
        window.try_find("reset").is_none()
    })
    .await;
}

// GIVEN a project open on a real PATH, with the override DiffView(Split) set before the window opens
// AND the settings window is open and its user scope drawn once
// WHEN the project tab (index 1) is clicked within "scope"
// AND "increment" is clicked within "setting-ContextLines"
// THEN the project's overrides are vec![Setting::DiffView(DiffView::Split), Setting::ContextLines(4)] within 10 s
// AND settings.code_font_size is 13
// AND settings.ui_font_size is 14
// Superseded 2026-12-23 (E27, Changed): the project tab is clicked by its id "scope-project"
#[gpui_kit::test]
async fn project_number_writes_its_own_key(cx: &mut TestAppContext) {
    let (_root, _fixture, core, key) = with_project(cx).await;
    let mut state = core.state();
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);
    settle(cx, settings);

    click(cx, settings, "scope-project");
    click_within(cx, settings, "setting-ContextLines", "increment");

    within(
        cx,
        state.wait_for(|s| {
            s.project_settings.get(&key).is_some_and(|settings| {
                settings == &vec![Setting::DiffView(DiffView::Split), Setting::ContextLines(4)]
            })
        }),
    )
    .await
    .unwrap();
    let state = state.borrow();
    assert_eq!(state.settings.code_font_size, 13);
    assert_eq!(state.settings.ui_font_size, 14);
}

// GIVEN no project is open and the settings window is open
// THEN "scope" is absent
// AND "edit-settings-file" exists
#[gpui_kit::test]
async fn no_project_hides_the_scope_switch(cx: &mut TestAppContext) {
    let (_root, core) = start(cx, std::env::var_os("PATH")).await;
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);

    assert!(!has(cx, settings, "scope"));
    assert!(has(cx, settings, "edit-settings-file"));
}

// GIVEN a core with search_path None and the settings window open
// WHEN "edit-settings-file" is clicked
// THEN the core holds one notice whose text starts with "Couldn't open settings.toml: " within 10 s
// AND the settings window has the button ("notice", notice_id.0)
// WHEN that button is clicked
// THEN the state has no notice
// AND the settings window no longer has the button
#[gpui_kit::test]
async fn settings_bar_shows_and_dismisses_notices(cx: &mut TestAppContext) {
    let (_root, core) = start(cx, None).await;
    let mut state = core.state();
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);

    click(cx, settings, "edit-settings-file");

    within(cx, state.wait_for(|s| s.notices.len() == 1))
        .await
        .unwrap();
    let (notice_id, text) = {
        let state = state.borrow();
        (state.notices[0].notice_id, state.notices[0].text.clone())
    };
    assert!(text.starts_with("Couldn't open settings.toml: "));
    let button = ("notice", notice_id.0);
    cx.wait_for(settings, timeout(), |window, _| {
        window.try_find(button).is_some()
    })
    .await;

    click(cx, settings, button);

    within(cx, state.wait_for(|s| s.notices.is_empty()))
        .await
        .unwrap();
    cx.wait_for(settings, timeout(), |window, _| {
        window.try_find(button).is_none()
    })
    .await;
}

// GIVEN a core on a real PATH with StatusBar(false) set before the window opens
// THEN "toggle-sidebar" is absent in the main window
// WHEN the settings window is open and "check" is clicked within "setting-StatusBar"
// THEN the core's settings.status_bar is true within 10 s
// AND "toggle-sidebar" is back in the main window
#[gpui_kit::test]
async fn status_bar_setting_hides_it(cx: &mut TestAppContext) {
    let (_root, core) = start(cx, std::env::var_os("PATH")).await;
    let mut state = core.state();
    core.send(UiMsg::SetSetting(Setting::StatusBar(false)));
    within(cx, state.wait_for(|s| !s.settings.status_bar))
        .await
        .unwrap();
    let main = open_main(cx, core).await;
    assert!(!has(cx, main, "toggle-sidebar"));

    let settings = open_settings(cx, main);
    click_within(cx, settings, "setting-StatusBar", "check");

    within(cx, state.wait_for(|s| s.settings.status_bar))
        .await
        .unwrap();
    cx.wait_for(main, timeout(), |window, _| {
        window.try_find("toggle-sidebar").is_some()
    })
    .await;
}

// GIVEN the keys are bound
// THEN bindings_for_action(&OpenSettings) is non-empty
// AND bindings_for_action(&CloseSettings) is non-empty
#[gpui_kit::test]
fn settings_keys_bound(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        bind_keys(cx);

        let keymap = cx.key_bindings();
        let keymap = keymap.borrow();
        assert!(keymap.bindings_for_action(&OpenSettings).count() > 0);
        assert!(keymap.bindings_for_action(&CloseSettings).count() > 0);
    });
}

// GIVEN gpui_kit is initialized
// WHEN apply_settings runs with ui_font_size 14 and code_font_size 13
// THEN cx.theme().font_size * mono_font_size / 16 is 13 px within 0.01
// WHEN apply_settings runs with ui_font_size 16 and code_font_size 15
// THEN cx.theme().font_size * mono_font_size / 16 is 15 px within 0.01
// Superseded 2026-12-23 (rever-diw): the kit draws with kit_rem, 16/14 of the UI font, so the size is kit_rem * mono_font_size / 16
#[gpui_kit::test]
fn apply_settings_sets_the_diff_code_size(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        rever_ui::init(METRICS, cx);
    });

    cx.update(|cx| {
        let settings = Settings {
            ui_font_size: 14,
            code_font_size: 13,
            ..Settings::default()
        };
        apply_settings(&settings, cx);

        let theme = gpui_kit::component::theme::ActiveTheme::theme(cx);
        let size = f32::from(kit_rem(cx)) * f32::from(theme.mono_font_size) / 16.;
        assert!((size - 13.).abs() < 0.01);
    });

    cx.update(|cx| {
        let settings = Settings {
            ui_font_size: 16,
            code_font_size: 15,
            ..Settings::default()
        };
        apply_settings(&settings, cx);

        let theme = gpui_kit::component::theme::ActiveTheme::theme(cx);
        let size = f32::from(kit_rem(cx)) * f32::from(theme.mono_font_size) / 16.;
        assert!((size - 15.).abs() < 0.01);
    });
}

// E27 AC 39
// GIVEN a project open and the settings window open
// THEN the settings window is 820 by 560 px
// AND "settings-bar" is 49 px high
// AND "scope-user" is toggled
#[gpui_kit::test]
async fn the_settings_window_is_820_by_560_with_its_bar(cx: &mut TestAppContext) {
    let (_root, _fixture, core, _key) = with_project(cx).await;
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);

    let window_size = cx
        .update_window(settings, |_, window, _| window.viewport_size())
        .unwrap();
    let user_toggled = cx
        .update_window(settings, |_, window, _| window.find("scope-user").checked())
        .unwrap();

    assert_eq!(window_size, size(px(SETTINGS_WIDTH), px(SETTINGS_HEIGHT)));
    assert!((height_of(cx, settings, "settings-bar") - SETTINGS_BAR_HEIGHT).abs() <= TOLERANCE);
    assert_eq!(user_toggled, Some(true));
}

// E27 AC 40
// GIVEN settings.toml with ui_font = "Inter", and the settings window open
// THEN the button labelled "UI font: Inter" is drawn in "setting-UiFont"
// WHEN that button is clicked, and "System" is clicked in its list
// THEN settings.ui_font is "" within 10 s
#[gpui_kit::test]
async fn choosing_system_clears_the_ui_font(cx: &mut TestAppContext) {
    let (_root, core) =
        start_with(cx, std::env::var_os("PATH"), Some("ui_font = \"Inter\"\n")).await;
    let mut state = core.state();
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);

    let drawn_label = cx
        .update_window(settings, |_, window, _| {
            window
                .within("setting-UiFont")
                .try_find_by_label("UI font: Inter")
                .is_some()
        })
        .unwrap();
    assert!(drawn_label);

    click_label_within(cx, settings, "setting-UiFont", "UI font: Inter");
    settle(cx, settings);
    settle(cx, settings);
    click_label_within(cx, settings, "setting-UiFont", "System");

    within(cx, state.wait_for(|s| s.settings.ui_font.is_empty()))
        .await
        .unwrap();
}

// E27 AC 40
// GIVEN settings.toml with code_font = "Inter", and the settings window open
// WHEN "System" is chosen in "setting-CodeFont"
// THEN settings.code_font is "" within 10 s
#[gpui_kit::test]
async fn choosing_system_clears_the_code_font(cx: &mut TestAppContext) {
    let (_root, core) = start_with(
        cx,
        std::env::var_os("PATH"),
        Some("code_font = \"Inter\"\n"),
    )
    .await;
    let mut state = core.state();
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);

    click_label_within(cx, settings, "setting-CodeFont", "Code font: Inter");
    settle(cx, settings);
    settle(cx, settings);
    click_label_within(cx, settings, "setting-CodeFont", "System");

    within(cx, state.wait_for(|s| s.settings.code_font.is_empty()))
        .await
        .unwrap();
}
