#![allow(clippy::disallowed_methods)]

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::base::test_support::texts;
use gpui_kit::component::diff::DiffMode;
use gpui_kit::test::{TestAppContextExt, TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, ClipboardItem, ElementId, Entity, Focusable as _,
    MouseButton, Pixels, Point, Role, ScrollDelta, TestAppContext, VisualTestContext, WindowBounds,
    WindowOptions, px, size,
};
use rever::changes::ChangesView;
use rever::explorer::ExplorerView;
use rever::file_view::FileView;
use rever::history::HistoryView;
use rever::targets::{active_review, target_items, title_target};
use rever::workspace::{
    MarkViewedAndNext, SwitchProject, SwitchReview, Workspace, apply_settings, bind_keys,
};
use rever_core::{
    Commit, Core, CoreConfig, FileDiff, FileKind, FileLoad, FileStatus, JobId, Listing, Load,
    OpenFile, ProjectId, ProjectLoad, Review, ReviewId, Settings, Source, State, Stored, Target,
    UiMsg,
};
use rever_testkit::sidebar_repo;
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
const FRAMES: usize = 2;
const SETTLE_FRAMES: usize = 5;
const PARSE_FRAMES: usize = 3;
const MANY: usize = 60;
const SCROLL_STEP: f32 = 150.;
const SCROLL_CAP: usize = 100;
const PANE_WIDTH: f32 = 900.;
const PANE_HEIGHT: f32 = 700.;
const TREE_ROW_HEIGHT: f32 = 26.;
const GUIDE_OFFSET: f32 = 12.;
const ICON_OFFSET: f32 = 5.;
const INDENT_STEP: f32 = 14.;
const TOLERANCE: f32 = 1.;
const COMMIT_HEIGHT: f32 = 30.;
const TAB_HEIGHT: f32 = 24.;
const ARROW_CAP: usize = 20;
const NARROW_SIDEBAR: u16 = 180;
const LONG_NAME_STEM: usize = 87;
const BELOW_ROWS: f32 = 20.;
const TOOLTIP_WAIT: Duration = Duration::from_millis(600);
const BEFORE_THE_TOOLTIP: Duration = Duration::from_millis(100);
const UNDER_THE_MENU: Duration = Duration::from_secs(1);
const WIDE_WINDOW: f32 = 1600.;
const MIN_WINDOW: f32 = 800.;
const WINDOW_HIGH: f32 = 800.;
const PICKER_CAP: f32 = 640.;
const TITLE_PICKER_CAP: f32 = 360.;
const POPOVER_EDGE: f32 = 10.;
const RETRY_HEIGHT: f32 = 28.;
const MENU_ROW_HEIGHT: f32 = 24.;
const FIRST_ROW_GAP: f32 = 8.;
const LONG_BRANCH: usize = 80;
const TOOLTIP_CAP: f32 = 480.;
const TOOLTIP_FILLED: f32 = 440.;
const STATUS_BAR: f32 = 30.;
const LONG_PATH: &str = "a-very-long-folder-name/and-another-very-long-folder-name/x.rs";
const LONG_FOLDER: &str = "a-very-long-folder-name/and-another-very-long-folder-name";
const X: &str = "src/a/x.rs";
const B: &str = "src/b.rs";
const C: &str = "src/c.rs";
const RLO_PATH: &str = "x\u{202E}y.rs";
const HOSTILE_SUBJECT: &str = "a\u{202E}b\u{7}c";
const SHA: &str = "1111111111111111111111111111111111111111";

#[derive(Default)]
struct Launch<'a> {
    branch: bool,
    marks: &'a [&'a str],
    hide: bool,
    sidebar: Option<u16>,
}

struct Env<R> {
    _root: TempDir,
    window: AnyWindowHandle,
    workspace: Entity<Workspace>,
    state: R,
}

macro_rules! wait_state {
    ($env:expr, $predicate:expr) => {
        $env.state.wait_for($predicate).await.unwrap()
    };
}

macro_rules! snapshot {
    ($env:expr) => {
        $env.state.borrow().clone()
    };
}

macro_rules! open_explorer {
    ($cx:expr, $env:expr) => {{
        click($cx, $env.window, "sidebar-tab-explorer");
        wait_state!($env, |s| active_review(s)
            .is_some_and(|review| matches!(review.listing, Listing::Ready(_))));
        settle_frames($cx, $env.window);
    }};
}

macro_rules! open_b {
    ($cx:expr, $env:expr) => {{
        open_explorer!($cx, $env);
        click($cx, $env.window, "entry-src");
        click($cx, $env.window, "entry-src/b.rs");
        wait_state!($env, |s| active_review(s).is_some_and(|review| review
            .open_file
            .as_ref()
            .is_some_and(
                |file| &*file.path == B && matches!(file.load, FileLoad::Ready(_))
            )));
        settle_frames($cx, $env.window);
    }};
}

fn init_app(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        rever_ui::init(METRICS, cx);
        apply_settings(&Settings::default(), cx);
        bind_keys(cx);
    });
}

fn branch_review(state: &State) -> Option<&Arc<Review>> {
    state
        .reviews
        .values()
        .find(|review| matches!(review.target, Target::Branch { .. }) && review.load == Load::Ready)
}

fn viewed_has(state: &State, path: &str) -> bool {
    active_review(state).is_some_and(|review| review.viewed.contains_key(path))
}

fn open_file_of(state: &State) -> Option<Arc<str>> {
    active_review(state)
        .and_then(|review| review.open_file.as_ref())
        .map(|file| file.path.clone())
}

async fn launch<R>(
    cx: &mut TestAppContext,
    folder: &Path,
    options: Launch<'_>,
    receiver: fn(&Core) -> R,
) -> Env<R> {
    let Launch {
        branch,
        marks,
        hide,
        sidebar,
    } = options;

    init_app(cx);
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
    std::fs::create_dir_all(&config.config_dir).unwrap();
    let core = Core::start(config).unwrap();

    core.send(UiMsg::OpenProject(Source::Local {
        path: folder.to_path_buf(),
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

    if branch {
        core.send(UiMsg::OpenReview(
            ProjectId(0),
            Target::Branch {
                base: "refs/heads/main".into(),
                head: "refs/heads/feature".into(),
            },
        ));
        core.state()
            .wait_for(|s| branch_review(s).is_some())
            .await
            .unwrap();
        let review_id = branch_review(&core.state().borrow())
            .map(|review| review.review_id)
            .unwrap();
        for path in marks {
            core.send(UiMsg::MarkViewed(review_id, Arc::from(*path), true));
        }
        if !marks.is_empty() {
            core.state()
                .wait_for(|s| marks.iter().all(|path| viewed_has(s, path)))
                .await
                .unwrap();
        }
        if hide {
            core.send(UiMsg::HideViewed(true));
            core.state().wait_for(|s| s.hide_viewed).await.unwrap();
        }
    }
    if let Some(size) = sidebar {
        let mut layout = core.state().borrow().layout;
        layout.sidebar.size = size;
        core.send(UiMsg::SetLayout(layout));
        core.state()
            .wait_for(|s| s.layout.sidebar.size == size)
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
    settle(cx, window);

    let ready = workspace.clone();
    cx.wait_for(window, UI_TIMEOUT, move |_, cx| {
        ready.read(cx).review_pane().read(cx).is_ready()
    })
    .await;
    settle_frames(cx, window);

    Env {
        _root: root,
        window,
        workspace,
        state,
    }
}

fn settle(cx: &mut TestAppContext, window: AnyWindowHandle) {
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| window.render_frame(cx))
        .unwrap();
}

fn settle_frames(cx: &mut TestAppContext, window: AnyWindowHandle) {
    for _ in 0..FRAMES {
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
    settle_frames(cx, window);
}

fn input(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) {
    cx.update_window(window, |_, window, cx| window.input(text, cx))
        .unwrap();
    settle(cx, window);
}

fn click(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<ElementId>) {
    let id = id.into();
    cx.update_window(window, |_, window, cx| window.click(id, cx))
        .unwrap();
    settle_frames(cx, window);
}

fn pointer_click(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    at: Point<gpui_kit::Pixels>,
    button: MouseButton,
) {
    cx.update_window(window, |_, window, cx| {
        window.pointer_move(at, None, cx);
        window.pointer_down(at, button, cx);
        window.pointer_up(at, button, cx);
    })
    .unwrap();
    settle_frames(cx, window);
}

fn center_of(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    id: impl Into<ElementId>,
) -> Point<gpui_kit::Pixels> {
    let id = id.into();
    cx.update_window(window, |_, window, _| window.find(id).bounds().center())
        .unwrap()
}

fn right_click(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<ElementId>) {
    let at = center_of(cx, window, id);
    pointer_click(cx, window, at, MouseButton::Right);
}

fn click_label(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str) {
    let at = cx
        .update_window(window, |_, window, _| {
            window.find_by_label(label).bounds().center()
        })
        .unwrap();
    pointer_click(cx, window, at, MouseButton::Left);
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

fn has_text(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) -> bool {
    cx.update_window(window, |_, window, _| {
        texts(window)
            .iter()
            .any(|shown| shown.visible() && shown.text() == text)
    })
    .unwrap()
}

fn status_message(cx: &mut TestAppContext, window: AnyWindowHandle) -> Option<String> {
    cx.update_window(window, |_, window, _| {
        window
            .try_find("status-message")
            .and_then(|message| message.label().map(str::to_string))
    })
    .unwrap()
}

fn run_command(cx: &mut TestAppContext, window: AnyWindowHandle, query: &str) {
    press(cx, window, "secondary-shift-p");
    input(cx, window, query);
    press(cx, window, "enter");
}

fn palette_labels(cx: &mut TestAppContext, window: AnyWindowHandle, query: &str) -> Vec<String> {
    press(cx, window, "secondary-shift-p");
    input(cx, window, query);
    let labels = cx
        .update_window(window, |_, window, _| {
            window
                .within("palette")
                .find_all_by_role(Role::ListBoxOption)
                .into_iter()
                .filter_map(|row| row.label().map(str::to_string))
                .collect()
        })
        .unwrap();
    press(cx, window, "escape");
    labels
}

fn rows(cx: &mut TestAppContext, window: AnyWindowHandle, prefix: &str) -> Vec<(String, String)> {
    cx.update_window(window, |_, window, _| {
        let shown = texts(window);
        let mut seen: Vec<String> = Vec::new();
        let mut rows = Vec::new();
        for element in window.elements() {
            let Some(id) = element.path().last().map(ToString::to_string) else {
                continue;
            };
            if !element.visible() || !id.starts_with(prefix) || seen.contains(&id) {
                continue;
            }
            seen.push(id.clone());
            let bounds = element.bounds();
            let label = shown
                .iter()
                .find(|text| text.visible() && bounds.contains(&text.bounds().origin))
                .map(|text| text.text().to_string())
                .unwrap_or_default();
            rows.push((id, label));
        }
        rows
    })
    .unwrap()
}

fn ids(rows: &[(String, String)]) -> Vec<&str> {
    rows.iter().map(|(id, _)| id.as_str()).collect()
}

fn labels(rows: &[(String, String)]) -> Vec<&str> {
    rows.iter().map(|(_, label)| label.as_str()).collect()
}

fn bounds_of(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    id: impl Into<ElementId>,
) -> gpui_kit::Bounds<gpui_kit::Pixels> {
    let id = id.into();
    cx.update_window(window, |_, window, _| window.find(id).bounds())
        .unwrap()
}

fn count_of(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<ElementId>) -> usize {
    let id = id.into();
    cx.update_window(window, |_, window, _| window.find_all(id).len())
        .unwrap()
}

fn assert_near(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() <= TOLERANCE,
        "{actual} is not within {TOLERANCE} of {expected}"
    );
}

fn assert_tree_geometry(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    prefix: &str,
    rows: &[(&str, usize)],
) {
    for &(path, depth) in rows {
        let row = bounds_of(cx, window, format!("{prefix}{path}"));
        assert_near(f32::from(row.size.height), TREE_ROW_HEIGHT);
        for level in 0..depth {
            let guide = bounds_of(cx, window, format!("guide-{path}-{level}"));
            let offset = GUIDE_OFFSET + INDENT_STEP * level as f32;
            assert_near(f32::from(guide.size.width), 1.);
            assert_near(f32::from(guide.size.height), TREE_ROW_HEIGHT);
            assert_near(f32::from(guide.origin.x - row.origin.x), offset);
        }
        assert_eq!(count_of(cx, window, format!("guide-{path}-{depth}")), 0);
    }
}

fn assert_folder_icons(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    prefix: &str,
    folders: &[(&str, usize)],
) {
    for &(path, depth) in folders {
        let row = bounds_of(cx, window, format!("{prefix}{path}"));
        let icon = bounds_of(cx, window, format!("folder-icon-{path}"));
        let offset = ICON_OFFSET + INDENT_STEP * depth as f32;
        assert_near(f32::from(icon.origin.x - row.origin.x), offset);
    }
}

fn height_of(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<ElementId>) -> f32 {
    let id = id.into();
    cx.update_window(window, |_, window, _| {
        f32::from(window.find(id).bounds().size.height)
    })
    .unwrap()
}

fn selected(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    id: impl Into<ElementId>,
) -> Option<bool> {
    let id = id.into();
    cx.update_window(window, |_, window, _| window.find(id).selected())
        .unwrap()
}

fn active_file<R>(cx: &TestAppContext, env: &Env<R>) -> Option<String> {
    cx.read(|app| {
        env.workspace
            .read(app)
            .review_pane()
            .read(app)
            .active_file()
            .map(|path| path.to_string())
    })
}

async fn wait_active<R>(cx: &mut TestAppContext, env: &Env<R>, path: &str) {
    let workspace = env.workspace.clone();
    let path = path.to_string();
    cx.wait_for(env.window, UI_TIMEOUT, move |_, cx| {
        workspace
            .read(cx)
            .review_pane()
            .read(cx)
            .active_file()
            .is_some_and(|active| &**active == path.as_str())
    })
    .await;
    settle_frames(cx, env.window);
}

fn collapsed<R>(cx: &TestAppContext, env: &Env<R>, path: &str) -> bool {
    cx.read(|app| {
        env.workspace
            .read(app)
            .review_pane()
            .read(app)
            .diff()
            .read(app)
            .is_file_collapsed(path)
    })
}

fn tree_rows(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<(String, String)> {
    rows(cx, window, "change-")
}

fn branch_rows() -> Vec<(&'static str, &'static str)> {
    vec![
        ("change-src", "src"),
        ("change-src/a", "a"),
        ("change-src/a/x.rs", "x.rs"),
        ("change-src/b.rs", "b.rs"),
        ("change-src/c.rs", "c.rs"),
    ]
}

fn pairs(rows: &[(String, String)]) -> Vec<(&str, &str)> {
    rows.iter()
        .map(|(id, label)| (id.as_str(), label.as_str()))
        .collect()
}

fn down_to(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) {
    for _ in 0..ARROW_CAP {
        press(cx, window, "down");
        if selected(cx, window, id) == Some(true) {
            return;
        }
    }
    panic!("{id} was never selected");
}

fn activate(cx: &mut TestAppContext, window: AnyWindowHandle) {
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
    settle(cx, window);
}

fn row_texts(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    id: &str,
) -> (
    gpui_kit::Bounds<gpui_kit::Pixels>,
    Vec<(String, gpui_kit::Bounds<gpui_kit::Pixels>)>,
) {
    let row = bounds_of(cx, window, id.to_string());
    let shown = cx
        .update_window(window, |_, window, _| {
            texts(window)
                .iter()
                .filter(|text| text.visible() && row.contains(&text.bounds().origin))
                .map(|text| (text.text().to_string(), text.bounds()))
                .collect()
        })
        .unwrap();
    (row, shown)
}

fn picker_label(cx: &mut TestAppContext, window: AnyWindowHandle) -> Option<String> {
    cx.update_window(window, |_, window, _| {
        window.find("target-picker").label().map(str::to_string)
    })
    .unwrap()
}

fn empty_review(listing: Listing, open_file: Option<OpenFile>) -> Review {
    Review {
        review_id: ReviewId(1),
        project_id: ProjectId(0),
        target: Target::WorkingTree,
        load: Load::Ready,
        loaded: true,
        offline: None,
        files: Vec::<Arc<FileDiff>>::new().into(),
        commits: Vec::<Commit>::new().into(),
        expanded: Vec::<Arc<str>>::new().into(),
        history: Target::WorkingTree,
        viewed: Arc::new(BTreeMap::new()),
        listing,
        open_file,
        drafts: Arc::default(),
        stored: Stored::Loaded,
        staging: Arc::default(),
        part: Default::default(),
        shown: Default::default(),
        diff_refs: None,
        mr: None,
        threads: Default::default(),
        load_id: JobId(0),
        message: Default::default(),
        past: Default::default(),
    }
}

fn standalone_options() -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(gpui_kit::Bounds::new(
            Default::default(),
            size(px(PANE_WIDTH), px(PANE_HEIGHT)),
        ))),
        ..Default::default()
    }
}

// GIVEN a branch review of the sidebar fixture
// WHEN the Changes tab is shown
// THEN the rows in order have labels ["src", "a", "x.rs", "b.rs", "c.rs"]
// AND the row ids are "change-src", "change-src/a", "change-src/a/x.rs", "change-src/b.rs", "change-src/c.rs"
#[gpui_kit::test]
async fn changes_tab_shows_the_branch_tree(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;

    let shown = tree_rows(cx, env.window);

    assert_eq!(pairs(&shown), branch_rows());
}

// GIVEN AC 63
// WHEN the row "change-src/a" is clicked (collapses it), src/b.rs is marked viewed
// (click "viewed-src/b.rs"), then HideViewed(true), then HideViewed(false)
// THEN the rows are ["src", "a", "b.rs", "c.rs"] after the collapse
// AND ["src", "a", "c.rs"] with hide on
// AND ["src", "a", "b.rs", "c.rs"] with hide off
#[gpui_kit::test]
async fn collapse_survives_hide_viewed_rebuilds(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;

    click(cx, env.window, "change-src/a");
    let collapsed_rows = tree_rows(cx, env.window);

    click(cx, env.window, "viewed-src/b.rs");
    wait_state!(env, |s| viewed_has(s, B));
    run_command(cx, env.window, "Hide viewed files");
    wait_state!(env, |s| s.hide_viewed);
    settle_frames(cx, env.window);
    let hidden_rows = tree_rows(cx, env.window);

    run_command(cx, env.window, "Show viewed files");
    wait_state!(env, |s| !s.hide_viewed);
    settle_frames(cx, env.window);
    let shown_rows = tree_rows(cx, env.window);

    assert_eq!(labels(&collapsed_rows), ["src", "a", "b.rs", "c.rs"]);
    assert_eq!(labels(&hidden_rows), ["src", "a", "c.rs"]);
    assert_eq!(labels(&shown_rows), ["src", "a", "b.rs", "c.rs"]);
}

// GIVEN a branch review on the Changes tab
// WHEN the palette command "Show files as tree or list" runs, then runs again
// THEN the rows are ["src/a/x.rs", "src/b.rs", "src/c.rs"]
// AND again AC 63's rows
// Superseded 2026-12-22 (visual test): a list row shows the file name first, then its folder (AC 123).
#[gpui_kit::test]
async fn tree_or_list_command_toggles_the_changes_rows(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;

    run_command(cx, env.window, "Show files as tree or list");
    let list = tree_rows(cx, env.window);
    run_command(cx, env.window, "Show files as tree or list");
    let tree = tree_rows(cx, env.window);

    assert_eq!(
        ids(&list),
        ["change-src/a/x.rs", "change-src/b.rs", "change-src/c.rs"]
    );
    assert_eq!(labels(&list), ["x.rs", "b.rs", "c.rs"]);
    assert_eq!(pairs(&tree), branch_rows());
}

// GIVEN a branch review on the Changes tab
// WHEN the row "change-src/c.rs" is clicked, then the key v is pressed
// THEN active_file() is Some("src/c.rs")
// AND the row is selected
// AND v sends MarkViewed(.., "src/c.rs", true)
#[gpui_kit::test]
async fn clicking_a_change_row_jumps_and_v_marks_it(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;

    click(cx, env.window, "change-src/c.rs");
    wait_active(cx, &env, C).await;
    let active = active_file(cx, &env);
    let row_selected = selected(cx, env.window, "change-src/c.rs");
    press(cx, env.window, "v");
    wait_state!(env, |s| viewed_has(s, C));

    assert_eq!(active.as_deref(), Some(C));
    assert_eq!(row_selected, Some(true));
}

// GIVEN a branch review with src/b.rs viewed and hide off
// WHEN the Changes tab is shown
// THEN the row of src/b.rs shows the check icon (id "viewed-mark-src/b.rs")
#[gpui_kit::test]
async fn a_viewed_row_shows_the_check_icon(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            marks: &[B],
            ..Default::default()
        },
        Core::state,
    )
    .await;

    assert!(has_id(cx, env.window, "viewed-mark-src/b.rs"));
    assert!(!has_id(cx, env.window, "viewed-mark-src/c.rs"));
}

// GIVEN a branch review with src/b.rs viewed and hide on
// WHEN the Changes tab is shown
// THEN no row "change-src/b.rs" exists
// AND with every file viewed there are no file rows
// Superseded 2026-12-22 (visual test): with every file viewed Changes also shows "Every file is viewed" (AC 131).
#[gpui_kit::test]
async fn hide_viewed_removes_the_viewed_rows(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            marks: &[B],
            hide: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    let after_one = tree_rows(cx, env.window);

    click(cx, env.window, "viewed-src/c.rs");
    click(cx, env.window, "viewed-src/a/x.rs");
    wait_state!(env, |s| viewed_has(s, C) && viewed_has(s, X));
    settle_frames(cx, env.window);
    let after_all = tree_rows(cx, env.window);

    assert_eq!(
        ids(&after_one),
        [
            "change-src",
            "change-src/a",
            "change-src/a/x.rs",
            "change-src/c.rs"
        ]
    );
    assert!(ids(&after_all).iter().all(|id| !id.ends_with(".rs")));
    assert!(has_text(cx, env.window, "Every file is viewed"));
}

// GIVEN a branch review
// WHEN the diff is scrolled to src/c.rs
// THEN the Changes row "change-src/c.rs" is selected
#[gpui_kit::test]
async fn scrolling_the_diff_selects_the_changes_row(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;

    for _ in 0..SCROLL_CAP {
        if active_file(cx, &env).as_deref() == Some(C) {
            break;
        }
        cx.update_window(env.window, |_, window, cx| {
            window.scroll(
                "review-body",
                ScrollDelta::Pixels(Point::new(px(0.), px(-SCROLL_STEP))),
                cx,
            )
        })
        .unwrap();
        settle_frames(cx, env.window);
    }

    assert_eq!(active_file(cx, &env).as_deref(), Some(C));
    assert_eq!(selected(cx, env.window, "change-src/c.rs"), Some(true));
}

// GIVEN a branch review on the Changes tab
// WHEN "change-src/b.rs" is right-clicked
// THEN the menu holds "Mark as viewed" (hint "v"), "Copy path", "Show as list"
// Superseded 2026-12-22 (E10, AC 37a): "Open in editor" comes between "Mark as viewed" and "Copy path"
// AND "Mark as viewed" sends MarkViewed(.., "src/b.rs", true), after it the label is "Mark as not viewed"
// AND "Copy path" puts "src/b.rs" on the clipboard and the message is "Path copied"
// AND "Show as list" gives AC 64's rows, then the entry reads "Show as tree"
// Superseded 2026-12-22 (visual test): AC 64's list rows show the file name first, then its folder (AC 123).
// Superseded 2026-12-23 (E27, Changed): the hint reads "V" and is the key text, not a description
#[gpui_kit::test]
async fn the_change_row_menu_marks_copies_and_toggles(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;

    right_click(cx, env.window, "change-src/b.rs");
    let first_menu = (
        has_label(cx, env.window, "Mark as viewed"),
        has_text(cx, env.window, "V"),
        has_label(cx, env.window, "Copy path"),
        has_label(cx, env.window, "Show as list"),
    );
    let order = ["Mark as viewed", "Open in editor", "Copy path"].map(|label| {
        cx.update_window(env.window, |_, window, _| {
            window.find_by_label(label).bounds().center().y
        })
        .unwrap()
    });

    click_label(cx, env.window, "Mark as viewed");
    wait_state!(env, |s| viewed_has(s, B));
    right_click(cx, env.window, "change-src/b.rs");
    let marked_menu = has_label(cx, env.window, "Mark as not viewed");

    click_label(cx, env.window, "Copy path");
    let clipboard = cx.read_from_clipboard().and_then(|item| item.text());
    let message = status_message(cx, env.window);

    right_click(cx, env.window, "change-src/b.rs");
    click_label(cx, env.window, "Show as list");
    let list = tree_rows(cx, env.window);
    right_click(cx, env.window, "change-src/b.rs");
    let list_menu = has_label(cx, env.window, "Show as tree");

    assert_eq!(first_menu, (true, true, true, true));
    assert!(order[0] < order[1] && order[1] < order[2]);
    assert!(marked_menu);
    assert_eq!(clipboard.as_deref(), Some("src/b.rs"));
    assert_eq!(message.as_deref(), Some("Path copied"));
    assert_eq!(labels(&list), ["x.rs", "b.rs", "c.rs"]);
    assert!(list_menu);
}

// GIVEN a WorkingTree review on the Changes tab
// WHEN "sidebar-tab-explorer" is clicked
// THEN no ListFiles was sent before (listing == Listing::Idle)
// AND ListFiles is sent once and listing becomes Ready
#[gpui_kit::test]
async fn the_explorer_lists_files_only_when_opened(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(cx, fixture.path(), Launch::default(), Core::state).await;

    let before = active_review(&snapshot!(env)).map(|review| review.listing.clone());
    click(cx, env.window, "sidebar-tab-explorer");
    wait_state!(env, |s| active_review(s)
        .is_some_and(|review| matches!(review.listing, Listing::Ready(_))));

    assert_eq!(before, Some(Listing::Idle));
}

// GIVEN AC 70 with the listing ready
// WHEN the Explorer tab is shown
// THEN the top-level rows are ["docs", "notes", "src", "big.txt", "logo.png", "README.md"]
// AND the row ids are "entry-<path>"
#[gpui_kit::test]
async fn the_explorer_orders_dirs_first_and_closed(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(cx, fixture.path(), Launch::default(), Core::state).await;

    open_explorer!(cx, env);
    let shown = rows(cx, env.window, "entry-");

    assert_eq!(
        labels(&shown),
        ["docs", "notes", "src", "big.txt", "logo.png", "README.md"]
    );
    assert_eq!(
        ids(&shown),
        [
            "entry-docs",
            "entry-notes",
            "entry-src",
            "entry-big.txt",
            "entry-logo.png",
            "entry-README.md"
        ]
    );
}

// GIVEN an Explorer with listing == Listing::Failed("git: fatal: bad")
// WHEN ExplorerView::show is called with a hand-built review
// THEN the texts "Couldn't list the files" and "git: fatal: bad" are shown
#[gpui_kit::test]
async fn a_failed_listing_shows_its_error(cx: &mut TestAppContext) {
    init_app(cx);
    let (window, explorer) = cx
        .update(|cx| {
            gpui_kit::open_window(standalone_options(), cx, |window, cx| {
                cx.new(|cx| ExplorerView::new(window, cx))
            })
        })
        .await
        .unwrap();
    let review = Arc::new(empty_review(
        Listing::Failed("git: fatal: bad".into()),
        None,
    ));

    cx.update(|cx| explorer.update(cx, |view, cx| view.show(&review, cx)));
    settle_frames(cx, window);

    assert!(has_text(cx, window, "Couldn't list the files"));
    assert!(has_text(cx, window, "git: fatal: bad"));
}

fn shows_part(cx: &mut TestAppContext, window: AnyWindowHandle, part: &str) -> bool {
    cx.update_window(window, |_, window, _| {
        texts(window)
            .iter()
            .any(|shown| shown.visible() && shown.text().contains(part))
    })
    .unwrap()
}

// AC 122
// GIVEN a folder "a<U+202E>b" whose repository error names its path
// AND an Explorer listing and a file read that failed with "git: fatal: a<U+202E>b"
// WHEN the center, the Explorer and the file view draw the errors
// THEN each drawn text reads "ab", without the U+202E
#[gpui_kit::test]
async fn drawn_errors_strip_bidi_controls(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let parent = TempDir::new().unwrap();
    let broken = parent.path().join("a\u{202E}b");
    std::fs::create_dir(&broken).unwrap();
    std::fs::write(broken.join(".git"), "gitdir: nowhere\n").unwrap();
    let mut env = launch(cx, fixture.path(), Launch::default(), Core::state).await;
    run_command(cx, env.window, "open folder");
    cx.simulate_path_prompt_response(|_| Some(vec![broken.clone()]));
    settle(cx, env.window);
    wait_state!(env, |s| s.projects.iter().any(|project| matches!(
        &project.load,
        ProjectLoad::Failed(error) if error.to_string().contains("a\u{202E}b")
    )));
    settle_frames(cx, env.window);
    let center = shows_part(cx, env.window, "ab/.git");

    let (window, explorer) = cx
        .update(|cx| {
            gpui_kit::open_window(standalone_options(), cx, |window, cx| {
                cx.new(|cx| ExplorerView::new(window, cx))
            })
        })
        .await
        .unwrap();
    let review = Arc::new(empty_review(
        Listing::Failed("git: fatal: a\u{202E}b".into()),
        None,
    ));
    cx.update(|cx| explorer.update(cx, |view, cx| view.show(&review, cx)));
    settle_frames(cx, window);
    let listing = has_text(cx, window, "git: fatal: ab");

    let (window, view) = cx
        .update(|cx| {
            gpui_kit::open_window(standalone_options(), cx, |window, cx| {
                cx.new(|cx| FileView::new(window, cx))
            })
        })
        .await
        .unwrap();
    let file = OpenFile {
        path: "a/n.txt".into(),
        load: FileLoad::Failed("git: fatal: a\u{202E}b".into()),
    };
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |view, cx| view.show(ReviewId(1), &file, window, cx))
    })
    .unwrap();
    settle_frames(cx, window);
    let file_view = has_text(cx, window, "git: fatal: ab");

    assert_eq!((center, listing, file_view), (true, true, true));
}

// GIVEN a WorkingTree review on the Explorer tab
// WHEN "entry-README.md" (changed) is clicked
// THEN active_file() is Some("README.md")
// AND no OpenFile was sent
#[gpui_kit::test]
async fn a_changed_entry_jumps_in_the_diff(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(cx, fixture.path(), Launch::default(), Core::state).await;

    open_explorer!(cx, env);
    click(cx, env.window, "entry-README.md");
    wait_active(cx, &env, "README.md").await;

    assert_eq!(active_file(cx, &env).as_deref(), Some("README.md"));
    assert_eq!(open_file_of(&snapshot!(env)), None);
}

// GIVEN a branch review, src/b.rs viewed, HideViewed(true)
// WHEN the Explorer tab is shown, src is expanded and "entry-src/b.rs" is clicked
// THEN core.state().hide_viewed == false
// AND is_file_collapsed("src/b.rs") is false
// AND active_file() is Some("src/b.rs")
// AND no OpenFile was sent
#[gpui_kit::test]
async fn jumping_to_a_hidden_viewed_file_unhides_it(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            marks: &[B],
            hide: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;

    open_explorer!(cx, env);
    click(cx, env.window, "entry-src");
    click(cx, env.window, "entry-src/b.rs");
    wait_state!(env, |s| !s.hide_viewed);
    wait_active(cx, &env, B).await;

    assert!(!snapshot!(env).hide_viewed);
    assert!(!collapsed(cx, &env, B));
    assert_eq!(active_file(cx, &env).as_deref(), Some(B));
    assert_eq!(open_file_of(&snapshot!(env)), None);
}

// GIVEN a WorkingTree review on the Explorer tab
// WHEN src is expanded and "entry-src/b.rs" (unchanged in WorkingTree) is clicked
// THEN OpenFile(.., "src/b.rs") was sent
// AND the center shows "file-view" with name "b.rs", dir "src", close button "close-file"
// (description "Close  Esc", label "Close file")
// AND the texts "b" and "b2" are shown
// Superseded 2026-12-23 (E27, Changed): the description is "Close" and the key is a key text
// Superseded 2026-12-23 (rever-diw): the tooltip names the key, "Close (Esc)"
#[gpui_kit::test]
async fn an_unchanged_entry_opens_the_file_view(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(cx, fixture.path(), Launch::default(), Core::state).await;

    open_b!(cx, env);
    let close = cx
        .update_window(env.window, |_, window, _| {
            let close = window.find("close-file");
            (
                close.description().map(str::to_string),
                close.label().map(str::to_string),
            )
        })
        .unwrap();

    assert_eq!(open_file_of(&snapshot!(env)).as_deref(), Some(B));
    assert!(has_id(cx, env.window, "file-view"));
    assert!(has_text(cx, env.window, "b.rs"));
    assert!(has_text(cx, env.window, "src"));
    assert_eq!(
        close,
        (
            Some("Close (Esc)".to_string()),
            Some("Close file".to_string())
        )
    );
}

// Readable text, AC 14 (file view)
// GIVEN src/b.rs open in the file view
// WHEN its name "b.rs", then its folder "src" in the head is hovered
// THEN a tooltip shows "src/b.rs"
#[gpui_kit::test]
async fn the_file_view_head_tells_the_whole_path(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(cx, fixture.path(), Launch::default(), Core::state).await;
    open_b!(cx, env);

    for part in ["b.rs", "src"] {
        assert!(!has_text(cx, env.window, B), "{part}");
        let at = cx
            .update_window(env.window, |_, window, _| {
                texts(window)
                    .iter()
                    .find(|shown| {
                        shown.text() == part && shown.path().contains(&"file-view".into())
                    })
                    .map(|shown| shown.bounds().center())
            })
            .unwrap()
            .expect(part);
        rest_on(cx, env.window, at);
        assert!(has_text(cx, env.window, B), "{part}");
        rest_on(cx, env.window, Point::default());
    }
}

// GIVEN a WorkingTree review on the Explorer tab
// WHEN "entry-logo.png" is clicked, then "entry-big.txt"
// THEN the text "Binary file" is shown, then "File too large to show"
#[gpui_kit::test]
async fn binary_and_large_files_show_a_notice(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(cx, fixture.path(), Launch::default(), Core::state).await;

    open_explorer!(cx, env);
    click(cx, env.window, "entry-logo.png");
    wait_state!(env, |s| open_file_of(s).as_deref() == Some("logo.png"));
    cx.wait_for(env.window, UI_TIMEOUT, |window, _| {
        texts(window)
            .iter()
            .any(|shown| shown.text() == "Binary file")
    })
    .await;

    click(cx, env.window, "entry-big.txt");
    wait_state!(env, |s| open_file_of(s).as_deref() == Some("big.txt"));
    cx.wait_for(env.window, UI_TIMEOUT, |window, _| {
        texts(window)
            .iter()
            .any(|shown| shown.text() == "File too large to show")
    })
    .await;
}

// GIVEN a FileView shown with a hand-built FileLoad::Failed("git: fatal: x") for "a/n.txt"
// WHEN it renders
// THEN the texts "Couldn't read n.txt" and "git: fatal: x" are shown
#[gpui_kit::test]
async fn a_failed_file_read_shows_its_error(cx: &mut TestAppContext) {
    init_app(cx);
    let (window, view) = cx
        .update(|cx| {
            gpui_kit::open_window(standalone_options(), cx, |window, cx| {
                cx.new(|cx| FileView::new(window, cx))
            })
        })
        .await
        .unwrap();
    let file = OpenFile {
        path: "a/n.txt".into(),
        load: FileLoad::Failed("git: fatal: x".into()),
    };

    cx.update_window(window, |_, window, cx| {
        view.update(cx, |view, cx| view.show(ReviewId(1), &file, window, cx))
    })
    .unwrap();
    settle_frames(cx, window);

    assert!(has_text(cx, window, "Couldn't read n.txt"));
    assert!(has_text(cx, window, "git: fatal: x"));
}

// GIVEN AC 74
// WHEN escape is pressed (focus on the Explorer tree); again with focus in the file view's editor
// (its text clicked first); and separately "close-file" is clicked
// THEN each time CloseFile(review_id) is sent
// AND "file-view" is gone
// AND the diff is back
#[gpui_kit::test]
async fn escape_and_the_close_button_close_the_file(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(cx, fixture.path(), Launch::default(), Core::state).await;

    open_b!(cx, env);
    press(cx, env.window, "escape");
    wait_state!(env, |s| open_file_of(s).is_none());
    settle_frames(cx, env.window);
    let from_tree = (
        has_id(cx, env.window, "file-view"),
        has_id(cx, env.window, "review-pane"),
    );

    click(cx, env.window, "entry-src/b.rs");
    wait_state!(env, |s| open_file_of(s).is_some());
    settle_frames(cx, env.window);
    click(cx, env.window, "close-file");
    wait_state!(env, |s| open_file_of(s).is_none());
    settle_frames(cx, env.window);
    let from_button = (
        has_id(cx, env.window, "file-view"),
        has_id(cx, env.window, "review-pane"),
    );

    assert_eq!(from_tree, (false, true));
    assert_eq!(from_button, (false, true));
}

// AC 121
// GIVEN a file view is open (AC 74) and focused (its text clicked)
// WHEN the empty title bar is clicked, then escape is pressed
// THEN the file view closes
// Added 2026-12-22 (code review 3): before escape the file's editor has the focus: secondary-a, secondary-c copy the file
#[gpui_kit::test]
async fn escape_closes_the_file_view_after_a_click_on_the_title_bar(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(cx, fixture.path(), Launch::default(), Core::state).await;

    activate(cx, env.window);
    open_b!(cx, env);
    let editor = center_of(cx, env.window, "file-view");
    pointer_click(cx, env.window, editor, MouseButton::Left);
    let picker = bounds_of(cx, env.window, "target-picker");
    let right = cx
        .update_window(env.window, |_, window, _| window.viewport_size().width)
        .unwrap();
    assert!(picker.right() < right);
    let title_bar = Point::new((picker.right() + right) / 2., picker.center().y);
    pointer_click(cx, env.window, title_bar, MouseButton::Left);
    cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(String::new())));
    press(cx, env.window, "secondary-a");
    press(cx, env.window, "secondary-c");
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    let shown = std::fs::read_to_string(fixture.path().join(B)).unwrap();
    assert_eq!(copied, Some(shown));
    press(cx, env.window, "escape");

    cx.wait_for(env.window, UI_TIMEOUT, |window, _| {
        window.try_find("file-view").is_none()
    })
    .await;
}

// GIVEN AC 74
// WHEN the Changes row "change-README.md" is clicked
// THEN CloseFile is sent
// AND active_file() is Some("README.md")
#[gpui_kit::test]
async fn a_changes_row_closes_the_file_view_and_jumps(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(cx, fixture.path(), Launch::default(), Core::state).await;

    open_b!(cx, env);
    click(cx, env.window, "sidebar-tab-changes");
    click(cx, env.window, "change-README.md");
    wait_state!(env, |s| open_file_of(s).is_none());
    wait_active(cx, &env, "README.md").await;

    assert!(!has_id(cx, env.window, "file-view"));
    assert_eq!(active_file(cx, &env).as_deref(), Some("README.md"));
}

// GIVEN AC 74
// WHEN secondary-p is pressed, "todo" is typed and enter is pressed
// THEN CloseFile is sent
// AND "file-view" is gone
// AND active_file() is Some("notes/todo.txt")
#[gpui_kit::test]
async fn go_to_file_closes_the_file_view_and_jumps(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(cx, fixture.path(), Launch::default(), Core::state).await;

    open_b!(cx, env);
    press(cx, env.window, "secondary-p");
    input(cx, env.window, "todo");
    press(cx, env.window, "enter");
    wait_state!(env, |s| open_file_of(s).is_none());
    wait_active(cx, &env, "notes/todo.txt").await;

    assert!(!has_id(cx, env.window, "file-view"));
    assert_eq!(active_file(cx, &env).as_deref(), Some("notes/todo.txt"));
}

fn branch_commits(state: &State) -> Vec<(Arc<str>, Arc<str>)> {
    active_review(state)
        .map(|review| {
            review
                .commits
                .iter()
                .map(|commit| (commit.sha.clone(), commit.subject.clone()))
                .collect()
        })
        .unwrap_or_default()
}

fn commit_subjects(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    commits: &[(Arc<str>, Arc<str>)],
) -> Vec<(Option<String>, Option<bool>)> {
    commits
        .iter()
        .map(|(sha, _)| {
            let id = format!("check-{sha}");
            cx.update_window(window, |_, window, _| {
                let check = window.find(id);
                (check.label().map(str::to_string), check.checked())
            })
            .unwrap()
        })
        .collect()
}

// GIVEN a branch review
// WHEN the History tab is shown
// THEN the rows "commit-<sha>" are 3 commits with subjects ["Edit x", "Edit b", "Add c"]
// AND the checkboxes "check-<sha>" are all checked
#[gpui_kit::test]
async fn history_lists_the_branch_commits_checked(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;

    click(cx, env.window, "sidebar-tab-history");
    let commits = branch_commits(&snapshot!(env));
    let shown = commit_subjects(cx, env.window, &commits);
    let commit_rows = rows(cx, env.window, "commit-");

    let expected: Vec<(Option<String>, Option<bool>)> = ["Edit x", "Edit b", "Add c"]
        .iter()
        .map(|subject| (Some(subject.to_string()), Some(true)))
        .collect();
    assert_eq!(shown, expected);
    assert_eq!(
        ids(&commit_rows),
        commits
            .iter()
            .map(|(sha, _)| format!("commit-{sha}"))
            .collect::<Vec<_>>()
    );
}

// GIVEN a WorkingTree review
// WHEN the History tab is shown
// THEN the rows are HEAD's log (4 commits: Edit x, Edit b, Add c, Base), none checked
// AND right-clicking a row shows no "Select all"
#[gpui_kit::test]
async fn working_tree_history_has_no_checks_and_no_select_all(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(cx, fixture.path(), Launch::default(), Core::state).await;

    click(cx, env.window, "sidebar-tab-history");
    let commits = branch_commits(&snapshot!(env));
    let shown = commit_subjects(cx, env.window, &commits);
    right_click(cx, env.window, format!("commit-{}", commits[0].0));

    let expected: Vec<(Option<String>, Option<bool>)> = ["Edit x", "Edit b", "Add c", "Base"]
        .iter()
        .map(|subject| (Some(subject.to_string()), Some(false)))
        .collect();
    assert_eq!(shown, expected);
    assert!(!has_label(cx, env.window, "Select all"));
}

// GIVEN AC 78
// WHEN the newest commit is unchecked
// THEN CheckCommit(.., <c3 sha>, false) is sent
// AND the target becomes Range { from: <c1>, to: <c2> }
// AND the title target picker label changes
// Superseded 2026-12-22 (visual test): the picker keeps reading "feature"; the status bar says
// "Some commits hidden" (AC 130).
#[gpui_kit::test]
async fn unchecking_the_newest_commit_narrows_the_range(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;

    click(cx, env.window, "sidebar-tab-history");
    let commits = branch_commits(&snapshot!(env));
    let (c3, c2, c1) = (
        commits[0].0.clone(),
        commits[1].0.clone(),
        commits[2].0.clone(),
    );
    let narrowed = Target::Range { from: c1, to: c2 };

    click(cx, env.window, format!("check-{c3}"));
    wait_state!(env, |s| active_review(s)
        .is_some_and(
            |review| review.target == narrowed && review.load == Load::Ready
        ));
    settle_frames(cx, env.window);
    let label = cx
        .update_window(env.window, |_, window, _| {
            window.find("target-picker").label().map(str::to_string)
        })
        .unwrap();

    assert_eq!(label.as_deref(), Some("feature"));
}

// GIVEN AC 80
// WHEN a commit is right-clicked and "Select all" is chosen
// THEN OpenReview(project, Branch main...feature) is sent
// AND all commits are checked again
#[gpui_kit::test]
async fn select_all_restores_every_commit(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;

    click(cx, env.window, "sidebar-tab-history");
    let commits = branch_commits(&snapshot!(env));
    let narrowed = Target::Range {
        from: commits[2].0.clone(),
        to: commits[1].0.clone(),
    };
    click(cx, env.window, format!("check-{}", commits[0].0));
    wait_state!(env, |s| active_review(s)
        .is_some_and(
            |review| review.target == narrowed && review.load == Load::Ready
        ));
    settle_frames(cx, env.window);

    right_click(cx, env.window, format!("commit-{}", commits[1].0));
    click_label(cx, env.window, "Select all");
    let branch = Target::Branch {
        base: "refs/heads/main".into(),
        head: "refs/heads/feature".into(),
    };
    wait_state!(env, |s| active_review(s)
        .is_some_and(
            |review| review.target == branch && review.load == Load::Ready
        ));
    settle_frames(cx, env.window);
    let shown = commit_subjects(cx, env.window, &commits);

    assert!(shown.iter().all(|(_, checked)| *checked == Some(true)));
    assert_eq!(shown.len(), 3);
}

// GIVEN the Changes, Explorer and History tabs
// WHEN their rows are laid out
// THEN Explorer and Changes rows are 26 px high
// AND History rows are 30 px high
#[gpui_kit::test]
async fn sidebar_rows_have_their_heights(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;

    let changes = height_of(cx, env.window, "change-src");
    open_explorer!(cx, env);
    let explorer = height_of(cx, env.window, "entry-src");
    click(cx, env.window, "sidebar-tab-history");
    let commits = branch_commits(&snapshot!(env));
    let history = height_of(cx, env.window, format!("commit-{}", commits[0].0));

    assert_eq!(changes, TREE_ROW_HEIGHT);
    assert_eq!(explorer, TREE_ROW_HEIGHT);
    assert_eq!(history, COMMIT_HEIGHT);
}

// AC 15
// GIVEN a branch review on the Changes tab
// WHEN the sidebar tabs are drawn
// THEN each tab "sidebar-tab-<label>" is 24 px high
#[gpui_kit::test]
async fn sidebar_tabs_are_24_px_high(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;

    for tab in ["explorer", "changes", "history"] {
        assert_eq!(
            height_of(cx, env.window, format!("sidebar-tab-{tab}")),
            TAB_HEIGHT
        );
    }
}

// GIVEN a WorkingTree review with no file open and the diff focused
// WHEN escape is pressed
// THEN no CloseFile is sent
// AND with the palette open, escape still closes the palette
#[gpui_kit::test]
async fn escape_leaves_the_diff_alone_and_still_closes_the_palette(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(cx, fixture.path(), Launch::default(), Core::state).await;

    click(cx, env.window, "change-README.md");
    wait_active(cx, &env, "README.md").await;
    let before = snapshot!(env);
    press(cx, env.window, "escape");
    let after = snapshot!(env);

    open_b!(cx, env);
    press(cx, env.window, "secondary-shift-p");
    let open = has_id(cx, env.window, "palette");
    press(cx, env.window, "escape");
    let closed = !has_id(cx, env.window, "palette");

    assert!(Arc::ptr_eq(&before, &after));
    assert!(open);
    assert!(closed);
    assert_eq!(open_file_of(&snapshot!(env)).as_deref(), Some(B));
}

// AC 11
// GIVEN a branch review on the Changes tab
// WHEN the tree is drawn
// THEN each folder row has one icon "folder-icon-<path>"
// AND each folder row is 26 px high
#[gpui_kit::test]
async fn folder_rows_have_one_icon_and_keep_their_height(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;

    for path in ["src", "src/a"] {
        assert_eq!(count_of(cx, env.window, format!("folder-icon-{path}")), 1);
        assert_eq!(
            height_of(cx, env.window, format!("change-{path}")),
            TREE_ROW_HEIGHT
        );
    }
}

// AC 12
// GIVEN a branch review on the Changes tab
// WHEN the tree is drawn
// THEN a row at depth d has the guides "guide-<path>-<level>" for level 0 to d - 1
// AND each guide is 1 px wide, the row's full height, and starts 12 + 14 * level px from the row's left edge
// AND the folder icons of src and src/a start 5 px and 19 px from their row's left edge
#[gpui_kit::test]
async fn tree_rows_draw_guides_and_indent_by_depth(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;

    assert_tree_geometry(
        cx,
        env.window,
        "change-",
        &[
            ("src", 0),
            ("src/a", 1),
            ("src/a/x.rs", 2),
            ("src/b.rs", 1),
            ("src/c.rs", 1),
        ],
    );
    assert_folder_icons(cx, env.window, "change-", &[("src", 0), ("src/a", 1)]);
}

// AC 13
// GIVEN the Explorer with src and src/a expanded
// WHEN the rows are drawn
// THEN the rows follow AC 11 and AC 12 with the ids "entry-<path>"
#[gpui_kit::test]
async fn explorer_rows_draw_guides_and_indent_by_depth(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(cx, fixture.path(), Launch::default(), Core::state).await;

    open_explorer!(cx, env);
    click(cx, env.window, "entry-src");
    click(cx, env.window, "entry-src/a");

    assert_tree_geometry(
        cx,
        env.window,
        "entry-",
        &[("src", 0), ("src/a", 1), ("src/a/x.rs", 2), ("src/b.rs", 1)],
    );
    assert_folder_icons(cx, env.window, "entry-", &[("src", 0), ("src/a", 1)]);
}

// AC 110
// GIVEN a folder with a loaded review, its Changes, Explorer and History rows drawn
// WHEN a folder that fails to load is opened and the failure is on screen
// THEN no "change-*", "entry-*" or "commit-*" row of the first folder is drawn on any tab
#[gpui_kit::test]
async fn a_folder_that_fails_to_load_shows_no_rows_of_the_previous_one(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let plain = TempDir::new().unwrap();
    let mut env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    let tabs = [
        ("sidebar-tab-changes", "change-"),
        ("sidebar-tab-explorer", "entry-"),
        ("sidebar-tab-history", "commit-"),
    ];
    open_explorer!(cx, env);
    for (tab, prefix) in tabs {
        click(cx, env.window, tab);
        assert!(!rows(cx, env.window, prefix).is_empty(), "{tab}");
    }

    run_command(cx, env.window, "open folder");
    cx.simulate_path_prompt_response(|_| Some(vec![plain.path().to_path_buf()]));
    settle(cx, env.window);
    wait_state!(env, |s| s
        .projects
        .iter()
        .any(|project| matches!(project.load, ProjectLoad::Failed(_))));
    settle_frames(cx, env.window);
    assert!(has_id(cx, env.window, "retry-load"));

    for (tab, prefix) in tabs {
        click(cx, env.window, tab);
        assert_eq!(rows(cx, env.window, prefix), [], "{tab}");
    }
}

// AC 111
// GIVEN the Explorer with README.md selected and notes closed
// WHEN the active file becomes notes/todo.txt
// THEN no Explorer row is selected
#[gpui_kit::test]
async fn an_active_file_in_a_closed_folder_selects_no_explorer_row(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(cx, fixture.path(), Launch::default(), Core::state).await;
    open_explorer!(cx, env);
    click(cx, env.window, "entry-README.md");
    wait_active(cx, &env, "README.md").await;
    assert_eq!(selected(cx, env.window, "entry-README.md"), Some(true));

    press(cx, env.window, "secondary-p");
    input(cx, env.window, "todo");
    press(cx, env.window, "enter");
    wait_active(cx, &env, "notes/todo.txt").await;

    let entries = rows(cx, env.window, "entry-");
    assert!(!ids(&entries).contains(&"entry-notes/todo.txt"));
    for (id, _) in entries {
        assert_ne!(selected(cx, env.window, id.clone()), Some(true), "{id}");
    }
}

// AC 112
// GIVEN a file view is open (AC 74)
// WHEN the MarkViewedAndNext action is dispatched from the palette
// THEN no MarkViewed is sent
// Superseded 2026-12-22 (second live test): the palette need not offer it over a file view (AC 144), so the action is dispatched directly
#[gpui_kit::test]
async fn mark_and_next_from_the_palette_does_nothing_over_a_file_view(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(cx, fixture.path(), Launch::default(), Core::state).await;
    open_b!(cx, env);

    cx.update_window(env.window, |_, window, cx| {
        window.dispatch_action(Box::new(MarkViewedAndNext), cx)
    })
    .unwrap();
    settle_frames(cx, env.window);

    // messages reach the core in order, so a mark would already be there once the file is closed
    click(cx, env.window, "close-file");
    wait_state!(env, |s| open_file_of(s).is_none());
    let state = snapshot!(env);
    assert!(active_review(&state).unwrap().viewed.is_empty());
}

fn hostile_review() -> Arc<Review> {
    let file = FileDiff {
        old_path: RLO_PATH.into(),
        new_path: RLO_PATH.into(),
        status: FileStatus::Added,
        old_mode: 0,
        new_mode: 0o100644,
        kind: FileKind::Text,
        added: 1,
        removed: 0,
        patch: "".into(),
        generated: false,
        full_context: true,
        blob: "blob".into(),
    };

    Arc::new(Review {
        files: vec![Arc::new(file)].into(),
        commits: vec![Commit {
            sha: SHA.into(),
            subject: HOSTILE_SUBJECT.into(),
        }]
        .into(),
        ..empty_review(Listing::Ready(vec![Arc::from(RLO_PATH)].into()), None)
    })
}

// AC 113 (Changes)
// GIVEN a review with the file "x<U+202E>y.rs"
// WHEN the Changes view draws it
// THEN its row reads "xy.rs"
// WHEN "Copy path" is chosen on the row
// THEN the clipboard holds "xy.rs"
#[gpui_kit::test]
async fn the_changes_view_strips_bidi_controls_from_the_path(cx: &mut TestAppContext) {
    init_app(cx);
    let (window, view) = cx
        .update(|cx| {
            gpui_kit::open_window(standalone_options(), cx, |window, cx| {
                cx.new(|cx| ChangesView::new(window, cx))
            })
        })
        .await
        .unwrap();
    let review = hostile_review();

    cx.update(|cx| view.update(cx, |view, cx| view.show(&review, false, cx)));
    settle_frames(cx, window);

    assert_eq!(labels(&tree_rows(cx, window)), ["xy.rs"]);

    right_click(cx, window, format!("change-{RLO_PATH}"));
    click_label(cx, window, "Copy path");

    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some("xy.rs"));
}

// AC 113 (Explorer)
// GIVEN a listing with the file "x<U+202E>y.rs"
// WHEN the Explorer draws it
// THEN its row reads "xy.rs"
#[gpui_kit::test]
async fn the_explorer_strips_bidi_controls_from_the_name(cx: &mut TestAppContext) {
    init_app(cx);
    let (window, explorer) = cx
        .update(|cx| {
            gpui_kit::open_window(standalone_options(), cx, |window, cx| {
                cx.new(|cx| ExplorerView::new(window, cx))
            })
        })
        .await
        .unwrap();
    let review = hostile_review();

    cx.update(|cx| explorer.update(cx, |view, cx| view.show(&review, cx)));
    settle_frames(cx, window);

    assert_eq!(labels(&rows(cx, window, "entry-")), ["xy.rs"]);
}

// AC 113 (History)
// GIVEN a review with a commit whose subject is "a<U+202E>b<BEL>c"
// WHEN the History view draws it
// THEN the drawn subject is "abc"
// AND the checkbox label is "abc"
#[gpui_kit::test]
async fn history_strips_control_characters_from_the_subject(cx: &mut TestAppContext) {
    init_app(cx);
    let (window, history) = cx
        .update(|cx| {
            gpui_kit::open_window(standalone_options(), cx, |_, cx| cx.new(HistoryView::new))
        })
        .await
        .unwrap();
    let review = hostile_review();

    cx.update(|cx| history.update(cx, |view, cx| view.show(&review, cx)));
    settle_frames(cx, window);

    assert!(has_text(cx, window, "abc"));
    let label = cx
        .update_window(window, |_, window, _| {
            window
                .find(format!("check-{SHA}"))
                .label()
                .map(str::to_string)
        })
        .unwrap();
    assert_eq!(label.as_deref(), Some("abc"));
}

// AC 123
// GIVEN the branch review, Changes shown as a list, the sidebar 180 px wide
// WHEN it is drawn
// THEN the row of src/a/x.rs shows the texts "x.rs" and "src/a", the name first
// AND the name's right edge is inside the row
// AND with a folder too long for the row, only the folder is cut
#[gpui_kit::test]
async fn a_narrow_list_row_cuts_the_folder_not_the_name(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            sidebar: Some(NARROW_SIDEBAR),
            ..Default::default()
        },
        Core::state,
    )
    .await;
    run_command(cx, env.window, "Show files as tree or list");

    let (row, shown) = row_texts(cx, env.window, "change-src/a/x.rs");

    assert!(row.size.width <= px(f32::from(NARROW_SIDEBAR)), "{row:?}");
    let words: Vec<&str> = shown.iter().map(|(text, _)| text.as_str()).collect();
    assert_eq!(words, ["x.rs", "src/a"]);
    assert!(shown[0].1.left() < shown[1].1.left());
    assert!(shown[0].1.right() <= row.right());

    let (window, view) = cx
        .update(|cx| {
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(gpui_kit::Bounds::new(
                    Default::default(),
                    size(px(f32::from(NARROW_SIDEBAR)), px(PANE_HEIGHT)),
                ))),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| ChangesView::new(window, cx))
            })
        })
        .await
        .unwrap();
    let files = ["b/x.rs", LONG_PATH].map(|path| {
        Arc::new(FileDiff {
            old_path: path.into(),
            new_path: path.into(),
            ..(*hostile_review().files[0]).clone()
        })
    });
    let review = Arc::new(Review {
        files: files.to_vec().into(),
        ..empty_review(Listing::Idle, None)
    });
    cx.update(|cx| {
        view.update(cx, |view, cx| {
            view.show(&review, false, cx);
            view.toggle_tree(cx);
        })
    });
    settle_frames(cx, window);

    let (_, short) = row_texts(cx, window, "change-b/x.rs");
    let (long_row, long) = row_texts(cx, window, &format!("change-{LONG_PATH}"));

    let words: Vec<&str> = long.iter().map(|(text, _)| text.as_str()).collect();
    assert_eq!(words, ["x.rs", LONG_FOLDER]);
    assert_near(
        f32::from(long[0].1.size.width),
        f32::from(short[0].1.size.width),
    );
    assert!(long[0].1.right() <= long_row.right());
    assert!(long[1].1.right() <= long_row.right());
}

// AC 124 (changed file)
// GIVEN the Explorer with the tree focused, README.md active
// WHEN down selects "entry-notes/todo.txt" and enter is pressed
// THEN it does what a click on that row does: the diff jumps to notes/todo.txt and no file opens
// AND the diff takes the focus: v marks notes/todo.txt
#[gpui_kit::test]
async fn enter_on_a_changed_explorer_row_jumps_like_a_click(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(cx, fixture.path(), Launch::default(), Core::state).await;
    open_explorer!(cx, env);

    click(cx, env.window, "entry-notes");
    click(cx, env.window, "entry-notes/todo.txt");
    wait_active(cx, &env, "notes/todo.txt").await;
    let clicked = (active_file(cx, &env), open_file_of(&snapshot!(env)));

    click(cx, env.window, "entry-README.md");
    wait_active(cx, &env, "README.md").await;
    click(cx, env.window, "entry-notes");
    click(cx, env.window, "entry-notes");
    down_to(cx, env.window, "entry-notes/todo.txt");
    assert_eq!(active_file(cx, &env).as_deref(), Some("README.md"));
    press(cx, env.window, "enter");
    wait_active(cx, &env, "notes/todo.txt").await;
    let entered = (active_file(cx, &env), open_file_of(&snapshot!(env)));
    press(cx, env.window, "v");
    wait_state!(env, |s| viewed_has(s, "notes/todo.txt"));

    assert_eq!(entered, clicked);
}

// AC 124 (unchanged file)
// GIVEN the Explorer with the tree focused and no file open
// WHEN down selects "entry-src/b.rs" (unchanged in WorkingTree) and enter is pressed
// THEN it does what a click on that row does: the file view of src/b.rs opens
#[gpui_kit::test]
async fn enter_on_an_unchanged_explorer_row_opens_it_like_a_click(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(cx, fixture.path(), Launch::default(), Core::state).await;
    open_b!(cx, env);
    click(cx, env.window, "close-file");
    wait_state!(env, |s| open_file_of(s).is_none());
    settle_frames(cx, env.window);

    click(cx, env.window, "entry-src");
    click(cx, env.window, "entry-src");
    down_to(cx, env.window, "entry-src/b.rs");
    assert_eq!(open_file_of(&snapshot!(env)), None);
    press(cx, env.window, "enter");

    cx.wait_for(env.window, UI_TIMEOUT, |window, _| {
        window.try_find("file-view").is_some()
    })
    .await;
    assert_eq!(open_file_of(&snapshot!(env)).as_deref(), Some(B));
}

// AC 124 (folder)
// GIVEN the Explorer with the tree focused and the closed folder src/a selected
// WHEN enter is pressed, then pressed again
// THEN src/a opens, then closes
#[gpui_kit::test]
async fn enter_still_toggles_an_explorer_folder(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(cx, fixture.path(), Launch::default(), Core::state).await;
    open_explorer!(cx, env);
    click(cx, env.window, "entry-src");
    down_to(cx, env.window, "entry-src/a");
    assert!(!has_id(cx, env.window, "entry-src/a/x.rs"));

    press(cx, env.window, "enter");
    let opened = has_id(cx, env.window, "entry-src/a/x.rs");
    press(cx, env.window, "enter");
    let closed = !has_id(cx, env.window, "entry-src/a/x.rs");

    assert_eq!((opened, closed), (true, true));
}

// AC 125
// GIVEN the branch review, the Changes tree focused, src/c.rs active
// WHEN down selects "change-src/b.rs" and enter is pressed
// THEN it does what a click on that row does: the diff jumps to src/b.rs
// AND the diff takes the focus: v marks src/b.rs
#[gpui_kit::test]
async fn enter_on_a_changes_row_jumps_like_a_click(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;

    click(cx, env.window, "change-src/b.rs");
    wait_active(cx, &env, B).await;
    let clicked = active_file(cx, &env);

    click(cx, env.window, "change-src/c.rs");
    wait_active(cx, &env, C).await;
    click(cx, env.window, "change-src/a");
    click(cx, env.window, "change-src/a");
    down_to(cx, env.window, "change-src/b.rs");
    assert_eq!(active_file(cx, &env).as_deref(), Some(C));
    press(cx, env.window, "enter");
    wait_active(cx, &env, B).await;
    let entered = active_file(cx, &env);
    press(cx, env.window, "v");
    wait_state!(env, |s| viewed_has(s, B));

    assert_eq!(entered, clicked);
}

// AC 130
// GIVEN the branch review of feature
// WHEN one commit is unchecked in History and the core answers
// THEN the target picker still reads "feature"
// AND the status bar shows "Some commits hidden"
// WHEN it is clicked
// THEN the whole branch is open again and the text goes away
#[gpui_kit::test]
async fn hidden_commits_are_noted_in_the_status_bar(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    click(cx, env.window, "sidebar-tab-history");
    let commits = branch_commits(&snapshot!(env));
    let narrowed = Target::Range {
        from: commits[2].0.clone(),
        to: commits[1].0.clone(),
    };
    assert!(!has_label(cx, env.window, "Some commits hidden"));

    click(cx, env.window, format!("check-{}", commits[0].0));
    wait_state!(env, |s| active_review(s)
        .is_some_and(
            |review| review.target == narrowed && review.load == Load::Ready
        ));
    settle_frames(cx, env.window);

    let (picker, note, height) = cx
        .update_window(env.window, |_, window, _| {
            (
                window.find("target-picker").label().map(str::to_string),
                window
                    .find_by_label("Some commits hidden")
                    .bounds()
                    .center(),
                window.viewport_size().height,
            )
        })
        .unwrap();
    assert_eq!(picker.as_deref(), Some("feature"));
    assert!(note.y > height - px(STATUS_BAR), "{note:?}");

    click_label(cx, env.window, "Some commits hidden");

    let branch = Target::Branch {
        base: "refs/heads/main".into(),
        head: "refs/heads/feature".into(),
    };
    wait_state!(env, |s| active_review(s)
        .is_some_and(
            |review| review.target == branch && review.load == Load::Ready
        ));
    settle_frames(cx, env.window);
    assert!(!has_label(cx, env.window, "Some commits hidden"));
}

// AC 130a
// GIVEN the review of the uncommitted changes
// WHEN one commit is checked in History and the core answers
// THEN the diff is that commit
// AND the target picker reads its short sha, not "Uncommitted changes"
// AND there is no "Some commits hidden"
// AND the picker's list still offers "Uncommitted changes"
// Added 2026-12-22 (code review 3): and offers it unchecked
// WHEN it is chosen
// THEN the uncommitted changes are open again
#[gpui_kit::test]
async fn one_checked_commit_names_the_uncommitted_review_by_its_sha(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(cx, fixture.path(), Launch::default(), Core::state).await;
    click(cx, env.window, "sidebar-tab-history");
    let (sha, subject) = branch_commits(&snapshot!(env))[0].clone();
    assert_eq!(&*subject, "Edit x");

    click(cx, env.window, format!("check-{sha}"));
    wait_state!(env, |s| active_review(s)
        .is_some_and(
            |review| review.target != Target::WorkingTree && review.load == Load::Ready
        ));
    settle_frames(cx, env.window);

    let files: Vec<String> = active_review(&snapshot!(env))
        .unwrap()
        .files
        .iter()
        .map(|file| file.new_path.to_string())
        .collect();
    assert_eq!(files, [X]);
    assert_eq!(picker_label(cx, env.window).as_deref(), Some(&sha[..7]));
    assert!(!has_label(cx, env.window, "Some commits hidden"));

    click(cx, env.window, "target-picker");
    let offered = cx
        .update_window(env.window, |_, window, _| {
            window
                .find_all_by_role(Role::ListBoxOption)
                .iter()
                .any(|row| row.label() == Some("Uncommitted changes"))
        })
        .unwrap();
    assert!(offered);
    // the picker's check mark is an icon no test can see, so ask what it is drawn from
    let state = snapshot!(env);
    let items = target_items(
        &[Target::WorkingTree],
        title_target(active_review(&state).unwrap()),
    );
    assert!(!items[0].current);
    click_label(cx, env.window, "Uncommitted changes");

    wait_state!(env, |s| active_review(s)
        .is_some_and(
            |review| review.target == Target::WorkingTree && review.load == Load::Ready
        ));
    settle_frames(cx, env.window);
    assert_eq!(
        picker_label(cx, env.window).as_deref(),
        Some("Uncommitted changes")
    );
}

// AC 131
// GIVEN the branch review, "Hide viewed files" on and every file viewed
// WHEN it is drawn
// THEN Changes shows "Every file is viewed"
// WHEN src/b.rs is unmarked
// THEN its row is shown and the text is gone
#[gpui_kit::test]
async fn changes_says_when_every_file_is_viewed(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            marks: &[X, B, C],
            hide: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    assert!(has_text(cx, env.window, "Every file is viewed"));

    click(cx, env.window, "viewed-src/b.rs");
    wait_state!(env, |s| !viewed_has(s, B));
    settle_frames(cx, env.window);

    assert_eq!(
        ids(&tree_rows(cx, env.window)),
        ["change-src", "change-src/b.rs"]
    );
    assert!(!has_text(cx, env.window, "Every file is viewed"));
}

// AC 139 (another tab)
// GIVEN the Explorer's tree focused and the unchanged file src/b.rs open
// WHEN the "Changes" tab is clicked, then escape is pressed
// THEN the file view closes
#[gpui_kit::test]
async fn escape_closes_the_file_view_after_the_focused_tree_is_tabbed_away(
    cx: &mut TestAppContext,
) {
    let fixture = sidebar_repo();
    let mut env = launch(cx, fixture.path(), Launch::default(), Core::state).await;
    activate(cx, env.window);
    open_b!(cx, env);
    click(cx, env.window, "entry-src");
    assert!(has_id(cx, env.window, "file-view"));

    click(cx, env.window, "sidebar-tab-changes");
    press(cx, env.window, "escape");

    cx.wait_for(env.window, UI_TIMEOUT, |window, _| {
        window.try_find("file-view").is_none()
    })
    .await;
}

// AC 139 (hidden sidebar)
// GIVEN the Explorer with a folder row clicked
// WHEN secondary-b is pressed twice
// THEN the sidebar closes and opens again
#[gpui_kit::test]
async fn the_sidebar_reopens_by_the_key_that_closed_it(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(cx, fixture.path(), Launch::default(), Core::state).await;
    activate(cx, env.window);
    open_explorer!(cx, env);
    click(cx, env.window, "entry-src");

    press(cx, env.window, "secondary-b");
    let first = has_id(cx, env.window, "sidebar-tab-explorer");
    press(cx, env.window, "secondary-b");
    let second = has_id(cx, env.window, "sidebar-tab-explorer");

    assert_eq!((first, second), (false, true));
}

// AC 140
// GIVEN the command palette is open
// WHEN secondary-k z is pressed
// THEN zen mode toggles: the sidebar is gone
// AND the palette's field keeps the focus: "zen" typed there filters the rows to "Toggle zen mode"
#[gpui_kit::test]
async fn zen_from_the_open_palette_leaves_it_the_focus(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(cx, fixture.path(), Launch::default(), Core::state).await;
    activate(cx, env.window);
    press(cx, env.window, "secondary-shift-p");

    press(cx, env.window, "secondary-k");
    press(cx, env.window, "z");
    let sidebar = has_id(cx, env.window, "sidebar-tab-changes");
    input(cx, env.window, "zen");
    let rows: Vec<String> = cx
        .update_window(env.window, |_, window, _| {
            window
                .within("palette")
                .find_all_by_role(Role::ListBoxOption)
                .iter()
                .filter_map(|row| row.label().map(str::to_string))
                .collect()
        })
        .unwrap();

    assert!(!sidebar);
    assert_eq!(rows, ["Toggle zen mode"]);
}

// AC 154
// GIVEN the target picker is open
// WHEN secondary-k z is pressed
// THEN zen mode toggles: the sidebar is gone
// AND the picker's field keeps the focus: "feat" typed there filters the rows to "feature"
#[gpui_kit::test]
async fn zen_from_the_open_target_picker_leaves_it_the_focus(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(cx, fixture.path(), Launch::default(), Core::state).await;
    activate(cx, env.window);
    click(cx, env.window, "target-picker");

    press(cx, env.window, "secondary-k");
    press(cx, env.window, "z");
    let sidebar = has_id(cx, env.window, "sidebar-tab-changes");
    input(cx, env.window, "feat");
    let rows: Vec<String> = cx
        .update_window(env.window, |_, window, _| {
            window
                .find_all_by_role(Role::ListBoxOption)
                .iter()
                .filter_map(|row| row.label().map(str::to_string))
                .collect()
        })
        .unwrap();

    assert!(!sidebar);
    assert_eq!(rows, ["feature"]);
}

// AC 141
// GIVEN Changes as a list, 180 px wide, a viewed file with a 90-character name in a folder
// WHEN it is drawn
// THEN the name is cut inside the row: it ends left of the check mark
// AND the check mark is inside the row, as wide as on a short name
#[gpui_kit::test]
async fn a_long_name_is_cut_before_the_check_mark(cx: &mut TestAppContext) {
    init_app(cx);
    let (window, view) = cx
        .update(|cx| {
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(gpui_kit::Bounds::new(
                    Default::default(),
                    size(px(f32::from(NARROW_SIDEBAR)), px(PANE_HEIGHT)),
                ))),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| ChangesView::new(window, cx))
            })
        })
        .await
        .unwrap();
    let name = format!("{}.rs", "n".repeat(LONG_NAME_STEM));
    assert_eq!(name.len(), 90);
    let paths = ["b/x.rs".to_string(), format!("d/{name}")];
    let files: Vec<Arc<FileDiff>> = paths
        .iter()
        .map(|path| {
            Arc::new(FileDiff {
                old_path: path.as_str().into(),
                new_path: path.as_str().into(),
                ..(*hostile_review().files[0]).clone()
            })
        })
        .collect();
    let viewed = paths
        .iter()
        .map(|path| (Arc::from(path.as_str()), Arc::from("blob")))
        .collect();
    let review = Arc::new(Review {
        files: files.into(),
        viewed: Arc::new(viewed),
        ..empty_review(Listing::Idle, None)
    });
    cx.update(|cx| {
        view.update(cx, |view, cx| {
            view.show(&review, false, cx);
            view.toggle_tree(cx);
        })
    });
    settle_frames(cx, window);

    let (row, shown) = row_texts(cx, window, &format!("change-d/{name}"));
    let drawn = shown
        .iter()
        .find(|(text, _)| *text == name)
        .expect("the name is drawn")
        .1;
    let mark = bounds_of(cx, window, format!("viewed-mark-d/{name}"));
    let short = bounds_of(cx, window, "viewed-mark-b/x.rs");

    assert!(row.size.width <= px(f32::from(NARROW_SIDEBAR)), "{row:?}");
    assert!(drawn.right() <= mark.left(), "{drawn:?} {mark:?}");
    assert!(
        mark.left() >= row.left() && mark.right() <= row.right(),
        "{mark:?} {row:?}"
    );
    assert_near(f32::from(mark.size.width), f32::from(short.size.width));
}

fn diff_focused<R>(cx: &mut TestAppContext, env: &Env<R>) -> bool {
    let workspace = env.workspace.clone();
    cx.update_window(env.window, |_, window, app| {
        let diff = workspace.read(app).review_pane().read(app).diff().clone();
        diff.focus_handle(app).is_focused(window)
    })
    .unwrap()
}

fn pane_mode<R>(cx: &TestAppContext, env: &Env<R>) -> DiffMode {
    cx.read(|app| env.workspace.read(app).review_pane().read(app).mode())
}

fn watch_marked<R>(cx: &mut TestAppContext, env: &Env<R>) -> Rc<RefCell<Vec<String>>> {
    let marked = Rc::new(RefCell::new(Vec::new()));
    cx.update(|cx| {
        let pane = env.workspace.read(cx).review_pane().clone();
        let marked = marked.clone();
        cx.subscribe(&pane, move |_, event: &UiMsg, _| {
            if let UiMsg::MarkViewed(_, path, true) = event {
                marked.borrow_mut().push(path.to_string());
            }
        })
        .detach();
    });
    marked
}

fn below_rows(cx: &mut TestAppContext, window: AnyWindowHandle, row: &str) -> Point<Pixels> {
    let x = bounds_of(cx, window, row.to_string()).center().x;
    let height = cx
        .update_window(window, |_, window, _| window.viewport_size().height)
        .unwrap();
    Point::new(x, height - px(STATUS_BAR + BELOW_ROWS))
}

fn assert_tree_keys_work<R>(cx: &mut TestAppContext, env: &Env<R>, at: Point<Pixels>) {
    assert_eq!(pane_mode(cx, env), DiffMode::Unified);
    let marked = watch_marked(cx, env);
    pointer_click(cx, env.window, at, MouseButton::Left);
    assert!(
        !diff_focused(cx, env),
        "the click left the focus on the diff"
    );

    press(cx, env.window, "u");
    let mode = pane_mode(cx, env);
    press(cx, env.window, "v");

    assert_eq!(mode, DiffMode::Split);
    assert_eq!(*marked.borrow(), [X]);
    assert!(collapsed(cx, env, X));
}

fn assert_v_marks_b<R>(cx: &mut TestAppContext, env: &Env<R>) {
    assert!(!diff_focused(cx, env), "the tree has the focus");
    assert_eq!(active_file(cx, env).as_deref(), Some(X));
    let marked = watch_marked(cx, env);

    press(cx, env.window, "v");

    assert_eq!(*marked.borrow(), [B]);
    assert!(collapsed(cx, env, B));
    assert!(!collapsed(cx, env, X));
    assert_eq!(active_file(cx, env).as_deref(), Some(C));
}

// AC 143 (Changes, a folder row)
// GIVEN the branch review and its diff, the Changes tree focused by a click on the folder row src/a
// WHEN u is pressed, then v
// THEN the mode switches to Split
// AND src/a/x.rs, the active file, is marked and collapsed
#[gpui_kit::test]
async fn u_and_v_work_from_a_changes_folder_row(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;

    let at = center_of(cx, env.window, "change-src/a");

    assert_tree_keys_work(cx, &env, at);
}

// AC 143 (Changes, under the rows)
// GIVEN the branch review and its diff, the Changes tree focused by a click under its rows
// WHEN u is pressed, then v
// THEN the mode switches to Split
// AND src/a/x.rs, the active file, is marked and collapsed
#[gpui_kit::test]
async fn u_and_v_work_from_the_space_under_the_changes_rows(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;

    let at = below_rows(cx, env.window, "change-src/b.rs");

    assert_tree_keys_work(cx, &env, at);
}

// AC 143 (Explorer, a folder row)
// GIVEN the branch review and its diff, the Explorer tree focused by a click on the folder row docs
// WHEN u is pressed, then v
// THEN the mode switches to Split
// AND src/a/x.rs, the active file, is marked and collapsed
#[gpui_kit::test]
async fn u_and_v_work_from_an_explorer_folder_row(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    open_explorer!(cx, env);

    let at = center_of(cx, env.window, "entry-docs");

    assert_tree_keys_work(cx, &env, at);
}

// AC 143 (Explorer, under the rows)
// GIVEN the branch review and its diff, the Explorer tree focused by a click under its rows
// WHEN u is pressed, then v
// THEN the mode switches to Split
// AND src/a/x.rs, the active file, is marked and collapsed
#[gpui_kit::test]
async fn u_and_v_work_from_the_space_under_the_explorer_rows(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    open_explorer!(cx, env);

    let at = below_rows(cx, env.window, "entry-docs");

    assert_tree_keys_work(cx, &env, at);
}

// AC 158 (Changes)
// GIVEN the branch review, src/a/x.rs active, the Changes tree focused and its highlight moved to src/b.rs
// WHEN v is pressed
// THEN src/b.rs is marked and collapsed, src/a/x.rs is not
// AND the diff goes to src/c.rs, the next unviewed file
#[gpui_kit::test]
async fn v_marks_the_file_highlighted_in_the_changes_tree(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    let at = below_rows(cx, env.window, "change-src/b.rs");
    pointer_click(cx, env.window, at, MouseButton::Left);
    down_to(cx, env.window, "change-src/b.rs");

    assert_v_marks_b(cx, &env);
}

// AC 158 (Explorer, a changed file)
// GIVEN the branch review, src/a/x.rs active, the Explorer tree focused and its highlight moved to src/b.rs
// WHEN v is pressed
// THEN src/b.rs is marked and collapsed, src/a/x.rs is not
// AND the diff goes to src/c.rs, the next unviewed file
#[gpui_kit::test]
async fn v_marks_the_file_highlighted_in_the_explorer(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    open_explorer!(cx, env);
    click(cx, env.window, "entry-src");
    down_to(cx, env.window, "entry-src/b.rs");

    assert_v_marks_b(cx, &env);
}

// AC 158 (Explorer, an unchanged file)
// GIVEN the branch review, src/a/x.rs active, the Explorer tree focused and its highlight moved to README.md
// WHEN v is pressed
// THEN nothing is marked
// AND the status bar says "This file has no changes"
#[gpui_kit::test]
async fn v_on_an_unchanged_explorer_file_marks_nothing_and_says_so(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    open_explorer!(cx, env);
    let at = below_rows(cx, env.window, "entry-docs");
    pointer_click(cx, env.window, at, MouseButton::Left);
    down_to(cx, env.window, "entry-README.md");
    let marked = watch_marked(cx, &env);

    press(cx, env.window, "v");

    assert!(marked.borrow().is_empty(), "{marked:?}");
    assert!(!collapsed(cx, &env, X));
    assert_eq!(
        status_message(cx, env.window).as_deref(),
        Some("This file has no changes")
    );
}

// AC 144
// GIVEN the unchanged file src/b.rs open from the Explorer, its tree focused
// WHEN u is pressed, then v, then the palette's "Split diff" is run
// THEN nothing changes behind the file: the mode stays Unified and no MarkViewed is sent
// Added 2026-12-22 (code review 4): AND the palette offers neither "Split diff" nor "Unified diff"
#[gpui_kit::test]
async fn keys_and_palette_change_nothing_behind_a_plain_file(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(cx, fixture.path(), Launch::default(), Core::state).await;
    assert!(palette_labels(cx, env.window, "diff").contains(&"Split diff".to_string()));
    open_b!(cx, env);
    click(cx, env.window, "entry-src");
    let marked = watch_marked(cx, &env);

    let offered = palette_labels(cx, env.window, "diff");
    assert!(
        !offered
            .iter()
            .any(|label| label == "Split diff" || label == "Unified diff"),
        "{offered:?}"
    );

    press(cx, env.window, "u");
    press(cx, env.window, "v");
    run_command(cx, env.window, "Split diff");

    assert_eq!(pane_mode(cx, &env), DiffMode::Unified);
    assert!(marked.borrow().is_empty(), "{marked:?}");
}

#[allow(clippy::disallowed_types)]
fn create_branch(path: &Path, name: &str) {
    let status = std::process::Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["branch", name, "feature"])
        .status()
        .unwrap();
    assert!(status.success());
}

// AC 146
// GIVEN a repository with a branch named by 80 characters, the window 1600 px wide
// WHEN the target picker is opened
// THEN its list is 640 px wide
// WHEN the branch is picked
// THEN the title button grows past 480 px and no further than 640 px
// WHEN the window is 800 px wide
// THEN the gear is inside the window, right of the title button
// AND the open list stays inside the window
// Superseded 2026-12-23 (E27, Changed): the list plus its 10 px frame is 640 px; the title button is at most 360 px and ends inside the window at 800 px, with no gear
#[gpui_kit::test]
async fn a_long_branch_name_widens_the_picker_to_640_px_inside_the_window(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let name = "w".repeat(LONG_BRANCH);
    create_branch(fixture.path(), &name);
    let mut env = launch(cx, fixture.path(), Launch::default(), Core::state).await;
    cx.simulate_window_resize(env.window, size(px(WIDE_WINDOW), px(WINDOW_HIGH)));
    settle_frames(cx, env.window);

    click(cx, env.window, "target-picker");
    let list = bounds_of(cx, env.window, "command");
    assert_near(f32::from(list.size.width) + POPOVER_EDGE, PICKER_CAP);
    assert!(list.right() <= px(WIDE_WINDOW), "{list:?}");

    click_label(cx, env.window, &name);
    let head = format!("refs/heads/{name}");
    wait_state!(env, |s| active_review(s).is_some_and(|review| matches!(
        &review.target,
        Target::Branch { head: picked, .. } if **picked == *head
    ) && review
        .load
        == Load::Ready));
    settle_frames(cx, env.window);
    let button = bounds_of(cx, env.window, "target-picker");
    let width = f32::from(button.size.width);
    assert!(width <= TITLE_PICKER_CAP + TOLERANCE, "{width} px");

    cx.simulate_window_resize(env.window, size(px(MIN_WINDOW), px(WINDOW_HIGH)));
    settle_frames(cx, env.window);
    let button = bounds_of(cx, env.window, "target-picker");
    assert!(button.right() <= px(MIN_WINDOW), "{button:?}");
    click(cx, env.window, "target-picker");
    let list = bounds_of(cx, env.window, "command");
    assert!(
        list.left() >= px(0.) && list.right() <= px(MIN_WINDOW),
        "{list:?}"
    );
}

fn shown_count(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) -> usize {
    cx.update_window(window, |_, window, _| {
        texts(window)
            .iter()
            .filter(|shown| shown.visible() && shown.text() == text)
            .count()
    })
    .unwrap()
}

fn rest_on(cx: &mut TestAppContext, window: AnyWindowHandle, at: Point<Pixels>) {
    cx.update_window(window, |_, window, cx| window.pointer_move(at, None, cx))
        .unwrap();
    settle(cx, window);
    cx.executor().advance_clock(TOOLTIP_WAIT);
    settle_frames(cx, window);
}

fn text_center(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) -> Point<Pixels> {
    cx.update_window(window, |_, window, _| {
        texts(window)
            .iter()
            .find(|shown| shown.visible() && shown.text() == text)
            .map(|shown| shown.bounds().center())
            .expect("the text is shown")
    })
    .unwrap()
}

// AC 147
// GIVEN the branch review
// WHEN the Changes row of src/a/x.rs is hovered
// THEN a tooltip shows "src/a/x.rs"
// WHEN the Explorer row of src/a/x.rs is hovered
// THEN a tooltip shows "src/a/x.rs"
// WHEN the History row of the commit "Edit x" is hovered
// THEN a tooltip shows "Edit x" beside the row's own text
#[gpui_kit::test]
async fn hovered_rows_tell_the_whole_path_and_subject(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;

    assert_eq!(shown_count(cx, env.window, X), 0);
    let at = center_of(cx, env.window, "change-src/a/x.rs");
    rest_on(cx, env.window, at);
    assert_eq!(shown_count(cx, env.window, X), 1, "Changes");

    open_explorer!(cx, env);
    click(cx, env.window, "entry-src");
    click(cx, env.window, "entry-src/a");
    assert_eq!(shown_count(cx, env.window, X), 0);
    let at = center_of(cx, env.window, "entry-src/a/x.rs");
    rest_on(cx, env.window, at);
    assert_eq!(shown_count(cx, env.window, X), 1, "Explorer");

    click(cx, env.window, "sidebar-tab-history");
    assert_eq!(shown_count(cx, env.window, "Edit x"), 1);
    let at = text_center(cx, env.window, "Edit x");
    rest_on(cx, env.window, at);
    assert_eq!(shown_count(cx, env.window, "Edit x"), 2, "History");
}

fn text_bounds(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    text: &str,
) -> Vec<gpui_kit::Bounds<Pixels>> {
    cx.update_window(window, |_, window, _| {
        texts(window)
            .iter()
            .filter(|shown| shown.visible() && shown.text() == text)
            .map(|shown| shown.bounds())
            .collect()
    })
    .unwrap()
}

// the row may show the same text, so the tooltip's is the one that appears on the hover
fn tooltip_of(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    at: Point<Pixels>,
    text: &str,
) -> gpui_kit::Bounds<Pixels> {
    let before = text_bounds(cx, window, text);
    rest_on(cx, window, at);
    text_bounds(cx, window, text)
        .into_iter()
        .find(|bounds| !before.contains(bounds))
        .expect("a tooltip")
}

fn assert_wrapped_inside_the_window(long: gpui_kit::Bounds<Pixels>, one_line: Pixels) {
    let width = f32::from(long.size.width);
    assert!(
        width > TOOLTIP_FILLED && width <= TOOLTIP_CAP + TOLERANCE,
        "{width} px wide"
    );
    assert!(long.size.height >= one_line * 2., "{long:?}");
    assert!(
        long.left() >= px(0.)
            && long.right() <= px(MIN_WINDOW)
            && long.top() >= px(0.)
            && long.bottom() <= px(WINDOW_HIGH),
        "{long:?}"
    );
}

fn min_window_options() -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(gpui_kit::Bounds::new(
            Default::default(),
            size(px(MIN_WINDOW), px(WINDOW_HIGH)),
        ))),
        ..Default::default()
    }
}

// AC 157 (a path without spaces)
// GIVEN the Changes view in a window 800 px wide
// AND the files "d/www…w.rs" of 300 characters, "wwwwwwwwww" and "wwwwwwwwwwwwwwwwwwww"
// WHEN the long row is hovered
// THEN its tooltip wraps at 480 px and lies inside the window
// WHEN each short row is hovered
// THEN its tooltip is as wide as its text: twice the letters, twice the width
#[gpui_kit::test]
async fn a_long_path_tooltip_wraps_at_480_px(cx: &mut TestAppContext) {
    init_app(cx);
    let (window, view) = cx
        .update(|cx| {
            gpui_kit::open_window(min_window_options(), cx, |window, cx| {
                cx.new(|cx| ChangesView::new(window, cx))
            })
        })
        .await
        .unwrap();
    let long = format!("d/{}.rs", "w".repeat(295));
    let ten = "w".repeat(10);
    let twenty = "w".repeat(20);
    let template = hostile_review().files[0].clone();
    let files: Vec<_> = [&long, &ten, &twenty]
        .map(|path| {
            Arc::new(FileDiff {
                old_path: path.as_str().into(),
                new_path: path.as_str().into(),
                ..(*template).clone()
            })
        })
        .into();
    let review = Arc::new(Review {
        files: files.into(),
        ..empty_review(Listing::Idle, None)
    });
    cx.update(|cx| view.update(cx, |view, cx| view.show(&review, false, cx)));
    settle_frames(cx, window);

    let at = center_of(cx, window, format!("change-{ten}"));
    let narrow = tooltip_of(cx, window, at, &ten);
    let at = center_of(cx, window, format!("change-{twenty}"));
    let wide = tooltip_of(cx, window, at, &twenty);
    let at = center_of(cx, window, format!("change-{long}"));
    let wrapped = tooltip_of(cx, window, at, &long);

    assert_near(
        f32::from(wide.size.width),
        2. * f32::from(narrow.size.width),
    );
    assert!(wide.size.width < px(TOOLTIP_CAP / 2.), "{wide:?}");
    assert_wrapped_inside_the_window(wrapped, narrow.size.height);
}

// AC 157 (a long commit subject)
// GIVEN the History view in a window 800 px wide, with a commit subject of 300 characters
// WHEN its row is hovered
// THEN the tooltip wraps at 480 px and lies inside the window
#[gpui_kit::test]
async fn a_long_subject_tooltip_wraps_at_480_px(cx: &mut TestAppContext) {
    init_app(cx);
    let (window, view) = cx
        .update(|cx| {
            gpui_kit::open_window(min_window_options(), cx, |_, cx| cx.new(HistoryView::new))
        })
        .await
        .unwrap();
    let subject = format!("{}abcde", "abcd ".repeat(59));
    let review = Arc::new(Review {
        commits: vec![Commit {
            sha: SHA.into(),
            subject: subject.as_str().into(),
        }]
        .into(),
        ..empty_review(Listing::Idle, None)
    });
    cx.update(|cx| view.update(cx, |view, cx| view.show(&review, cx)));
    settle_frames(cx, window);
    let row = text_bounds(cx, window, &subject)[0];

    let wrapped = tooltip_of(cx, window, row.center(), &subject);

    assert_wrapped_inside_the_window(wrapped, row.size.height);
}

// AC 147 (through display_text)
// GIVEN a review with the file "d/x<U+202E>y.rs" and a commit with the subject "a<U+202E>b<BEL>c"
// WHEN the file's row in Changes is hovered
// THEN the tooltip shows "d/xy.rs"
// WHEN the commit's row in History is hovered
// THEN the tooltip shows "abc" beside the row's own text
#[gpui_kit::test]
async fn row_tooltips_strip_bidi_and_control_characters(cx: &mut TestAppContext) {
    init_app(cx);
    let (changes, view) = cx
        .update(|cx| {
            gpui_kit::open_window(standalone_options(), cx, |window, cx| {
                cx.new(|cx| ChangesView::new(window, cx))
            })
        })
        .await
        .unwrap();
    let path = format!("d/{RLO_PATH}");
    let review = Arc::new(Review {
        files: vec![Arc::new(FileDiff {
            old_path: path.as_str().into(),
            new_path: path.as_str().into(),
            ..(*hostile_review().files[0]).clone()
        })]
        .into(),
        ..empty_review(Listing::Idle, None)
    });
    cx.update(|cx| view.update(cx, |view, cx| view.show(&review, false, cx)));
    settle_frames(cx, changes);

    let at = center_of(cx, changes, format!("change-{path}"));
    rest_on(cx, changes, at);

    assert_eq!(shown_count(cx, changes, "d/xy.rs"), 1);

    let (history, view) = cx
        .update(|cx| {
            gpui_kit::open_window(standalone_options(), cx, |_, cx| cx.new(HistoryView::new))
        })
        .await
        .unwrap();
    let review = hostile_review();
    cx.update(|cx| view.update(cx, |view, cx| view.show(&review, cx)));
    settle_frames(cx, history);

    let at = text_center(cx, history, "abc");
    rest_on(cx, history, at);

    assert_eq!(shown_count(cx, history, "abc"), 2);
}

fn disabled(cx: &mut TestAppContext, window: AnyWindowHandle, sha: &str) -> bool {
    let id = format!("check-{sha}");
    cx.update_window(window, |_, window, _| {
        window.find(id).disabled() == Some(true)
    })
    .unwrap()
}

// AC 148 (History, a branch)
// GIVEN the branch review with one commit left checked
// THEN that commit's checkbox is disabled
// AND the others are not
#[gpui_kit::test]
async fn the_last_checked_commit_of_a_branch_cannot_be_unchecked(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    click(cx, env.window, "sidebar-tab-history");
    let commits = branch_commits(&snapshot!(env));
    for (sha, _) in &commits[..2] {
        click(cx, env.window, format!("check-{sha}"));
        let unchecked = sha.clone();
        wait_state!(env, |s| active_review(s).is_some_and(|review| {
            review.load == Load::Ready
                && match &review.target {
                    Target::Range { to, .. } => *to != unchecked,
                    Target::Commit { sha } => *sha != unchecked,
                    _ => false,
                }
        }));
        settle_frames(cx, env.window);
    }

    let states: Vec<bool> = commits
        .iter()
        .map(|(sha, _)| disabled(cx, env.window, sha))
        .collect();

    assert_eq!(states, [false, false, true]);
}

// AC 148 (History, the uncommitted changes)
// GIVEN the review of the uncommitted changes with one commit checked
// THEN its checkbox is enabled
// WHEN it is unchecked
// THEN the uncommitted changes are open again
#[gpui_kit::test]
async fn unchecking_the_only_commit_returns_to_the_uncommitted_changes(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(cx, fixture.path(), Launch::default(), Core::state).await;
    click(cx, env.window, "sidebar-tab-history");
    let (sha, _) = branch_commits(&snapshot!(env))[0].clone();
    click(cx, env.window, format!("check-{sha}"));
    wait_state!(env, |s| active_review(s)
        .is_some_and(
            |review| review.target != Target::WorkingTree && review.load == Load::Ready
        ));
    settle_frames(cx, env.window);
    assert!(!disabled(cx, env.window, &sha));

    click(cx, env.window, format!("check-{sha}"));

    cx.wait_for(env.window, UI_TIMEOUT, |window, _| {
        window
            .try_find("target-picker")
            .is_some_and(|picker| picker.label() == Some("Uncommitted changes"))
    })
    .await;
}

macro_rules! assert_escape_returns_to_the_tree {
    ($cx:expr, $key:expr) => {{
        let fixture = sidebar_repo();
        let mut env = launch($cx, fixture.path(), Launch::default(), Core::state).await;
        open_explorer!($cx, env);
        click($cx, env.window, "entry-src");
        assert!(has_id($cx, env.window, "entry-src/a"));

        press($cx, env.window, $key);
        assert!(has_id($cx, env.window, "palette"));
        press($cx, env.window, "escape");
        assert!(!has_id($cx, env.window, "palette"));
        press($cx, env.window, "enter");

        assert!(
            !has_id($cx, env.window, "entry-src/a"),
            "enter did not reach the tree"
        );
    }};
}

// AC 149 (Go to file)
// GIVEN the Explorer's tree focused on the open folder src
// WHEN secondary-p, then escape, are pressed
// THEN the tree has the focus again: enter closes src
#[gpui_kit::test]
async fn escape_from_go_to_file_returns_the_focus_to_the_tree(cx: &mut TestAppContext) {
    assert_escape_returns_to_the_tree!(cx, "secondary-p");
}

// AC 149 (command palette)
// GIVEN the Explorer's tree focused on the open folder src
// WHEN secondary-shift-p, then escape, are pressed
// THEN the tree has the focus again: enter closes src
#[gpui_kit::test]
async fn escape_from_the_palette_returns_the_focus_to_the_tree(cx: &mut TestAppContext) {
    assert_escape_returns_to_the_tree!(cx, "secondary-shift-p");
}

// AC 149 (shortcut sheet)
// GIVEN the Explorer's tree focused on the open folder src
// WHEN ?, then escape, are pressed
// THEN the tree has the focus again: enter closes src
#[gpui_kit::test]
async fn escape_from_the_shortcut_sheet_returns_the_focus_to_the_tree(cx: &mut TestAppContext) {
    assert_escape_returns_to_the_tree!(cx, "?");
}

// right clicks where the pointer rests: no move in between
fn assert_menu_keeps_the_tooltip_away(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    (at, tooltip): (Point<Pixels>, &str),
    (next, next_tooltip): (Point<Pixels>, &str),
    menu_item: &str,
    shown_first: bool,
) {
    let base = shown_count(cx, window, tooltip);
    cx.update_window(window, |_, window, cx| window.pointer_move(at, None, cx))
        .unwrap();
    settle(cx, window);
    cx.executor().advance_clock(if shown_first {
        TOOLTIP_WAIT
    } else {
        BEFORE_THE_TOOLTIP
    });
    settle_frames(cx, window);
    assert_eq!(
        shown_count(cx, window, tooltip),
        base + usize::from(shown_first)
    );

    cx.update_window(window, |_, window, cx| {
        window.pointer_down(at, MouseButton::Right, cx);
        window.pointer_up(at, MouseButton::Right, cx);
    })
    .unwrap();
    settle_frames(cx, window);
    cx.executor().advance_clock(UNDER_THE_MENU);
    settle_frames(cx, window);
    assert!(has_label(cx, window, menu_item), "no context menu");
    assert_eq!(
        shown_count(cx, window, tooltip),
        base,
        "a tooltip over the menu"
    );

    press(cx, window, "escape");
    assert!(!has_label(cx, window, menu_item));
    let base = shown_count(cx, window, next_tooltip);
    rest_on(cx, window, next);
    assert_eq!(shown_count(cx, window, next_tooltip), base + 1);
}

macro_rules! assert_no_tooltip_under_the_menu {
    ($cx:expr, $tab:literal, $shown_first:expr) => {{
        let fixture = sidebar_repo();
        let mut env = launch(
            $cx,
            fixture.path(),
            Launch {
                branch: true,
                ..Default::default()
            },
            Core::state,
        )
        .await;
        activate($cx, env.window);
        let (row, next, menu_item) = match $tab {
            "changes" => (
                (center_of($cx, env.window, "change-src/a/x.rs"), X),
                (center_of($cx, env.window, "change-src/b.rs"), B),
                "Copy path",
            ),
            "explorer" => {
                open_explorer!($cx, env);
                click($cx, env.window, "entry-src");
                click($cx, env.window, "entry-src/a");
                (
                    (center_of($cx, env.window, "entry-src/a/x.rs"), X),
                    (center_of($cx, env.window, "entry-src/b.rs"), B),
                    "Copy path",
                )
            }
            _ => {
                click($cx, env.window, "sidebar-tab-history");
                (
                    (text_center($cx, env.window, "Edit x"), "Edit x"),
                    (text_center($cx, env.window, "Edit b"), "Edit b"),
                    "Select all",
                )
            }
        };

        assert_menu_keeps_the_tooltip_away($cx, env.window, row, next, menu_item, $shown_first);
    }};
}

// AC 160 (Changes, the tooltip already shown)
// GIVEN the Changes row of src/a/x.rs with its tooltip "src/a/x.rs" shown
// WHEN it is right clicked and the pointer rests for one second
// THEN no tooltip is drawn while the context menu is open
// WHEN escape is pressed and the pointer moves onto the row of src/b.rs
// THEN the tooltip "src/b.rs" shows
#[gpui_kit::test]
async fn a_changes_menu_closes_a_shown_tooltip(cx: &mut TestAppContext) {
    assert_no_tooltip_under_the_menu!(cx, "changes", true);
}

// AC 160 (Changes, before the tooltip)
// GIVEN the pointer on the Changes row of src/a/x.rs, its tooltip not yet shown
// WHEN it is right clicked and the pointer rests for one second
// THEN no tooltip is drawn while the context menu is open
// WHEN escape is pressed and the pointer moves onto the row of src/b.rs
// THEN the tooltip "src/b.rs" shows
#[gpui_kit::test]
async fn a_changes_menu_stops_a_pending_tooltip(cx: &mut TestAppContext) {
    assert_no_tooltip_under_the_menu!(cx, "changes", false);
}

// AC 160 (Explorer, the tooltip already shown)
// GIVEN the Explorer row of src/a/x.rs with its tooltip "src/a/x.rs" shown
// WHEN it is right clicked and the pointer rests for one second
// THEN no tooltip is drawn while the context menu is open
// WHEN escape is pressed and the pointer moves onto the row of src/b.rs
// THEN the tooltip "src/b.rs" shows
#[gpui_kit::test]
async fn an_explorer_menu_closes_a_shown_tooltip(cx: &mut TestAppContext) {
    assert_no_tooltip_under_the_menu!(cx, "explorer", true);
}

// AC 160 (Explorer, before the tooltip)
// GIVEN the pointer on the Explorer row of src/a/x.rs, its tooltip not yet shown
// WHEN it is right clicked and the pointer rests for one second
// THEN no tooltip is drawn while the context menu is open
// WHEN escape is pressed and the pointer moves onto the row of src/b.rs
// THEN the tooltip "src/b.rs" shows
#[gpui_kit::test]
async fn an_explorer_menu_stops_a_pending_tooltip(cx: &mut TestAppContext) {
    assert_no_tooltip_under_the_menu!(cx, "explorer", false);
}

// AC 160 (History, the tooltip already shown)
// GIVEN the History row of the commit "Edit x" with its tooltip shown
// WHEN it is right clicked and the pointer rests for one second
// THEN no tooltip is drawn while the context menu is open
// WHEN escape is pressed and the pointer moves onto the row of "Edit b"
// THEN the tooltip "Edit b" shows
#[gpui_kit::test]
async fn a_history_menu_closes_a_shown_tooltip(cx: &mut TestAppContext) {
    assert_no_tooltip_under_the_menu!(cx, "history", true);
}

// AC 160 (History, before the tooltip)
// GIVEN the pointer on the History row of the commit "Edit x", its tooltip not yet shown
// WHEN it is right clicked and the pointer rests for one second
// THEN no tooltip is drawn while the context menu is open
// WHEN escape is pressed and the pointer moves onto the row of "Edit b"
// THEN the tooltip "Edit b" shows
#[gpui_kit::test]
async fn a_history_menu_stops_a_pending_tooltip(cx: &mut TestAppContext) {
    assert_no_tooltip_under_the_menu!(cx, "history", false);
}

fn assert_escape_keeps_the_row<R>(cx: &mut TestAppContext, env: &Env<R>) {
    press(cx, env.window, "escape");

    assert!(!has_id(cx, env.window, "file-view"));
    assert!(!diff_focused(cx, env), "the diff took the focus");
    assert_eq!(selected(cx, env.window, "entry-src/b.rs"), Some(true));
    press(cx, env.window, "down");
    assert_eq!(selected(cx, env.window, "entry-src/c.rs"), Some(true));
}

// AC 162 (opened by enter)
// GIVEN the Explorer's tree focused and the unchanged file src/b.rs opened by enter
// WHEN escape is pressed
// THEN the file view closes, the tree has the focus and the row of src/b.rs is still selected
// WHEN down is pressed
// THEN the next row, src/c.rs, is selected
#[gpui_kit::test]
async fn closing_a_file_opened_by_enter_returns_to_its_row(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(cx, fixture.path(), Launch::default(), Core::state).await;
    activate(cx, env.window);
    open_explorer!(cx, env);
    click(cx, env.window, "entry-src");
    down_to(cx, env.window, "entry-src/b.rs");
    press(cx, env.window, "enter");
    wait_state!(env, |s| open_file_of(s).as_deref() == Some(B));
    settle_frames(cx, env.window);
    assert!(has_id(cx, env.window, "file-view"));

    assert_escape_keeps_the_row(cx, &env);
}

// AC 162 (opened by a click)
// GIVEN the unchanged file src/b.rs opened by a click on its Explorer row
// WHEN escape is pressed
// THEN the file view closes, the tree has the focus and the row of src/b.rs is still selected
// WHEN down is pressed
// THEN the next row, src/c.rs, is selected
#[gpui_kit::test]
async fn closing_a_file_opened_by_a_click_returns_to_its_row(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(cx, fixture.path(), Launch::default(), Core::state).await;
    activate(cx, env.window);
    open_b!(cx, env);
    assert!(has_id(cx, env.window, "file-view"));

    assert_escape_keeps_the_row(cx, &env);
}

// AC 162a
// GIVEN Explorer on screen with an unchanged file open in the file view
// WHEN a changed file is opened through Go to file
// THEN the file view closes, the diff has the focus, and Explorer's selected row is that changed file
#[gpui_kit::test]
async fn go_to_file_from_a_file_view_selects_the_changed_row(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(cx, fixture.path(), Launch::default(), Core::state).await;
    activate(cx, env.window);
    open_b!(cx, env);

    press(cx, env.window, "secondary-p");
    input(cx, env.window, "readme");
    press(cx, env.window, "enter");
    wait_state!(env, |s| open_file_of(s).is_none());
    wait_active(cx, &env, "README.md").await;

    assert!(!has_id(cx, env.window, "file-view"));
    assert!(diff_focused(cx, &env), "the diff has no focus");
    assert_eq!(selected(cx, env.window, "entry-README.md"), Some(true));
}

macro_rules! assert_escape_returns_to_the_diff {
    ($cx:expr, $env:ident, $leave:block) => {{
        let fixture = sidebar_repo();
        let mut $env = launch($cx, fixture.path(), Launch::default(), Core::state).await;
        activate($cx, $env.window);
        open_b!($cx, $env);
        $leave
        assert!(has_id($cx, $env.window, "file-view"));

        press($cx, $env.window, "escape");

        assert!(!has_id($cx, $env.window, "file-view"));
        assert!(diff_focused($cx, &$env), "the diff has no focus");
    }};
}

// AC 162 (another tab)
// GIVEN the unchanged file src/b.rs open and the Changes tab on screen
// WHEN escape is pressed
// THEN the file view closes and the diff has the focus
#[gpui_kit::test]
async fn closing_a_file_behind_another_tab_focuses_the_diff(cx: &mut TestAppContext) {
    assert_escape_returns_to_the_diff!(cx, env, {
        click(cx, env.window, "sidebar-tab-changes");
    });
}

// AC 162 (the sidebar closed)
// GIVEN the unchanged file src/b.rs open and the sidebar closed
// WHEN escape is pressed
// THEN the file view closes and the diff has the focus
#[gpui_kit::test]
async fn closing_a_file_with_the_sidebar_closed_focuses_the_diff(cx: &mut TestAppContext) {
    assert_escape_returns_to_the_diff!(cx, env, {
        press(cx, env.window, "secondary-b");
        assert!(!has_id(cx, env.window, "sidebar-tab-explorer"));
    });
}

// AC 162 (zen)
// GIVEN the unchanged file src/b.rs open and zen mode on
// WHEN escape is pressed
// THEN the file view closes and the diff has the focus
#[gpui_kit::test]
async fn closing_a_file_in_zen_focuses_the_diff(cx: &mut TestAppContext) {
    assert_escape_returns_to_the_diff!(cx, env, {
        press(cx, env.window, "secondary-k");
        press(cx, env.window, "z");
        assert!(!has_id(cx, env.window, "sidebar-tab-explorer"));
    });
}

fn palette_open(cx: &mut TestAppContext, window: AnyWindowHandle) -> bool {
    cx.update_window(window, |_, window, _| window.try_find("palette").is_some())
        .unwrap()
}

fn palette_rows(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<String> {
    cx.update_window(window, |_, window, _| {
        window
            .within("palette")
            .find_all_by_role(Role::ListBoxOption)
            .iter()
            .filter_map(|row| row.label().map(str::to_string))
            .collect()
    })
    .unwrap()
}

fn picker_rows(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<String> {
    cx.update_window(window, |_, window, _| {
        window
            .find_all_by_role(Role::ListBoxOption)
            .iter()
            .filter_map(|row| row.label().map(str::to_string))
            .collect()
    })
    .unwrap()
}

fn focused(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    id: impl Into<ElementId>,
) -> Option<bool> {
    let id = id.into();
    cx.update_window(window, |_, window, _| window.find(id).focused())
        .unwrap()
}

fn visible(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<ElementId>) -> bool {
    let id = id.into();
    cx.update_window(window, |_, window, _| {
        window.try_find(id).is_some_and(|element| element.visible())
    })
    .unwrap()
}

// AC 17
// GIVEN sidebar_repo with uncommitted changes, on the Changes tab
// WHEN the tree is switched to a list
// THEN the rows are change-notes/todo.txt and change-README.md
// WHEN Go to file is opened
// THEN its rows are notes/todo.txt and README.md
#[gpui_kit::test]
async fn changes_list_and_go_to_file_share_one_order(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(cx, fixture.path(), Launch::default(), Core::state).await;

    run_command(cx, env.window, "Show files as tree or list");
    let list = tree_rows(cx, env.window);
    assert_eq!(ids(&list), ["change-notes/todo.txt", "change-README.md"]);

    press(cx, env.window, "secondary-p");
    assert_eq!(
        palette_rows(cx, env.window),
        ["notes/todo.txt", "README.md"]
    );
}

// AC 18
// GIVEN a branch review with the sidebar closed, its active file src/a/x.rs
// WHEN secondary-shift-e and down are pressed
// THEN the sidebar is open
// AND change-src/b.rs is highlighted
// WHEN secondary-shift-e is pressed
// THEN the diff has the focus
#[gpui_kit::test]
async fn sidebar_key_opens_focuses_and_returns_to_the_diff(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    press(cx, env.window, "secondary-b");
    assert!(!has_id(cx, env.window, "sidebar-tab-changes"));

    press(cx, env.window, "secondary-shift-e");
    press(cx, env.window, "down");

    assert!(has_id(cx, env.window, "sidebar-tab-changes"));
    assert!(env.state.borrow().layout.sidebar.open);
    assert_eq!(selected(cx, env.window, "change-src/b.rs"), Some(true));

    press(cx, env.window, "secondary-shift-e");

    assert!(diff_focused(cx, &env));
}

// AC 19
// GIVEN a branch review with the sidebar open and zen on
// WHEN secondary-shift-e and down are pressed
// THEN sidebar-tab-changes is there
// AND layout.sidebar.open is true
// AND change-src/b.rs is highlighted
// WHEN escape is pressed
// THEN the diff has the focus
#[gpui_kit::test]
async fn escape_leaves_the_sidebar_in_zen(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    activate(cx, env.window);
    press(cx, env.window, "secondary-k");
    press(cx, env.window, "z");

    press(cx, env.window, "secondary-shift-e");
    press(cx, env.window, "down");

    assert!(has_id(cx, env.window, "sidebar-tab-changes"));
    assert!(env.state.borrow().layout.sidebar.open);
    assert_eq!(selected(cx, env.window, "change-src/b.rs"), Some(true));
    press(cx, env.window, "escape");
    assert!(diff_focused(cx, &env));
}

// AC 20
// GIVEN a branch review with the sidebar closed, then zen on
// WHEN secondary-shift-e and down are pressed
// THEN sidebar-tab-changes is there
// AND layout.sidebar.open is true
// AND change-src/b.rs is highlighted
// WHEN escape is pressed
// THEN the diff has the focus
#[gpui_kit::test]
async fn escape_leaves_the_sidebar_in_zen_after_it_was_closed(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    activate(cx, env.window);
    press(cx, env.window, "secondary-b");
    press(cx, env.window, "secondary-k");
    press(cx, env.window, "z");

    press(cx, env.window, "secondary-shift-e");
    press(cx, env.window, "down");

    assert!(has_id(cx, env.window, "sidebar-tab-changes"));
    assert!(env.state.borrow().layout.sidebar.open);
    assert_eq!(selected(cx, env.window, "change-src/b.rs"), Some(true));
    press(cx, env.window, "escape");
    assert!(diff_focused(cx, &env));
}

// AC 21
// GIVEN a branch review and the project picker open
// WHEN secondary-shift-e and down are pressed
// THEN no row "Open folder…" is shown
// AND change-src/b.rs is highlighted
// GIVEN the project picker open again
// WHEN the action SwitchReview is dispatched
// THEN no row "Open folder…" is shown
// AND the row "feature" is shown
// GIVEN the target picker open
// WHEN the action SwitchProject is dispatched, and zzzz typed
// THEN "No matches" is shown
#[gpui_kit::test]
async fn switch_actions_replace_an_open_picker(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    click(cx, env.window, "project-picker");

    press(cx, env.window, "secondary-shift-e");
    press(cx, env.window, "down");

    assert!(!picker_rows(cx, env.window).contains(&"Open folder…".to_string()));
    assert_eq!(selected(cx, env.window, "change-src/b.rs"), Some(true));

    click(cx, env.window, "project-picker");
    cx.update_window(env.window, |_, window, cx| {
        window.dispatch_action(Box::new(SwitchReview), cx)
    })
    .unwrap();
    settle_frames(cx, env.window);

    let rows = picker_rows(cx, env.window);
    assert!(!rows.contains(&"Open folder…".to_string()));
    assert!(rows.contains(&"feature".to_string()));

    cx.update_window(env.window, |_, window, cx| {
        window.dispatch_action(Box::new(SwitchProject), cx)
    })
    .unwrap();
    settle_frames(cx, env.window);
    input(cx, env.window, "zzzz");

    assert!(has_text(cx, env.window, "No matches"));
}

// AC 22
// GIVEN uncommitted changes, whose active file notes/todo.txt is in the closed folder notes
// AND the Explorer is listed
// WHEN secondary-shift-e is pressed
// THEN entry-docs is highlighted
// WHEN down is pressed
// THEN entry-notes is highlighted
#[gpui_kit::test]
async fn explorer_focus_starts_at_the_first_row(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(cx, fixture.path(), Launch::default(), Core::state).await;
    activate(cx, env.window);
    open_explorer!(cx, env);

    press(cx, env.window, "secondary-shift-e");
    assert_eq!(selected(cx, env.window, "entry-docs"), Some(true));
    press(cx, env.window, "down");
    assert_eq!(selected(cx, env.window, "entry-notes"), Some(true));
}

// AC 23
// GIVEN uncommitted changes, the window active
// WHEN the Explorer tab is clicked and secondary-shift-e pressed in one update
// AND the listing is Ready
// THEN entry-docs is highlighted
#[gpui_kit::test]
async fn explorer_focus_survives_the_listing_arriving(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(cx, fixture.path(), Launch::default(), Core::state).await;
    activate(cx, env.window);

    cx.update_window(env.window, |_, window, cx| {
        window.click("sidebar-tab-explorer", cx);
        window.press("secondary-shift-e", cx);
    })
    .unwrap();
    wait_state!(env, |s| active_review(s)
        .is_some_and(|review| matches!(review.listing, Listing::Ready(_))));
    settle_frames(cx, env.window);

    assert_eq!(selected(cx, env.window, "entry-docs"), Some(true));
}

// AC 24
// GIVEN a branch review
// WHEN the palette's Focus files panel is run, and down pressed
// THEN the palette is closed
// AND change-src/b.rs is highlighted
#[gpui_kit::test]
async fn focus_files_panel_from_the_palette(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    activate(cx, env.window);

    run_command(cx, env.window, "Focus files panel");
    assert!(!palette_open(cx, env.window));
    press(cx, env.window, "down");

    assert_eq!(selected(cx, env.window, "change-src/b.rs"), Some(true));
}

// AC 25
// GIVEN a branch review with the History tab shown
// WHEN secondary-shift-e and down are pressed
// THEN row 0 is highlighted, then row 1 "Edit b"
// WHEN space is pressed
// THEN the target becomes Commit "Edit x"
// AND row 1 is still highlighted
// WHEN up is pressed
// THEN row 0 is highlighted
#[gpui_kit::test]
async fn history_keys_move_and_check(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    activate(cx, env.window);
    click(cx, env.window, "sidebar-tab-history");
    let commits = branch_commits(&snapshot!(env));
    let edit_x = commits[0].0.clone();
    let edit_b = format!("commit-{}", commits[1].0);

    press(cx, env.window, "secondary-shift-e");
    assert_eq!(
        selected(cx, env.window, format!("commit-{}", edit_x)),
        Some(true)
    );
    press(cx, env.window, "down");
    assert_eq!(selected(cx, env.window, edit_b.clone()), Some(true));

    press(cx, env.window, "space");
    wait_state!(env, |s| active_review(s).is_some_and(|review| review
        .target
        == Target::Commit {
            sha: edit_x.clone()
        }));
    settle_frames(cx, env.window);
    assert_eq!(selected(cx, env.window, edit_b.clone()), Some(true));

    press(cx, env.window, "up");
    assert_eq!(
        selected(cx, env.window, format!("commit-{}", edit_x)),
        Some(true)
    );
}

// AC 26
// GIVEN a branch review with the History tab shown and the diff focused
// WHEN the checkbox of row 1 is clicked
// THEN row 1 is highlighted
// WHEN down is pressed
// THEN row 2 is highlighted
// WHEN escape is pressed
// THEN the diff has the focus
#[gpui_kit::test]
async fn clicking_a_checkbox_highlights_its_row(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    activate(cx, env.window);
    click(cx, env.window, "sidebar-tab-history");
    let commits = branch_commits(&snapshot!(env));
    let row_1 = format!("commit-{}", commits[1].0);
    let row_2 = format!("commit-{}", commits[2].0);

    click(cx, env.window, format!("check-{}", commits[1].0));
    assert_eq!(selected(cx, env.window, row_1.clone()), Some(true));

    press(cx, env.window, "down");
    assert_eq!(selected(cx, env.window, row_2.clone()), Some(true));

    press(cx, env.window, "escape");
    assert!(diff_focused(cx, &env));
}

// AC 27
// GIVEN a branch review with the History tab shown, secondary-shift-e pressed
// WHEN tab is pressed until the checkbox of row 1 is focused, at most 20 times, and space is pressed
// THEN the target becomes Commit "Edit x"
// AND row 1 was unchecked, not the highlighted row 0
#[gpui_kit::test]
async fn space_checks_the_focused_checkbox_not_the_row(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    activate(cx, env.window);
    click(cx, env.window, "sidebar-tab-history");
    let commits = branch_commits(&snapshot!(env));
    let edit_x = commits[0].0.clone();
    let check_1 = format!("check-{}", commits[1].0);
    press(cx, env.window, "secondary-shift-e");

    let mut reached = false;
    for _ in 0..ARROW_CAP {
        press(cx, env.window, "tab");
        if focused(cx, env.window, check_1.clone()) == Some(true) {
            reached = true;
            break;
        }
    }
    assert!(reached, "{check_1} was never focused");
    press(cx, env.window, "space");

    wait_state!(env, |s| active_review(s).is_some_and(|review| review
        .target
        == Target::Commit {
            sha: edit_x.clone()
        }));
}

// AC 28
// GIVEN a HistoryView alone in an 800 px window, with 100 commits
// WHEN row 0 is clicked and up is pressed
// THEN row 99 is drawn, visible and highlighted
#[gpui_kit::test]
async fn up_from_the_first_row_wraps_to_a_visible_last_row(cx: &mut TestAppContext) {
    init_app(cx);
    let (window, view) = cx
        .update(|cx| {
            gpui_kit::open_window(min_window_options(), cx, |_, cx| cx.new(HistoryView::new))
        })
        .await
        .unwrap();
    let commits: Vec<Commit> = (0..100)
        .map(|n| Commit {
            sha: format!("{n:040}").into(),
            subject: format!("Commit {n}").into(),
        })
        .collect();
    let review = Arc::new(Review {
        commits: commits.into(),
        ..empty_review(Listing::Idle, None)
    });
    cx.update(|cx| view.update(cx, |view, cx| view.show(&review, cx)));
    settle_frames(cx, window);
    let first = center_of(cx, window, format!("commit-{:040}", 0));

    pointer_click(cx, window, first, MouseButton::Left);
    press(cx, window, "up");

    let last = format!("commit-{:040}", 99);
    assert_eq!(selected(cx, window, last.clone()), Some(true));
    assert!(visible(cx, window, last));
}

// AC 30
// GIVEN a branch review
// WHEN "Switch review…" is run from the palette, and "feat" typed
// THEN the only row is "feature"
// Superseded 2026-12-23 (E27, Changed): the palette row reads "Switch review", without the ellipsis
#[gpui_kit::test]
async fn switch_review_filters_its_rows(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    activate(cx, env.window);

    run_command(cx, env.window, "Switch review");
    input(cx, env.window, "feat");

    assert_eq!(picker_rows(cx, env.window), ["feature"]);
}

fn refocus(cx: &mut TestAppContext, window: AnyWindowHandle) {
    VisualTestContext::from_window(window, cx).deactivate_window();
    activate(cx, window);
}

// AC 41
// GIVEN a branch review, active file src/a/x.rs
// WHEN secondary-shift-e and down are pressed
// THEN change-src/b.rs is highlighted
// WHEN escape is pressed
// THEN change-src/a/x.rs is highlighted again
// AND the diff has the focus
#[gpui_kit::test]
async fn escape_returns_the_highlight_to_the_active_file(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    activate(cx, env.window);

    press(cx, env.window, "secondary-shift-e");
    press(cx, env.window, "down");
    assert_eq!(selected(cx, env.window, "change-src/b.rs"), Some(true));

    press(cx, env.window, "escape");

    assert_eq!(selected(cx, env.window, "change-src/a/x.rs"), Some(true));
    assert!(diff_focused(cx, &env));
}

// AC 42
// GIVEN a branch review, secondary-shift-e and down pressed
// THEN change-src/b.rs is highlighted
// WHEN the window is deactivated, then activated
// THEN change-src/b.rs is still highlighted
// WHEN down is pressed
// THEN change-src/c.rs is highlighted
#[gpui_kit::test]
async fn reactivating_the_window_keeps_the_tree_highlight(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    activate(cx, env.window);
    press(cx, env.window, "secondary-shift-e");
    press(cx, env.window, "down");
    assert_eq!(selected(cx, env.window, "change-src/b.rs"), Some(true));

    refocus(cx, env.window);

    assert_eq!(selected(cx, env.window, "change-src/b.rs"), Some(true));

    press(cx, env.window, "down");

    assert_eq!(selected(cx, env.window, "change-src/c.rs"), Some(true));
}

// AC 43
// GIVEN a branch review on the Changes tab
// WHEN change-src/b.rs is clicked
// THEN change-src/b.rs is highlighted after the click
// AND in every frame drawn after it, while the diff scrolls there
#[gpui_kit::test]
async fn clicked_row_stays_highlighted_while_the_diff_scrolls(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    activate(cx, env.window);

    click(cx, env.window, "change-src/b.rs");
    assert_eq!(selected(cx, env.window, "change-src/b.rs"), Some(true));
    for _ in 0..SETTLE_FRAMES {
        settle(cx, env.window);
        assert_eq!(selected(cx, env.window, "change-src/b.rs"), Some(true));
    }
}

// AC 44
// GIVEN a branch review, the Explorer listed with src and src/a open, the diff on src/a/x.rs
// WHEN secondary-shift-e and down are pressed
// THEN entry-src/a/x.rs is not highlighted
// WHEN escape is pressed
// THEN entry-src/a/x.rs is highlighted again
#[gpui_kit::test]
async fn explorer_escape_returns_to_the_open_file(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    activate(cx, env.window);
    open_explorer!(cx, env);
    click(cx, env.window, "entry-src");
    click(cx, env.window, "entry-src/a");
    assert_eq!(active_file(cx, &env).as_deref(), Some(X));
    press(cx, env.window, "escape");
    assert!(diff_focused(cx, &env));

    press(cx, env.window, "secondary-shift-e");
    press(cx, env.window, "down");
    assert_ne!(selected(cx, env.window, "entry-src/a/x.rs"), Some(true));

    press(cx, env.window, "escape");

    assert_eq!(selected(cx, env.window, "entry-src/a/x.rs"), Some(true));
}

fn render(cx: &mut TestAppContext, window: AnyWindowHandle) {
    cx.update_window(window, |_, window, cx| window.render_frame(cx))
        .unwrap();
}

fn pane_ready(cx: &TestAppContext, workspace: &Entity<Workspace>) -> bool {
    cx.read(|app| workspace.read(app).review_pane().read(app).is_ready())
}

// AC 45
// GIVEN a branch review, the Explorer open, the plain file README.md shown in the file view
// WHEN entry-src and entry-src/b.rs are clicked
// THEN the file view is gone
// AND entry-src/b.rs is highlighted once everything has settled
#[gpui_kit::test]
async fn changed_entry_click_closes_the_plain_file_view(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    activate(cx, env.window);
    open_explorer!(cx, env);
    click(cx, env.window, "entry-README.md");
    wait_state!(env, |s| open_file_of(s).as_deref() == Some("README.md"));

    click(cx, env.window, "entry-src");
    click(cx, env.window, "entry-src/b.rs");
    wait_state!(env, |s| open_file_of(s).is_none());
    wait_active(cx, &env, B).await;

    assert!(!has_id(cx, env.window, "file-view"));
    assert_eq!(selected(cx, env.window, "entry-src/b.rs"), Some(true));
}

// AC 46
// GIVEN a branch review shown whose diff is still being parsed, the window active
// WHEN change-src/b.rs is clicked
// THEN change-src/b.rs is highlighted in each frame until the parse is done
// AND after it
#[gpui_kit::test]
async fn click_holds_while_the_diff_is_parsed(cx: &mut TestAppContext) {
    init_app(cx);
    let fixture = sidebar_repo();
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
    std::fs::create_dir_all(&config.config_dir).unwrap();
    let core = Core::start(config).unwrap();
    core.send(UiMsg::OpenProject(Source::Local {
        path: fixture.path().to_path_buf(),
    }));
    core.state()
        .wait_for(|s| {
            !s.projects.is_empty()
                && s.projects
                    .iter()
                    .all(|project| matches!(project.load, ProjectLoad::Ready(_)))
        })
        .await
        .unwrap();
    core.send(UiMsg::OpenReview(
        ProjectId(0),
        Target::Branch {
            base: "refs/heads/main".into(),
            head: "refs/heads/feature".into(),
        },
    ));
    core.state()
        .wait_for(|s| branch_review(s).is_some())
        .await
        .unwrap();

    let (window, workspace) = cx
        .update(|cx| {
            let options = rever_ui::window_options("rever", "rever", cx);
            gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| Workspace::new(core, window, cx))
            })
        })
        .await
        .unwrap();
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
    while !cx
        .update_window(window, |_, window, _| window.is_window_active())
        .unwrap()
    {
        assert!(cx.executor().tick());
    }
    assert!(!pane_ready(cx, &workspace));

    cx.update_window(window, |_, window, cx| window.click("change-src/b.rs", cx))
        .unwrap();
    for _ in 0..PARSE_FRAMES {
        render(cx, window);
        assert_eq!(selected(cx, window, "change-src/b.rs"), Some(true));
        assert!(!pane_ready(cx, &workspace));
    }

    cx.run_until_parked();
    assert!(pane_ready(cx, &workspace));
    for _ in 0..SETTLE_FRAMES {
        render(cx, window);
        assert_eq!(selected(cx, window, "change-src/b.rs"), Some(true));
    }
}

fn wheel_to_the_end(cx: &mut TestAppContext, window: AnyWindowHandle, over: impl Into<ElementId>) {
    let over = over.into();
    cx.update_window(window, |_, window, cx| {
        let rows = MANY as f32 * COMMIT_HEIGHT;
        window.scroll(over, ScrollDelta::Pixels(Point::new(px(0.), px(-rows))), cx)
    })
    .unwrap();
    settle_frames(cx, window);
}

#[allow(clippy::disallowed_types)]
fn empty_commit(path: &Path, subject: &str) {
    let status = std::process::Command::new("git")
        .arg("-C")
        .arg(path)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(["-c", "commit.gpgsign=false"])
        .args(["commit", "-q", "--allow-empty", "-m", subject])
        .status()
        .unwrap();
    assert!(status.success());
}

// AC 48
// GIVEN a branch review with 63 commits, the History tab shown, row 0 highlighted
// AND the list wheeled away until row 0 isn't visible
// WHEN secondary-shift-e is pressed
// THEN row 0 is visible again, and still highlighted
#[gpui_kit::test]
async fn focusing_history_shows_the_highlighted_commit(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    for number in 0..MANY {
        empty_commit(fixture.path(), &format!("Empty {number}"));
    }
    let env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    activate(cx, env.window);
    click(cx, env.window, "sidebar-tab-history");
    let newest = branch_commits(&env.state.borrow())[0].0.clone();
    let first = format!("commit-{newest}");
    press(cx, env.window, "secondary-shift-e");
    press(cx, env.window, "escape");

    wheel_to_the_end(cx, env.window, first.clone());
    assert!(!visible(cx, env.window, first.clone()));

    press(cx, env.window, "secondary-shift-e");

    assert!(visible(cx, env.window, first.clone()));
    assert_eq!(selected(cx, env.window, first), Some(true));
}

// AC 50
// GIVEN 60 new files, more than the sidebar can show, the diff on the first one
// AND secondary-shift-e pressed, then the list wheeled to its end
// WHEN the row of the file many/f58.rs is right-clicked
// THEN the menu holds "Mark as viewed"
// AND still does after 5 frames, over the same row
#[gpui_kit::test]
async fn a_tree_menu_stays_open_after_scrolling_away(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    std::fs::create_dir(fixture.path().join("many")).unwrap();
    for number in 0..MANY {
        let path = fixture.path().join(format!("many/f{number:02}.rs"));
        std::fs::write(path, "x\n").unwrap();
    }
    let env = launch(cx, fixture.path(), Launch::default(), Core::state).await;
    activate(cx, env.window);
    assert_eq!(active_file(cx, &env).as_deref(), Some("many/f00.rs"));
    press(cx, env.window, "secondary-shift-e");
    wheel_to_the_end(cx, env.window, "change-many/f00.rs");
    assert!(!visible(cx, env.window, "change-many/f00.rs"));

    right_click(cx, env.window, "change-many/f58.rs");

    for _ in 0..SETTLE_FRAMES {
        settle(cx, env.window);
        assert!(has_label(cx, env.window, "Mark as viewed"));
        assert!(visible(cx, env.window, "change-many/f58.rs"));
    }
}

// AC 53
// GIVEN a branch review with the History tab shown and focused
// WHEN j is pressed
// THEN the diff's cursor moves on, past the one changed line of src/a/x.rs into src/b.rs
// WHEN v is pressed
// THEN src/b.rs is viewed
#[gpui_kit::test]
async fn diff_keys_work_while_history_has_the_focus(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    activate(cx, env.window);
    click(cx, env.window, "sidebar-tab-history");
    press(cx, env.window, "secondary-shift-e");
    assert!(!diff_focused(cx, &env));
    let pane = cx.read(|app| env.workspace.read(app).review_pane().clone());
    let before = cx.read(|app| pane.read(app).cursor().cloned());

    press(cx, env.window, "j");
    assert_ne!(cx.read(|app| pane.read(app).cursor().cloned()), before);
    assert_eq!(active_file(cx, &env).as_deref(), Some(B));

    press(cx, env.window, "v");
    wait_state!(env, |s| viewed_has(s, B));
}

// AC 55
// GIVEN a branch review, active file src/a/x.rs, change-src/b.rs highlighted by secondary-shift-e and down
// WHEN escape is pressed, and only the frames are drawn that the app asks for
// THEN change-src/a/x.rs is highlighted again
#[gpui_kit::test]
async fn the_highlight_returns_without_another_input(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    activate(cx, env.window);
    press(cx, env.window, "secondary-shift-e");
    press(cx, env.window, "down");
    assert_eq!(selected(cx, env.window, "change-src/b.rs"), Some(true));

    cx.simulate_keystrokes(env.window, "escape");

    assert_eq!(selected(cx, env.window, "change-src/a/x.rs"), Some(true));
}

// AC 56
// GIVEN a branch review, the Explorer listed with src and src/a open, the diff on src/a/x.rs
// AND the highlight moved off entry-src/a/x.rs by secondary-shift-e and down
// WHEN escape is pressed, and only the frames are drawn that the app asks for
// THEN entry-src/a/x.rs is highlighted again
#[gpui_kit::test]
async fn the_explorer_highlight_returns_without_another_input(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    activate(cx, env.window);
    open_explorer!(cx, env);
    click(cx, env.window, "entry-src");
    click(cx, env.window, "entry-src/a");
    press(cx, env.window, "escape");
    press(cx, env.window, "secondary-shift-e");
    press(cx, env.window, "down");
    assert_ne!(selected(cx, env.window, "entry-src/a/x.rs"), Some(true));

    cx.simulate_keystrokes(env.window, "escape");

    assert_eq!(selected(cx, env.window, "entry-src/a/x.rs"), Some(true));
}

// AC 57
// GIVEN a branch review, its active file src/a/x.rs inside the closed folder src
// WHEN secondary-shift-e is pressed
// THEN change-src, the first row, is highlighted
#[gpui_kit::test]
async fn changes_focus_starts_at_the_first_row(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    activate(cx, env.window);
    click(cx, env.window, "change-src");
    press(cx, env.window, "escape");
    assert_ne!(selected(cx, env.window, "change-src"), Some(true));

    press(cx, env.window, "secondary-shift-e");

    assert_eq!(selected(cx, env.window, "change-src"), Some(true));
}

// AC 60
// GIVEN uncommitted changes, the Explorer listed, its second row highlighted by secondary-shift-e and down
// WHEN the window is deactivated, then activated
// THEN entry-notes is still highlighted
#[gpui_kit::test]
async fn reactivating_the_window_keeps_the_explorer_highlight(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(cx, fixture.path(), Launch::default(), Core::state).await;
    activate(cx, env.window);
    open_explorer!(cx, env);
    press(cx, env.window, "secondary-shift-e");
    press(cx, env.window, "down");
    assert_eq!(selected(cx, env.window, "entry-notes"), Some(true));

    refocus(cx, env.window);

    assert_eq!(selected(cx, env.window, "entry-notes"), Some(true));
}

// E27 AC 21
// GIVEN a branch review with the diff focused
// WHEN app-menu is clicked, down is pressed twice and enter is pressed
// THEN the palette is open
// WHEN escape is pressed
// THEN the palette is closed
// AND the diff has the focus
#[gpui_kit::test]
async fn the_app_menu_opens_the_palette_and_escape_returns_the_focus(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    activate(cx, env.window);
    assert!(diff_focused(cx, &env));

    click(cx, env.window, "app-menu");
    press(cx, env.window, "down");
    press(cx, env.window, "down");
    press(cx, env.window, "enter");
    assert!(palette_open(cx, env.window));

    cx.simulate_keystrokes(env.window, "escape");

    assert!(!palette_open(cx, env.window));
    assert!(diff_focused(cx, &env));
}

// E27 AC 22
// GIVEN a branch review with the diff focused
// WHEN app-menu is clicked, then escape is pressed
// THEN the diff has the focus
#[gpui_kit::test]
async fn escape_closes_the_app_menu_and_returns_the_focus(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    activate(cx, env.window);
    assert!(diff_focused(cx, &env));

    click(cx, env.window, "app-menu");
    cx.simulate_keystrokes(env.window, "escape");

    assert!(diff_focused(cx, &env));
}

// E27 AC 46
// GIVEN a branch review with the focus in the Changes list
// WHEN app-menu is clicked, then escape is pressed
// THEN the Changes list has the focus again
#[gpui_kit::test]
async fn escape_closes_the_app_menu_and_returns_the_focus_to_the_list(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    activate(cx, env.window);
    press(cx, env.window, "secondary-shift-e");
    assert_eq!(count_of(cx, env.window, "focus-border"), 1);

    click(cx, env.window, "app-menu");
    assert_eq!(count_of(cx, env.window, "focus-border"), 0);
    cx.simulate_keystrokes(env.window, "escape");

    assert_eq!(count_of(cx, env.window, "focus-border"), 1);
}

// E27 AC 25
// GIVEN a sidebar repo window
// WHEN "open folder" is run and a folder that does not exist is picked
// THEN the project fails
// AND the texts "Couldn't load " and "The folder doesn't exist" are shown
// AND retry-load is 28 px high
#[gpui_kit::test]
async fn a_missing_folder_shows_its_failure_and_retry(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let parent = TempDir::new().unwrap();
    let missing = parent.path().join("gone");
    let mut env = launch(cx, fixture.path(), Launch::default(), Core::state).await;

    run_command(cx, env.window, "open folder");
    cx.simulate_path_prompt_response(|_| Some(vec![missing.clone()]));
    settle(cx, env.window);
    wait_state!(env, |s| s
        .projects
        .iter()
        .any(|project| matches!(project.load, ProjectLoad::Failed(_))));
    settle_frames(cx, env.window);

    assert!(shows_part(cx, env.window, "Couldn't load "));
    assert!(has_text(cx, env.window, "The folder doesn't exist"));
    assert_near(height_of(cx, env.window, "retry-load"), RETRY_HEIGHT);
}

// E27 AC 29
// GIVEN a branch review with the diff focused
// WHEN change-src/b.rs is right-clicked
// AND 5 frames are drawn
// THEN change-src/b.rs is highlighted in each frame
// WHEN escape is pressed
// THEN change-src/a/x.rs is highlighted
// AND the diff has the focus
#[gpui_kit::test]
async fn a_change_row_menu_keeps_its_row_highlighted_while_open(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    activate(cx, env.window);
    assert!(diff_focused(cx, &env));

    right_click(cx, env.window, "change-src/b.rs");
    for _ in 0..SETTLE_FRAMES {
        settle(cx, env.window);
        assert_eq!(selected(cx, env.window, "change-src/b.rs"), Some(true));
    }

    cx.simulate_keystrokes(env.window, "escape");

    assert_eq!(selected(cx, env.window, "change-src/a/x.rs"), Some(true));
    assert!(diff_focused(cx, &env));
}

// E27 AC 30
// GIVEN a branch review with the diff focused, and secondary-shift-e pressed
// WHEN change-src/b.rs is right-clicked
// THEN change-src/b.rs is highlighted
// WHEN escape is pressed
// THEN change-src/b.rs is still highlighted
// AND the tree has the focus
#[gpui_kit::test]
async fn a_change_row_menu_in_a_focused_tree_leaves_the_tree_focused(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    activate(cx, env.window);
    assert!(diff_focused(cx, &env));
    press(cx, env.window, "secondary-shift-e");
    assert!(!diff_focused(cx, &env));

    right_click(cx, env.window, "change-src/b.rs");
    assert_eq!(selected(cx, env.window, "change-src/b.rs"), Some(true));
    cx.simulate_keystrokes(env.window, "escape");

    assert_eq!(selected(cx, env.window, "change-src/b.rs"), Some(true));
    assert!(!diff_focused(cx, &env));
}

// E27 AC 31
// GIVEN a branch review, the Explorer open with src and src/a open, and the diff focused
// WHEN entry-src/b.rs is right-clicked
// AND 5 frames are drawn
// THEN entry-src/b.rs is highlighted in each frame
// WHEN escape is pressed
// THEN entry-src/a/x.rs is highlighted
// AND the diff has the focus
#[gpui_kit::test]
async fn an_explorer_row_menu_keeps_its_row_highlighted_while_open(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    activate(cx, env.window);
    open_explorer!(cx, env);
    click(cx, env.window, "entry-src");
    click(cx, env.window, "entry-src/a");
    press(cx, env.window, "escape");
    assert!(diff_focused(cx, &env));

    right_click(cx, env.window, "entry-src/b.rs");
    for _ in 0..SETTLE_FRAMES {
        settle(cx, env.window);
        assert_eq!(selected(cx, env.window, "entry-src/b.rs"), Some(true));
    }

    cx.simulate_keystrokes(env.window, "escape");

    assert_eq!(selected(cx, env.window, "entry-src/a/x.rs"), Some(true));
    assert!(diff_focused(cx, &env));
}

// E27 AC 32
// GIVEN a branch review with the History tab shown
// WHEN the second commit row is right-clicked
// THEN its row is highlighted
// WHEN escape is pressed
// THEN its row is still highlighted
#[gpui_kit::test]
async fn a_history_row_menu_keeps_its_row_highlighted(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    click(cx, env.window, "sidebar-tab-history");
    let commits = branch_commits(&snapshot!(env));
    let row = format!("commit-{}", commits[1].0);

    right_click(cx, env.window, row.clone());
    assert_eq!(selected(cx, env.window, row.clone()), Some(true));

    cx.simulate_keystrokes(env.window, "escape");

    assert_eq!(selected(cx, env.window, row), Some(true));
}

// E27 AC 33
// GIVEN a branch review with the diff focused
// WHEN secondary-shift-e is pressed
// THEN one focus-border is drawn
// WHEN escape is pressed
// THEN no focus-border is drawn
// WHEN the History tab is clicked and secondary-shift-e is pressed
// THEN one focus-border is drawn
// AND none after escape
// WHEN the same is done in the Explorer
// THEN it is the same
// WHEN README.md is clicked there and opens
// THEN one focus-border is drawn
// WHEN the opened file is clicked
// THEN the row of README.md is highlighted without a focus-border
#[gpui_kit::test]
async fn the_focus_border_follows_the_list_with_the_focus(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    activate(cx, env.window);
    assert!(diff_focused(cx, &env));

    press(cx, env.window, "secondary-shift-e");
    assert_eq!(count_of(cx, env.window, "focus-border"), 1);
    cx.simulate_keystrokes(env.window, "escape");
    assert_eq!(count_of(cx, env.window, "focus-border"), 0);

    for tab in ["sidebar-tab-history", "sidebar-tab-explorer"] {
        click(cx, env.window, tab);
        press(cx, env.window, "secondary-shift-e");
        assert_eq!(count_of(cx, env.window, "focus-border"), 1, "{tab}");
        cx.simulate_keystrokes(env.window, "escape");
        assert_eq!(count_of(cx, env.window, "focus-border"), 0, "{tab}");
    }

    click(cx, env.window, "entry-README.md");
    wait_state!(env, |s| active_review(s)
        .is_some_and(|review| review.open_file.is_some()));
    settle_frames(cx, env.window);
    assert_eq!(count_of(cx, env.window, "focus-border"), 1);

    click(cx, env.window, "file-view");
    assert_eq!(selected(cx, env.window, "entry-README.md"), Some(true));
    assert_eq!(count_of(cx, env.window, "focus-border"), 0);
}

// E27 AC 48
// GIVEN uncommitted changes and the Explorer, the active file in a closed folder
// WHEN secondary-shift-e is pressed
// THEN docs, the first row, is highlighted
// WHEN app-menu is clicked, then escape is pressed
// THEN docs is highlighted with the focus border
#[gpui_kit::test]
async fn a_list_that_gets_the_focus_back_marks_a_row(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(cx, fixture.path(), Launch::default(), Core::state).await;
    activate(cx, env.window);
    open_explorer!(cx, env);
    press(cx, env.window, "secondary-shift-e");
    assert_eq!(selected(cx, env.window, "entry-docs"), Some(true));

    click(cx, env.window, "app-menu");
    press(cx, env.window, "escape");

    assert_eq!(selected(cx, env.window, "entry-docs"), Some(true));
    assert_eq!(count_of(cx, env.window, "focus-border"), 1);
}

// E27 AC 49
// GIVEN uncommitted changes and the Explorer with no row highlighted
// WHEN the mouse button goes down on src
// THEN docs, the first row, is not highlighted
#[gpui_kit::test]
async fn a_mouse_press_in_a_list_does_not_mark_the_first_row(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(cx, fixture.path(), Launch::default(), Core::state).await;
    activate(cx, env.window);
    open_explorer!(cx, env);
    let at = bounds_of(cx, env.window, "entry-src").center();

    cx.update_window(env.window, |_, window, cx| {
        window.pointer_move(at, None, cx);
        window.pointer_down(at, MouseButton::Left, cx);
    })
    .unwrap();
    settle_frames(cx, env.window);

    assert_eq!(selected(cx, env.window, "entry-docs"), Some(false));
}

// E27 AC 47
// GIVEN a branch review with the focus in the Changes list
// WHEN "split" is clicked
// THEN the diff has the focus
#[gpui_kit::test]
async fn a_click_on_split_focuses_the_diff(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    activate(cx, env.window);
    press(cx, env.window, "secondary-shift-e");
    assert!(!diff_focused(cx, &env));

    click(cx, env.window, "split");

    assert!(diff_focused(cx, &env));
}

// E27 AC 34
// GIVEN a branch review on the Changes tab
// THEN change-src, the first row, starts 8 px below changes
// WHEN the History tab is clicked
// THEN its first row starts at the same height
#[gpui_kit::test]
async fn the_first_change_row_starts_below_the_changes_list(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        fixture.path(),
        Launch {
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;

    let changes = bounds_of(cx, env.window, "changes");
    let first = bounds_of(cx, env.window, "change-src");

    assert_near(f32::from(first.top() - changes.top()), FIRST_ROW_GAP);

    click(cx, env.window, "sidebar-tab-history");
    let newest = branch_commits(&snapshot!(env))[0].0.clone();
    let commit = bounds_of(cx, env.window, format!("commit-{newest}"));

    assert_near(f32::from(commit.top()), f32::from(first.top()));
}

// E27 AC 44
// GIVEN the unchanged file src/b.rs open from the Explorer
// THEN "close-file", centered in the file's head, is level with "sidebar-tab-explorer", centered in the sidebar's head
#[gpui_kit::test]
async fn the_file_head_is_as_high_as_the_sidebar_head(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(cx, fixture.path(), Launch::default(), Core::state).await;
    open_b!(cx, env);

    let close = bounds_of(cx, env.window, "close-file");
    let tab = bounds_of(cx, env.window, "sidebar-tab-explorer");

    assert_eq!(close.center().y, tab.center().y);
}

// E27 AC 36
// GIVEN the unchanged file src/b.rs open from the Explorer, with nothing selected
// AND the clipboard holds "kept"
// WHEN the file view's text is right-clicked
// THEN "Copy" and "Open in editor" are 24 px high
// WHEN "Copy" is clicked
// THEN the clipboard holds "kept"
#[gpui_kit::test]
async fn the_file_view_menu_rows_are_24_px_high(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(cx, fixture.path(), Launch::default(), Core::state).await;
    open_b!(cx, env);
    cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string("kept".to_string())));

    right_click(cx, env.window, "file-view");
    let (copy, open) = cx
        .update_window(env.window, |_, window, _| {
            (
                f32::from(window.find_by_label("Copy").bounds().size.height),
                f32::from(window.find_by_label("Open in editor").bounds().size.height),
            )
        })
        .unwrap();
    assert_near(copy, MENU_ROW_HEIGHT);
    assert_near(open, MENU_ROW_HEIGHT);

    click_label(cx, env.window, "Copy");

    assert_eq!(
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .as_deref(),
        Some("kept")
    );
}
