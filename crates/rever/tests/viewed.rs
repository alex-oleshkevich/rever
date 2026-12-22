#![allow(clippy::disallowed_methods)]

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::base::test_support::texts;
use gpui_kit::component::diff::DiffSide;
use gpui_kit::test::{TestAppContextExt, TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Entity, MouseButton, Pixels, Point, Role, ScrollDelta,
    TestAppContext, Window, WindowBounds, WindowOptions, px, size,
};
use rever::review_pane::{PaneEvent, ReviewPane};
use rever::workspace::{Workspace, apply_settings, bind_keys};
use rever_core::{
    Core, CoreConfig, FileDiff, FileKind, FileStatus, Listing, Load, ProjectId, ProjectLoad,
    Review, ReviewId, Settings, Source, State, Target, UiMsg,
};
use rever_testkit::{clean_repo, sidebar_repo};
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
const SCROLL_STEP: f32 = 10.;
const SCROLL_CAP: usize = 100;
const HEADER_OFFSET: f32 = 100.;
const PANE_WIDTH: f32 = 1400.;
const PANE_HEIGHT: f32 = 900.;
const READY_ROUNDS: usize = 20;
const X: &str = "src/a/x.rs";
const B: &str = "src/b.rs";
const C: &str = "src/c.rs";
const B_BLOB: &str = "b89df23defe5ae95cfb2ff7408d90afd689b8c43";

#[derive(Default)]
struct Launch<'a> {
    settings: Option<&'a str>,
    folder: Option<&'a Path>,
    root: Option<TempDir>,
    branch: bool,
    marks: &'a [&'a str],
    hide: bool,
}

struct Env<R> {
    root: TempDir,
    window: AnyWindowHandle,
    workspace: Entity<Workspace>,
    state: R,
}

struct Toggle {
    checked: Option<bool>,
    description: Option<String>,
    label: Option<String>,
    center: Point<Pixels>,
}

fn branch_review(state: &State) -> Option<&Arc<Review>> {
    state
        .reviews
        .values()
        .find(|review| matches!(review.target, Target::Branch { .. }) && review.load == Load::Ready)
}

fn viewed_has(state: &State, path: &str) -> bool {
    branch_review(state).is_some_and(|review| review.viewed.contains_key(path))
}

fn expanded_has(state: &State, path: &str) -> bool {
    branch_review(state)
        .is_some_and(|review| review.expanded.iter().any(|expanded| &**expanded == path))
}

async fn launch<R>(
    cx: &mut TestAppContext,
    options: Launch<'_>,
    receiver: fn(&Core) -> R,
) -> Env<R> {
    let Launch {
        settings,
        folder,
        root,
        branch,
        marks,
        hide,
    } = options;

    cx.executor().allow_parking();
    if root.is_none() {
        cx.update(|cx| {
            gpui_kit::init(cx);
            rever_ui::init(METRICS, cx);
            apply_settings(&Settings::default(), cx);
            bind_keys(cx);
        });
    }

    let root = root.unwrap_or_else(|| TempDir::new().unwrap());
    let config = CoreConfig {
        config_dir: root.path().join("config"),
        state_dir: root.path().join("state"),
        search_path: std::env::var_os("PATH"),
        home_dir: None,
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

    if branch {
        let project_id = core
            .state()
            .borrow()
            .projects
            .iter()
            .find(|project| matches!(project.load, ProjectLoad::Ready(_)))
            .map(|project| project.project_id)
            .unwrap();
        core.send(UiMsg::OpenReview(
            project_id,
            Target::Branch {
                base: "refs/heads/main".into(),
                head: "refs/heads/feature".into(),
            },
        ));
        core.state()
            .wait_for(|s| branch_review(s).is_some())
            .await
            .unwrap();
        let review_id = core
            .state()
            .borrow()
            .reviews
            .values()
            .find(|review| matches!(review.target, Target::Branch { .. }))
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
    let env = Env {
        root,
        window,
        workspace,
        state,
    };
    settle(cx, window);

    if branch {
        env.until(cx, |app| env.pane(app).read(app).is_ready())
            .await;
        settle_frames(cx, window);
    }
    env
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

fn click_at(cx: &mut TestAppContext, window: AnyWindowHandle, position: Point<Pixels>) {
    cx.update_window(window, |_, window, cx| {
        window.pointer_move(position, None, cx);
        window.pointer_down(position, MouseButton::Left, cx);
        window.pointer_up(position, MouseButton::Left, cx);
    })
    .unwrap();
    settle_frames(cx, window);
}

fn right_click_at(cx: &mut TestAppContext, window: AnyWindowHandle, position: Point<Pixels>) {
    cx.update_window(window, |_, window, cx| {
        window.pointer_move(position, None, cx);
        window.pointer_down(position, MouseButton::Right, cx);
        window.pointer_up(position, MouseButton::Right, cx);
    })
    .unwrap();
    settle_frames(cx, window);
}

fn click_label(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str) {
    let position = cx
        .update_window(window, |_, window, _| {
            window.find_by_label(label).bounds().center()
        })
        .unwrap();
    click_at(cx, window, position);
}

fn click_id(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) {
    let position = cx
        .update_window(window, |_, window, _| window.find(id).bounds().center())
        .unwrap();
    click_at(cx, window, position);
}

fn has_label(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str) -> bool {
    cx.update_window(window, |_, window, _| {
        window.try_find_by_label(label).is_some()
    })
    .unwrap()
}

fn has_row(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str) -> bool {
    cx.update_window(window, |_, window, _| {
        window.within("palette").try_find_by_label(label).is_some()
    })
    .unwrap()
}

fn is_open(cx: &mut TestAppContext, window: AnyWindowHandle) -> bool {
    cx.update_window(window, |_, window, _| window.try_find("palette").is_some())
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
    settle_frames(cx, window);
}

fn run_command(cx: &mut TestAppContext, window: AnyWindowHandle, query: &str) {
    press(cx, window, "secondary-shift-p");
    input(cx, window, query);
    press(cx, window, "enter");
}

fn palette_has(cx: &mut TestAppContext, window: AnyWindowHandle, query: &str, label: &str) -> bool {
    press(cx, window, "secondary-shift-p");
    input(cx, window, query);
    let found = has_row(cx, window, label);
    press(cx, window, "escape");
    found
}

fn overlay_rows(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<String> {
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

fn row_has_key(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str, key: &str) -> bool {
    cx.update_window(window, |_, window, _| {
        let row = window.within("palette").find_by_label(label).bounds();
        texts(window).iter().any(|shown| {
            shown.visible() && shown.text() == key && row.contains(&shown.bounds().center())
        })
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

fn clipboard(cx: &mut TestAppContext) -> Option<String> {
    cx.read_from_clipboard().and_then(|item| item.text())
}

fn watch_active(cx: &mut TestAppContext, pane: &Entity<ReviewPane>) -> Rc<RefCell<Vec<String>>> {
    let seen = Rc::new(RefCell::new(Vec::new()));
    cx.update(|cx| {
        let seen = seen.clone();
        cx.subscribe(pane, move |_, event: &PaneEvent, _| {
            if let PaneEvent::Active(Some(path)) = event {
                seen.borrow_mut().push(path.to_string());
            }
        })
        .detach();
    });
    seen
}

impl<R> Env<R> {
    async fn until(&self, cx: &mut TestAppContext, ready: impl Fn(&App) -> bool) {
        cx.wait_for(self.window, UI_TIMEOUT, |_, app| ready(app))
            .await;
    }

    fn pane(&self, app: &App) -> Entity<ReviewPane> {
        self.workspace.read(app).review_pane().clone()
    }

    fn collapsed(&self, app: &App, path: &str) -> bool {
        let diff = self.pane(app).read(app).diff().clone();
        diff.read(app).is_file_collapsed(path)
    }

    fn file_count(&self, app: &App) -> usize {
        let diff = self.pane(app).read(app).diff().clone();
        diff.read(app).files().len()
    }

    fn active(&self, app: &App) -> Option<String> {
        self.pane(app)
            .read(app)
            .active_file()
            .map(|path| path.to_string())
    }

    fn top_line(&self, app: &App) -> Option<(String, usize)> {
        let diff = self.pane(app).read(app).diff().clone();
        diff.read(app)
            .top_visible_line(DiffSide::Modified)
            .map(|line| (line.path().to_string(), line.line()))
    }

    fn jump(&self, cx: &mut TestAppContext, path: &str) {
        let pane = cx.read(|app| self.pane(app));
        cx.update(|app| pane.update(app, |pane, cx| pane.jump(path, cx)));
        settle_frames(cx, self.window);
    }

    fn toggle(&self, cx: &mut TestAppContext, path: &str) -> Toggle {
        let id = format!("viewed-{path}");
        cx.update_window(self.window, |_, window, _| {
            let button = window
                .find_all(id)
                .pop()
                .expect("a viewed toggle in the diff");
            Toggle {
                checked: button.checked(),
                description: button.description().map(str::to_string),
                label: button.label().map(str::to_string),
                center: button.bounds().center(),
            }
        })
        .unwrap()
    }

    fn click_toggle(&self, cx: &mut TestAppContext, path: &str) {
        let position = self.toggle(cx, path).center;
        click_at(cx, self.window, position);
    }

    fn click_expand(&self, cx: &mut TestAppContext, path: &str) {
        let label = format!("Expand {path}");
        let position = cx
            .update_window(self.window, |_, window, _| {
                window
                    .find_all_by_label(&label)
                    .pop()
                    .expect("an expand button in the diff")
                    .bounds()
                    .center()
            })
            .unwrap();
        click_at(cx, self.window, position);
    }

    fn wheel(&self, cx: &mut TestAppContext) {
        cx.update_window(self.window, |_, window, cx| {
            window.scroll(
                "review-body",
                ScrollDelta::Pixels(Point::new(px(0.), px(-SCROLL_STEP))),
                cx,
            )
        })
        .unwrap();
        settle(cx, self.window);
    }

    fn close(self, cx: &mut TestAppContext) -> TempDir {
        let Env {
            root,
            window,
            workspace,
            ..
        } = self;
        drop(workspace);
        cx.update_window(window, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        root
    }
}

macro_rules! expand_b_by_hand {
    ($cx:expr, $env:expr) => {{
        $env.click_expand($cx, B);
        $env.until($cx, |app| !$env.collapsed(app, B)).await;
    }};
}

// The pane-level harness: a ReviewPane alone in a window, fed hand-built reviews.

struct PaneHarness {
    window: AnyWindowHandle,
    pane: Entity<ReviewPane>,
    events: Rc<RefCell<Vec<UiMsg>>>,
}

async fn open_pane(cx: &mut TestAppContext) -> PaneHarness {
    cx.update(|cx| {
        gpui_kit::init(cx);
        rever_ui::init(METRICS, cx);
        apply_settings(&Settings::default(), cx);
        bind_keys(cx);
    });

    let (window, pane) = cx
        .update(|cx| {
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(gpui_kit::Bounds::new(
                    Default::default(),
                    size(px(PANE_WIDTH), px(PANE_HEIGHT)),
                ))),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |window, cx| {
                let focus = cx.focus_handle();
                cx.new(|cx| ReviewPane::new(focus, window, cx))
            })
        })
        .await
        .unwrap();

    let events = Rc::new(RefCell::new(Vec::new()));
    cx.update(|cx| {
        let events = events.clone();
        cx.subscribe(&pane, move |_, event: &UiMsg, _| {
            events.borrow_mut().push(event.clone())
        })
        .detach();
    });

    let harness = PaneHarness {
        window,
        pane,
        events,
    };
    harness.settle(cx);
    harness
}

impl PaneHarness {
    fn settle(&self, cx: &mut TestAppContext) {
        settle(cx, self.window);
    }

    fn show(&self, cx: &mut TestAppContext, review: &Review, hide_viewed: bool) {
        cx.update_window(self.window, |_, window, cx| {
            self.pane.update(cx, |pane, cx| {
                pane.show(review, &Settings::default(), false, hide_viewed, window, cx)
            });
        })
        .unwrap();
        for _ in 0..READY_ROUNDS {
            cx.run_until_parked();
            if cx.read(|app| self.pane.read(app).is_ready()) {
                break;
            }
        }
        assert!(cx.read(|app| self.pane.read(app).is_ready()));
        self.settle(cx);
    }

    fn jump(&self, cx: &mut TestAppContext, path: &str) {
        cx.update(|app| self.pane.update(app, |pane, cx| pane.jump(path, cx)));
        self.settle(cx);
    }

    fn collapsed(&self, cx: &mut TestAppContext, path: &str) -> bool {
        let diff = cx.read(|app| self.pane.read(app).diff().clone());
        cx.read(|app| diff.read(app).is_file_collapsed(path))
    }

    fn active(&self, cx: &mut TestAppContext) -> Option<String> {
        cx.read(|app| {
            self.pane
                .read(app)
                .active_file()
                .map(|path| path.to_string())
        })
    }

    fn events(&self) -> Vec<UiMsg> {
        self.events.borrow().clone()
    }
}

fn file(path: &str, patch: String, full_context: bool, blob: &str) -> FileDiff {
    FileDiff {
        old_path: path.into(),
        new_path: path.into(),
        status: FileStatus::Modified,
        old_mode: 0o100644,
        new_mode: 0o100644,
        kind: FileKind::Text,
        added: 1,
        removed: 1,
        patch: patch.into(),
        generated: false,
        full_context,
        blob: blob.into(),
    }
}

fn three_line_patch(path: &str) -> String {
    format!(
        "diff --git a/{path} b/{path}\nindex 1111111..2222222 100644\n--- a/{path}\n+++ b/{path}\n@@ -1,3 +1,3 @@\n one\n-two\n+TWO\n three\n"
    )
}

fn one_line_patch(path: &str) -> String {
    format!(
        "diff --git a/{path} b/{path}\nindex 1111111..2222222 100644\n--- a/{path}\n+++ b/{path}\n@@ -1,1 +1,1 @@\n-one\n+ONE\n"
    )
}

fn pane_review(files: Vec<FileDiff>, viewed: &Arc<BTreeMap<Arc<str>, Arc<str>>>) -> Review {
    Review {
        review_id: ReviewId(1),
        project_id: ProjectId(0),
        target: Target::WorkingTree,
        load: Load::Ready,
        files: files.into_iter().map(Arc::new).collect(),
        commits: Arc::from([]),
        expanded: Arc::from([]),
        history: Target::WorkingTree,
        viewed: viewed.clone(),
        listing: Listing::Idle,
        open_file: None,
    }
}

fn viewed_map(pairs: &[(&str, &str)]) -> Arc<BTreeMap<Arc<str>, Arc<str>>> {
    Arc::new(
        pairs
            .iter()
            .map(|(path, blob)| (Arc::from(*path), Arc::from(*blob)))
            .collect(),
    )
}

// AC 43
// GIVEN the branch review shown
// THEN each header holds a button "viewed-src/b.rs" (and its siblings) labelled "Viewed"
// AND its description is "Mark as viewed  v"
// AND checked is Some(false)
#[gpui_kit::test]
async fn every_header_has_an_unchecked_viewed_toggle(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        Launch {
            folder: Some(fixture.path()),
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;

    for path in [X, B, C] {
        let toggle = env.toggle(cx, path);

        assert_eq!(toggle.label.as_deref(), Some("Viewed"), "{path}");
        assert_eq!(
            toggle.description.as_deref(),
            Some("Mark as viewed  v"),
            "{path}"
        );
        assert_eq!(toggle.checked, Some(false), "{path}");
    }
}

// AC 44
// GIVEN the branch review shown
// WHEN "viewed-src/b.rs" is clicked
// THEN the core receives MarkViewed(review_id, "src/b.rs", true)
// AND once the state arrives the description is "Viewed  v" and checked is Some(true)
// AND diff.is_file_collapsed("src/b.rs") is true
#[gpui_kit::test]
async fn clicking_the_toggle_marks_the_file_and_collapses_it(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(
        cx,
        Launch {
            folder: Some(fixture.path()),
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;

    env.click_toggle(cx, B);

    let state = env.state.wait_for(|s| viewed_has(s, B)).await.unwrap();
    let blob = branch_review(&state).unwrap().viewed.get(B).cloned();
    drop(state);
    assert_eq!(blob.as_deref(), Some(B_BLOB));

    env.until(cx, |app| env.collapsed(app, B)).await;
    let toggle = env.toggle(cx, B);

    assert_eq!(toggle.description.as_deref(), Some("Viewed  v"));
    assert_eq!(toggle.checked, Some(true));
    assert!(cx.read(|app| env.collapsed(app, B)));
}

// AC 45
// GIVEN src/b.rs marked viewed by clicking "viewed-src/b.rs"
// WHEN "viewed-src/b.rs" is clicked again
// THEN the core receives MarkViewed(.., "src/b.rs", false)
// AND diff.is_file_collapsed("src/b.rs") is false
#[gpui_kit::test]
async fn clicking_again_unmarks_the_file_and_expands_it(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(
        cx,
        Launch {
            folder: Some(fixture.path()),
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    env.click_toggle(cx, B);
    env.state.wait_for(|s| viewed_has(s, B)).await.unwrap();
    env.until(cx, |app| env.collapsed(app, B)).await;

    env.click_toggle(cx, B);

    env.state.wait_for(|s| !viewed_has(s, B)).await.unwrap();
    env.until(cx, |app| !env.collapsed(app, B)).await;
    assert!(!cx.read(|app| env.collapsed(app, B)));
}

// AC 46
// GIVEN src/b.rs marked viewed by clicking "viewed-src/b.rs" and the workspace closed
// WHEN a new harness on the same state dir opens the same review
// THEN diff.is_file_collapsed("src/b.rs") is true once the review is shown
#[gpui_kit::test]
async fn a_mark_survives_a_restart(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(
        cx,
        Launch {
            folder: Some(fixture.path()),
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    env.click_toggle(cx, B);
    env.state.wait_for(|s| viewed_has(s, B)).await.unwrap();
    let root = env.close(cx);

    let env = launch(
        cx,
        Launch {
            folder: Some(fixture.path()),
            root: Some(root),
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;

    assert!(cx.read(|app| env.collapsed(app, B)));
}

// AC 47
// GIVEN the branch review shown
// WHEN the header of src/b.rs is right-clicked
// THEN the menu rows are "Mark as viewed" (key hint "v") above "Copy path"
// WHEN "Copy path" is clicked
// THEN the clipboard holds "src/b.rs"
// AND the status message is "Path copied"
#[gpui_kit::test]
async fn the_header_menu_marks_and_copies_the_path(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        Launch {
            folder: Some(fixture.path()),
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    let toggle = env.toggle(cx, B).center;

    right_click_at(
        cx,
        env.window,
        Point::new(toggle.x - px(HEADER_OFFSET), toggle.y),
    );

    let (mark_y, copy_y) = cx
        .update_window(env.window, |_, window, _| {
            (
                window.find_by_label("Mark as viewed").bounds().center().y,
                window.find_by_label("Copy path").bounds().center().y,
            )
        })
        .unwrap();
    assert!(mark_y < copy_y);
    assert!(has_text(cx, env.window, "v"));

    click_label(cx, env.window, "Copy path");

    assert_eq!(clipboard(cx).as_deref(), Some(B));
    assert_eq!(
        status_message(cx, env.window).as_deref(),
        Some("Path copied")
    );
}

// AC 48
// GIVEN a pane showing a.txt (blob "b1", full context) and Cargo.lock (blob "l1", not full context)
// AND viewed = {"a.txt": "b1", "Cargo.lock": "l1"}
// THEN both are collapsed
// WHEN the same review id is shown with new files whose blobs are "b2" and "l2"
// THEN a.txt is expanded and Cargo.lock stays collapsed
// AND no ExpandFile event was emitted
#[gpui_kit::test]
async fn a_changed_blob_stops_counting_as_viewed(cx: &mut TestAppContext) {
    let harness = open_pane(cx).await;
    let viewed = viewed_map(&[("a.txt", "b1"), ("Cargo.lock", "l1")]);
    let first = pane_review(
        vec![
            file("a.txt", three_line_patch("a.txt"), true, "b1"),
            file("Cargo.lock", three_line_patch("Cargo.lock"), false, "l1"),
        ],
        &viewed,
    );

    harness.show(cx, &first, false);

    assert!(harness.collapsed(cx, "a.txt"));
    assert!(harness.collapsed(cx, "Cargo.lock"));

    let second = pane_review(
        vec![
            file("a.txt", three_line_patch("a.txt"), true, "b2"),
            file("Cargo.lock", three_line_patch("Cargo.lock"), false, "l2"),
        ],
        &viewed,
    );
    harness.show(cx, &second, false);

    assert!(!harness.collapsed(cx, "a.txt"));
    assert!(harness.collapsed(cx, "Cargo.lock"));
    assert!(
        !harness
            .events()
            .iter()
            .any(|event| matches!(event, UiMsg::ExpandFile(..)))
    );
}

// AC 49
// GIVEN the diff focused with active file src/a/x.rs
// WHEN v is pressed
// THEN MarkViewed(.., "src/a/x.rs", true) is sent
// AND active_file() is Some("src/b.rs")
#[gpui_kit::test]
async fn v_marks_the_active_file_and_goes_to_the_next(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(
        cx,
        Launch {
            folder: Some(fixture.path()),
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    env.jump(cx, X);

    press(cx, env.window, "v");

    env.state.wait_for(|s| viewed_has(s, X)).await.unwrap();
    settle_frames(cx, env.window);
    assert_eq!(cx.read(|app| env.active(app)).as_deref(), Some(B));
}

// AC 50
// GIVEN src/b.rs already viewed and active file src/a/x.rs
// WHEN v is pressed
// THEN the diff jumps to src/c.rs, skipping the viewed file
#[gpui_kit::test]
async fn v_skips_viewed_files(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(
        cx,
        Launch {
            folder: Some(fixture.path()),
            branch: true,
            marks: &[B],
            ..Default::default()
        },
        Core::state,
    )
    .await;
    env.jump(cx, X);

    press(cx, env.window, "v");

    env.state.wait_for(|s| viewed_has(s, X)).await.unwrap();
    settle_frames(cx, env.window);
    assert_eq!(cx.read(|app| env.active(app)).as_deref(), Some(C));
}

// AC 51
// GIVEN src/b.rs and src/c.rs viewed and active file src/a/x.rs
// WHEN v is pressed
// THEN MarkViewed(.., "src/a/x.rs", true) is sent
// AND the diff does not jump: active_file() stays Some("src/a/x.rs")
#[gpui_kit::test]
async fn v_marks_without_jumping_when_nothing_is_left(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(
        cx,
        Launch {
            folder: Some(fixture.path()),
            branch: true,
            marks: &[B, C],
            ..Default::default()
        },
        Core::state,
    )
    .await;
    env.jump(cx, X);

    press(cx, env.window, "v");

    env.state.wait_for(|s| viewed_has(s, X)).await.unwrap();
    settle_frames(cx, env.window);
    assert_eq!(cx.read(|app| env.active(app)).as_deref(), Some(X));
}

// AC 52
// GIVEN settings single_key_shortcuts = false
// WHEN v is pressed
// THEN nothing is sent
#[gpui_kit::test]
async fn v_sends_nothing_without_single_key_shortcuts(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(
        cx,
        Launch {
            settings: Some("single_key_shortcuts = false\n"),
            folder: Some(fixture.path()),
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    env.jump(cx, X);

    press(cx, env.window, "v");
    env.click_toggle(cx, C);

    // messages reach the core in order, so a mark of src/a/x.rs would already be there
    let state = env.state.wait_for(|s| viewed_has(s, C)).await.unwrap();
    assert!(!viewed_has(&state, X));
}

// AC 53
// GIVEN src/b.rs viewed, then expanded by hand with hide off (the header button "Expand src/b.rs")
// WHEN "Hide viewed files" runs
// THEN the diff holds 3 files and src/b.rs is collapsed
// AND the toolbar texts are "+121" and "−0" (U+2212)
// WHEN "Show viewed files" runs
// THEN the toolbar texts are "+122" and "−0"
// AND src/b.rs is still collapsed
#[gpui_kit::test]
async fn hiding_viewed_files_keeps_every_header_and_drops_their_counts(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        Launch {
            folder: Some(fixture.path()),
            branch: true,
            marks: &[B],
            ..Default::default()
        },
        Core::state,
    )
    .await;
    expand_b_by_hand!(cx, env);

    run_command(cx, env.window, "hide viewed");

    wait_for_text(cx, env.window, "+121").await;
    assert_eq!(cx.read(|app| env.file_count(app)), 3);
    assert!(cx.read(|app| env.collapsed(app, B)));
    assert!(has_text(cx, env.window, "\u{2212}0"));

    run_command(cx, env.window, "show viewed");

    wait_for_text(cx, env.window, "+122").await;
    assert!(has_text(cx, env.window, "\u{2212}0"));
    assert!(cx.read(|app| env.collapsed(app, B)));
}

// AC 53a
// GIVEN hide on and src/b.rs viewed and collapsed
// WHEN its header button "Expand src/b.rs" is clicked
// THEN is_file_collapsed("src/b.rs") stays true
// AND no ExpandFile is sent
#[gpui_kit::test]
async fn a_hidden_viewed_file_stays_collapsed_when_expanded_by_hand(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(
        cx,
        Launch {
            folder: Some(fixture.path()),
            branch: true,
            marks: &[B],
            hide: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;

    env.click_expand(cx, B);

    assert!(cx.read(|app| env.collapsed(app, B)));

    // the status bar button sends HideViewed(false) behind any ExpandFile
    click_id(cx, env.window, "viewed-hidden");
    let state = env.state.wait_for(|s| !s.hide_viewed).await.unwrap();
    assert!(!expanded_has(&state, B));
}

// AC 54
// GIVEN the state of AC 53 with hide on
// THEN the status bar button "viewed-hidden" is labelled "Viewed files hidden"
// AND its tooltip is "Show viewed files"
// WHEN it is clicked
// THEN HideViewed(false) is sent
// AND the diff holds 3 files with src/b.rs collapsed
#[gpui_kit::test]
async fn the_status_bar_button_shows_viewed_files_again(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(
        cx,
        Launch {
            folder: Some(fixture.path()),
            branch: true,
            marks: &[B],
            ..Default::default()
        },
        Core::state,
    )
    .await;
    expand_b_by_hand!(cx, env);
    run_command(cx, env.window, "hide viewed");
    cx.wait_for(env.window, UI_TIMEOUT, |window, _| {
        window.try_find("viewed-hidden").is_some()
    })
    .await;

    let (label, description) = cx
        .update_window(env.window, |_, window, _| {
            let button = window.find("viewed-hidden");
            (
                button.label().map(str::to_string),
                button.description().map(str::to_string),
            )
        })
        .unwrap();
    assert_eq!(label.as_deref(), Some("Viewed files hidden"));
    assert_eq!(description.as_deref(), Some("Show viewed files"));

    click_id(cx, env.window, "viewed-hidden");

    env.state.wait_for(|s| !s.hide_viewed).await.unwrap();
    assert_eq!(cx.read(|app| env.file_count(app)), 3);
    assert!(cx.read(|app| env.collapsed(app, B)));
}

// AC 56
// GIVEN the branch review shown with viewed files visible
// WHEN the palette action ToggleViewedHidden ("Hide viewed files") runs
// THEN hide_viewed is true
// WHEN it runs again ("Show viewed files")
// THEN hide_viewed is false
#[gpui_kit::test]
async fn the_palette_action_flips_hide_viewed(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(
        cx,
        Launch {
            folder: Some(fixture.path()),
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;

    run_command(cx, env.window, "hide viewed");

    env.state.wait_for(|s| s.hide_viewed).await.unwrap();

    run_command(cx, env.window, "show viewed");

    env.state.wait_for(|s| !s.hide_viewed).await.unwrap();
}

// AC 57 (no project)
// GIVEN a window with no project
// THEN the palette has no "Hide viewed files", "Show viewed files",
// "Mark file as viewed and go to next" or "Show files as tree or list" row
#[gpui_kit::test]
async fn palette_has_no_viewed_rows_without_a_project(cx: &mut TestAppContext) {
    let env = launch(cx, Launch::default(), Core::state).await;

    assert!(!palette_has(
        cx,
        env.window,
        "viewed files",
        "Hide viewed files"
    ));
    assert!(!palette_has(
        cx,
        env.window,
        "viewed files",
        "Show viewed files"
    ));
    assert!(!palette_has(
        cx,
        env.window,
        "go to next",
        "Mark file as viewed and go to next"
    ));
    assert!(!palette_has(
        cx,
        env.window,
        "tree",
        "Show files as tree or list"
    ));
}

// AC 57 (review with no files)
// GIVEN a review with no files
// THEN the palette has "Hide viewed files" and "Show files as tree or list"
// AND no "Mark file as viewed and go to next" row
#[gpui_kit::test]
async fn palette_rows_for_a_review_with_no_files(cx: &mut TestAppContext) {
    let fixture = clean_repo();
    let env = launch(
        cx,
        Launch {
            folder: Some(fixture.path()),
            ..Default::default()
        },
        Core::state,
    )
    .await;

    assert!(palette_has(
        cx,
        env.window,
        "viewed files",
        "Hide viewed files"
    ));
    assert!(palette_has(
        cx,
        env.window,
        "tree",
        "Show files as tree or list"
    ));
    assert!(!palette_has(
        cx,
        env.window,
        "go to next",
        "Mark file as viewed and go to next"
    ));
}

// AC 57 (diff shown)
// GIVEN the branch review shown
// THEN the palette also has "Mark file as viewed and go to next"
// AND "Hide viewed files" but no "Show viewed files"
#[gpui_kit::test]
async fn palette_rows_with_the_diff_shown(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        Launch {
            folder: Some(fixture.path()),
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;

    assert!(palette_has(
        cx,
        env.window,
        "go to next",
        "Mark file as viewed and go to next"
    ));
    assert!(palette_has(
        cx,
        env.window,
        "tree",
        "Show files as tree or list"
    ));
    assert!(palette_has(
        cx,
        env.window,
        "viewed files",
        "Hide viewed files"
    ));
    assert!(!palette_has(
        cx,
        env.window,
        "viewed files",
        "Show viewed files"
    ));
}

// AC 57 (hide on)
// GIVEN the branch review shown with hide on
// THEN the palette has "Show viewed files" instead of "Hide viewed files"
#[gpui_kit::test]
async fn palette_offers_show_viewed_files_when_hidden(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        Launch {
            folder: Some(fixture.path()),
            branch: true,
            hide: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;

    assert!(palette_has(
        cx,
        env.window,
        "viewed files",
        "Show viewed files"
    ));
    assert!(!palette_has(
        cx,
        env.window,
        "viewed files",
        "Hide viewed files"
    ));
}

// AC 58
// GIVEN the diff shown
// WHEN secondary-p is pressed
// THEN an overlay opens whose rows are ["src/a/x.rs", "src/b.rs", "src/c.rs"]
#[gpui_kit::test]
async fn go_to_file_lists_the_files(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        Launch {
            folder: Some(fixture.path()),
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;

    press(cx, env.window, "secondary-p");

    assert!(is_open(cx, env.window));
    assert_eq!(overlay_rows(cx, env.window), [X, B, C]);
}

// AC 58 (hide on)
// GIVEN src/b.rs viewed and hide on
// WHEN secondary-p is pressed
// THEN the overlay rows are ["src/a/x.rs", "src/c.rs"]
#[gpui_kit::test]
async fn go_to_file_leaves_out_hidden_viewed_files(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        Launch {
            folder: Some(fixture.path()),
            branch: true,
            marks: &[B],
            hide: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;

    press(cx, env.window, "secondary-p");

    assert_eq!(overlay_rows(cx, env.window), [X, C]);
}

// AC 59
// GIVEN the Go to file overlay open
// WHEN "c.rs" is typed and enter is pressed
// THEN the overlay is closed
// AND active_file() is Some("src/c.rs")
// AND the diff's top file is src/c.rs after a frame
#[gpui_kit::test]
async fn go_to_file_jumps_to_the_chosen_file(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        Launch {
            folder: Some(fixture.path()),
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    press(cx, env.window, "secondary-p");

    input(cx, env.window, "c.rs");
    press(cx, env.window, "enter");
    settle_frames(cx, env.window);

    assert!(!is_open(cx, env.window));
    assert_eq!(cx.read(|app| env.active(app)).as_deref(), Some(C));
    assert_eq!(
        cx.read(|app| env.top_line(app)).map(|(path, _)| path),
        Some(C.to_string())
    );
}

// AC 59a
// GIVEN a pane showing a.txt and Cargo.lock (collapsed, not full context)
// WHEN pane.jump("Cargo.lock") runs
// THEN Cargo.lock is not collapsed
// AND the events hold UiMsg::ExpandFile(review_id, "Cargo.lock")
// AND active_file() is Some("Cargo.lock")
#[gpui_kit::test]
async fn jumping_to_a_collapsed_file_expands_it(cx: &mut TestAppContext) {
    let harness = open_pane(cx).await;
    let review = pane_review(
        vec![
            file("a.txt", three_line_patch("a.txt"), true, "b1"),
            file("Cargo.lock", three_line_patch("Cargo.lock"), false, "l1"),
        ],
        &viewed_map(&[]),
    );
    harness.show(cx, &review, false);
    assert!(harness.collapsed(cx, "Cargo.lock"));

    harness.jump(cx, "Cargo.lock");

    assert!(!harness.collapsed(cx, "Cargo.lock"));
    assert!(harness.events().iter().any(|event| matches!(
        event,
        UiMsg::ExpandFile(review_id, path)
            if *review_id == ReviewId(1) && &**path == "Cargo.lock"
    )));
    assert_eq!(harness.active(cx).as_deref(), Some("Cargo.lock"));
}

// AC 59b
// GIVEN a pane showing a.txt and b.txt (both full context) with b.txt viewed and hide on
// WHEN pane.jump("b.txt") runs
// THEN the events hold UiMsg::HideViewed(false)
// AND b.txt is not collapsed
// AND active_file() is Some("b.txt")
#[gpui_kit::test]
async fn jumping_to_a_hidden_viewed_file_shows_viewed_files(cx: &mut TestAppContext) {
    let harness = open_pane(cx).await;
    let review = pane_review(
        vec![
            file("a.txt", three_line_patch("a.txt"), true, "a-blob"),
            file("b.txt", three_line_patch("b.txt"), true, "b-blob"),
        ],
        &viewed_map(&[("b.txt", "b-blob")]),
    );
    harness.show(cx, &review, true);

    harness.jump(cx, "b.txt");

    assert!(
        harness
            .events()
            .iter()
            .any(|event| matches!(event, UiMsg::HideViewed(false)))
    );
    assert!(!harness.collapsed(cx, "b.txt"));
    assert_eq!(harness.active(cx).as_deref(), Some("b.txt"));
}

// AC 59c
// GIVEN a pane showing two 1-line files a.txt and b.txt (the diff cannot scroll)
// WHEN pane.jump("b.txt") runs and two frames render
// THEN active_file() is Some("b.txt")
#[gpui_kit::test]
async fn a_jump_in_a_diff_that_cannot_scroll_stays_active(cx: &mut TestAppContext) {
    let harness = open_pane(cx).await;
    let review = pane_review(
        vec![
            file("a.txt", one_line_patch("a.txt"), true, "a-blob"),
            file("b.txt", one_line_patch("b.txt"), true, "b-blob"),
        ],
        &viewed_map(&[]),
    );
    harness.show(cx, &review, false);

    harness.jump(cx, "b.txt");
    settle_frames(cx, harness.window);

    assert_eq!(harness.active(cx).as_deref(), Some("b.txt"));
}

// AC 60
// GIVEN a window with no review
// WHEN secondary-p is pressed
// THEN no overlay opens
#[gpui_kit::test]
async fn go_to_file_needs_a_review(cx: &mut TestAppContext) {
    let env = launch(cx, Launch::default(), Core::state).await;

    press(cx, env.window, "secondary-p");

    assert!(!is_open(cx, env.window));
}

// AC 61
// GIVEN a window on Linux
// WHEN ? is pressed
// THEN the sheet lists "Go to file" with the keys "Ctrl-P"
// AND then "Mark viewed and go to next" with "v" and "Unified or split"
// (the group headings "Navigate" and "Review" are not observable)
#[cfg(target_os = "linux")]
#[gpui_kit::test]
async fn the_shortcut_sheet_lists_go_to_file_and_mark_viewed(cx: &mut TestAppContext) {
    let env = launch(cx, Launch::default(), Core::state).await;

    press(cx, env.window, "?");

    let rows = overlay_rows(cx, env.window);
    assert_eq!(
        rows[..3],
        [
            "Go to file",
            "Mark viewed and go to next",
            "Unified or split"
        ]
    );
    assert!(row_has_key(cx, env.window, "Go to file", "Ctrl-P"));
    assert!(row_has_key(
        cx,
        env.window,
        "Mark viewed and go to next",
        "v"
    ));
    assert!(!has_label(cx, env.window, "Navigate"));
}

// AC 62
// GIVEN the branch review shown
// WHEN the diff is wheel-scrolled until src/c.rs's first line is the top line
// AND one more frame renders
// THEN PaneEvent::Active(Some("src/c.rs")) was emitted
// AND active_file() is Some("src/c.rs")
#[gpui_kit::test]
async fn scrolling_into_a_file_makes_it_active(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        Launch {
            folder: Some(fixture.path()),
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    let pane = cx.read(|app| env.pane(app));
    let seen = watch_active(cx, &pane);

    for _ in 0..SCROLL_CAP {
        if cx
            .read(|app| env.top_line(app))
            .is_some_and(|(path, _)| path == C)
        {
            break;
        }
        env.wheel(cx);
    }
    assert_eq!(cx.read(|app| env.top_line(app)), Some((C.to_string(), 1)));
    settle_frames(cx, env.window);

    assert!(seen.borrow().iter().any(|path| path == C));
    assert_eq!(cx.read(|app| env.active(app)).as_deref(), Some(C));
}

// AC 91
// GIVEN the branch review shown and env.jump(cx, src/a/x.rs)
// WHEN v is pressed and src/a/x.rs is marked viewed
// THEN the next file's first line is the top line: top_line() == Some(("src/b.rs", 1))
#[gpui_kit::test]
async fn v_keeps_the_next_file_at_the_top(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(
        cx,
        Launch {
            folder: Some(fixture.path()),
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    env.jump(cx, X);

    press(cx, env.window, "v");

    env.state.wait_for(|s| viewed_has(s, X)).await.unwrap();
    settle_frames(cx, env.window);
    assert_eq!(cx.read(|app| env.top_line(app)), Some((B.to_string(), 1)));
}

// AC 92
// GIVEN the branch review shown and env.jump(cx, src/a/x.rs)
// WHEN the viewed toggle in the header of src/a/x.rs is clicked
// THEN the next file's first line is the top line: top_line() == Some(("src/b.rs", 1))
#[gpui_kit::test]
async fn the_viewed_toggle_keeps_the_next_file_at_the_top(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(
        cx,
        Launch {
            folder: Some(fixture.path()),
            branch: true,
            ..Default::default()
        },
        Core::state,
    )
    .await;
    env.jump(cx, X);

    env.click_toggle(cx, X);

    env.state.wait_for(|s| viewed_has(s, X)).await.unwrap();
    settle_frames(cx, env.window);
    assert_eq!(cx.read(|app| env.top_line(app)), Some((B.to_string(), 1)));
}

// AC 93
// GIVEN the branch review launched with src/b.rs viewed (collapsed)
// WHEN the review is shown and settles
// THEN the first file's first line is the top line: top_line() == Some(("src/a/x.rs", 1))
#[gpui_kit::test]
async fn a_viewed_file_does_not_scroll_the_first_file_on_open(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        Launch {
            folder: Some(fixture.path()),
            branch: true,
            marks: &[B],
            ..Default::default()
        },
        Core::state,
    )
    .await;

    settle_frames(cx, env.window);
    assert_eq!(cx.read(|app| env.top_line(app)), Some((X.to_string(), 1)));
}
