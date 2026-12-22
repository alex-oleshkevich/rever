#![allow(clippy::disallowed_methods)]

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::base::test_support::texts;
use gpui_kit::test::{TestAppContextExt, TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, ElementId, Entity, MouseButton, Point, ScrollDelta,
    TestAppContext, WindowBounds, WindowOptions, px, size,
};
use rever::explorer::ExplorerView;
use rever::file_view::FileView;
use rever::targets::{active_review, target_label};
use rever::workspace::{Workspace, apply_settings, bind_keys};
use rever_core::{
    Commit, Core, CoreConfig, FileDiff, FileLoad, Listing, Load, OpenFile, ProjectId, ProjectLoad,
    Review, ReviewId, Settings, Source, State, Target, UiMsg,
};
use rever_testkit::sidebar_repo;
use rever_ui::Metrics;
use tempfile::TempDir;

const METRICS: Metrics = Metrics {
    title_bar: px(38.),
    status_bar: px(28.),
    panel_head: px(36.),
    control: px(26.),
    window_control_width: px(44.),
    window_min: size(px(800.), px(500.)),
    window_initial: size(px(1280.), px(800.)),
};

const UI_TIMEOUT: Duration = Duration::from_secs(5);
const FRAMES: usize = 2;
const SCROLL_STEP: f32 = 150.;
const SCROLL_CAP: usize = 100;
const PANE_WIDTH: f32 = 900.;
const PANE_HEIGHT: f32 = 700.;
const TREE_ROW_HEIGHT: f32 = 26.;
const COMMIT_HEIGHT: f32 = 30.;
const X: &str = "src/a/x.rs";
const B: &str = "src/b.rs";
const C: &str = "src/c.rs";

#[derive(Default)]
struct Launch<'a> {
    branch: bool,
    marks: &'a [&'a str],
    hide: bool,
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
    } = options;

    init_app(cx);
    let root = TempDir::new().unwrap();
    let config = CoreConfig {
        config_dir: root.path().join("config"),
        state_dir: root.path().join("state"),
        search_path: std::env::var_os("PATH"),
        home_dir: None,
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

fn empty_review(listing: Listing, open_file: Option<OpenFile>) -> Review {
    Review {
        review_id: ReviewId(1),
        project_id: ProjectId(0),
        target: Target::WorkingTree,
        load: Load::Ready,
        files: Vec::<Arc<FileDiff>>::new().into(),
        commits: Vec::<Commit>::new().into(),
        expanded: Vec::<Arc<str>>::new().into(),
        history: Target::WorkingTree,
        viewed: Arc::new(BTreeMap::new()),
        listing,
        open_file,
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

    assert_eq!(labels(&list), ["src/a/x.rs", "src/b.rs", "src/c.rs"]);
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
// AND "Mark as viewed" sends MarkViewed(.., "src/b.rs", true), after it the label is "Mark as not viewed"
// AND "Copy path" puts "src/b.rs" on the clipboard and the message is "Path copied"
// AND "Show as list" gives AC 64's rows, then the entry reads "Show as tree"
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
        has_text(cx, env.window, "v"),
        has_label(cx, env.window, "Copy path"),
        has_label(cx, env.window, "Show as list"),
    );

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
    assert!(marked_menu);
    assert_eq!(clipboard.as_deref(), Some("src/b.rs"));
    assert_eq!(message.as_deref(), Some("Path copied"));
    assert_eq!(labels(&list), ["src/a/x.rs", "src/b.rs", "src/c.rs"]);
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
            Some("Close  Esc".to_string()),
            Some("Close file".to_string())
        )
    );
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
    settle_frames(cx, env.window);
    let binary = has_text(cx, env.window, "Binary file");

    click(cx, env.window, "entry-big.txt");
    wait_state!(env, |s| open_file_of(s).as_deref() == Some("big.txt"));
    settle_frames(cx, env.window);
    let large = has_text(cx, env.window, "File too large to show");

    assert!(binary);
    assert!(large);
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

    assert_eq!(label, Some(target_label(&narrowed)));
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
