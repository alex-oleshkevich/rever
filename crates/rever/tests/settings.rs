#![allow(clippy::disallowed_methods)]

use std::ffi::OsString;
use std::fs;
use std::future::Future;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::base::test_support::texts;
use gpui_kit::test::{
    ElementSnapshot, TestAppContextExt, TestEventExt, TestQueryExt, TestWindowExt,
};
use gpui_kit::{
    Action as _, AnyWindowHandle, AppContext as _, Bounds, ElementId, FutureExt as _, MouseButton,
    Pixels, Point, Role, ScrollDelta, TestAppContext, Window, point, px, size,
};
use rever::settings::{CloseSettings, OpenSettings, SettingsView, settings_window_options};
use rever::workspace::{Workspace, apply_settings, bind_keys};
use rever_core::{
    Core, CoreConfig, DiffView, Load, ProjectLoad, Setting, Settings, Source, Theme, UiMsg,
};
use rever_testkit::{FixtureRepo, build_repo_with_changes, repo_with_changes};
use rever_ui::{Metrics, kit_rem};
use tempfile::TempDir;

const TIMEOUT_SECS: u64 = 10;
const SETTINGS_WIDTH: f32 = 820.;
const SETTINGS_HEIGHT: f32 = 640.;
const SETTINGS_BAR_HEIGHT: f32 = 49.;
const TOLERANCE: f32 = 1.;
const SMALL_WIDTH: f32 = 640.;
const SMALL_HEIGHT: f32 = 420.;
const MAIN_NARROW_WIDTH: f32 = 900.;
const MAIN_HEIGHT: f32 = 800.;
const NAV_WIDTH: f32 = 190.;
const TAB_WIDTH: f32 = 173.;
const TAB_HEIGHT: f32 = 32.;
const TAB_INSET: f32 = 8.;
const TAB_TOP: f32 = 10.;
const TAB_GAP: f32 = 2.;
const ROW_X: f32 = 222.;
const ROW_WIDTH: f32 = 566.;
const SEARCH_HEIGHT: f32 = 28.;
const SEARCH_RIGHT: f32 = 806.;
const SMALL_SEARCH_RIGHT: f32 = 626.;
const SMALL_SEARCH_MIN_WIDTH: f32 = 200.;
const EDIT_WIDTH: f32 = 173.;
const EDGE_GAP: f32 = 10.;
const SELECT_WIDTH: f32 = 160.;
const SELECT_HEIGHT: f32 = 28.;
const NUMBER_WIDTH: f32 = 88.;
const NUMBER_HEIGHT: f32 = 26.;
const SCOPE_WIDTH: f32 = 240.;
const TAB_LIMIT: usize = 12;
const PANEL_FRAMES: usize = 2;
const LABEL_X: f32 = 10.;
const LABEL_Y: f32 = 24.;
const CUT_VISIBLE: f32 = 16.;
const PAGE_PAD_TOP: f32 = 8.;
const SCROLL_TO_END: f32 = 2000.;
const NOTICE_WORDS: usize = 400;
const NOTICES_HEIGHT: f32 = 120.;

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
        keyring: None,
        ssh: rever_core::SshConfig::default(),
    };
    fs::create_dir_all(&config.config_dir).unwrap();
    if let Some(text) = settings_toml {
        fs::write(config.config_dir.join("settings.toml"), text).unwrap();
    }
    let core = Core::start(config).unwrap();
    (root, core)
}

async fn with_project(cx: &mut TestAppContext) -> (TempDir, FixtureRepo, Core, String) {
    let (root, fixture, core, key) = with_plain_project(cx).await;
    let mut state = core.state();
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

fn rows_drawn(window: &Window) -> Vec<String> {
    let mut rows: Vec<String> = window
        .elements()
        .iter()
        .flat_map(|element| element.path().to_vec())
        .filter_map(|id| match id {
            ElementId::Name(name) => name
                .strip_prefix("setting-")
                .filter(|key| key.starts_with(|c: char| c.is_ascii_uppercase()))
                .map(|key| format!("setting-{key}")),
            _ => None,
        })
        .collect();
    rows.sort();
    rows.dedup();
    rows
}

fn any_item(window: &Window) -> bool {
    !rows_drawn(window).is_empty()
}

fn is_drawn(cx: &mut TestAppContext, window: AnyWindowHandle, item: &'static str) -> bool {
    cx.update_window(window, |_, window, _| drawn(window, item))
        .unwrap()
}

fn has(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<ElementId>) -> bool {
    cx.update_window(window, |_, window, _| window.try_find(id).is_some())
        .unwrap()
}

#[derive(Clone, Copy)]
struct Rect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Rect {
    fn of(bounds: Bounds<Pixels>) -> Self {
        Self {
            x: f32::from(bounds.origin.x),
            y: f32::from(bounds.origin.y),
            w: f32::from(bounds.size.width),
            h: f32::from(bounds.size.height),
        }
    }

    fn right(self) -> f32 {
        self.x + self.w
    }

    fn bottom(self) -> f32 {
        self.y + self.h
    }

    fn inside(self, outer: Rect) -> bool {
        self.y >= outer.y - TOLERANCE && self.bottom() <= outer.bottom() + TOLERANCE
    }
}

fn assert_near(actual: f32, expected: f32, what: &str) {
    assert!(
        (actual - expected).abs() <= TOLERANCE,
        "{what}: {actual} is not {expected}"
    );
}

fn element(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    scope: Option<&'static str>,
    id: &'static str,
) -> ElementSnapshot {
    cx.update_window(window, |_, window, _| match scope {
        Some(scope) => window.within(scope).find(id),
        None => window.find(id),
    })
    .unwrap()
}

fn rect(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> Rect {
    Rect::of(element(cx, window, None, id).bounds())
}

fn selected(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> Option<bool> {
    cx.update_window(window, |_, window, _| {
        window.try_find(id).and_then(|element| element.selected())
    })
    .unwrap()
}

fn focused(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    scope: Option<&'static str>,
    id: &'static str,
) -> bool {
    element(cx, window, scope, id).focused() == Some(true)
}

fn element_focus(window: &mut Window, scope: Option<&'static str>, id: &'static str) -> bool {
    let focus = match scope {
        Some(scope) => window.within(scope).find(id).focused(),
        None => window.find(id).focused(),
    };
    focus == Some(true)
}

fn label_focus(window: &mut Window, scope: &'static str, label: &'static str) -> bool {
    window.within(scope).find_by_label(label).focused() == Some(true)
}

fn field_focus(window: &mut Window, scope: &'static str) -> bool {
    window
        .within(scope)
        .find_all_by_role(Role::TextInput)
        .first()
        .and_then(|field| field.focused())
        == Some(true)
}

fn tab_until(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    at: impl Fn(&mut Window) -> bool,
) -> bool {
    press_until(cx, window, "tab", at)
}

fn press_until(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    key: &str,
    at: impl Fn(&mut Window) -> bool,
) -> bool {
    for _ in 0..TAB_LIMIT {
        if cx.update_window(window, |_, window, _| at(window)).unwrap() {
            return true;
        }
        cx.simulate_keystrokes(window, key);
    }
    cx.update_window(window, |_, window, _| at(window)).unwrap()
}

fn labelled(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    scope: &'static str,
    label: &'static str,
) -> (Rect, Option<String>) {
    cx.update_window(window, |_, window, _| {
        let element = window.within(scope).find_by_label(label);
        (
            Rect::of(element.bounds()),
            element.value().map(str::to_string),
        )
    })
    .unwrap()
}

fn label_value(window: &mut Window, scope: &'static str, label: &'static str) -> Option<String> {
    window
        .within(scope)
        .try_find_by_label(label)
        .and_then(|element| element.value().map(str::to_string))
}

fn field_focused(cx: &mut TestAppContext, window: AnyWindowHandle, scope: &'static str) -> bool {
    cx.update_window(window, |_, window, _| field_focus(window, scope))
        .unwrap()
}

fn field_text(window: &mut Window, scope: &'static str) -> Option<String> {
    window
        .within(scope)
        .find_all_by_role(Role::TextInput)
        .first()
        .and_then(|field| field.value().map(str::to_string))
}

fn field(cx: &mut TestAppContext, window: AnyWindowHandle, scope: &'static str) -> Option<String> {
    cx.update_window(window, |_, window, _| field_text(window, scope))
        .unwrap()
}

fn shown_within(window: &Window, scope: &'static str) -> Vec<String> {
    let scope = ElementId::from(scope);
    texts(window)
        .iter()
        .filter(|shown| shown.visible() && shown.path().contains(&scope))
        .map(|shown| shown.text().to_string())
        .collect()
}

fn texts_within(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    scope: &'static str,
) -> Vec<String> {
    cx.update_window(window, |_, window, _| shown_within(window, scope))
        .unwrap()
}

fn has_in(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    scope: &'static str,
    id: &'static str,
) -> bool {
    cx.update_window(window, |_, window, _| {
        window.within(scope).try_find(id).is_some()
    })
    .unwrap()
}

fn label_within(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    scope: &'static str,
    label: &'static str,
) -> bool {
    cx.update_window(window, |_, window, _| {
        window.within(scope).try_find_by_label(label).is_some()
    })
    .unwrap()
}

fn has_label(cx: &mut TestAppContext, window: AnyWindowHandle, label: &'static str) -> bool {
    cx.update_window(window, |_, window, _| {
        window.try_find_by_label(label).is_some()
    })
    .unwrap()
}

fn menu_open(cx: &mut TestAppContext, window: AnyWindowHandle) -> bool {
    cx.update_window(window, |_, window, _| {
        window.elements().iter().any(|element| {
            element.path().iter().any(
                |id| matches!(id, ElementId::NamedInteger(name, _) if &**name == "select-popup"),
            )
        })
    })
    .unwrap()
}

fn activate(cx: &mut TestAppContext, window: AnyWindowHandle) {
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
}

fn click_offset(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    id: &'static str,
    offset: Point<Pixels>,
) {
    cx.update_window(window, |_, window, cx| window.click_at(id, offset, cx))
        .unwrap();
    settle(cx, window);
}

fn settle_panels(cx: &mut TestAppContext, window: AnyWindowHandle) {
    for _ in 0..PANEL_FRAMES {
        cx.update_window(window, |_, window, cx| {
            window.simulate_next_frame(cx);
            window.render_frame(cx);
        })
        .unwrap();
    }
    settle(cx, window);
}

fn choose_split(cx: &mut TestAppContext, settings: AnyWindowHandle) {
    click_label_within(cx, settings, "setting-DiffView", "Diff view");
    press(cx, settings, "down");
    press(cx, settings, "enter");
}

async fn open_settings_on(cx: &mut TestAppContext, core: Arc<Core>) -> AnyWindowHandle {
    let (window, _) = cx
        .update(|cx| {
            let options = settings_window_options(cx);
            gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| SettingsView::new(core, window, cx))
            })
        })
        .await
        .unwrap();
    settle(cx, window);
    settle(cx, window);
    window
}

async fn open_ready(cx: &mut TestAppContext, core: &Core, path: &Path) -> String {
    let mut state = core.state();
    core.send(UiMsg::OpenProject(Source::Local {
        path: path.to_path_buf(),
    }));
    within(
        cx,
        state.wait_for(|s| {
            s.projects
                .iter()
                .all(|project| matches!(project.load, ProjectLoad::Ready(_)))
                && s.projects.iter().any(|project| {
                    matches!(&project.load, ProjectLoad::Ready(repo) if repo.path.file_name() == path.file_name())
                })
                && s.reviews.values().any(|review| review.load == Load::Ready)
        }),
    )
    .await
    .unwrap();
    let state = state.borrow();
    state
        .projects
        .iter()
        .find_map(|project| match &project.load {
            ProjectLoad::Ready(repo) if repo.path.file_name() == path.file_name() => {
                Some(repo.path.to_string_lossy().into_owned())
            }
            _ => None,
        })
        .unwrap()
}

async fn with_plain_project(cx: &mut TestAppContext) -> (TempDir, FixtureRepo, Core, String) {
    let (root, core) = start(cx, std::env::var_os("PATH")).await;
    let fixture = repo_with_changes();
    let key = open_ready(cx, &core, fixture.path()).await;
    (root, fixture, core, key)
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
// Superseded 2026-12-23 (E28, Changed): the no-hit element is "settings-no-match"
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
    assert!(has(cx, settings, "settings-no-match"));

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
// Superseded 2026-12-23 (E28, Changed): the field is clicked by its label "UI font size" and "up" is pressed
#[gpui_kit::test]
async fn number_stepper_writes_the_setting(cx: &mut TestAppContext) {
    let (_root, core) = start(cx, std::env::var_os("PATH")).await;
    let mut state = core.state();
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);

    click_label_within(cx, settings, "setting-UiFontSize", "UI font size");
    press(cx, settings, "up");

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
// Superseded 2026-12-23 (E28, Changed): the field is clicked by its label "Context lines" and "up" is pressed
#[gpui_kit::test]
async fn project_number_writes_its_own_key(cx: &mut TestAppContext) {
    let (_root, _fixture, core, key) = with_project(cx).await;
    let mut state = core.state();
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);
    settle(cx, settings);

    click(cx, settings, "scope-project");
    click_label_within(cx, settings, "setting-ContextLines", "Context lines");
    press(cx, settings, "up");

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
// Superseded 2026-12-23 (E28, Changed): the control is labelled "UI font" and its value is "Inter"; it is clicked, "System" is typed and "enter" is pressed
#[gpui_kit::test]
async fn choosing_system_clears_the_ui_font(cx: &mut TestAppContext) {
    let (_root, core) =
        start_with(cx, std::env::var_os("PATH"), Some("ui_font = \"Inter\"\n")).await;
    let mut state = core.state();
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);

    let shown = cx
        .update_window(settings, |_, window, _| {
            label_value(window, "setting-UiFont", "UI font")
        })
        .unwrap();
    assert_eq!(shown.as_deref(), Some("Inter"));

    click_label_within(cx, settings, "setting-UiFont", "UI font");
    input(cx, settings, "System");
    press(cx, settings, "enter");

    within(cx, state.wait_for(|s| s.settings.ui_font.is_empty()))
        .await
        .unwrap();
}

// E27 AC 40
// GIVEN settings.toml with code_font = "Inter", and the settings window open
// WHEN "System" is chosen in "setting-CodeFont"
// THEN settings.code_font is "" within 10 s
// Superseded 2026-12-23 (E28, Changed): the control is labelled "Code font" and its value is "Inter"; it is clicked, "System" is typed and "enter" is pressed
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

    let shown = cx
        .update_window(settings, |_, window, _| {
            label_value(window, "setting-CodeFont", "Code font")
        })
        .unwrap();
    assert_eq!(shown.as_deref(), Some("Inter"));

    click_label_within(cx, settings, "setting-CodeFont", "Code font");
    input(cx, settings, "System");
    press(cx, settings, "enter");

    within(cx, state.wait_for(|s| s.settings.code_font.is_empty()))
        .await
        .unwrap();
}

// AC 12
// GIVEN the window opens with a project
// THEN "settings-bar" is 49 px high
// AND "settings-nav" is 190 px wide
// AND "settings-nav-Appearance" is 173 x 32 px, 8 px from the nav's left edge and 10 px below its top
// AND "settings-nav-Diff" starts 2 px below it
#[gpui_kit::test]
async fn bar_and_page_list_sizes(cx: &mut TestAppContext) {
    let (_root, _fixture, core, _key) = with_project(cx).await;
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);

    let bar = rect(cx, settings, "settings-bar");
    let nav = rect(cx, settings, "settings-nav");
    let appearance = rect(cx, settings, "settings-nav-Appearance");
    let diff = rect(cx, settings, "settings-nav-Diff");

    assert_near(bar.h, SETTINGS_BAR_HEIGHT, "settings-bar height");
    assert_near(nav.w, NAV_WIDTH, "settings-nav width");
    assert_near(appearance.w, TAB_WIDTH, "settings-nav-Appearance width");
    assert_near(appearance.h, TAB_HEIGHT, "settings-nav-Appearance height");
    assert_near(
        appearance.x - nav.x,
        TAB_INSET,
        "settings-nav-Appearance left",
    );
    assert_near(appearance.y - nav.y, TAB_TOP, "settings-nav-Appearance top");
    assert_near(
        diff.y - appearance.bottom(),
        TAB_GAP,
        "settings-nav-Diff gap",
    );
}

// AC 13
// GIVEN the window opens with a project
// THEN "settings-search" is 28 px high and ends at x 806
// AND "setting-Theme" is at x 222 and 566 px wide
#[gpui_kit::test]
async fn search_and_first_row_positions(cx: &mut TestAppContext) {
    let (_root, _fixture, core, _key) = with_project(cx).await;
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);

    let search = rect(cx, settings, "settings-search");
    let theme = rect(cx, settings, "setting-Theme");

    assert_near(search.h, SEARCH_HEIGHT, "settings-search height");
    assert_near(search.right(), SEARCH_RIGHT, "settings-search right edge");
    assert_near(theme.x, ROW_X, "setting-Theme left");
    assert_near(theme.w, ROW_WIDTH, "setting-Theme width");
}

// AC 14
// GIVEN the window opens with a project
// THEN "edit-settings-file" is 173 px wide
// AND it ends 10 px above the window's bottom
#[gpui_kit::test]
async fn edit_button_sits_at_the_bottom_of_the_list(cx: &mut TestAppContext) {
    let (_root, _fixture, core, _key) = with_project(cx).await;
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);

    let edit = rect(cx, settings, "edit-settings-file");

    assert_near(edit.w, EDIT_WIDTH, "edit-settings-file width");
    assert_near(
        edit.bottom(),
        SETTINGS_HEIGHT - EDGE_GAP,
        "edit-settings-file bottom",
    );
}

// AC 15
// GIVEN the window opens with a project, on Appearance
// THEN the rows from top to bottom are "Theme", "UiFont", "UiFontSize", "CodeFont", "CodeFontSize" and "StatusBar"
// AND the row "Theme" shows "Theme" and "Follows the system appearance, or stays dark or light."
#[gpui_kit::test]
async fn appearance_rows_in_order(cx: &mut TestAppContext) {
    let (_root, _fixture, core, _key) = with_project(cx).await;
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);

    let tops: Vec<f32> = [
        "setting-Theme",
        "setting-UiFont",
        "setting-UiFontSize",
        "setting-CodeFont",
        "setting-CodeFontSize",
        "setting-StatusBar",
    ]
    .into_iter()
    .map(|row| rect(cx, settings, row).y)
    .collect();
    assert!(
        tops.windows(2).all(|pair| pair[0] < pair[1]),
        "row tops {tops:?}"
    );
    assert_eq!(
        cx.update_window(settings, |_, window, _| rows_drawn(window))
            .unwrap(),
        [
            "setting-CodeFont",
            "setting-CodeFontSize",
            "setting-StatusBar",
            "setting-Theme",
            "setting-UiFont",
            "setting-UiFontSize",
        ]
    );

    let theme = texts_within(cx, settings, "setting-Theme");
    assert!(theme.iter().any(|text| text == "Theme"), "{theme:?}");
    assert!(
        theme
            .iter()
            .any(|text| text == "Follows the system appearance, or stays dark or light."),
        "{theme:?}"
    );
}

// AC 16
// GIVEN the window opens with a project, on Appearance
// THEN in "setting-Theme" the element labelled "Theme" is 160 x 28 px with the value "System"
// AND in "setting-UiFontSize" the element labelled "UI font size" is 88 x 26 px
// AND no "increment" exists
#[gpui_kit::test]
async fn controls_have_their_sizes(cx: &mut TestAppContext) {
    let (_root, _fixture, core, _key) = with_project(cx).await;
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);

    let (theme, value) = labelled(cx, settings, "setting-Theme", "Theme");
    assert_near(theme.w, SELECT_WIDTH, "Theme select width");
    assert_near(theme.h, SELECT_HEIGHT, "Theme select height");
    assert_eq!(value.as_deref(), Some("System"));

    let (number, _) = labelled(cx, settings, "setting-UiFontSize", "UI font size");
    assert_near(number.w, NUMBER_WIDTH, "UI font size width");
    assert_near(number.h, NUMBER_HEIGHT, "UI font size height");

    assert!(!has(cx, settings, "increment"));
}

// AC 17
// GIVEN the settings window is open
// WHEN "settings-nav-Diff" is clicked
// THEN the title is "Diff"
// AND "setting-DiffView" exists
// AND "setting-Theme" does not
// AND "settings-nav-Diff" is selected
// AND "settings-nav-Appearance" is not
#[gpui_kit::test]
async fn diff_tab_shows_its_rows(cx: &mut TestAppContext) {
    let (_root, core) = start(cx, std::env::var_os("PATH")).await;
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);

    click(cx, settings, "settings-nav-Diff");

    assert_eq!(texts_within(cx, settings, "settings-page-title"), ["Diff"]);
    assert!(is_drawn(cx, settings, "setting-DiffView"));
    assert!(!is_drawn(cx, settings, "setting-Theme"));
    assert_eq!(selected(cx, settings, "settings-nav-Diff"), Some(true));
    assert_ne!(
        selected(cx, settings, "settings-nav-Appearance"),
        Some(true)
    );
}

// AC 18
// GIVEN the settings window is open
// WHEN "font" is typed
// THEN no tab is selected
// AND "settings-page-title" does not exist
// WHEN "settings-nav-Diff" is clicked
// THEN the search is empty
// AND the title is "Diff"
#[gpui_kit::test]
async fn tab_click_ends_the_search(cx: &mut TestAppContext) {
    let (_root, core) = start(cx, std::env::var_os("PATH")).await;
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);

    input(cx, settings, "font");
    assert_ne!(
        selected(cx, settings, "settings-nav-Appearance"),
        Some(true)
    );
    assert_ne!(selected(cx, settings, "settings-nav-Diff"), Some(true));
    assert!(!has(cx, settings, "settings-page-title"));

    click(cx, settings, "settings-nav-Diff");

    let search = element(cx, settings, None, "settings-search")
        .value()
        .map(str::to_string);
    assert!(search.is_none_or(|text| text.is_empty()));
    assert_eq!(texts_within(cx, settings, "settings-page-title"), ["Diff"]);
}

// AC 19
// GIVEN the settings window is open with the focus in the search
// WHEN "tab" is pressed, then "down"
// THEN the title is "Appearance"
// AND "settings-nav-Diff" has the focus
// WHEN "enter" is pressed
// THEN the title is "Diff"
#[gpui_kit::test]
async fn page_list_moves_with_arrows(cx: &mut TestAppContext) {
    let (_root, core) = start(cx, std::env::var_os("PATH")).await;
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);
    activate(cx, settings);

    press(cx, settings, "tab");
    press(cx, settings, "down");

    assert_eq!(
        texts_within(cx, settings, "settings-page-title"),
        ["Appearance"]
    );
    assert!(focused(cx, settings, None, "settings-nav-Diff"));

    press(cx, settings, "enter");

    assert_eq!(texts_within(cx, settings, "settings-page-title"), ["Diff"]);
}

// AC 20
// GIVEN the settings window is open
// WHEN "zzz" is typed
// THEN "settings-no-match" exists
// WHEN "escape" is pressed
// THEN "settings-no-match" does not exist
// AND there are 2 windows
// WHEN "escape" is pressed
// THEN there is 1 window
#[gpui_kit::test]
async fn escape_clears_the_search_then_closes(cx: &mut TestAppContext) {
    let (_root, core) = start(cx, std::env::var_os("PATH")).await;
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);

    input(cx, settings, "zzz");
    assert!(has(cx, settings, "settings-no-match"));

    press(cx, settings, "escape");
    assert!(!has(cx, settings, "settings-no-match"));
    assert_eq!(cx.windows().len(), 2);

    cx.simulate_keystrokes(settings, "escape");
    assert_eq!(cx.windows().len(), 1);
}

// AC 21
// GIVEN the settings window is open
// WHEN the select labelled "Theme" is clicked, then "down" and "enter" are pressed
// THEN settings.theme is Theme::Dark within 10 s
// AND the select's value is "Dark"
#[gpui_kit::test]
async fn theme_select_chooses_dark(cx: &mut TestAppContext) {
    let (_root, core) = start(cx, std::env::var_os("PATH")).await;
    let mut state = core.state();
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);

    click_label_within(cx, settings, "setting-Theme", "Theme");
    press(cx, settings, "down");
    press(cx, settings, "enter");

    within(cx, state.wait_for(|s| s.settings.theme == Theme::Dark))
        .await
        .unwrap();
    cx.wait_for(settings, timeout(), |window, _| {
        label_value(window, "setting-Theme", "Theme").as_deref() == Some("Dark")
    })
    .await;
}

// AC 22
// GIVEN the settings window is open
// WHEN "secondary-a" and "15" are typed in the "UI font size" field
// THEN settings.ui_font_size is 15 within 10 s, without Enter
#[gpui_kit::test]
async fn number_field_writes_while_typing(cx: &mut TestAppContext) {
    let (_root, core) = start(cx, std::env::var_os("PATH")).await;
    let mut state = core.state();
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);

    click_label_within(cx, settings, "setting-UiFontSize", "UI font size");
    press(cx, settings, "secondary-a");
    input(cx, settings, "15");

    within(cx, state.wait_for(|s| s.settings.ui_font_size == 15))
        .await
        .unwrap();
}

// AC 23
// GIVEN the settings window is open and the "UI font size" field has the focus
// WHEN "70" is typed and the test is parked
// THEN settings.ui_font_size is 14
// WHEN "tab" is pressed
// THEN settings.ui_font_size is 32 within 10 s
// AND the "UI font size" field shows "32"
#[gpui_kit::test]
async fn number_field_clamps_on_tab(cx: &mut TestAppContext) {
    let (_root, core) = start(cx, std::env::var_os("PATH")).await;
    let mut state = core.state();
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);
    activate(cx, settings);

    click_label_within(cx, settings, "setting-UiFontSize", "UI font size");
    press(cx, settings, "secondary-a");
    input(cx, settings, "70");
    assert_eq!(state.borrow().settings.ui_font_size, 14);

    press(cx, settings, "tab");
    within(cx, state.wait_for(|s| s.settings.ui_font_size == 32))
        .await
        .unwrap();
    assert_eq!(
        field(cx, settings, "setting-UiFontSize").as_deref(),
        Some("32")
    );
}

// AC 24
// GIVEN the settings window is open
// WHEN the "UI font size" field is clicked, emptied and "tab" is pressed
// THEN the field shows "14" and settings.ui_font_size is 14
// WHEN the field is clicked again and "." is typed, and "tab" is pressed
// THEN the field shows "14" and settings.ui_font_size is 14
#[gpui_kit::test]
async fn number_field_restores_text_that_is_not_a_number(cx: &mut TestAppContext) {
    let (_root, core) = start(cx, std::env::var_os("PATH")).await;
    let state = core.state();
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);
    activate(cx, settings);

    click_label_within(cx, settings, "setting-UiFontSize", "UI font size");
    press(cx, settings, "secondary-a");
    press(cx, settings, "backspace");
    press(cx, settings, "tab");
    assert_eq!(
        field(cx, settings, "setting-UiFontSize").as_deref(),
        Some("14")
    );
    assert_eq!(state.borrow().settings.ui_font_size, 14);

    click_label_within(cx, settings, "setting-UiFontSize", "UI font size");
    press(cx, settings, "secondary-a");
    input(cx, settings, ".");
    press(cx, settings, "tab");
    assert_eq!(
        field(cx, settings, "setting-UiFontSize").as_deref(),
        Some("14")
    );
    assert_eq!(state.borrow().settings.ui_font_size, 14);
}

// AC 25
// GIVEN a project open with DiffView(Split) overridden and no ContextLines override
// AND the settings window open in project scope, and active
// WHEN the "Context lines" field is clicked and "tab" is pressed
// AND SetSetting(StatusBar(false)) is sent and has arrived
// THEN the project's overrides are vec![Setting::DiffView(DiffView::Split)]
#[gpui_kit::test]
async fn leaving_a_field_writes_nothing(cx: &mut TestAppContext) {
    let (_root, _fixture, core, key) = with_project(cx).await;
    let mut state = core.state();
    let core = Arc::new(core);
    let settings = open_settings_on(cx, core.clone()).await;
    activate(cx, settings);

    click(cx, settings, "scope-project");
    click_label_within(cx, settings, "setting-ContextLines", "Context lines");
    press(cx, settings, "tab");
    core.send(UiMsg::SetSetting(Setting::StatusBar(false)));
    within(cx, state.wait_for(|s| !s.settings.status_bar))
        .await
        .unwrap();

    assert_eq!(
        state.borrow().project_settings.get(&key),
        Some(&vec![Setting::DiffView(DiffView::Split)])
    );
}

// AC 26
// GIVEN the settings window is open
// WHEN "secondary-a" and "15" are typed in the "UI font size" field, and "escape" is pressed
// THEN there is 1 window
// AND settings.ui_font_size is 15
#[gpui_kit::test]
async fn escape_in_a_number_field_closes_and_keeps_the_value(cx: &mut TestAppContext) {
    let (_root, core) = start(cx, std::env::var_os("PATH")).await;
    let mut state = core.state();
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);

    click_label_within(cx, settings, "setting-UiFontSize", "UI font size");
    press(cx, settings, "secondary-a");
    input(cx, settings, "15");
    within(cx, state.wait_for(|s| s.settings.ui_font_size == 15))
        .await
        .unwrap();

    cx.simulate_keystrokes(settings, "escape");

    assert_eq!(cx.windows().len(), 1);
    assert_eq!(state.borrow().settings.ui_font_size, 15);
}

// AC 27 and AC 28
// GIVEN a project open with DiffView(Split) overridden and the settings window open
// WHEN the project scope is chosen
// THEN "setting-DiffView" shows "Set for this project" and not "Shows changes in one column or side by side."
// AND its value is "Split"
// AND the button labelled "Reset Diff view" exists in it
// AND "setting-ContextLines" has no "reset"
// WHEN the user scope is chosen
// THEN "setting-DiffView" shows "Shows changes in one column or side by side.", its value is "Unified" and it has no "reset"
// WHEN the project scope is chosen again and "reset" in "setting-DiffView" is clicked
// THEN the project's overrides are empty within 10 s
// AND "setting-DiffView" shows "Shows changes in one column or side by side." with the value "Unified"
// AND no "reset" exists
#[gpui_kit::test]
async fn overridden_row_resets_itself(cx: &mut TestAppContext) {
    let (_root, _fixture, core, key) = with_project(cx).await;
    let mut state = core.state();
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);
    let description = "Shows changes in one column or side by side.";

    click(cx, settings, "scope-project");
    let shown = texts_within(cx, settings, "setting-DiffView");
    assert!(
        shown.iter().any(|text| text == "Set for this project"),
        "{shown:?}"
    );
    assert!(!shown.iter().any(|text| text == description), "{shown:?}");
    assert_eq!(
        labelled(cx, settings, "setting-DiffView", "Diff view")
            .1
            .as_deref(),
        Some("Split")
    );
    assert!(label_within(
        cx,
        settings,
        "setting-DiffView",
        "Reset Diff view"
    ));
    assert!(!has_in(cx, settings, "setting-ContextLines", "reset"));

    click(cx, settings, "scope-user");
    let shown = texts_within(cx, settings, "setting-DiffView");
    assert!(shown.iter().any(|text| text == description), "{shown:?}");
    assert_eq!(
        labelled(cx, settings, "setting-DiffView", "Diff view")
            .1
            .as_deref(),
        Some("Unified")
    );
    assert!(!has_in(cx, settings, "setting-DiffView", "reset"));

    click(cx, settings, "scope-project");
    click_within(cx, settings, "setting-DiffView", "reset");

    within(
        cx,
        state.wait_for(|s| s.project_settings.get(&key).is_none_or(Vec::is_empty)),
    )
    .await
    .unwrap();
    cx.wait_for(settings, timeout(), |window, _| {
        shown_within(window, "setting-DiffView")
            .iter()
            .any(|text| text == description)
            && label_value(window, "setting-DiffView", "Diff view").as_deref() == Some("Unified")
            && window.try_find("reset").is_none()
    })
    .await;
}

// AC 29
// GIVEN a project open with ContextLines(7) overridden and the settings window open in project scope
// AND the "Context lines" field has the focus
// WHEN "reset" in "setting-ContextLines" is clicked
// THEN the "Context lines" field shows "3"
// AND the field still has the focus
#[gpui_kit::test]
async fn reset_updates_a_focused_field(cx: &mut TestAppContext) {
    let (_root, _fixture, core, key) = with_project(cx).await;
    let mut state = core.state();
    core.send(UiMsg::SetProjectSetting(
        key.clone(),
        Setting::ContextLines(7),
    ));
    within(
        cx,
        state.wait_for(|s| {
            s.project_settings
                .get(&key)
                .is_some_and(|values| values.contains(&Setting::ContextLines(7)))
        }),
    )
    .await
    .unwrap();
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);

    click(cx, settings, "scope-project");
    click_label_within(cx, settings, "setting-ContextLines", "Context lines");
    assert!(field_focused(cx, settings, "setting-ContextLines"));
    click_within(cx, settings, "setting-ContextLines", "reset");

    within(
        cx,
        state.wait_for(|s| {
            s.project_settings
                .get(&key)
                .is_some_and(|values| !values.contains(&Setting::ContextLines(7)))
        }),
    )
    .await
    .unwrap();
    settle(cx, settings);
    assert_eq!(
        field(cx, settings, "setting-ContextLines").as_deref(),
        Some("3")
    );
    assert!(field_focused(cx, settings, "setting-ContextLines"));
}

// AC 30
// GIVEN a project open and the settings window open in user scope
// WHEN "settings-nav-Diff" is clicked
// AND "scope-project" is clicked
// THEN the title is "Diff"
// WHEN "scope-user" is clicked
// THEN the title is "Diff"
// WHEN "settings-nav-Appearance" is clicked
// AND "scope-project" is clicked
// THEN the title is "Diff"
#[gpui_kit::test]
async fn scope_change_keeps_the_page(cx: &mut TestAppContext) {
    let (_root, _fixture, core, _key) = with_project(cx).await;
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);

    click(cx, settings, "settings-nav-Diff");
    click(cx, settings, "scope-project");
    assert_eq!(texts_within(cx, settings, "settings-page-title"), ["Diff"]);
    click(cx, settings, "scope-user");
    assert_eq!(texts_within(cx, settings, "settings-page-title"), ["Diff"]);
    click(cx, settings, "settings-nav-Appearance");
    click(cx, settings, "scope-project");
    assert_eq!(texts_within(cx, settings, "settings-page-title"), ["Diff"]);
}

// AC 31
// GIVEN the settings window opened by the test with SettingsView::new on a core, with the focus in the search
// WHEN SetSetting(StatusBar(false)) and SetSetting(UiFontSize(16)) are sent
// THEN the "check" in "setting-StatusBar" is unchecked and the field shows "16" within 10 s
// WHEN "1" is typed over the field's text, and SetSetting(StatusBar(true)) is sent
// THEN the "check" in "setting-StatusBar" is checked within 10 s
// AND the field still shows "1"
#[gpui_kit::test]
async fn external_value_does_not_overwrite_the_typed_field(cx: &mut TestAppContext) {
    let (_root, core) = start(cx, std::env::var_os("PATH")).await;
    let core = Arc::new(core);
    let settings = open_settings_on(cx, core.clone()).await;
    activate(cx, settings);

    core.send(UiMsg::SetSetting(Setting::StatusBar(false)));
    core.send(UiMsg::SetSetting(Setting::UiFontSize(16)));
    cx.wait_for(settings, timeout(), |window, _| {
        window.within("setting-StatusBar").find("check").checked() == Some(false)
            && field_text(window, "setting-UiFontSize").as_deref() == Some("16")
    })
    .await;

    click_label_within(cx, settings, "setting-UiFontSize", "UI font size");
    press(cx, settings, "secondary-a");
    input(cx, settings, "1");
    core.send(UiMsg::SetSetting(Setting::StatusBar(true)));
    cx.wait_for(settings, timeout(), |window, _| {
        window.within("setting-StatusBar").find("check").checked() == Some(true)
    })
    .await;
    assert_eq!(
        field(cx, settings, "setting-UiFontSize").as_deref(),
        Some("1")
    );
}

// AC 32
// GIVEN the settings window is 640 x 420 with the focus in the search
// WHEN "tab" is pressed from the search, at most 12 times, until the select in "setting-Theme" has the focus
// THEN "setting-Theme" lies inside "settings-page"
// WHEN "tab" is pressed until the field in "setting-CodeFontSize" has the focus
// THEN "setting-CodeFontSize" lies inside "settings-page"
// WHEN "tab" is pressed until "check" in "setting-StatusBar" has the focus
// THEN "setting-StatusBar" lies inside "settings-page"
// WHEN "s" is typed in the search, which every setting matches, and the same three rows are tabbed to in turn
// THEN each of them lies inside "settings-page"
// WHEN "tab" is pressed until "check" in the last row, "setting-SingleKeyShortcuts", has the focus
// THEN "setting-SingleKeyShortcuts" lies inside "settings-page"
// WHEN "shift-tab" is pressed until the select in "setting-Theme" has the focus
// THEN "setting-Theme" lies inside "settings-page"
#[gpui_kit::test]
async fn tabbing_reveals_the_focused_row(cx: &mut TestAppContext) {
    let (_root, core) = start(cx, std::env::var_os("PATH")).await;
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);
    cx.simulate_window_resize(settings, size(px(SMALL_WIDTH), px(SMALL_HEIGHT)));
    settle(cx, settings);
    activate(cx, settings);

    reveal_rows(cx, settings);
    click(cx, settings, "settings-search");
    input(cx, settings, "s");
    reveal_rows(cx, settings);
    assert!(
        tab_until(cx, settings, |window| element_focus(
            window,
            Some("setting-SingleKeyShortcuts"),
            "check"
        )),
        "check in setting-SingleKeyShortcuts never took the focus"
    );
    assert_inside(cx, settings, "setting-SingleKeyShortcuts");
    assert!(
        press_until(cx, settings, "shift-tab", |window| label_focus(
            window,
            "setting-Theme",
            "Theme"
        )),
        "the select in setting-Theme never took the focus again"
    );
    assert_inside(cx, settings, "setting-Theme");
}

fn reveal_rows(cx: &mut TestAppContext, settings: AnyWindowHandle) {
    assert!(
        tab_until(cx, settings, |window| label_focus(
            window,
            "setting-Theme",
            "Theme"
        )),
        "the select in setting-Theme never took the focus"
    );
    assert_inside(cx, settings, "setting-Theme");
    assert!(
        tab_until(cx, settings, |window| field_focus(
            window,
            "setting-CodeFontSize"
        )),
        "the field in setting-CodeFontSize never took the focus"
    );
    assert_inside(cx, settings, "setting-CodeFontSize");
    assert!(
        tab_until(cx, settings, |window| element_focus(
            window,
            Some("setting-StatusBar"),
            "check"
        )),
        "check in setting-StatusBar never took the focus"
    );
    assert_inside(cx, settings, "setting-StatusBar");
}

fn assert_inside(cx: &mut TestAppContext, settings: AnyWindowHandle, row: &'static str) {
    let page = rect(cx, settings, "settings-page");
    let shown = rect(cx, settings, row);
    assert!(
        shown.inside(page),
        "{row} is {}..{}, outside settings-page {}..{}",
        shown.y,
        shown.bottom(),
        page.y,
        page.bottom()
    );
}

// AC 32a
// GIVEN the settings window is 640 x 420, and "settings-page" is scrolled with the wheel until the select "Code font" is cut off at its bottom
// WHEN the mouse is pressed on the visible part of that select, frames are drawn, and the mouse is released there
// THEN "settings-page" has not scrolled
// AND the select's menu is open
#[gpui_kit::test]
async fn select_cut_off_at_the_bottom_opens_without_scrolling(cx: &mut TestAppContext) {
    let (_root, core) = start(cx, std::env::var_os("PATH")).await;
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);
    activate(cx, settings);
    cx.simulate_window_resize(settings, size(px(SMALL_WIDTH), px(SMALL_HEIGHT)));
    settle(cx, settings);

    let page = rect(cx, settings, "settings-page");
    let (code, _) = labelled(cx, settings, "setting-CodeFont", "Code font");
    let by = code.y - (page.bottom() - CUT_VISIBLE);
    cx.update_window(settings, |_, window, cx| {
        window.scroll(
            "settings-page",
            ScrollDelta::Pixels(point(px(0.), px(-by))),
            cx,
        );
    })
    .unwrap();
    settle(cx, settings);

    let page = rect(cx, settings, "settings-page");
    let mut cut = None;
    let mut seen = Vec::new();
    for (row, label) in [
        ("setting-Theme", "Theme"),
        ("setting-UiFont", "UI font"),
        ("setting-CodeFont", "Code font"),
    ] {
        let (select, _) = labelled(cx, settings, row, label);
        seen.push(format!("{row} {}..{}", select.y, select.bottom()));
        if select.y < page.bottom() - TOLERANCE && select.bottom() > page.bottom() + TOLERANCE {
            cut = Some((row, label, select));
        }
    }
    let (row, label, before) = cut.unwrap_or_else(|| {
        panic!(
            "no select on Appearance is cut off at the page's bottom {}: {seen:?}",
            page.bottom()
        )
    });

    let at = point(
        px(before.x + before.w / 2.),
        px((before.y + page.bottom()) / 2.),
    );
    cx.update_window(settings, |_, window, cx| {
        window.pointer_move(at, None, cx);
        window.pointer_down(at, MouseButton::Left, cx);
    })
    .unwrap();
    settle(cx, settings);
    cx.update_window(settings, |_, window, cx| {
        window.pointer_up(at, MouseButton::Left, cx);
    })
    .unwrap();
    settle(cx, settings);

    let (after, _) = labelled(cx, settings, row, label);
    assert_near(after.y, before.y, "the page scrolled");
    assert!(menu_open(cx, settings), "the select's menu is not open");
}

// AC 32b
// GIVEN the settings window is open with the focus in the search
// WHEN the label of "setting-Theme" is clicked, and "font" is typed
// THEN "setting-Theme" does not exist
// AND "setting-UiFontSize" exists
#[gpui_kit::test]
async fn row_label_click_keeps_the_search_focus(cx: &mut TestAppContext) {
    let (_root, core) = start(cx, std::env::var_os("PATH")).await;
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);
    activate(cx, settings);

    click_offset(
        cx,
        settings,
        "setting-Theme",
        point(px(LABEL_X), px(LABEL_Y)),
    );
    input(cx, settings, "font");

    cx.wait_for(settings, timeout(), |window, _| {
        !drawn(window, "setting-Theme")
    })
    .await;
    assert!(is_drawn(cx, settings, "setting-UiFontSize"));
}

// AC 32c
// GIVEN a project open without overrides and the settings window open in project scope on Diff
// WHEN "3" is typed over "3" in "Context lines"
// AND "Unified" is chosen while "Unified" is shown
// AND SetSetting(StatusBar(false)) is sent and has arrived
// THEN the project has no overrides
#[gpui_kit::test]
async fn equal_values_make_no_override(cx: &mut TestAppContext) {
    let (_root, _fixture, core, key) = with_plain_project(cx).await;
    let mut state = core.state();
    let core = Arc::new(core);
    let settings = open_settings_on(cx, core.clone()).await;

    click(cx, settings, "scope-project");
    click_label_within(cx, settings, "setting-ContextLines", "Context lines");
    press(cx, settings, "secondary-a");
    input(cx, settings, "3");
    click_label_within(cx, settings, "setting-DiffView", "Diff view");
    press(cx, settings, "enter");
    core.send(UiMsg::SetSetting(Setting::StatusBar(false)));
    within(cx, state.wait_for(|s| !s.settings.status_bar))
        .await
        .unwrap();

    assert!(
        state
            .borrow()
            .project_settings
            .get(&key)
            .is_none_or(Vec::is_empty)
    );
}

// AC 32d
// GIVEN the settings window open in project scope of "/a", whose overrides are ContextLines(7)
// AND the "Context lines" field has the focus
// WHEN "/b" opens, without overrides
// THEN the scope button shows the name of "/b" and the field shows "3"
// WHEN "5" is typed over the field's text in "Context lines"
// THEN the overrides of "/b" are ContextLines(5)
// AND the overrides of "/a" are still ContextLines(7)
#[gpui_kit::test]
async fn scope_follows_the_newly_opened_project(cx: &mut TestAppContext) {
    let folder = TempDir::new().unwrap();
    let path_a = folder.path().join("alpha");
    let path_b = folder.path().join("bravo");
    build_repo_with_changes(&path_a);
    build_repo_with_changes(&path_b);
    let (_root, core) = start(cx, std::env::var_os("PATH")).await;
    let mut state = core.state();
    let key_a = open_ready(cx, &core, &path_a).await;
    core.send(UiMsg::SetProjectSetting(
        key_a.clone(),
        Setting::ContextLines(7),
    ));
    within(
        cx,
        state.wait_for(|s| {
            s.project_settings
                .get(&key_a)
                .is_some_and(|values| values == &vec![Setting::ContextLines(7)])
        }),
    )
    .await
    .unwrap();
    let core = Arc::new(core);
    let settings = open_settings_on(cx, core.clone()).await;
    activate(cx, settings);
    click(cx, settings, "scope-project");
    click_label_within(cx, settings, "setting-ContextLines", "Context lines");
    assert!(field_focused(cx, settings, "setting-ContextLines"));

    let key_b = open_ready(cx, &core, &path_b).await;
    cx.wait_for(settings, timeout(), |window, _| {
        shown_within(window, "scope-project")
            .iter()
            .any(|text| text == "bravo")
    })
    .await;
    assert_eq!(
        field(cx, settings, "setting-ContextLines").as_deref(),
        Some("3")
    );

    click_label_within(cx, settings, "setting-ContextLines", "Context lines");
    press(cx, settings, "secondary-a");
    input(cx, settings, "5");
    within(
        cx,
        state.wait_for(|s| {
            s.project_settings
                .get(&key_b)
                .is_some_and(|values| values == &vec![Setting::ContextLines(5)])
        }),
    )
    .await
    .unwrap();
    assert!(
        state
            .borrow()
            .project_settings
            .get(&key_a)
            .is_some_and(|values| values == &vec![Setting::ContextLines(7)])
    );
}

// AC 33
// GIVEN a project open with DiffView(Split) overridden and the settings window open in project scope on Diff
// WHEN "reset" is focused by keyboard and "enter" is pressed
// THEN the project's overrides are empty within 10 s
// AND the focus is in the search
// WHEN "font" is typed
// THEN "setting-DiffView" does not exist
// AND "settings-no-match" exists
#[gpui_kit::test]
async fn reset_by_keyboard_moves_the_focus_to_the_search(cx: &mut TestAppContext) {
    let (_root, _fixture, core, key) = with_project(cx).await;
    let mut state = core.state();
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);

    click(cx, settings, "scope-project");
    click(cx, settings, "settings-search");
    activate(cx, settings);
    assert!(
        tab_until(cx, settings, |window| element_focus(window, None, "reset")),
        "reset never took the focus"
    );
    press(cx, settings, "enter");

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
    assert!(focused(cx, settings, None, "settings-search"));

    input(cx, settings, "font");
    assert!(!is_drawn(cx, settings, "setting-DiffView"));
    assert!(has(cx, settings, "settings-no-match"));
}

// AC 34
// GIVEN a project in a folder named 120 times "a", and the settings window of 640 x 420
// THEN "scope-project" is 240 px wide
// AND "settings-search" is at least 200 px wide and ends at x 626
// AND "edit-settings-file" ends at or above y 420
#[gpui_kit::test]
async fn long_project_name_keeps_the_bar_usable(cx: &mut TestAppContext) {
    let folder = TempDir::new().unwrap();
    let path = folder.path().join("a".repeat(120));
    build_repo_with_changes(&path);
    let (_root, core) = start(cx, std::env::var_os("PATH")).await;
    open_ready(cx, &core, &path).await;
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);
    cx.simulate_window_resize(settings, size(px(SMALL_WIDTH), px(SMALL_HEIGHT)));
    settle(cx, settings);

    let scope = rect(cx, settings, "scope-project");
    let search = rect(cx, settings, "settings-search");
    let edit = rect(cx, settings, "edit-settings-file");
    assert_near(scope.w, SCOPE_WIDTH, "scope-project width");
    assert!(
        search.w >= SMALL_SEARCH_MIN_WIDTH,
        "settings-search is {} wide",
        search.w
    );
    assert_near(
        search.right(),
        SMALL_SEARCH_RIGHT,
        "settings-search right edge",
    );
    assert!(
        edit.bottom() <= SMALL_HEIGHT + TOLERANCE,
        "edit-settings-file ends at {}",
        edit.bottom()
    );
}

// AC 35
// GIVEN a project with changes and no override, and the main window 900 x 800 with the assistant opened by "secondary-r"
// WHEN "Split" is chosen for "Diff view" in the settings window, in project scope
// THEN the main window shows the label "Split needs a wider pane" within 10 s
// AND "unified" is toggled
#[gpui_kit::test]
async fn split_says_when_it_cannot_fit(cx: &mut TestAppContext) {
    let (_root, _fixture, core, _key) = with_plain_project(cx).await;
    let main = open_main(cx, core).await;
    cx.simulate_window_resize(main, size(px(MAIN_NARROW_WIDTH), px(MAIN_HEIGHT)));
    settle(cx, main);
    press(cx, main, "secondary-r");
    settle_panels(cx, main);

    let settings = open_settings(cx, main);
    click(cx, settings, "scope-project");
    choose_split(cx, settings);

    cx.wait_for(main, timeout(), |window, _| {
        window
            .try_find_by_label("Split needs a wider pane")
            .is_some()
    })
    .await;
    assert_eq!(element(cx, main, None, "unified").checked(), Some(true));
}

// AC 36
// GIVEN a project with changes and no override, and the main window 1280 x 800 with the assistant closed
// WHEN "Split" is chosen for "Diff view" in the settings window, in project scope
// THEN "split" is toggled within 10 s
// AND the label "Split needs a wider pane" does not exist
#[gpui_kit::test]
async fn wide_window_splits_without_a_note(cx: &mut TestAppContext) {
    let (_root, _fixture, core, _key) = with_plain_project(cx).await;
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);
    click(cx, settings, "scope-project");
    choose_split(cx, settings);

    cx.wait_for(main, timeout(), |window, _| {
        window
            .try_find("split")
            .is_some_and(|split| split.checked() == Some(true))
    })
    .await;
    assert!(!has_label(cx, main, "Split needs a wider pane"));
}

// AC 36a
// GIVEN no project is open
// WHEN "Split" is chosen for "Diff view" in the settings window
// THEN the main window does not show the label "Split needs a wider pane"
#[gpui_kit::test]
async fn no_split_note_without_a_diff(cx: &mut TestAppContext) {
    let (_root, core) = start(cx, std::env::var_os("PATH")).await;
    let mut state = core.state();
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);
    click(cx, settings, "settings-nav-Diff");
    choose_split(cx, settings);

    within(
        cx,
        state.wait_for(|s| s.settings.diff_view == DiffView::Split),
    )
    .await
    .unwrap();
    settle(cx, main);
    assert!(!has_label(cx, main, "Split needs a wider pane"));
}

// AC 37
// GIVEN the override DiffView(Split) is stored before the main window opens
// WHEN the main window is resized to 900 x 800 and "secondary-r" is pressed
// THEN "unified" is toggled
// AND the label "Split needs a wider pane" does not exist
// WHEN "5" is typed in "Context lines" of the settings window, in user scope, and then "6"
// THEN the label "Split needs a wider pane" does not exist
#[gpui_kit::test]
async fn stored_split_gives_no_note_at_start_or_on_other_changes(cx: &mut TestAppContext) {
    let (_root, _fixture, core, _key) = with_project(cx).await;
    let mut state = core.state();
    let main = open_main(cx, core).await;
    cx.simulate_window_resize(main, size(px(MAIN_NARROW_WIDTH), px(MAIN_HEIGHT)));
    settle(cx, main);
    press(cx, main, "secondary-r");
    settle_panels(cx, main);
    assert_eq!(element(cx, main, None, "unified").checked(), Some(true));
    assert!(!has_label(cx, main, "Split needs a wider pane"));

    let settings = open_settings(cx, main);
    click(cx, settings, "settings-nav-Diff");
    click_label_within(cx, settings, "setting-ContextLines", "Context lines");
    press(cx, settings, "secondary-a");
    input(cx, settings, "5");
    within(cx, state.wait_for(|s| s.settings.context_lines == 5))
        .await
        .unwrap();
    press(cx, settings, "secondary-a");
    input(cx, settings, "6");
    within(cx, state.wait_for(|s| s.settings.context_lines == 6))
        .await
        .unwrap();

    settle(cx, main);
    assert!(!has_label(cx, main, "Split needs a wider pane"));
}

// AC 38
// GIVEN no project and the settings window open
// THEN "settings-notices" does not exist
// AND "settings-bar" is 49 px high
// WHEN "edit-settings-file" is clicked
// THEN "settings-notices" exists within 10 s
// AND "settings-bar" is 49 px high
// WHEN the notice's button is clicked
// THEN "settings-notices" does not exist
#[gpui_kit::test]
async fn notice_strip_exists_only_with_notices(cx: &mut TestAppContext) {
    let (_root, core) = start(cx, None).await;
    let mut state = core.state();
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);

    assert!(!has(cx, settings, "settings-notices"));
    assert_near(
        rect(cx, settings, "settings-bar").h,
        SETTINGS_BAR_HEIGHT,
        "settings-bar before the notice",
    );

    click(cx, settings, "edit-settings-file");
    within(cx, state.wait_for(|s| s.notices.len() == 1))
        .await
        .unwrap();
    cx.wait_for(settings, timeout(), |window, _| {
        window.try_find("settings-notices").is_some()
    })
    .await;
    assert_near(
        rect(cx, settings, "settings-bar").h,
        SETTINGS_BAR_HEIGHT,
        "settings-bar with the notice",
    );

    let notice_id = state.borrow().notices[0].notice_id;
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
        window.try_find("settings-notices").is_none()
    })
    .await;
}

// AC 38a
// GIVEN settings.toml with a theme name of 400 words and a U+202E, which its message repeats
// WHEN the settings window is open
// THEN "settings-notices" is 120 px high
// AND its text has the words but not the U+202E
#[gpui_kit::test]
async fn a_long_notice_leaves_room_for_the_page(cx: &mut TestAppContext) {
    let broken = format!("theme = \"\u{202e}{}\"\n", "word ".repeat(NOTICE_WORDS));
    let (_root, core) = start_with(cx, std::env::var_os("PATH"), Some(&broken)).await;
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);

    cx.wait_for(settings, timeout(), |window, _| {
        window.try_find("settings-notices").is_some()
    })
    .await;
    assert_near(
        rect(cx, settings, "settings-notices").h,
        NOTICES_HEIGHT,
        "settings-notices with a long notice",
    );
    let text = texts_within(cx, settings, "settings-notices").concat();
    assert!(
        text.contains("word word") && !text.contains('\u{202e}'),
        "{text}"
    );
}

async fn status_bar_off(cx: &mut TestAppContext, settings: AnyWindowHandle) {
    cx.wait_for(settings, timeout(), |window, _| {
        window.within("setting-StatusBar").find("check").checked() == Some(false)
    })
    .await;
}

fn input_holds(cx: &mut TestAppContext, window: AnyWindowHandle, text: &'static str) -> bool {
    cx.update_window(window, |_, window, _| {
        window
            .elements()
            .iter()
            .any(|element| element.role() == Some(Role::TextInput) && element.value() == Some(text))
    })
    .unwrap()
}

// AC 39
// GIVEN the settings window opened by the test on a core, in user scope
// AND "UI font size" is clicked and nothing is typed, so its field shows "14"
// WHEN SetSetting(UiFontSize(20)) is sent
// THEN within 10 s the field, still focused, shows "20"
#[gpui_kit::test]
async fn focused_untouched_field_follows_a_stored_value(cx: &mut TestAppContext) {
    let (_root, core) = start(cx, std::env::var_os("PATH")).await;
    let core = Arc::new(core);
    let settings = open_settings_on(cx, core.clone()).await;
    activate(cx, settings);

    click_label_within(cx, settings, "setting-UiFontSize", "UI font size");
    assert_eq!(
        field(cx, settings, "setting-UiFontSize").as_deref(),
        Some("14")
    );
    core.send(UiMsg::SetSetting(Setting::UiFontSize(20)));

    cx.wait_for(settings, timeout(), |window, _| {
        field_focus(window, "setting-UiFontSize")
            && field_text(window, "setting-UiFontSize").as_deref() == Some("20")
    })
    .await;
}

// AC 40
// GIVEN the settings window opened by the test on a core, in user scope
// AND "1" is typed over the text of "UI font size", which writes nothing: no number in range
// WHEN SetSetting(UiFontSize(20)) and SetSetting(StatusBar(false)) are sent
// THEN the "check" in "setting-StatusBar" is unchecked within 10 s
// AND the field still shows "1"
#[gpui_kit::test]
async fn typed_text_is_kept_over_a_stored_value(cx: &mut TestAppContext) {
    let (_root, core) = start(cx, std::env::var_os("PATH")).await;
    let core = Arc::new(core);
    let settings = open_settings_on(cx, core.clone()).await;
    activate(cx, settings);

    click_label_within(cx, settings, "setting-UiFontSize", "UI font size");
    press(cx, settings, "secondary-a");
    input(cx, settings, "1");
    core.send(UiMsg::SetSetting(Setting::UiFontSize(20)));
    core.send(UiMsg::SetSetting(Setting::StatusBar(false)));

    status_bar_off(cx, settings).await;
    assert_eq!(
        field(cx, settings, "setting-UiFontSize").as_deref(),
        Some("1")
    );
}

// AC 41
// GIVEN settings.toml with code_font = "No Such Font 7c1", and the settings window opened by the test on a core
// AND the "Code font" menu is open and "mono" is typed in its search
// WHEN SetSetting(StatusBar(false)) is sent
// THEN the "check" in "setting-StatusBar" is unchecked within 10 s
// AND the menu's search still holds "mono"
#[gpui_kit::test]
async fn open_font_menu_keeps_its_search(cx: &mut TestAppContext) {
    let (_root, core) = start_with(
        cx,
        std::env::var_os("PATH"),
        Some("code_font = \"No Such Font 7c1\"\n"),
    )
    .await;
    let core = Arc::new(core);
    let settings = open_settings_on(cx, core.clone()).await;
    activate(cx, settings);

    click_label_within(cx, settings, "setting-CodeFont", "Code font");
    assert!(menu_open(cx, settings));
    input(cx, settings, "mono");
    core.send(UiMsg::SetSetting(Setting::StatusBar(false)));

    status_bar_off(cx, settings).await;
    assert!(input_holds(cx, settings, "mono"));
}

fn scroll_to_end(cx: &mut TestAppContext, settings: AnyWindowHandle) {
    cx.update_window(settings, |_, window, cx| {
        window.scroll(
            "settings-page",
            ScrollDelta::Pixels(point(px(0.), px(-SCROLL_TO_END))),
            cx,
        );
    })
    .unwrap();
    settle(cx, settings);
    assert!(!rect(cx, settings, "setting-Theme").inside(rect(cx, settings, "settings-page")));
}

// AC 42
// GIVEN the settings window is 640 x 420, with Appearance scrolled to its end
// WHEN the search is clicked and "s" is typed, which every setting matches
// THEN "setting-Theme" lies inside "settings-page", at its top
#[gpui_kit::test]
async fn search_starts_at_the_top(cx: &mut TestAppContext) {
    let (_root, core) = start(cx, std::env::var_os("PATH")).await;
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);
    cx.simulate_window_resize(settings, size(px(SMALL_WIDTH), px(SMALL_HEIGHT)));
    settle(cx, settings);
    scroll_to_end(cx, settings);

    click(cx, settings, "settings-search");
    input(cx, settings, "s");

    let page = rect(cx, settings, "settings-page");
    let row = rect(cx, settings, "setting-Theme");
    assert!(row.inside(page), "setting-Theme is outside settings-page");
    assert_near(
        row.y - page.y,
        PAGE_PAD_TOP,
        "setting-Theme below the top of settings-page",
    );
}

// AC 42a
// GIVEN the settings window is 640 x 420, with Appearance scrolled to its end
// WHEN "settings-nav-Diff" is clicked, then "settings-nav-Appearance"
// THEN "setting-Theme" is where it was before the scrolling
#[gpui_kit::test]
async fn a_chosen_page_starts_at_the_top(cx: &mut TestAppContext) {
    let (_root, core) = start(cx, std::env::var_os("PATH")).await;
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);
    cx.simulate_window_resize(settings, size(px(SMALL_WIDTH), px(SMALL_HEIGHT)));
    settle(cx, settings);
    let before = rect(cx, settings, "setting-Theme");
    scroll_to_end(cx, settings);

    click(cx, settings, "settings-nav-Diff");
    click(cx, settings, "settings-nav-Appearance");

    assert_near(
        rect(cx, settings, "setting-Theme").y,
        before.y,
        "setting-Theme on the page chosen again",
    );
}

// AC 42b
// GIVEN the settings window open in project scope of "/alpha"
// WHEN a folder that is no repository is opened, and "settings-nav-Appearance" is clicked
// AND "/alpha" is opened again
// THEN "scope-user" is toggled
// AND "setting-Theme" exists
#[gpui_kit::test]
async fn a_project_that_fails_to_open_ends_the_project_scope(cx: &mut TestAppContext) {
    let folder = TempDir::new().unwrap();
    let alpha = folder.path().join("alpha");
    let plain = folder.path().join("plain");
    build_repo_with_changes(&alpha);
    std::fs::create_dir(&plain).unwrap();
    let (_root, core) = start(cx, std::env::var_os("PATH")).await;
    let mut state = core.state();
    open_ready(cx, &core, &alpha).await;
    let core = Arc::new(core);
    let settings = open_settings_on(cx, core.clone()).await;
    click(cx, settings, "scope-project");

    core.send(UiMsg::OpenProject(Source::Local { path: plain }));
    within(
        cx,
        state.wait_for(|s| {
            s.projects
                .iter()
                .any(|project| matches!(project.load, ProjectLoad::Failed(_)))
        }),
    )
    .await
    .unwrap();
    cx.wait_for(settings, timeout(), |window, _| {
        window.try_find("scope-project").is_none()
    })
    .await;
    click(cx, settings, "settings-nav-Appearance");

    core.send(UiMsg::OpenProject(Source::Local { path: alpha }));
    cx.wait_for(settings, timeout(), |window, _| {
        window.try_find("scope-user").is_some()
    })
    .await;
    assert_eq!(
        element(cx, settings, None, "scope-user").checked(),
        Some(true)
    );
    assert!(is_drawn(cx, settings, "setting-Theme"));
}
