#![allow(clippy::disallowed_methods)]

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::base::test_support::texts;
use gpui_kit::component::diff::{DiffLinePosition, DiffSide};
use gpui_kit::test::{TestAppContextExt, TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Bounds, Entity, MouseButton, Pixels, Point, TestAppContext,
    Window, WindowBounds, WindowOptions, point, px, size,
};
use rever::review_pane::Cursor;
use rever::workspace::{Workspace, apply_settings, bind_keys};
use rever_core::{Core, CoreConfig, FileLoad, Load, ProjectLoad, Settings, Source, State, UiMsg};
#[cfg(unix)]
use rever_testkit::{FixtureRepo, editor_bin, fake_editor};
use rever_testkit::{clean_repo, diff_repo, sidebar_repo};
use rever_ui::Metrics;
use tempfile::TempDir;

const METRICS: Metrics = Metrics {
    title_bar: px(34.),
    status_bar: px(30.),
    panel_head: px(32.),
    control: px(28.),
    window_control_width: px(46.),
    window_min: size(px(800.), px(500.)),
    window_initial: size(px(1280.), px(800.)),
};

const UI_TIMEOUT: Duration = Duration::from_secs(5);
const PANEL_FRAMES: usize = 2;
const NARROW_WIDTH: f32 = 900.;
const NARROW_HEIGHT: f32 = 800.;
const NEW_CHAT_HEIGHT: f32 = 24.;
const STATUS_NOTE_HEIGHT: f32 = 20.;
const PAST_LOADING_DELAY: Duration = Duration::from_millis(300);
const IDLE_WAIT: Duration = Duration::from_millis(5);
const SHORT_WINDOW: f32 = 550.;
const TALL_WINDOW: f32 = 1000.;
const SAVED_TERMINAL: u16 = 700;
const DIFF_ROOM: f32 = 200.;
const HANDLE_AND_BORDER: f32 = 5.;
const PLAIN_VIEW_FIRST_LINE: f32 = 48.;

async fn harness<R>(
    cx: &mut TestAppContext,
    receiver: fn(&Core) -> R,
) -> (TempDir, AnyWindowHandle, R) {
    harness_with(cx, None, None, receiver).await
}

async fn harness_with<R>(
    cx: &mut TestAppContext,
    settings: Option<&str>,
    folder: Option<&Path>,
    receiver: fn(&Core) -> R,
) -> (TempDir, AnyWindowHandle, R) {
    let (root, window, _, state) = build(
        cx,
        settings,
        folder,
        std::env::var_os("PATH"),
        None,
        receiver,
    )
    .await;
    settle(cx, window);

    (root, window, state)
}

async fn build<R>(
    cx: &mut TestAppContext,
    settings: Option<&str>,
    folder: Option<&Path>,
    search_path: Option<OsString>,
    visual: Option<OsString>,
    receiver: fn(&Core) -> R,
) -> (TempDir, AnyWindowHandle, Entity<Workspace>, R) {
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
        visual,
        editor: None,
        keyring: None,
        ssh: rever_core::SshConfig::default(),
    };
    fs::create_dir_all(&config.config_dir).unwrap();
    if let Some(text) = settings {
        fs::write(config.config_dir.join("settings.toml"), text).unwrap();
    }
    let core = Core::start(config).unwrap();
    if let Some(path) = folder {
        core.send(UiMsg::OpenProject(Source::Local {
            path: path.to_path_buf(),
        }));
        core.state()
            .wait_for(|s| {
                s.projects
                    .iter()
                    .all(|project| matches!(project.load, ProjectLoad::Ready(_)))
                    && s.reviews.values().any(|review| review.load == Load::Ready)
            })
            .await
            .unwrap();
    }
    let state = receiver(&core);

    let (window, workspace) = cx
        .update(|cx| {
            let options = rever_ui::window_options("rever", "rever", cx);
            gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| Workspace::new(core, window, cx))
            })
        })
        .await
        .unwrap();

    (root, window, workspace, state)
}

fn settle(cx: &mut TestAppContext, window: AnyWindowHandle) {
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| window.render_frame(cx))
        .unwrap();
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

fn click(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) {
    cx.update_window(window, |_, window, cx| window.click(id, cx))
        .unwrap();
    settle(cx, window);
}

fn click_label(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str) {
    cx.update_window(window, |_, window, cx| {
        let center = window.find_by_label(label).bounds().center();
        window.pointer_move(center, None, cx);
        window.pointer_down(center, MouseButton::Left, cx);
        window.pointer_up(center, MouseButton::Left, cx);
    })
    .unwrap();
    settle(cx, window);
}

fn click_at(cx: &mut TestAppContext, window: AnyWindowHandle, at: Point<Pixels>) {
    cx.update_window(window, |_, window, cx| {
        window.pointer_move(at, None, cx);
        window.pointer_down(at, MouseButton::Left, cx);
        window.pointer_up(at, MouseButton::Left, cx);
    })
    .unwrap();
    settle(cx, window);
}

fn has_label(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str) -> bool {
    cx.update_window(window, |_, window, _| {
        window.try_find_by_label(label).is_some()
    })
    .unwrap()
}

fn height_of(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> f32 {
    cx.update_window(window, |_, window, _| {
        f32::from(window.find(id).bounds().size.height)
    })
    .unwrap()
}

fn has_row(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str) -> bool {
    cx.update_window(window, |_, window, _| {
        window.within("palette").try_find_by_label(label).is_some()
    })
    .unwrap()
}

fn shows_text(window: &Window, text: &str) -> bool {
    texts(window)
        .iter()
        .any(|shown| shown.visible() && shown.text() == text)
}

fn has_text(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) -> bool {
    cx.update_window(window, |_, window, _| shows_text(window, text))
        .unwrap()
}

async fn wait_for_text(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) {
    cx.wait_for(window, UI_TIMEOUT, |window, _| shows_text(window, text))
        .await;
    settle(cx, window);
    settle(cx, window);
}

fn review_ready(state: &Arc<State>) -> bool {
    state
        .reviews
        .values()
        .any(|review| review.load == Load::Ready)
}

async fn open_fixture(cx: &mut TestAppContext, window: AnyWindowHandle, path: &Path) {
    press(cx, window, "secondary-shift-p");
    input(cx, window, "open folder");
    press(cx, window, "enter");
    cx.simulate_path_prompt_response(|_| Some(vec![path.to_path_buf()]));
    settle(cx, window);
}

fn palette_has(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str) -> bool {
    press(cx, window, "secondary-shift-p");
    let found = has_row(cx, window, label);
    press(cx, window, "escape");
    found
}

// GIVEN a rever window on a real PATH
// WHEN the diff_repo fixture is opened through the palette
// THEN the label "Unified" exists
// AND the texts hold "+1" and "−3" (U+2212)
#[gpui_kit::test]
async fn opening_a_repo_shows_the_diff(cx: &mut TestAppContext) {
    let fixture = diff_repo();
    let (_root, window, mut state) = harness(cx, Core::state).await;

    open_fixture(cx, window, fixture.path()).await;
    state.wait_for(review_ready).await.unwrap();
    wait_for_text(cx, window, "+1").await;

    assert!(has_label(cx, window, "Unified"));
    assert!(has_text(cx, window, "+1"));
    assert!(has_text(cx, window, "\u{2212}3"));
}

// GIVEN the diff_repo fixture opened with the project Ready before the window exists
// WHEN the window is settled and no further message is sent
// THEN the texts hold "+1" and "−3" (U+2212)
#[gpui_kit::test]
async fn a_review_ready_before_the_window_shows_the_diff(cx: &mut TestAppContext) {
    let fixture = diff_repo();
    let (_root, window, _, _state) = build(
        cx,
        None,
        Some(fixture.path()),
        std::env::var_os("PATH"),
        None,
        Core::state,
    )
    .await;

    cx.update_window(window, |_, window, cx| window.render_frame(cx))
        .unwrap();

    assert!(has_text(cx, window, "+1"));
    assert!(has_text(cx, window, "\u{2212}3"));

    settle(cx, window);

    assert!(has_text(cx, window, "+1"));
    assert!(has_text(cx, window, "\u{2212}3"));
}

// GIVEN the diff_repo fixture opened
// WHEN the palette opens
// THEN it holds the rows "Split diff" and "Hide whitespace changes"
// WHEN "split diff" is typed and enter is pressed
// AND the palette opens again
// THEN it holds the row "Unified diff"
// AND it holds no row "Split diff"
#[gpui_kit::test]
async fn palette_switches_the_view(cx: &mut TestAppContext) {
    let fixture = diff_repo();
    let (_root, window, mut state) = harness(cx, Core::state).await;
    open_fixture(cx, window, fixture.path()).await;
    state.wait_for(review_ready).await.unwrap();
    wait_for_text(cx, window, "+1").await;

    press(cx, window, "secondary-shift-p");

    assert!(has_row(cx, window, "Split diff"));
    assert!(has_row(cx, window, "Hide whitespace changes"));

    input(cx, window, "split diff");
    press(cx, window, "enter");
    press(cx, window, "secondary-shift-p");

    assert!(has_row(cx, window, "Unified diff"));
    assert!(!has_row(cx, window, "Split diff"));
}

// GIVEN the diff_repo fixture opened
// WHEN u is pressed and the palette opens
// THEN the palette holds the row "Unified diff"
// WHEN escape is pressed, then u, and the palette opens again
// THEN the palette holds the row "Split diff"
#[gpui_kit::test]
async fn u_switches_the_view_and_survives_the_palette(cx: &mut TestAppContext) {
    let fixture = diff_repo();
    let (_root, window, mut state) = harness(cx, Core::state).await;
    open_fixture(cx, window, fixture.path()).await;
    state.wait_for(review_ready).await.unwrap();
    wait_for_text(cx, window, "+1").await;

    press(cx, window, "u");
    press(cx, window, "secondary-shift-p");

    assert!(has_row(cx, window, "Unified diff"));

    press(cx, window, "escape");
    press(cx, window, "u");
    press(cx, window, "secondary-shift-p");

    assert!(has_row(cx, window, "Split diff"));
}

// GIVEN the diff_repo fixture opened
// WHEN the toggle "Split" is clicked, then u is pressed, and the palette opens
// THEN the palette holds the row "Split diff"
#[gpui_kit::test]
async fn toolbar_click_keeps_u_working(cx: &mut TestAppContext) {
    let fixture = diff_repo();
    let (_root, window, mut state) = harness(cx, Core::state).await;
    open_fixture(cx, window, fixture.path()).await;
    state.wait_for(review_ready).await.unwrap();
    wait_for_text(cx, window, "+1").await;

    click_label(cx, window, "Split");
    press(cx, window, "u");
    press(cx, window, "secondary-shift-p");

    assert!(has_row(cx, window, "Split diff"));
}

// AC 120
// GIVEN the diff_repo fixture opened and the diff clicked
// WHEN the empty title bar is clicked and u is pressed
// AND the empty status bar is clicked and u is pressed
// AND an empty part of the sidebar head is clicked and u is pressed
// THEN the mode toggles each time: the palette offers "Unified diff", then not, then again
#[gpui_kit::test]
async fn u_works_after_a_click_on_empty_chrome(cx: &mut TestAppContext) {
    let fixture = diff_repo();
    let (_root, window, mut state) = harness(cx, Core::state).await;
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
    open_fixture(cx, window, fixture.path()).await;
    state.wait_for(review_ready).await.unwrap();
    wait_for_text(cx, window, "+1").await;
    click(cx, window, "review-body");

    let empty_spots = cx
        .update_window(window, |_, window, _| {
            let picker = window.find("target-picker").bounds();
            let tab = window.find("sidebar-tab-history").bounds();
            let body = window.find("review-body").bounds();
            let viewport = window.viewport_size();
            assert!(picker.right() < viewport.width && tab.right() < body.left());
            [
                Point::new((picker.right() + viewport.width) / 2., picker.center().y),
                Point::new(
                    viewport.width / 2.,
                    viewport.height - METRICS.status_bar / 2.,
                ),
                Point::new((tab.right() + body.left()) / 2., tab.center().y),
            ]
        })
        .unwrap();
    let split = empty_spots.map(|at| {
        click_at(cx, window, at);
        press(cx, window, "u");
        palette_has(cx, window, "Unified diff")
    });

    assert_eq!(split, [true, false, true]);
}

// GIVEN the diff_repo fixture opened
// WHEN "target-picker" is clicked, escape is pressed, then u, and the palette opens
// THEN the palette holds the row "Unified diff"
#[gpui_kit::test]
async fn u_survives_the_target_picker(cx: &mut TestAppContext) {
    let fixture = diff_repo();
    let (_root, window, mut state) = harness(cx, Core::state).await;
    open_fixture(cx, window, fixture.path()).await;
    state.wait_for(review_ready).await.unwrap();
    wait_for_text(cx, window, "+1").await;

    click(cx, window, "target-picker");
    press(cx, window, "escape");
    press(cx, window, "u");
    press(cx, window, "secondary-shift-p");

    assert!(has_row(cx, window, "Unified diff"));
}

// AC 26
// GIVEN the diff_repo fixture opened, then secondary-r pressed so the assistant is open
// AND the palette holds the row "Split diff"
// WHEN "close-assistant" is clicked
// THEN the core's state has the assistant closed
// WHEN u is pressed, and the palette opens
// THEN the palette holds the row "Unified diff"
#[gpui_kit::test]
async fn close_assistant_keeps_u_working(cx: &mut TestAppContext) {
    let fixture = diff_repo();
    let (_root, window, mut state) = harness(cx, Core::state).await;
    open_fixture(cx, window, fixture.path()).await;
    state.wait_for(review_ready).await.unwrap();
    wait_for_text(cx, window, "+1").await;
    press(cx, window, "secondary-r");
    state.wait_for(|s| s.layout.assistant.open).await.unwrap();
    settle_panels(cx, window);
    assert!(palette_has(cx, window, "Split diff"));

    click(cx, window, "close-assistant");

    state.wait_for(|s| !s.layout.assistant.open).await.unwrap();
    press(cx, window, "u");
    press(cx, window, "secondary-shift-p");
    assert!(has_row(cx, window, "Unified diff"));
}

fn toggled(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> Option<bool> {
    cx.update_window(window, |_, window, _| window.find(id).checked())
        .unwrap()
}

// AC 37 (split)
// GIVEN the diff_repo fixture opened, the diff in Unified
// THEN "unified" is toggled and "split" is not
// WHEN "split" is clicked
// THEN "split" is toggled
// WHEN "split" is clicked again
// THEN "split" is still toggled
#[gpui_kit::test]
async fn split_stays_toggled_after_a_second_click(cx: &mut TestAppContext) {
    let fixture = diff_repo();
    let (_root, window, mut state) = harness(cx, Core::state).await;
    open_fixture(cx, window, fixture.path()).await;
    state.wait_for(review_ready).await.unwrap();
    wait_for_text(cx, window, "+1").await;
    assert_eq!(toggled(cx, window, "unified"), Some(true));
    assert_eq!(toggled(cx, window, "split"), Some(false));

    click(cx, window, "split");
    assert_eq!(toggled(cx, window, "split"), Some(true));

    click(cx, window, "split");
    assert_eq!(toggled(cx, window, "split"), Some(true));
}

// GIVEN the diff_repo fixture opened
// WHEN ? is pressed
// THEN the palette holds the row "Unified or split"
#[gpui_kit::test]
async fn shortcut_list_has_unified_or_split(cx: &mut TestAppContext) {
    let fixture = diff_repo();
    let (_root, window, mut state) = harness(cx, Core::state).await;
    open_fixture(cx, window, fixture.path()).await;
    state.wait_for(review_ready).await.unwrap();
    wait_for_text(cx, window, "+1").await;

    press(cx, window, "?");

    assert!(has_row(cx, window, "Unified or split"));
}

// GIVEN settings.toml is "single_key_shortcuts = false\n" before the core starts
// AND the diff_repo fixture opened
// WHEN the palette opens, "keyboard shortcuts" is typed and enter is pressed
// THEN the shortcut list shows the row "Command palette"
// AND no label "Unified or split" exists
#[gpui_kit::test]
async fn shortcut_list_without_single_keys_has_no_unified_or_split(cx: &mut TestAppContext) {
    let fixture = diff_repo();
    let (_root, window, mut state) = harness_with(
        cx,
        Some("single_key_shortcuts = false\n"),
        None,
        Core::state,
    )
    .await;
    open_fixture(cx, window, fixture.path()).await;
    state.wait_for(review_ready).await.unwrap();
    wait_for_text(cx, window, "+1").await;

    press(cx, window, "secondary-shift-p");
    input(cx, window, "keyboard shortcuts");
    press(cx, window, "enter");

    assert!(has_row(cx, window, "Command palette"));
    assert!(!has_label(cx, window, "Unified or split"));
}

// GIVEN the diff_repo fixture opened
// WHEN the palette runs "hide whitespace"
// THEN the core's state has hide_whitespace
// AND the label "Whitespace hidden" exists
// WHEN "Whitespace hidden" is clicked
// THEN the core's state has no hide_whitespace
// AND the label "Whitespace hidden" is gone
#[gpui_kit::test]
async fn whitespace_flag_shows_and_undoes(cx: &mut TestAppContext) {
    let fixture = diff_repo();
    let (_root, window, mut state) = harness(cx, Core::state).await;
    open_fixture(cx, window, fixture.path()).await;
    state.wait_for(review_ready).await.unwrap();
    wait_for_text(cx, window, "+1").await;

    press(cx, window, "secondary-shift-p");
    input(cx, window, "hide whitespace");
    press(cx, window, "enter");

    state.wait_for(|s| s.hide_whitespace).await.unwrap();
    settle(cx, window);
    assert!(has_label(cx, window, "Whitespace hidden"));

    click_label(cx, window, "Whitespace hidden");

    state.wait_for(|s| !s.hide_whitespace).await.unwrap();
    settle(cx, window);
    assert!(!has_label(cx, window, "Whitespace hidden"));
}

// AC 25
// GIVEN the diff_repo fixture opened
// WHEN the palette runs "hide whitespace"
// THEN the status bar button "whitespace-hidden" is 20 px high
#[gpui_kit::test]
async fn whitespace_note_is_20_px_high(cx: &mut TestAppContext) {
    let fixture = diff_repo();
    let (_root, window, mut state) = harness(cx, Core::state).await;
    open_fixture(cx, window, fixture.path()).await;
    state.wait_for(review_ready).await.unwrap();
    wait_for_text(cx, window, "+1").await;

    press(cx, window, "secondary-shift-p");
    input(cx, window, "hide whitespace");
    press(cx, window, "enter");

    state.wait_for(|s| s.hide_whitespace).await.unwrap();
    settle(cx, window);
    assert_eq!(
        height_of(cx, window, "whitespace-hidden"),
        STATUS_NOTE_HEIGHT
    );
}

// GIVEN the diff_repo fixture opened
// WHEN review-pane is hovered and right-clicked
// AND "Hide whitespace changes" is clicked
// THEN the core's state has hide_whitespace
#[gpui_kit::test]
async fn right_click_hides_whitespace(cx: &mut TestAppContext) {
    let fixture = diff_repo();
    let (_root, window, mut state) = harness(cx, Core::state).await;
    open_fixture(cx, window, fixture.path()).await;
    state.wait_for(review_ready).await.unwrap();
    wait_for_text(cx, window, "+1").await;

    cx.update_window(window, |_, window, cx| {
        window.hover("review-pane", cx);
        window.right_click("review-pane", cx);
    })
    .unwrap();
    settle(cx, window);
    click_label(cx, window, "Hide whitespace changes");

    state.wait_for(|s| s.hide_whitespace).await.unwrap();
}

// AC 24
// GIVEN the diff_repo fixture opened, then secondary-r pressed so the assistant is open
// THEN the button "new-chat" is 24 px high
#[gpui_kit::test]
async fn new_chat_button_is_24_px_high(cx: &mut TestAppContext) {
    let fixture = diff_repo();
    let (_root, window, mut state) = harness(cx, Core::state).await;
    open_fixture(cx, window, fixture.path()).await;
    state.wait_for(review_ready).await.unwrap();
    wait_for_text(cx, window, "+1").await;

    press(cx, window, "secondary-r");
    state.wait_for(|s| s.layout.assistant.open).await.unwrap();
    settle_panels(cx, window);

    assert_eq!(height_of(cx, window, "new-chat"), NEW_CHAT_HEIGHT);
}

// AC 25
// GIVEN the diff_repo fixture opened, the assistant open and the center under 760 px
// WHEN escape and then u are pressed
// THEN the status bar button "split-note" is 20 px high
#[gpui_kit::test]
async fn split_note_is_20_px_high(cx: &mut TestAppContext) {
    let fixture = diff_repo();
    let (_root, window, mut state) = harness(cx, Core::state).await;
    open_fixture(cx, window, fixture.path()).await;
    state.wait_for(review_ready).await.unwrap();
    wait_for_text(cx, window, "+1").await;

    press(cx, window, "secondary-r");
    settle_panels(cx, window);
    press(cx, window, "secondary-shift-p");
    press(cx, window, "escape");
    press(cx, window, "u");

    state.wait_for(|s| !s.layout.assistant.open).await.unwrap();
    settle_panels(cx, window);
    assert_eq!(height_of(cx, window, "split-note"), STATUS_NOTE_HEIGHT);
}

// GIVEN the diff_repo fixture opened, then secondary-r pressed so the assistant is open and the center is under 760 px
// AND the palette shows the row "Split diff"
// WHEN escape and then u are pressed
// THEN the core's state has the assistant closed
// AND the label "Assistant panel hidden for split" exists
// AND the palette shows the row "Unified diff"
// WHEN the label "Assistant panel hidden for split" is clicked
// THEN the core's state has the assistant open
// AND the note is gone
// AND the palette shows the row "Split diff"
#[gpui_kit::test]
async fn split_hides_the_assistant_when_that_fits(cx: &mut TestAppContext) {
    let fixture = diff_repo();
    let (_root, window, mut state) = harness(cx, Core::state).await;
    open_fixture(cx, window, fixture.path()).await;
    state.wait_for(review_ready).await.unwrap();
    wait_for_text(cx, window, "+1").await;

    press(cx, window, "secondary-r");
    settle_panels(cx, window);
    press(cx, window, "secondary-shift-p");

    assert!(has_row(cx, window, "Split diff"));

    press(cx, window, "escape");
    press(cx, window, "u");

    state.wait_for(|s| !s.layout.assistant.open).await.unwrap();
    settle_panels(cx, window);
    assert!(has_label(cx, window, "Assistant panel hidden for split"));
    assert!(palette_has(cx, window, "Unified diff"));

    click_label(cx, window, "Assistant panel hidden for split");

    state.wait_for(|s| s.layout.assistant.open).await.unwrap();
    settle_panels(cx, window);
    assert!(!has_label(cx, window, "Assistant panel hidden for split"));
    assert!(palette_has(cx, window, "Split diff"));
}

// GIVEN the diff_repo fixture opened
// WHEN the window is resized to 900 by 800 and settled
// AND secondary-r and then u are pressed
// THEN the core's state still has the assistant open
// AND the label "Split needs a wider pane" exists
// AND the palette shows the row "Split diff"
#[gpui_kit::test]
async fn split_says_when_it_cannot_fit(cx: &mut TestAppContext) {
    let fixture = diff_repo();
    let (_root, window, mut state) = harness(cx, Core::state).await;
    open_fixture(cx, window, fixture.path()).await;
    state.wait_for(review_ready).await.unwrap();
    wait_for_text(cx, window, "+1").await;

    cx.simulate_window_resize(window, size(px(NARROW_WIDTH), px(NARROW_HEIGHT)));
    settle(cx, window);
    settle(cx, window);
    press(cx, window, "secondary-r");
    settle_panels(cx, window);
    press(cx, window, "u");
    settle_panels(cx, window);

    assert!(state.borrow().layout.assistant.open);
    assert!(has_label(cx, window, "Split needs a wider pane"));
    assert!(palette_has(cx, window, "Split diff"));
}

// GIVEN the clean_repo fixture opened
// THEN the texts hold "No uncommitted changes"
// WHEN the label "Pick a branch" is clicked
// THEN the label "topic" exists
// WHEN "topic" is clicked
// THEN the review turns Ready with one file
// AND the label "Unified" exists
#[gpui_kit::test]
async fn clean_tree_offers_a_branch(cx: &mut TestAppContext) {
    let fixture = clean_repo();
    let (_root, window, mut state) = harness(cx, Core::state).await;

    open_fixture(cx, window, fixture.path()).await;
    state.wait_for(review_ready).await.unwrap();
    wait_for_text(cx, window, "No uncommitted changes").await;

    assert!(has_text(cx, window, "No uncommitted changes"));

    click_label(cx, window, "Pick a branch");

    assert!(has_label(cx, window, "topic"));

    click_label(cx, window, "topic");

    state
        .wait_for(|s| {
            s.reviews
                .values()
                .any(|review| review.load == Load::Ready && review.files.len() == 1)
        })
        .await
        .unwrap();
    cx.wait_for(window, UI_TIMEOUT, |window, _| {
        window.try_find_by_label("Unified").is_some()
    })
    .await;
}

// GIVEN the diff_repo fixture opened
// WHEN "target-picker" is clicked and the row "same" is clicked
// THEN the texts hold "No changed files"
// AND no label "Pick a branch" exists
#[gpui_kit::test]
async fn empty_branch_says_no_changed_files(cx: &mut TestAppContext) {
    let fixture = diff_repo();
    let (_root, window, mut state) = harness(cx, Core::state).await;
    open_fixture(cx, window, fixture.path()).await;
    state.wait_for(review_ready).await.unwrap();
    wait_for_text(cx, window, "+1").await;

    click(cx, window, "target-picker");
    click_label(cx, window, "same");
    wait_for_text(cx, window, "No changed files").await;

    assert!(has_text(cx, window, "No changed files"));
    assert!(!has_label(cx, window, "Pick a branch"));
}

// GIVEN a rever window with no project
// WHEN the palette opens
// THEN it holds no row "Split diff", "Unified diff" or "Hide whitespace changes"
#[gpui_kit::test]
async fn no_diff_rows_without_a_review(cx: &mut TestAppContext) {
    let (_root, window, _state) = harness(cx, Core::state).await;

    press(cx, window, "secondary-shift-p");

    assert!(has_row(cx, window, "Keyboard shortcuts"));
    assert!(!has_row(cx, window, "Split diff"));
    assert!(!has_row(cx, window, "Unified diff"));
    assert!(!has_row(cx, window, "Hide whitespace changes"));
}

// GIVEN the clean_repo fixture with two trailing spaces on a.txt's first line in the working tree
// AND settings.toml is "hide_whitespace = true\n" before the core starts
// WHEN the fixture is opened
// THEN the review is Ready with no files
// AND the texts hold "No changes besides whitespace" and not "No uncommitted changes"
// AND the label "Whitespace hidden" exists
// WHEN "Whitespace hidden" is clicked
// THEN the review reloads with one file
// AND the label "Unified" exists
#[gpui_kit::test]
async fn whitespace_only_changes_say_so(cx: &mut TestAppContext) {
    let fixture = clean_repo();
    fs::write(fixture.path().join("a.txt"), "a  \n").unwrap();
    let (_root, window, mut state) =
        harness_with(cx, Some("hide_whitespace = true\n"), None, Core::state).await;

    open_fixture(cx, window, fixture.path()).await;
    state
        .wait_for(|s| {
            s.reviews
                .values()
                .any(|review| review.load == Load::Ready && review.files.is_empty())
        })
        .await
        .unwrap();
    wait_for_text(cx, window, "No changes with whitespace hidden").await;

    assert!(has_text(cx, window, "No changes with whitespace hidden"));
    assert!(!has_text(cx, window, "No uncommitted changes"));
    assert!(has_label(cx, window, "Whitespace hidden"));

    click_label(cx, window, "Whitespace hidden");

    state
        .wait_for(|s| {
            s.reviews
                .values()
                .any(|review| review.load == Load::Ready && review.files.len() == 1)
        })
        .await
        .unwrap();
    cx.wait_for(window, UI_TIMEOUT, |window, _| {
        window.try_find_by_label("Unified").is_some()
    })
    .await;
}

#[cfg(unix)]
fn holdable_git(dir: &Path, hold: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;

    let real = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|dir| dir.join("git"))
        .find(|candidate| candidate.is_file())
        .unwrap();
    let script = dir.join("git");
    fs::write(
        &script,
        format!(
            "#!/bin/sh\nfor a in \"$@\"; do\n  if [ \"$a\" = diff ]; then\n    while [ -e \"{}\" ]; do sleep 0.05; done\n    break\n  fi\ndone\nexec \"{}\" \"$@\"\n",
            hold.display(),
            real.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    script
}

// GIVEN the diff_repo fixture opened, on a git whose diff waits while a hold file exists
// AND the palette shows the row "Split diff"
// WHEN the hold file is created, "target-picker" is clicked and the row "feature" is clicked
// AND the new review is Loading with no files
// THEN the palette holds neither "Split diff" nor "Unified diff"
// WHEN the hold file is removed and the review turns Ready with files
// THEN the palette holds the row "Split diff" again
#[cfg(unix)]
#[gpui_kit::test]
async fn palette_has_no_view_row_while_loading(cx: &mut TestAppContext) {
    let fixture = diff_repo();
    let bin = TempDir::new().unwrap();
    let hold = bin.path().join("hold");
    holdable_git(bin.path(), &hold);
    let (_root, window, _, mut state) = build(
        cx,
        None,
        None,
        Some(bin.path().as_os_str().to_owned()),
        None,
        Core::state,
    )
    .await;
    settle(cx, window);
    open_fixture(cx, window, fixture.path()).await;
    state.wait_for(review_ready).await.unwrap();
    wait_for_text(cx, window, "+1").await;
    assert!(palette_has(cx, window, "Split diff"));

    fs::write(&hold, "").unwrap();
    click(cx, window, "target-picker");
    click_label(cx, window, "feature");
    state
        .wait_for(|s| {
            s.reviews.values().any(|review| {
                matches!(review.load, Load::Loading { .. }) && review.files.is_empty()
            })
        })
        .await
        .unwrap();
    settle(cx, window);

    assert!(!palette_has(cx, window, "Split diff"));
    assert!(!palette_has(cx, window, "Unified diff"));

    fs::remove_file(&hold).unwrap();
    state
        .wait_for(|s| {
            s.reviews
                .values()
                .any(|review| review.load == Load::Ready && !review.files.is_empty())
        })
        .await
        .unwrap();
    settle(cx, window);

    assert!(palette_has(cx, window, "Split diff"));
}

// AC 151
// GIVEN the diff_repo fixture opened, on a git whose diff waits while a hold file exists
// AND the branch "feature" picked, the loading note "Loading feature" shown after its delay
// WHEN the hold file is removed and the app runs one task at a time
// THEN "Loading feature" stays in every frame until the diff is drawn
// Superseded 2026-12-23 (E27, Changed): the note reads "Loading feature…", with the ellipsis
#[cfg(unix)]
#[gpui_kit::test]
async fn the_loading_note_stays_until_the_diff_is_drawn(cx: &mut TestAppContext) {
    let fixture = diff_repo();
    let bin = TempDir::new().unwrap();
    let hold = bin.path().join("hold");
    holdable_git(bin.path(), &hold);
    let (_root, window, _, mut state) = build(
        cx,
        None,
        None,
        Some(bin.path().as_os_str().to_owned()),
        None,
        Core::state,
    )
    .await;
    settle(cx, window);
    open_fixture(cx, window, fixture.path()).await;
    state.wait_for(review_ready).await.unwrap();
    wait_for_text(cx, window, "+1").await;

    fs::write(&hold, "").unwrap();
    click(cx, window, "target-picker");
    click_label(cx, window, "feature");
    cx.executor().advance_clock(PAST_LOADING_DELAY);
    settle(cx, window);
    assert!(has_text(cx, window, "Loading feature…"));

    fs::remove_file(&hold).unwrap();
    let started = Instant::now();
    loop {
        if !cx.executor().tick() {
            std::thread::sleep(IDLE_WAIT);
        }
        let (drawn, noted) = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                (
                    window.try_find("viewed-Cargo.lock").is_some(),
                    shows_text(window, "Loading feature…"),
                )
            })
            .unwrap();
        if drawn {
            break;
        }
        assert!(noted, "the note left before the diff was drawn");
        assert!(started.elapsed() < UI_TIMEOUT, "no diff");
    }
}

struct Split {
    above: f32,
    terminal: f32,
    saved: u16,
}

async fn split_with_a_saved_terminal(cx: &mut TestAppContext, height: f32) -> Split {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        rever_ui::init(METRICS, cx);
        apply_settings(&Settings::default(), cx);
        bind_keys(cx);
    });
    let fixture = diff_repo();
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
    let core = Core::start(config).unwrap();
    core.send(UiMsg::OpenProject(Source::Local {
        path: fixture.path().to_path_buf(),
    }));
    let mut layout = core.state().borrow().layout;
    layout.terminal.open = true;
    layout.terminal.size = SAVED_TERMINAL;
    core.send(UiMsg::SetLayout(layout));
    core.state()
        .wait_for(|s| review_ready(s) && s.layout.terminal == layout.terminal)
        .await
        .unwrap();
    let state = core.state();

    let (window, _) = cx
        .update(|cx| {
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    Default::default(),
                    size(px(NARROW_WIDTH), px(height)),
                ))),
                ..rever_ui::window_options("rever", "rever", cx)
            };
            gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| Workspace::new(core, window, cx))
            })
        })
        .await
        .unwrap();
    settle(cx, window);
    wait_for_text(cx, window, "+1").await;
    settle_panels(cx, window);
    settle_panels(cx, window);

    let (top, handle) = cx
        .update_window(window, |_, window, _| {
            let handle = window
                .within("workbench-rows")
                .find(("resizable-handle", 0usize));
            (
                f32::from(window.find("review-pane").bounds().top()),
                f32::from(handle.bounds().center().y),
            )
        })
        .unwrap();
    let saved = state.borrow().layout.terminal.size;

    Split {
        above: handle - top,
        terminal: height - f32::from(METRICS.status_bar) - handle,
        saved,
    }
}

// AC 159 (a low window)
// GIVEN a window 900 px wide and 550 px high, a review with a diff
// AND the terminal panel open with a saved size of 700 px
// WHEN it is drawn
// THEN the space above the terminal, diff toolbar included, is 200 px, within 5 px
// AND the saved size stays 700
#[gpui_kit::test]
async fn a_saved_terminal_leaves_the_diff_200_px(cx: &mut TestAppContext) {
    let split = split_with_a_saved_terminal(cx, SHORT_WINDOW).await;

    assert!(
        (split.above - DIFF_ROOM).abs() <= HANDLE_AND_BORDER,
        "{} px above the terminal",
        split.above
    );
    assert_eq!(split.saved, SAVED_TERMINAL);
}

// AC 159 (a high window)
// GIVEN the same, in a window 1000 px high
// WHEN it is drawn
// THEN the terminal is 700 px high, within 5 px
// AND the saved size stays 700
#[gpui_kit::test]
async fn a_saved_terminal_is_drawn_whole_in_a_high_window(cx: &mut TestAppContext) {
    let split = split_with_a_saved_terminal(cx, TALL_WINDOW).await;

    assert!(
        (split.terminal - f32::from(SAVED_TERMINAL)).abs() <= HANDLE_AND_BORDER,
        "the terminal is {} px high",
        split.terminal
    );
    assert_eq!(split.saved, SAVED_TERMINAL);
}

fn cursor_of(cx: &mut TestAppContext, workspace: &Entity<Workspace>) -> Option<Cursor> {
    cx.read(|cx| workspace.read(cx).review_pane().read(cx).cursor().cloned())
}

async fn wait_for_id(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) {
    cx.wait_for(window, UI_TIMEOUT, |window, _| {
        window.try_find(id).is_some()
    })
    .await;
    settle_panels(cx, window);
}

#[cfg(unix)]
struct Editor {
    _root: TempDir,
    tmp: TempDir,
    _fixture: FixtureRepo,
    window: AnyWindowHandle,
    repo: Arc<Path>,
}

#[cfg(unix)]
impl Editor {
    async fn open(cx: &mut TestAppContext, name: &str, code: i32) -> Self {
        Self::open_on(cx, diff_repo(), name, code).await
    }

    async fn open_on(cx: &mut TestAppContext, fixture: FixtureRepo, name: &str, code: i32) -> Self {
        let tmp = TempDir::new().unwrap();
        let bin = editor_bin(&tmp.path().join("bin"));
        let visual = fake_editor(&bin, name, &tmp.path().join("out"), code);
        let (root, window, _, state) = build(
            cx,
            None,
            Some(fixture.path()),
            Some(bin.into()),
            Some(visual.into()),
            Core::state,
        )
        .await;
        cx.update_window(window, |_, window, _| window.activate_window())
            .unwrap();
        settle(cx, window);
        wait_for_id(cx, window, "cursor-bar").await;
        let repo = state
            .borrow()
            .projects
            .iter()
            .find_map(|project| match &project.load {
                ProjectLoad::Ready(repo) => Some(repo.path.clone()),
                _ => None,
            })
            .unwrap();

        Self {
            _root: root,
            tmp,
            _fixture: fixture,
            window,
            repo,
        }
    }

    fn wrote(&self, cx: &mut TestAppContext, line: u32, file: &str) {
        let out = self.tmp.path().join("out");
        let expected = format!("fake-visual\n+{line}\n{}\n", self.repo.join(file).display());
        let started = Instant::now();
        while !fs::read_to_string(&out).is_ok_and(|text| text == expected) {
            assert!(
                started.elapsed() < UI_TIMEOUT,
                "the editor got {:?}, not {expected:?}",
                fs::read_to_string(&out)
            );
            std::thread::sleep(IDLE_WAIT);
            settle(cx, self.window);
        }
        fs::remove_file(out).unwrap();
    }

    fn right_click(&self, cx: &mut TestAppContext, id: &'static str) {
        cx.update_window(self.window, |_, window, cx| {
            let at = window.find(id).bounds().center();
            window.pointer_move(at, None, cx);
            window.pointer_down(at, MouseButton::Right, cx);
            window.pointer_up(at, MouseButton::Right, cx);
        })
        .unwrap();
        settle(cx, self.window);
    }

    fn label_y(&self, cx: &mut TestAppContext, label: &str) -> Pixels {
        cx.update_window(self.window, |_, window, _| {
            window.find_by_label(label).bounds().center().y
        })
        .unwrap()
    }
}

// AC 37
// GIVEN the diff_repo fixture, on a fake $VISUAL and a PATH of only git and the fakes
// WHEN secondary-o is pressed, then after each of n, ], k, j, [ and p
// THEN the editor gets (+1, .gitattributes), (+2, .gitattributes), (+6, gen.js), (+5, gen.js),
//   (+6, gen.js), (+1, .gitattributes), (+6, gen.js)
// AND after the first the text "Opening .gitattributes:1" exists
#[cfg(unix)]
#[gpui_kit::test]
async fn secondary_o_opens_the_cursor_line(cx: &mut TestAppContext) {
    let editor = Editor::open(cx, "fake-visual", 0).await;
    let window = editor.window;

    press(cx, window, "secondary-o");

    editor.wrote(cx, 1, ".gitattributes");
    assert!(has_label(cx, window, "Opening .gitattributes:1"));

    for (key, line, file) in [
        ("n", 2, ".gitattributes"),
        ("]", 6, "gen.js"),
        ("k", 5, "gen.js"),
        ("j", 6, "gen.js"),
        ("[", 1, ".gitattributes"),
        ("p", 6, "gen.js"),
    ] {
        press(cx, window, key);
        press(cx, window, "secondary-o");

        editor.wrote(cx, line, file);
    }
}

// AC 37a
// GIVEN the diff_repo fixture on the Changes tab
// WHEN "change-gen.js" is right-clicked
// THEN the menu holds "Mark as viewed", "Open in editor", "Copy path" in that order
// WHEN "Open in editor" is clicked
// THEN the editor gets (+1, gen.js)
// AND the text "Opening gen.js:1" exists
#[cfg(unix)]
#[gpui_kit::test]
async fn the_changes_menu_opens_in_the_editor(cx: &mut TestAppContext) {
    let editor = Editor::open(cx, "fake-visual", 0).await;
    let window = editor.window;
    wait_for_id(cx, window, "change-gen.js").await;

    editor.right_click(cx, "change-gen.js");

    let mark = editor.label_y(cx, "Mark as viewed");
    let open = editor.label_y(cx, "Open in editor");
    let copy = editor.label_y(cx, "Copy path");
    assert!(mark < open && open < copy);

    click_label(cx, window, "Open in editor");

    editor.wrote(cx, 1, "gen.js");
    assert!(has_label(cx, window, "Opening gen.js:1"));
}

// AC 37b
// GIVEN the diff_repo fixture on the Explorer tab
// WHEN "entry-gen.js" is right-clicked
// THEN the menu holds "Open in editor", "Copy path" in that order
// WHEN "Open in editor" is clicked
// THEN the editor gets (+1, gen.js)
#[cfg(unix)]
#[gpui_kit::test]
async fn the_explorer_menu_opens_in_the_editor(cx: &mut TestAppContext) {
    let editor = Editor::open(cx, "fake-visual", 0).await;
    let window = editor.window;
    click(cx, window, "sidebar-tab-explorer");
    wait_for_id(cx, window, "entry-gen.js").await;

    editor.right_click(cx, "entry-gen.js");

    let open = editor.label_y(cx, "Open in editor");
    let copy = editor.label_y(cx, "Copy path");
    assert!(open < copy);

    click_label(cx, window, "Open in editor");

    editor.wrote(cx, 1, "gen.js");
}

// AC 53
// GIVEN the sidebar_repo working tree, its diff shown, the Explorer tree focused by a click on "docs/guide"
// WHEN down highlights the unchanged file docs/guide/intro.md and secondary-o is pressed
// THEN the editor gets (+1, docs/guide/intro.md)
// AC 54
// WHEN enter opens that file in the plain file view, a click there takes the focus and secondary-o is pressed
// THEN the editor gets (+1, docs/guide/intro.md)
// Added 2026-12-23 (AC 60): the editor's own cursor counts, so it goes to line 1 first
#[cfg(unix)]
#[gpui_kit::test]
async fn secondary_o_takes_the_highlighted_row_and_the_open_file(cx: &mut TestAppContext) {
    let editor = Editor::open_on(cx, sidebar_repo(), "fake-visual", 0).await;
    let window = editor.window;
    click(cx, window, "sidebar-tab-explorer");
    wait_for_id(cx, window, "entry-docs").await;
    click(cx, window, "entry-docs");
    wait_for_id(cx, window, "entry-docs/guide").await;
    click(cx, window, "entry-docs/guide");
    wait_for_id(cx, window, "entry-docs/guide/intro.md").await;

    press(cx, window, "down");
    press(cx, window, "secondary-o");

    editor.wrote(cx, 1, "docs/guide/intro.md");

    press(cx, window, "enter");
    wait_for_id(cx, window, "file-view").await;
    click(cx, window, "file-view");
    press(cx, window, "secondary-home");
    press(cx, window, "secondary-o");

    editor.wrote(cx, 1, "docs/guide/intro.md");
}

// AC 60, AC 60a
// GIVEN the unchanged new.txt of the diff_repo fixture open in the plain file view
// WHEN down is pressed twice there, then secondary-o
// THEN the editor gets (+3, new.txt)
// WHEN the view is right-clicked on its first line
// THEN the menu holds "Copy" and "Open in editor", not "Go to Definition", "Cut" or "Paste"
// Added 2026-12-23 (second review): nothing is selected, so "Copy" is disabled
// WHEN "Open in editor" is clicked
// THEN the editor gets (+1, new.txt)
#[cfg(unix)]
#[gpui_kit::test]
async fn the_plain_view_opens_its_own_line(cx: &mut TestAppContext) {
    let editor = Editor::open(cx, "fake-visual", 0).await;
    let window = editor.window;
    click(cx, window, "sidebar-tab-explorer");
    wait_for_id(cx, window, "entry-new.txt").await;
    click(cx, window, "entry-new.txt");
    wait_for_id(cx, window, "file-view").await;
    click(cx, window, "file-view");
    press(cx, window, "secondary-home");
    for _ in 0..2 {
        press(cx, window, "down");
    }

    press(cx, window, "secondary-o");

    editor.wrote(cx, 3, "new.txt");

    let first_line = cx
        .update_window(window, |_, window, _| {
            let view = window.find("file-view").bounds();
            view.origin + point(px(200.), px(PLAIN_VIEW_FIRST_LINE))
        })
        .unwrap();
    cx.update_window(window, |_, window, cx| {
        window.pointer_move(first_line, None, cx);
        window.pointer_down(first_line, MouseButton::Right, cx);
        window.pointer_up(first_line, MouseButton::Right, cx);
    })
    .unwrap();
    settle(cx, window);

    for (label, there) in [
        ("Copy", true),
        ("Open in editor", true),
        ("Go to Definition", false),
        ("Cut", false),
        ("Paste", false),
    ] {
        assert_eq!(has_label(cx, window, label), there, "{label}");
    }
    let copy_disabled = cx
        .update_window(window, |_, window, _| {
            window.find_by_label("Copy").disabled()
        })
        .unwrap();
    assert_eq!(copy_disabled, Some(true));

    click_label(cx, window, "Open in editor");

    editor.wrote(cx, 1, "new.txt");
}

// AC 62
// GIVEN the diff_repo fixture, on a $VISUAL that exits 3
// WHEN secondary-o is pressed and the failure arrives
// THEN the notice is shown and "Opening .gitattributes:1" is not
#[cfg(unix)]
#[gpui_kit::test]
async fn one_note_at_a_time_about_the_editor(cx: &mut TestAppContext) {
    let editor = Editor::open(cx, "fake-fail", 3).await;
    let window = editor.window;
    let failure = "Couldn't open in editor: fake-fail failed (exit status: 3)";
    press(cx, window, "secondary-o");
    cx.wait_for(window, UI_TIMEOUT, |window, _| {
        window.try_find_by_label(failure).is_some()
    })
    .await;
    settle(cx, window);

    assert!(!has_label(cx, window, "Opening .gitattributes:1"));
}

// AC 38
// GIVEN the diff_repo fixture, on a $VISUAL that exits 3
// WHEN secondary-o is pressed
// THEN the text "Couldn't open in editor: fake-fail failed (exit status: 3)" exists
#[cfg(unix)]
#[gpui_kit::test]
async fn a_failing_editor_shows_a_notice(cx: &mut TestAppContext) {
    let editor = Editor::open(cx, "fake-fail", 3).await;
    press(cx, editor.window, "secondary-o");

    cx.wait_for(editor.window, UI_TIMEOUT, |window, _| {
        window
            .try_find_by_label("Couldn't open in editor: fake-fail failed (exit status: 3)")
            .is_some()
    })
    .await;
}

// AC 37c
// GIVEN the sidebar_repo working tree, README.md the first change, the cursor moved off it
// WHEN the Explorer tree is focused by a click on the folder row "docs" and n is pressed
// THEN the pane's cursor() is on the first change
// WHEN the unchanged file docs/guide/intro.md is opened from Explorer and n is pressed
// THEN cursor() is the same as before
// Superseded 2026-12-23 (E26, Changed): notes/todo.txt is the first change, its Modified side, line 1
#[gpui_kit::test]
async fn motions_work_from_a_tree_but_not_over_a_plain_file(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let (_root, window, workspace, mut state) = build(
        cx,
        None,
        Some(fixture.path()),
        std::env::var_os("PATH"),
        None,
        Core::state,
    )
    .await;
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
    settle(cx, window);
    wait_for_id(cx, window, "change-notes/todo.txt").await;
    let first = cursor_of(cx, &workspace);
    let todo = DiffLinePosition::new("notes/todo.txt", DiffSide::Modified, 1);
    assert_eq!(first, Some(Cursor::Line(todo)));
    press(cx, window, "n");
    assert_ne!(cursor_of(cx, &workspace), first);

    click(cx, window, "sidebar-tab-explorer");
    wait_for_id(cx, window, "entry-docs").await;
    click(cx, window, "entry-docs");
    press(cx, window, "n");

    assert_eq!(cursor_of(cx, &workspace), first);

    click(cx, window, "entry-docs/guide");
    click(cx, window, "entry-docs/guide/intro.md");
    state
        .wait_for(|s| {
            s.reviews.values().any(|review| {
                review
                    .open_file
                    .as_ref()
                    .is_some_and(|file| matches!(file.load, FileLoad::Ready(_)))
            })
        })
        .await
        .unwrap();
    settle_panels(cx, window);
    press(cx, window, "n");

    assert_eq!(cursor_of(cx, &workspace), first);
}

// AC 40
// GIVEN the diff_repo fixture opened
// WHEN ? is pressed
// THEN the rows "Next or previous line", "Next or previous change", "Next or previous file"
//   and "Open in editor" exist
// AND the texts "j / k", "n / p", "] / [" and "Ctrl-O" exist
// Superseded 2026-12-23 (E27, Changed): the texts are "J / K", "N / P", "] / [" and "Ctrl+O"
#[gpui_kit::test]
async fn shortcut_list_has_the_navigation_rows(cx: &mut TestAppContext) {
    let fixture = diff_repo();
    let (_root, window, mut state) = harness(cx, Core::state).await;
    open_fixture(cx, window, fixture.path()).await;
    state.wait_for(review_ready).await.unwrap();
    wait_for_text(cx, window, "+1").await;

    press(cx, window, "?");

    for row in [
        "Next or previous line",
        "Next or previous change",
        "Next or previous file",
        "Open in editor",
    ] {
        assert!(has_row(cx, window, row), "no row {row}");
    }
    for keys in ["J / K", "N / P", "] / [", "Ctrl+O"] {
        assert!(has_text(cx, window, keys), "no keys {keys}");
    }
}

// AC 41
// GIVEN settings "single_key_shortcuts = false" and the diff_repo fixture opened
// WHEN the shortcut list is opened through the palette
// THEN the rows "Open in editor" and "Go to file" exist
// AND no row "Next or previous line" exists
#[gpui_kit::test]
async fn shortcut_list_without_single_keys_keeps_open_in_editor(cx: &mut TestAppContext) {
    let fixture = diff_repo();
    let (_root, window, mut state) = harness_with(
        cx,
        Some("single_key_shortcuts = false\n"),
        None,
        Core::state,
    )
    .await;
    open_fixture(cx, window, fixture.path()).await;
    state.wait_for(review_ready).await.unwrap();
    wait_for_text(cx, window, "+1").await;

    press(cx, window, "secondary-shift-p");
    input(cx, window, "keyboard shortcuts");
    press(cx, window, "enter");

    assert!(has_row(cx, window, "Open in editor"));
    assert!(has_row(cx, window, "Go to file"));
    assert!(!has_label(cx, window, "Next or previous line"));
}

fn sheet_open(cx: &mut TestAppContext, window: AnyWindowHandle) -> bool {
    cx.update_window(window, |_, window, _| window.try_find("palette").is_some())
        .unwrap()
}

// AC 34
// GIVEN the diff_repo fixture shown, with j moving the cursor down one line
// WHEN ? is pressed, then enter runs the first row, "Next or previous line"
// THEN the sheet is closed
// AND the cursor moved on from where j left it
// WHEN k is pressed
// THEN the cursor is where j left it
#[gpui_kit::test]
async fn enter_runs_a_sheet_row_and_closes_the_sheet(cx: &mut TestAppContext) {
    let fixture = diff_repo();
    let (_root, window, workspace, _state) = build(
        cx,
        None,
        Some(fixture.path()),
        std::env::var_os("PATH"),
        None,
        Core::state,
    )
    .await;
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
    settle(cx, window);
    wait_for_text(cx, window, "+1").await;
    press(cx, window, "j");
    let left_by_j = cursor_of(cx, &workspace);

    press(cx, window, "?");
    press(cx, window, "enter");

    assert!(!sheet_open(cx, window));
    let moved_on = cursor_of(cx, &workspace);
    assert_ne!(moved_on, left_by_j);

    press(cx, window, "k");
    assert_eq!(cursor_of(cx, &workspace), left_by_j);
}
