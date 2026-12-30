#![allow(clippy::disallowed_methods)]

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::base::test_support::texts;
use gpui_kit::component::diff::{DiffMode, DiffSide};
use gpui_kit::test::{TestAppContextExt, TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, Entity, Focusable as _, InputEvent as _,
    Keystroke, MouseButton, Pixels, Point, Role, ScrollDelta, ScrollEvent, TestAppContext, Window,
    WindowBounds, WindowOptions, point, px, size,
};
use rever::review_pane::{PaneEvent, ReviewPane};
use rever::workspace::{Workspace, apply_settings, bind_keys};
use rever_core::{
    Core, CoreConfig, FileDiff, FileKind, FileStatus, JobId, Listing, Load, ProjectId, ProjectLoad,
    Review, ReviewId, Settings, Source, State, Stored, Target, UiMsg,
};
use rever_testkit::{clean_repo, sidebar_repo};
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
const SCROLL_STEP: f32 = 10.;
const SCROLL_CAP: usize = 100;
const HEADER_OFFSET: f32 = 100.;
const PANE_WIDTH: f32 = 1400.;
const PANE_HEIGHT: f32 = 900.;
const PANE_LOW: f32 = 400.;
const READY_ROUNDS: usize = 20;
const TOLERANCE: f32 = 1.;
const NOTE_GAP: f32 = 24.;
const WHEEL_STEPS: usize = 6;
const PANE_SCROLL_STEP: f32 = 100.;
const DEEP_LINE: usize = 10;
const LONG_LINES: usize = 60;
const STATUS_NOTE_HEIGHT: f32 = 20.;
const SAME_LINE: f32 = 8.;
const DRAG_DOWN: f32 = 40.;
const DRAG_SIDE: f32 = 20.;
const HEADER_HEIGHT: f32 = 33.;
const RLO_PATH: &str = "x\u{202E}y.rs";
const X: &str = "src/a/x.rs";
const B: &str = "src/b.rs";
const C: &str = "src/c.rs";
const B_BLOB: &str = "b89df23defe5ae95cfb2ff7408d90afd689b8c43";
const TOOLTIP_WAIT: Duration = Duration::from_millis(600);
const SHEET_WHEEL: f32 = 60.;
const SHEET_WHEEL_CAP: usize = 50;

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
        visual: None,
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

fn top_toggle(cx: &mut TestAppContext, window: AnyWindowHandle, path: &str) -> Point<Pixels> {
    let id = format!("viewed-{path}");
    cx.update_window(window, |_, window, _| {
        window
            .find_all(id)
            .iter()
            .filter(|toggle| toggle.visible())
            .map(|toggle| toggle.bounds().center())
            .min_by(|a, b| f32::from(a.y).total_cmp(&f32::from(b.y)))
            .expect("a visible viewed toggle")
    })
    .unwrap()
}

fn toggle_y(cx: &mut TestAppContext, window: AnyWindowHandle, path: &str) -> f32 {
    f32::from(top_toggle(cx, window, path).y)
}

fn header_name(cx: &mut TestAppContext, window: AnyWindowHandle, path: &str) -> Point<Pixels> {
    let line = top_toggle(cx, window, path).y;
    let name = path.rsplit('/').next().unwrap_or(path);
    cx.update_window(window, |_, window, _| {
        let body = window.find("review-body").bounds();
        texts(window)
            .iter()
            .filter(|shown| shown.visible() && (shown.text() == name || shown.text() == path))
            .map(|shown| shown.bounds().center())
            .find(|at| body.contains(at) && f32::from(at.y - line).abs() <= SAME_LINE)
            .expect("the file name in its header")
    })
    .unwrap()
}

fn drag_down(cx: &mut TestAppContext, window: AnyWindowHandle, from: Point<Pixels>) {
    cx.update_window(window, |_, window, cx| {
        window.drag(from, Point::new(from.x, from.y + px(DRAG_DOWN)), cx)
    })
    .unwrap();
    settle_frames(cx, window);
}

fn watch_marked(cx: &mut TestAppContext, pane: &Entity<ReviewPane>) -> Rc<RefCell<Vec<String>>> {
    let marked = Rc::new(RefCell::new(Vec::new()));
    cx.update(|cx| {
        let marked = marked.clone();
        cx.subscribe(pane, move |_, event: &UiMsg, _| {
            if let UiMsg::MarkViewed(_, path, true) = event {
                marked.borrow_mut().push(path.to_string());
            }
        })
        .detach();
    });
    marked
}

fn row_heights(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<f32> {
    cx.update_window(window, |_, window, _| {
        window
            .within("palette")
            .find_all_by_role(Role::ListBoxOption)
            .into_iter()
            .map(|row| f32::from(row.bounds().size.height))
            .collect()
    })
    .unwrap()
}

fn assert_near(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() <= TOLERANCE,
        "{actual} is not within {TOLERANCE} of {expected}"
    );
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

    fn selected_text(&self, cx: &mut TestAppContext) -> String {
        let diff = cx.read(|app| self.pane(app).read(app).diff().clone());
        cx.update(|app| diff.update(app, |diff, cx| diff.selected_text(cx)))
    }

    fn diff_focused(&self, cx: &mut TestAppContext) -> bool {
        cx.update_window(self.window, |_, window, app| {
            let diff = self.pane(app).read(app).diff().clone();
            diff.focus_handle(app).is_focused(window)
        })
        .unwrap()
    }

    #[allow(clippy::disallowed_types)]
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
        // the dropped core's thread frees this a moment later, and the next core refuses it until then
        let lock = fs::OpenOptions::new()
            .write(true)
            .open(root.path().join("state/rever.lock"))
            .unwrap();
        lock.lock().unwrap();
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

    fn top(&self, cx: &mut TestAppContext, side: DiffSide) -> Option<(String, usize)> {
        let diff = cx.read(|app| self.pane.read(app).diff().clone());
        cx.read(|app| {
            diff.read(app)
                .top_visible_line(side)
                .map(|line| (line.path().to_string(), line.line()))
        })
    }

    fn wheel_into(&self, cx: &mut TestAppContext, path: &str) {
        let inside = |top: Option<(String, usize)>| {
            top.is_some_and(|(at, line)| at == path && line >= DEEP_LINE)
        };

        for _ in 0..SCROLL_CAP {
            if inside(self.top(cx, DiffSide::Original)) {
                break;
            }
            cx.update_window(self.window, |_, window, cx| {
                window.scroll(
                    "review-body",
                    ScrollDelta::Pixels(Point::new(px(0.), px(-PANE_SCROLL_STEP))),
                    cx,
                )
            })
            .unwrap();
            self.settle(cx);
        }
        settle_frames(cx, self.window);
        assert!(inside(self.top(cx, DiffSide::Original)));
    }

    fn mark_viewed_and_next(&self, cx: &mut TestAppContext) {
        cx.update(|app| {
            self.pane
                .update(app, |pane, cx| pane.mark_viewed_and_next(None, cx))
        });
        settle_frames(cx, self.window);
    }

    fn marked(&self) -> Vec<(String, bool)> {
        self.events()
            .into_iter()
            .filter_map(|event| match event {
                UiMsg::MarkViewed(_, path, on) => Some((path.to_string(), on)),
                _ => None,
            })
            .collect()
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

fn deleted_file(path: &str) -> FileDiff {
    let lines: String = (1..=LONG_LINES).map(|n| format!("-g{n}\n")).collect();
    let patch = format!(
        "diff --git a/{path} b/{path}\ndeleted file mode 100644\nindex 1111111..0000000\n--- a/{path}\n+++ /dev/null\n@@ -1,{LONG_LINES} +0,0 @@\n{lines}"
    );

    FileDiff {
        status: FileStatus::Deleted,
        ..file(path, patch, true, "deleted-blob")
    }
}

fn added_file(path: &str) -> FileDiff {
    let lines: String = (1..=LONG_LINES).map(|n| format!("+z{n}\n")).collect();
    let patch = format!(
        "diff --git a/{path} b/{path}\nnew file mode 100644\nindex 0000000..2222222\n--- /dev/null\n+++ b/{path}\n@@ -0,0 +1,{LONG_LINES} @@\n{lines}"
    );

    FileDiff {
        status: FileStatus::Added,
        ..file(path, patch, true, "added-blob")
    }
}

fn removed_block_file(path: &str) -> FileDiff {
    let lines: String = (1..=LONG_LINES).map(|n| format!("-r{n}\n")).collect();
    let old_len = LONG_LINES + 2;
    let patch = format!(
        "diff --git a/{path} b/{path}\nindex 1111111..2222222 100644\n--- a/{path}\n+++ b/{path}\n@@ -1,{old_len} +1,2 @@\n top\n{lines} bottom\n"
    );

    file(path, patch, true, "a-blob")
}

fn deleted_in_the_middle() -> Review {
    pane_review(
        vec![
            file("a.txt", three_line_patch("a.txt"), true, "a-blob"),
            deleted_file("gone.txt"),
            added_file("z.txt"),
        ],
        &viewed_map(&[]),
    )
}

fn pane_review(files: Vec<FileDiff>, viewed: &Arc<BTreeMap<Arc<str>, Arc<str>>>) -> Review {
    Review {
        review_id: ReviewId(1),
        project_id: ProjectId(0),
        target: Target::WorkingTree,
        load: Load::Ready,
        loaded: true,
        offline: None,
        files: files.into_iter().map(Arc::new).collect(),
        commits: Arc::from([]),
        expanded: Arc::from([]),
        history: Target::WorkingTree,
        viewed: viewed.clone(),
        listing: Listing::Idle,
        open_file: None,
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
// Superseded 2026-12-23 (E27, Changed): the description is "Mark as viewed" and the key "V" is a key text
// Superseded 2026-12-23 (rever-diw): the tooltip names the key, "Mark as viewed (V)"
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
            Some("Mark as viewed (V)"),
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
// Superseded 2026-12-23 (E27, Changed): the description is "Viewed" and the key "V" is a key text
// Superseded 2026-12-23 (rever-diw): the tooltip names the key, "Viewed (V)"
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

    assert_eq!(toggle.description.as_deref(), Some("Viewed (V)"));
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
// Superseded 2026-12-22 (E10, AC 34): "Open in editor" comes between them
// WHEN "Copy path" is clicked
// THEN the clipboard holds "src/b.rs"
// AND the status message is "Path copied"
// Superseded 2026-12-23 (E27, Changed): the hint reads "V" and is the key text
// Superseded 2026-12-23 (E11): "Comment on file" comes above "Mark as viewed"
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

    let (comment_y, mark_y, open_y, copy_y) = cx
        .update_window(env.window, |_, window, _| {
            (
                window.find_by_label("Comment on file").bounds().center().y,
                window.find_by_label("Mark as viewed").bounds().center().y,
                window.find_by_label("Open in editor").bounds().center().y,
                window.find_by_label("Copy path").bounds().center().y,
            )
        })
        .unwrap();
    assert!(comment_y < mark_y && mark_y < open_y && open_y < copy_y);
    assert!(has_text(cx, env.window, "V"));

    click_label(cx, env.window, "Copy path");

    assert_eq!(clipboard(cx).as_deref(), Some(B));
    assert_eq!(
        status_message(cx, env.window).as_deref(),
        Some("Path copied")
    );
}

// AC 113 (diff header)
// GIVEN a pane showing the file "d<U+202E>e/x<U+202E>y.rs"
// WHEN its header is drawn
// THEN the drawn name is "xy.rs" and the drawn directory is "de"
// WHEN the header is right-clicked and "Copy path" is clicked
// THEN the clipboard holds "de/xy.rs"
#[gpui_kit::test]
async fn the_diff_header_strips_bidi_controls_from_the_path(cx: &mut TestAppContext) {
    let harness = open_pane(cx).await;
    let path = format!("d\u{202E}e/{RLO_PATH}");
    let review = pane_review(
        vec![file(&path, one_line_patch(&path), true, "a-blob")],
        &viewed_map(&[]),
    );
    harness.show(cx, &review, false);
    settle_frames(cx, harness.window);

    assert!(has_text(cx, harness.window, "xy.rs"));
    assert!(has_text(cx, harness.window, "de"));

    let toggle = top_toggle(cx, harness.window, &path);
    right_click_at(
        cx,
        harness.window,
        Point::new(toggle.x - px(HEADER_OFFSET), toggle.y),
    );
    click_label(cx, harness.window, "Copy path");

    assert_eq!(clipboard(cx).as_deref(), Some("de/xy.rs"));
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

// AC 109
// GIVEN the pane of AC 48 shown with hide_viewed = true
// WHEN the blobs change to "b2" and "l2"
// THEN a.txt is expanded again
#[gpui_kit::test]
async fn a_changed_blob_expands_the_file_while_viewed_files_are_hidden(cx: &mut TestAppContext) {
    let harness = open_pane(cx).await;
    let viewed = viewed_map(&[("a.txt", "b1"), ("Cargo.lock", "l1")]);
    let first = pane_review(
        vec![
            file("a.txt", three_line_patch("a.txt"), true, "b1"),
            file("Cargo.lock", three_line_patch("Cargo.lock"), false, "l1"),
        ],
        &viewed,
    );
    harness.show(cx, &first, true);
    assert!(harness.collapsed(cx, "a.txt"));

    let second = pane_review(
        vec![
            file("a.txt", three_line_patch("a.txt"), true, "b2"),
            file("Cargo.lock", three_line_patch("Cargo.lock"), false, "l2"),
        ],
        &viewed,
    );
    harness.show(cx, &second, true);

    assert!(!harness.collapsed(cx, "a.txt"));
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
// Superseded 2026-12-22 (third live test): with hide on the totals still read "+122" and "−0" (AC 163)
// WHEN "Show viewed files" runs
// THEN the toolbar texts are "+122" and "−0"
// AND src/b.rs is still collapsed
#[gpui_kit::test]
async fn hiding_viewed_files_keeps_every_header_and_their_counts(cx: &mut TestAppContext) {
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

    env.state.wait_for(|s| s.hide_viewed).await.unwrap();
    env.until(cx, |app| env.collapsed(app, B)).await;
    settle_frames(cx, env.window);
    assert_eq!(cx.read(|app| env.file_count(app)), 3);
    assert!(has_text(cx, env.window, "+122"));
    assert!(has_text(cx, env.window, "\u{2212}0"));

    run_command(cx, env.window, "show viewed");

    env.state.wait_for(|s| !s.hide_viewed).await.unwrap();
    settle_frames(cx, env.window);
    assert!(has_text(cx, env.window, "+122"));
    assert!(has_text(cx, env.window, "\u{2212}0"));
    assert!(cx.read(|app| env.collapsed(app, B)));
}

// AC 163
// GIVEN the branch review with the totals "+122" and "−0" (U+2212) and every file marked viewed
// WHEN "Hide viewed files" runs
// THEN the diff lists the 3 files, collapsed
// AND the totals still read "+122" and "−0"
#[gpui_kit::test]
async fn hiding_every_file_leaves_the_totals(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(
        cx,
        Launch {
            folder: Some(fixture.path()),
            branch: true,
            marks: &[X, B, C],
            ..Default::default()
        },
        Core::state,
    )
    .await;
    assert!(has_text(cx, env.window, "+122"));

    run_command(cx, env.window, "hide viewed");

    env.state.wait_for(|s| s.hide_viewed).await.unwrap();
    cx.wait_for(env.window, UI_TIMEOUT, |window, _| {
        window.try_find("viewed-hidden").is_some()
    })
    .await;
    settle_frames(cx, env.window);
    assert_eq!(cx.read(|app| env.file_count(app)), 3);
    for path in [X, B, C] {
        assert!(cx.read(|app| env.collapsed(app, path)), "{path}");
    }
    assert!(has_text(cx, env.window, "+122"));
    assert!(has_text(cx, env.window, "\u{2212}0"));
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

// AC 108
// GIVEN the branch review with src/b.rs viewed and hide on
// WHEN the viewed toggle of src/b.rs in the diff is clicked and src/b.rs is no longer viewed
// THEN src/b.rs is expanded
#[gpui_kit::test]
async fn unmarking_a_file_while_viewed_files_are_hidden_expands_it(cx: &mut TestAppContext) {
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
    assert!(cx.read(|app| env.collapsed(app, B)));

    env.click_toggle(cx, B);
    env.state.wait_for(|s| !viewed_has(s, B)).await.unwrap();
    settle_frames(cx, env.window);

    assert!(!cx.read(|app| env.collapsed(app, B)));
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

// AC 25 (rever-zed-look)
// GIVEN the branch review with src/b.rs viewed
// WHEN viewed files are hidden
// THEN the status bar button "viewed-hidden" is 20 px high
#[gpui_kit::test]
async fn viewed_note_is_20_px_high(cx: &mut TestAppContext) {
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

    let height = cx
        .update_window(env.window, |_, window, _| {
            f32::from(window.find("viewed-hidden").bounds().size.height)
        })
        .unwrap();

    assert_eq!(height, STATUS_NOTE_HEIGHT);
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
// Superseded 2026-12-23 (E26, Changed): the palette's row is "Mark viewed and go to next"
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
        "Mark viewed and go to next"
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
// Superseded 2026-12-23 (E26, Changed): the palette's row is "Mark viewed and go to next", absent here as before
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
        "Mark viewed and go to next"
    ));
}

// AC 57 (diff shown)
// GIVEN the branch review shown
// THEN the palette also has "Mark file as viewed and go to next"
// AND "Hide viewed files" but no "Show viewed files"
// Superseded 2026-12-23 (E26, Changed): the palette's row is "Mark viewed and go to next"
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
        "Mark viewed and go to next"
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

// AC 113 (Go to file)
// GIVEN a WorkingTree review with the untracked file "x<U+202E>y.rs"
// WHEN secondary-p is pressed
// THEN the overlay lists it as "xy.rs"
#[cfg(unix)]
#[gpui_kit::test]
async fn go_to_file_strips_bidi_controls_from_the_path(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    fs::write(fixture.path().join(RLO_PATH), "y\n").unwrap();
    let env = launch(
        cx,
        Launch {
            folder: Some(fixture.path()),
            ..Default::default()
        },
        Core::state,
    )
    .await;

    press(cx, env.window, "secondary-p");

    let rows = overlay_rows(cx, env.window);
    assert!(rows.iter().any(|row| row == "xy.rs"), "{rows:?}");
    assert!(!rows.iter().any(|row| row == RLO_PATH), "{rows:?}");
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
// Superseded 2026-12-22 (E10, AC 40): the three pairs come before "Go to file"
// Superseded 2026-12-23 (E27, Changed): the keys read "Ctrl+P" and "V"
// Superseded 2026-12-23 (E11): the pairs are line, change, thread, file; then "Comment" and "Suggest change" come before "Mark viewed and go to next"
#[cfg(target_os = "linux")]
#[gpui_kit::test]
async fn the_shortcut_sheet_lists_go_to_file_and_mark_viewed(cx: &mut TestAppContext) {
    let env = launch(cx, Launch::default(), Core::state).await;

    press(cx, env.window, "?");

    let rows = overlay_rows(cx, env.window);
    assert_eq!(
        rows[..10],
        [
            "Next or previous line",
            "Next or previous change",
            "Next or previous thread",
            "Next or previous file",
            "Go to file",
            "Open in editor",
            "Comment",
            "Suggest change",
            "Mark viewed and go to next",
            "Unified or split"
        ]
    );
    assert!(row_has_key(cx, env.window, "Go to file", "Ctrl+P"));
    assert!(row_has_key(
        cx,
        env.window,
        "Mark viewed and go to next",
        "V"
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

// AC 95
// GIVEN the branch review shown
// AND top = y(src/a/x.rs) and body = y(src/b.rs) - y(src/a/x.rs) on open
// WHEN env.jump(cx, src/a/x.rs) runs, v is pressed and src/a/x.rs is marked viewed
// THEN y(src/b.rs) == top and y(src/c.rs) - y(src/b.rs) == body, each within 1 px
// AND no line of src/b.rs is hidden under its pinned header
#[gpui_kit::test]
async fn v_shows_the_whole_next_file(cx: &mut TestAppContext) {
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
    let top = toggle_y(cx, env.window, X);
    let body = toggle_y(cx, env.window, B) - top;

    env.jump(cx, X);
    press(cx, env.window, "v");
    env.state.wait_for(|s| viewed_has(s, X)).await.unwrap();
    settle_frames(cx, env.window);

    assert_near(toggle_y(cx, env.window, B), top);
    assert_near(
        toggle_y(cx, env.window, C) - toggle_y(cx, env.window, B),
        body,
    );
}

// AC 96
// GIVEN the branch review launched with src/b.rs viewed
// AND top = y(src/a/x.rs) and gap = y(src/b.rs) - y(src/a/x.rs) measured on open
// WHEN env.jump(cx, src/a/x.rs) runs
// THEN y(src/a/x.rs) == top and y(src/b.rs) - y(src/a/x.rs) == gap, each within 1 px
#[gpui_kit::test]
async fn a_review_with_a_viewed_file_opens_at_its_first_header(cx: &mut TestAppContext) {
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
    let top = toggle_y(cx, env.window, X);
    let gap = toggle_y(cx, env.window, B) - top;

    env.jump(cx, X);

    assert_near(toggle_y(cx, env.window, X), top);
    assert_near(
        toggle_y(cx, env.window, B) - toggle_y(cx, env.window, X),
        gap,
    );
}

// AC 97
// GIVEN the branch review shown, with top = y(src/a/x.rs) on open
// WHEN env.jump(cx, src/a/x.rs) runs and the diff is wheel-scrolled 60 px down
// AND the viewed toggle of src/a/x.rs is clicked, and viewed_has(s, src/a/x.rs) holds after settle_frames
// THEN y(src/a/x.rs) == top within 1 px
// AND src/a/x.rs is collapsed
// AND env.active(app) is still src/a/x.rs
#[gpui_kit::test]
async fn marking_a_file_while_reading_it_keeps_it_in_view(cx: &mut TestAppContext) {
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
    let top = toggle_y(cx, env.window, X);

    env.jump(cx, X);
    for _ in 0..WHEEL_STEPS {
        env.wheel(cx);
    }
    let at = top_toggle(cx, env.window, X);
    click_at(cx, env.window, at);
    env.state.wait_for(|s| viewed_has(s, X)).await.unwrap();
    settle_frames(cx, env.window);

    assert_near(toggle_y(cx, env.window, X), top);
    assert!(cx.read(|app| env.collapsed(app, X)));
    assert_eq!(cx.read(|app| env.active(app)).as_deref(), Some(X));
}

// AC 98
// GIVEN the branch review just opened, with src/a/x.rs's header at the top
// AND top = y(src/a/x.rs) and body = y(src/b.rs) - y(src/a/x.rs)
// WHEN the viewed toggle of src/b.rs is clicked, and viewed_has(s, src/b.rs) holds after settle_frames
// THEN y(src/a/x.rs) == top and y(src/b.rs) - y(src/a/x.rs) == body, each within 1 px
#[gpui_kit::test]
async fn marking_a_lower_file_keeps_the_top_file_in_place(cx: &mut TestAppContext) {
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
    let top = toggle_y(cx, env.window, X);
    let body = toggle_y(cx, env.window, B) - top;

    env.click_toggle(cx, B);
    env.state.wait_for(|s| viewed_has(s, B)).await.unwrap();
    settle_frames(cx, env.window);

    assert_near(toggle_y(cx, env.window, X), top);
    assert_near(
        toggle_y(cx, env.window, B) - toggle_y(cx, env.window, X),
        body,
    );
}

// AC 119
// GIVEN the branch review just opened, with top = y(src/a/x.rs) and body = y(src/b.rs) - y(src/a/x.rs)
// WHEN the kit's chevron "Collapse src/b.rs" is clicked, and settle_frames runs
// THEN src/b.rs is collapsed
// AND y(src/a/x.rs) == top and y(src/b.rs) - y(src/a/x.rs) == body, each within 1 px
#[gpui_kit::test]
async fn collapsing_a_lower_file_by_its_chevron_keeps_the_top_file_in_place(
    cx: &mut TestAppContext,
) {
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
    let top = toggle_y(cx, env.window, X);
    let body = toggle_y(cx, env.window, B) - top;

    click_label(cx, env.window, "Collapse src/b.rs");
    settle_frames(cx, env.window);

    assert!(cx.read(|app| env.collapsed(app, B)));
    assert_near(toggle_y(cx, env.window, X), top);
    assert_near(
        toggle_y(cx, env.window, B) - toggle_y(cx, env.window, X),
        body,
    );
}

// AC 115
// GIVEN the branch review just opened, with top = y(src/a/x.rs) and body = y(src/b.rs) - y(src/a/x.rs)
// AND one wheel step of 10 px down: src/a/x.rs's header is cut off but still partly visible
// WHEN the viewed toggle of src/b.rs is clicked, and viewed_has(s, src/b.rs) holds after settle_frames
// THEN y(src/a/x.rs) == top within 1 px
// AND no line of src/a/x.rs is hidden: y(src/b.rs) - y(src/a/x.rs) == body within 1 px
#[gpui_kit::test]
async fn marking_a_lower_file_under_a_partly_scrolled_header_hides_no_line(
    cx: &mut TestAppContext,
) {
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
    let top = toggle_y(cx, env.window, X);
    let body = toggle_y(cx, env.window, B) - top;
    env.wheel(cx);
    settle_frames(cx, env.window);
    assert_near(toggle_y(cx, env.window, X), top - SCROLL_STEP);

    env.click_toggle(cx, B);
    env.state.wait_for(|s| viewed_has(s, B)).await.unwrap();
    settle_frames(cx, env.window);

    assert_near(toggle_y(cx, env.window, X), top);
    assert_near(
        toggle_y(cx, env.window, B) - toggle_y(cx, env.window, X),
        body,
    );
}

// AC 99
// GIVEN the branch review, the view jumped to src/c.rs and wheeled 60 px down (the top row is inside src/c.rs, the last file)
// WHEN the topmost viewed toggle of src/c.rs is clicked, and viewed_has(s, src/c.rs) holds after settle_frames
// AND the pointer moves over the diff, and settle_frames runs again
// THEN after each settle: src/c.rs is collapsed, its toggle is in the window, and env.active(app) is still src/c.rs
#[gpui_kit::test]
async fn marking_the_last_file_while_reading_it_keeps_it_active(cx: &mut TestAppContext) {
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

    env.jump(cx, C);
    for _ in 0..WHEEL_STEPS {
        env.wheel(cx);
    }
    let at = top_toggle(cx, env.window, C);
    click_at(cx, env.window, at);
    env.state.wait_for(|s| viewed_has(s, C)).await.unwrap();
    settle_frames(cx, env.window);

    assert!(cx.read(|app| env.collapsed(app, C)));
    let height = cx
        .update_window(env.window, |_, window, _| window.viewport_size().height)
        .unwrap();
    assert!((0. ..=f32::from(height)).contains(&toggle_y(cx, env.window, C)));
    assert_eq!(cx.read(|app| env.active(app)).as_deref(), Some(C));

    cx.update_window(env.window, |_, window, cx| window.hover("review-pane", cx))
        .unwrap();
    settle_frames(cx, env.window);

    assert!(cx.read(|app| env.collapsed(app, C)));
    let height = cx
        .update_window(env.window, |_, window, _| window.viewport_size().height)
        .unwrap();
    assert!((0. ..=f32::from(height)).contains(&toggle_y(cx, env.window, C)));
    assert_eq!(cx.read(|app| env.active(app)).as_deref(), Some(C));
}

async fn all_collapsed<R>(
    cx: &mut TestAppContext,
    folder: &Path,
    receiver: fn(&Core) -> R,
) -> Env<R> {
    let env = launch(
        cx,
        Launch {
            folder: Some(folder),
            branch: true,
            marks: &[X, B],
            ..Default::default()
        },
        receiver,
    )
    .await;
    env.click_toggle(cx, C);
    env.until(cx, |app| env.collapsed(app, C)).await;
    settle_frames(cx, env.window);
    env
}

// AC 100
// GIVEN the branch review with src/a/x.rs and src/b.rs viewed, then src/c.rs viewed: every file is collapsed
// WHEN the header button "Expand src/a/x.rs" is clicked, and settle_frames runs
// THEN diff.is_file_collapsed("src/a/x.rs") is false
#[gpui_kit::test]
async fn the_chevron_expands_a_file_when_all_are_collapsed(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = all_collapsed(cx, fixture.path(), Core::state).await;

    env.click_expand(cx, X);
    settle_frames(cx, env.window);

    assert!(!cx.read(|app| env.collapsed(app, X)));
}

// AC 101
// GIVEN the branch review with src/a/x.rs and src/b.rs viewed, then src/c.rs viewed: every file is collapsed
// WHEN the viewed toggle of src/a/x.rs is clicked, and src/a/x.rs is no longer viewed after settle_frames
// THEN diff.is_file_collapsed("src/a/x.rs") is false
#[gpui_kit::test]
async fn unmarking_expands_a_file_when_all_are_collapsed(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = all_collapsed(cx, fixture.path(), Core::state).await;

    env.click_toggle(cx, X);
    env.state.wait_for(|s| !viewed_has(s, X)).await.unwrap();
    settle_frames(cx, env.window);

    assert!(!cx.read(|app| env.collapsed(app, X)));
}

// AC 102
// GIVEN the branch review launched with src/a/x.rs viewed: it is collapsed at the very top
// WHEN settle_frames runs
// THEN env.active(app) is src/a/x.rs
// Superseded 2026-12-23 (E10, AC 63): the active file is src/b.rs, where the cursor starts
#[gpui_kit::test]
async fn a_collapsed_file_at_the_top_leaves_the_cursors_file_active(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let env = launch(
        cx,
        Launch {
            folder: Some(fixture.path()),
            branch: true,
            marks: &[X],
            ..Default::default()
        },
        Core::state,
    )
    .await;

    settle_frames(cx, env.window);

    assert!(cx.read(|app| env.collapsed(app, X)));
    assert_eq!(cx.read(|app| env.active(app)).as_deref(), Some("src/b.rs"));
}

// AC 103
// GIVEN the review of AC 102, with top = y(src/a/x.rs)
// WHEN the viewed toggle of src/a/x.rs is clicked and it is no longer viewed
// THEN src/a/x.rs is expanded
// AND y(src/a/x.rs) == top within 1 px
// AND env.active(app) is src/a/x.rs
// Superseded 2026-12-23 (E10, AC 63): the active file stays src/b.rs, where the cursor is
#[gpui_kit::test]
async fn unmarking_the_collapsed_file_at_the_top_keeps_it_there(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(
        cx,
        Launch {
            folder: Some(fixture.path()),
            branch: true,
            marks: &[X],
            ..Default::default()
        },
        Core::state,
    )
    .await;
    let top = toggle_y(cx, env.window, X);

    env.click_toggle(cx, X);
    env.state.wait_for(|s| !viewed_has(s, X)).await.unwrap();
    settle_frames(cx, env.window);

    assert!(!cx.read(|app| env.collapsed(app, X)));
    assert_near(toggle_y(cx, env.window, X), top);
    assert_eq!(cx.read(|app| env.active(app)).as_deref(), Some("src/b.rs"));
}

// AC 104
// GIVEN the review of AC 102, with top = y(src/a/x.rs)
// WHEN the viewed toggle of src/b.rs is clicked and viewed_has(s, src/b.rs) holds
// THEN y(src/a/x.rs) == top within 1 px: the collapsed header at the top stays
#[gpui_kit::test]
async fn marking_a_lower_file_keeps_the_collapsed_header_at_the_top(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let mut env = launch(
        cx,
        Launch {
            folder: Some(fixture.path()),
            branch: true,
            marks: &[X],
            ..Default::default()
        },
        Core::state,
    )
    .await;
    let top = toggle_y(cx, env.window, X);

    env.click_toggle(cx, B);
    env.state.wait_for(|s| viewed_has(s, B)).await.unwrap();
    settle_frames(cx, env.window);

    assert_near(toggle_y(cx, env.window, X), top);
}

// AC 105
// GIVEN a pane showing a.txt (modified), gone.txt (deleted, 60 lines) and z.txt (added, 60 lines)
// AND the diff wheel-scrolled until gone.txt's header has left the top and its lines fill it
// WHEN mark_viewed_and_next runs
// THEN active_file() was Some("gone.txt") before the call
// AND the events hold MarkViewed(.., "gone.txt", true) and no MarkViewed for another file
// AND active_file() is Some("z.txt")
#[gpui_kit::test]
async fn mark_and_next_inside_a_deleted_file_marks_that_file(cx: &mut TestAppContext) {
    let harness = open_pane(cx).await;
    harness.show(cx, &deleted_in_the_middle(), false);
    harness.wheel_into(cx, "gone.txt");
    assert_eq!(harness.active(cx).as_deref(), Some("gone.txt"));

    harness.mark_viewed_and_next(cx);

    assert_eq!(harness.marked(), [("gone.txt".to_string(), true)]);
    assert_eq!(harness.active(cx).as_deref(), Some("z.txt"));
}

// AC 106
// GIVEN the pane of AC 105, scrolled inside gone.txt
// WHEN gone.txt's topmost viewed toggle is clicked
// THEN gone.txt is collapsed
// AND its toggle is at the top, where it was in the pinned header, within 1 px
// AND active_file() is Some("gone.txt")
#[gpui_kit::test]
async fn marking_a_deleted_file_while_reading_it_keeps_it_at_the_top(cx: &mut TestAppContext) {
    let harness = open_pane(cx).await;
    harness.show(cx, &deleted_in_the_middle(), false);
    harness.wheel_into(cx, "gone.txt");
    let top = toggle_y(cx, harness.window, "gone.txt");

    let at = top_toggle(cx, harness.window, "gone.txt");
    click_at(cx, harness.window, at);

    assert!(harness.collapsed(cx, "gone.txt"));
    assert_near(toggle_y(cx, harness.window, "gone.txt"), top);
    assert_eq!(harness.active(cx).as_deref(), Some("gone.txt"));
}

// AC 107
// GIVEN a unified pane: a.txt with 60 removed lines in one block, then b.txt and z.txt (60 added lines each)
// AND the diff wheel-scrolled into the removed block, line = top_visible_line(Original)
// WHEN b.txt is marked viewed
// THEN b.txt is collapsed
// AND top_visible_line(Original) == line
#[gpui_kit::test]
async fn marking_a_lower_file_keeps_the_place_in_a_removed_block(cx: &mut TestAppContext) {
    let harness = open_pane(cx).await;
    let review = pane_review(
        vec![
            removed_block_file("a.txt"),
            added_file("b.txt"),
            added_file("z.txt"),
        ],
        &viewed_map(&[]),
    );
    harness.show(cx, &review, false);
    assert_eq!(
        cx.read(|app| harness.pane.read(app).mode()),
        DiffMode::Unified
    );
    harness.wheel_into(cx, "a.txt");
    let line = harness.top(cx, DiffSide::Original);

    let marked = Review {
        viewed: viewed_map(&[("b.txt", "added-blob")]),
        ..review.clone()
    };
    harness.show(cx, &marked, false);
    settle_frames(cx, harness.window);

    assert!(harness.collapsed(cx, "b.txt"));
    assert_eq!(harness.top(cx, DiffSide::Original), line);
}

fn reloaded(review: &Review) -> Review {
    Review {
        files: review
            .files
            .iter()
            .map(|file| Arc::new((**file).clone()))
            .collect(),
        ..review.clone()
    }
}

// AC 117
// GIVEN a pane showing a.txt viewed (collapsed, its header at the top), b.txt and z.txt expanded (60 lines each)
// AND top = y(a.txt)
// WHEN the same files are shown again as new Arcs
// THEN y(a.txt) == top within 1 px
// AND active_file() is still Some("a.txt")
// Superseded 2026-12-23 (E10, AC 63): active_file() is Some("b.txt"), where the cursor is, before and after
#[gpui_kit::test]
async fn a_reload_keeps_a_collapsed_header_at_the_top(cx: &mut TestAppContext) {
    let harness = open_pane(cx).await;
    let review = pane_review(
        vec![
            file("a.txt", three_line_patch("a.txt"), true, "a-blob"),
            added_file("b.txt"),
            added_file("z.txt"),
        ],
        &viewed_map(&[("a.txt", "a-blob")]),
    );
    harness.show(cx, &review, false);
    settle_frames(cx, harness.window);
    assert!(harness.collapsed(cx, "a.txt"));
    assert_eq!(harness.active(cx).as_deref(), Some("b.txt"));
    let top = toggle_y(cx, harness.window, "a.txt");

    harness.show(cx, &reloaded(&review), false);
    settle_frames(cx, harness.window);

    assert_near(toggle_y(cx, harness.window, "a.txt"), top);
    assert_eq!(harness.active(cx).as_deref(), Some("b.txt"));
}

// AC 118
// GIVEN the pane of AC 105, wheel-scrolled into gone.txt, line = top_visible_line(Original)
// WHEN the same files are shown again as new Arcs
// THEN top_visible_line(Original) == line
// AND active_file() is still Some("gone.txt")
#[gpui_kit::test]
async fn a_reload_keeps_the_place_inside_a_deleted_file(cx: &mut TestAppContext) {
    let harness = open_pane(cx).await;
    let review = deleted_in_the_middle();
    harness.show(cx, &review, false);
    harness.wheel_into(cx, "gone.txt");
    assert_eq!(harness.active(cx).as_deref(), Some("gone.txt"));
    let line = harness.top(cx, DiffSide::Original);

    harness.show(cx, &reloaded(&review), false);
    settle_frames(cx, harness.window);

    assert_eq!(harness.top(cx, DiffSide::Original), line);
    assert_eq!(harness.active(cx).as_deref(), Some("gone.txt"));
}

// no render_frame, refresh or pointer event: each would redraw what the app did not ask to redraw
fn app_frames(cx: &mut TestAppContext, window: AnyWindowHandle) {
    for _ in 0..FRAMES {
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| window.simulate_next_frame(cx))
            .unwrap();
    }
    cx.run_until_parked();
}

fn review_body_with_its_toggles(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
) -> (Bounds<Pixels>, Vec<(&'static str, Bounds<Pixels>)>) {
    cx.update_window(window, |_, window, _| {
        let toggles = [X, B, C]
            .into_iter()
            .flat_map(|path| {
                window
                    .find_all(format!("viewed-{path}"))
                    .into_iter()
                    .map(move |toggle| (path, toggle.bounds()))
            })
            .collect();
        (window.find("review-body").bounds(), toggles)
    })
    .unwrap()
}

fn assert_toggles_inside(body: Bounds<Pixels>, toggles: &[(&str, Bounds<Pixels>)]) {
    for path in [X, B, C] {
        assert!(
            toggles.iter().any(|(at, _)| *at == path),
            "no toggle {path}"
        );
    }
    for (path, toggle) in toggles {
        assert!(
            toggle.left() >= body.left() && toggle.right() <= body.right(),
            "viewed-{path} {toggle:?} is outside review-body {body:?}"
        );
    }
}

// AC 116
// GIVEN the branch review with the diff drawn
// WHEN the assistant panel is opened by its key, no other input follows
// AND only the frames the app asks for are drawn
// THEN each "viewed-*" toggle lies inside "review-body"
// AND the same holds after the panel is closed again
#[gpui_kit::test]
async fn header_toggles_follow_the_diff_width_without_further_input(cx: &mut TestAppContext) {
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
    let open_before = env.state.borrow().layout.assistant.open;
    let (before, _) = review_body_with_its_toggles(cx, env.window);

    for open in [!open_before, open_before] {
        cx.update_window(env.window, |_, window, cx| {
            window.dispatch_keystroke(
                Keystroke::parse_with_os("secondary-r", cx.platform_info().os).unwrap(),
                cx,
            )
        })
        .unwrap();
        env.state
            .wait_for(|s| s.layout.assistant.open == open)
            .await
            .unwrap();
        app_frames(cx, env.window);

        let (body, toggles) = review_body_with_its_toggles(cx, env.window);
        assert_eq!(body.size.width < before.size.width, open != open_before);
        assert_toggles_inside(body, &toggles);
    }
}

// AC 132
// GIVEN the branch review with every file expanded
// WHEN the file name in the header of src/b.rs is clicked
// THEN src/b.rs collapses, y(src/a/x.rs) and y(src/b.rs) - y(src/a/x.rs) staying within 1 px (AC 119)
// WHEN it is clicked again
// THEN src/b.rs expands
#[gpui_kit::test]
async fn a_click_on_the_header_name_collapses_and_expands_the_file(cx: &mut TestAppContext) {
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
    let top = toggle_y(cx, env.window, X);
    let body = toggle_y(cx, env.window, B) - top;
    assert!(!cx.read(|app| env.collapsed(app, B)));

    let at = header_name(cx, env.window, B);
    click_at(cx, env.window, at);
    settle_frames(cx, env.window);

    assert!(cx.read(|app| env.collapsed(app, B)));
    assert_near(toggle_y(cx, env.window, X), top);
    assert_near(
        toggle_y(cx, env.window, B) - toggle_y(cx, env.window, X),
        body,
    );

    let at = header_name(cx, env.window, B);
    click_at(cx, env.window, at);
    settle_frames(cx, env.window);

    assert!(!cx.read(|app| env.collapsed(app, B)));
}

// AC 133
// GIVEN a pane showing a.txt and Cargo.lock (collapsed, not full context)
// WHEN the file name in the header of Cargo.lock is clicked
// THEN Cargo.lock expands
// AND the events hold UiMsg::ExpandFile(review_id, "Cargo.lock"), as with the chevron
#[gpui_kit::test]
async fn a_click_on_a_collapsed_lockfiles_name_expands_it(cx: &mut TestAppContext) {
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

    let at = header_name(cx, harness.window, "Cargo.lock");
    click_at(cx, harness.window, at);

    assert!(!harness.collapsed(cx, "Cargo.lock"));
    assert!(harness.events().iter().any(|event| matches!(
        event,
        UiMsg::ExpandFile(review_id, path)
            if *review_id == ReviewId(1) && &**path == "Cargo.lock"
    )));
}

// AC 134
// GIVEN the branch review with every file expanded
// WHEN the viewed toggle of src/b.rs is clicked
// THEN src/b.rs is viewed and collapsed, not expanded again
#[gpui_kit::test]
async fn the_viewed_toggle_in_a_header_changes_the_file_once(cx: &mut TestAppContext) {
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
    settle_frames(cx, env.window);

    assert!(cx.read(|app| env.collapsed(app, B)));
}

// AC 134 (the click does not reach the header)
// GIVEN a pane showing a.txt and Cargo.lock (collapsed, not full context)
// WHEN the viewed toggle of Cargo.lock is clicked
// THEN MarkViewed(.., "Cargo.lock", true) is the only change asked for: no ExpandFile is sent
// AND Cargo.lock stays collapsed
#[gpui_kit::test]
async fn the_viewed_toggle_does_not_click_the_header_under_it(cx: &mut TestAppContext) {
    let harness = open_pane(cx).await;
    let review = pane_review(
        vec![
            file("a.txt", three_line_patch("a.txt"), true, "b1"),
            file("Cargo.lock", three_line_patch("Cargo.lock"), false, "l1"),
        ],
        &viewed_map(&[]),
    );
    harness.show(cx, &review, false);

    let at = top_toggle(cx, harness.window, "Cargo.lock");
    click_at(cx, harness.window, at);

    assert_eq!(harness.marked(), [("Cargo.lock".to_string(), true)]);
    assert!(
        !harness
            .events()
            .iter()
            .any(|event| matches!(event, UiMsg::ExpandFile(..)))
    );
    assert!(harness.collapsed(cx, "Cargo.lock"));
}

// AC 136 (row height)
// GIVEN the branch review shown
// WHEN Go to file opens, and then the command palette
// THEN the Go to file rows are exactly as high as the command palette rows
#[gpui_kit::test]
async fn go_to_file_rows_are_as_high_as_command_rows(cx: &mut TestAppContext) {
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
    let files = row_heights(cx, env.window);
    press(cx, env.window, "escape");
    press(cx, env.window, "secondary-shift-p");
    let commands = row_heights(cx, env.window);

    let height = *commands.first().expect("a command row");
    assert_eq!(files, [height; 3]);
    assert!(commands.iter().all(|&row| row == height), "{commands:?}");
}

// AC 132 (only a click toggles)
// GIVEN the branch review with every file expanded
// WHEN the file name in the header of src/b.rs is right-clicked
// THEN src/b.rs is not collapsed
// WHEN escape is pressed, and a drag of 40 px down starts on the file name
// THEN src/b.rs is not collapsed
// Added 2026-12-22 (code review 4): WHEN a drag of 20 px sideways stays on the header's row, THEN src/b.rs is not collapsed
#[gpui_kit::test]
async fn a_right_click_or_a_drag_on_a_header_name_does_not_toggle(cx: &mut TestAppContext) {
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

    let at = header_name(cx, env.window, B);
    right_click_at(cx, env.window, at);
    assert!(has_label(cx, env.window, "Copy path"));
    assert!(!cx.read(|app| env.collapsed(app, B)));

    press(cx, env.window, "escape");
    let at = header_name(cx, env.window, B);
    drag_down(cx, env.window, at);

    assert!(!cx.read(|app| env.collapsed(app, B)));

    let at = header_name(cx, env.window, B);
    cx.update_window(env.window, |_, window, cx| {
        window.drag(at, Point::new(at.x + px(DRAG_SIDE), at.y), cx)
    })
    .unwrap();
    settle_frames(cx, env.window);

    assert!(!cx.read(|app| env.collapsed(app, B)));
}

macro_rules! pin_x {
    ($cx:expr, $env:expr) => {{
        let top = toggle_y($cx, $env.window, X);
        let body = toggle_y($cx, $env.window, B) - top;
        let wheeled = WHEEL_STEPS as f32 * SCROLL_STEP;
        assert!(wheeled > HEADER_HEIGHT && body - wheeled > HEADER_HEIGHT);
        for _ in 0..WHEEL_STEPS {
            $env.wheel($cx);
        }
        settle_frames($cx, $env.window);
        assert_near(toggle_y($cx, $env.window, X), top);
        assert_near(toggle_y($cx, $env.window, B), top + body - wheeled);
    }};
}

// AC 138 (click)
// GIVEN the branch review, the Changes tree focused, wheel-scrolled 60 px into src/a/x.rs so that its header is pinned
// WHEN the pinned file name is clicked
// THEN selected_text is empty
// AND src/a/x.rs collapses
// AND v marks src/a/x.rs right after it: the diff has the focus
// Added 2026-12-22 (code review 4): THEN the diff's focus handle has the focus
#[gpui_kit::test]
async fn a_click_on_a_pinned_header_name_collapses_and_selects_nothing(cx: &mut TestAppContext) {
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
    click_id(cx, env.window, "change-src/a");
    click_id(cx, env.window, "change-src/a");
    pin_x!(cx, env);
    assert!(!env.diff_focused(cx));
    let pane = cx.read(|app| env.pane(app));
    let marked = watch_marked(cx, &pane);

    let at = header_name(cx, env.window, X);
    click_at(cx, env.window, at);

    assert_eq!(env.selected_text(cx), "");
    assert!(cx.read(|app| env.collapsed(app, X)));
    assert!(env.diff_focused(cx));
    press(cx, env.window, "v");
    assert_eq!(*marked.borrow(), [X]);
}

// AC 138 (drag)
// GIVEN the branch review wheel-scrolled 60 px into src/a/x.rs so that its header is pinned
// WHEN the pinned file name is dragged 40 px down
// THEN selected_text is empty
#[gpui_kit::test]
async fn a_drag_from_a_pinned_header_name_selects_nothing(cx: &mut TestAppContext) {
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
    pin_x!(cx, env);

    let at = header_name(cx, env.window, X);
    drag_down(cx, env.window, at);

    assert_eq!(env.selected_text(cx), "");
}

fn palette_row(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    label: &str,
) -> (Bounds<Pixels>, Vec<(String, Bounds<Pixels>)>) {
    cx.update_window(window, |_, window, _| {
        let row = window.within("palette").find_by_label(label);
        let shown = texts(window)
            .iter()
            .filter(|text| text.visible() && text.path().starts_with(row.path()))
            .map(|text| (text.text().to_string(), text.bounds()))
            .collect();
        (row.bounds(), shown)
    })
    .unwrap()
}

fn write_file(root: &Path, path: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, "new\n").unwrap();
}

// AC 145
// GIVEN a changed file src/deep/a_name.rs
// WHEN Go to file is open
// THEN its row shows "a_name.rs", then "src/deep"
// AND the row's accessible label is "src/deep/a_name.rs"
// WHEN "deep/a" is typed
// THEN the row is still found
// (the faint color of the folder is not observable)
#[gpui_kit::test]
async fn go_to_file_shows_the_name_then_the_folder(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    write_file(fixture.path(), "src/deep/a_name.rs");
    let env = launch(
        cx,
        Launch {
            folder: Some(fixture.path()),
            ..Default::default()
        },
        Core::state,
    )
    .await;

    press(cx, env.window, "secondary-p");
    let (_, shown) = palette_row(cx, env.window, "src/deep/a_name.rs");
    let words: Vec<&str> = shown.iter().map(|(text, _)| text.as_str()).collect();
    assert_eq!(words, ["a_name.rs", "src/deep"]);
    assert!(shown[0].1.left() < shown[1].1.left());

    input(cx, env.window, "deep/a");

    assert_eq!(overlay_rows(cx, env.window), ["src/deep/a_name.rs"]);
}

// AC 145 (cutting)
// GIVEN changed files b/x.rs, x.rs under two folders of 100 characters each, and a name of 150 characters
// WHEN Go to file is open
// THEN under the long folders "x.rs" is as wide as in b/x.rs: only the folder is cut, inside the row
// AND the 150-character name is cut inside the row
// (the ellipsis itself is not observable)
#[gpui_kit::test]
async fn go_to_file_cuts_the_folder_before_the_name(cx: &mut TestAppContext) {
    let fixture = sidebar_repo();
    let folder = format!("{}/{}", "f".repeat(100), "g".repeat(100));
    let deep = format!("{folder}/x.rs");
    let name = format!("{}.rs", "n".repeat(150));
    for path in ["b/x.rs", &deep, &name] {
        write_file(fixture.path(), path);
    }
    let env = launch(
        cx,
        Launch {
            folder: Some(fixture.path()),
            ..Default::default()
        },
        Core::state,
    )
    .await;

    press(cx, env.window, "secondary-p");
    let (_, short) = palette_row(cx, env.window, "b/x.rs");
    let (deep_row, long) = palette_row(cx, env.window, &deep);
    let (name_row, named) = palette_row(cx, env.window, &name);

    let words: Vec<&str> = long.iter().map(|(text, _)| text.as_str()).collect();
    assert_eq!(words, ["x.rs", folder.as_str()]);
    assert_near(
        f32::from(long[0].1.size.width),
        f32::from(short[0].1.size.width),
    );
    assert!(
        long[1].1.right() <= deep_row.right(),
        "{long:?} {deep_row:?}"
    );
    assert_eq!(named[0].0, name);
    assert!(
        named[0].1.right() <= name_row.right(),
        "{named:?} {name_row:?}"
    );
}

#[allow(clippy::disallowed_types)]
fn git(root: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

// AC 150 (no "Pick a branch")
// GIVEN a repository without branches and files
// WHEN it is drawn
// THEN the center says "No uncommitted changes"
// AND offers no "Pick a branch"
#[gpui_kit::test]
async fn an_empty_repository_offers_no_branch_to_pick(cx: &mut TestAppContext) {
    let repo = TempDir::new().unwrap();
    git(repo.path(), &["init", "-q"]);
    let env = launch(
        cx,
        Launch {
            folder: Some(repo.path()),
            ..Default::default()
        },
        Core::state,
    )
    .await;

    wait_for_text(cx, env.window, "No uncommitted changes").await;

    assert!(!has_label(cx, env.window, "Pick a branch"));
}

// AC 150 (Explorer)
// GIVEN a repository without branches and files
// WHEN the Explorer is shown
// THEN it says "No files"
// Added 2026-12-23 (E27, AC 35): AND the note is centered in the list, 24 px below its top
#[gpui_kit::test]
async fn the_explorer_of_an_empty_repository_says_no_files(cx: &mut TestAppContext) {
    let repo = TempDir::new().unwrap();
    git(repo.path(), &["init", "-q"]);
    let env = launch(
        cx,
        Launch {
            folder: Some(repo.path()),
            ..Default::default()
        },
        Core::state,
    )
    .await;

    click_id(cx, env.window, "sidebar-tab-explorer");

    wait_for_text(cx, env.window, "No files").await;

    let (list, note) = cx
        .update_window(env.window, |_, window, _| {
            let note = texts(window)
                .into_iter()
                .find(|shown| shown.visible() && shown.text() == "No files")
                .unwrap()
                .bounds();
            (window.find("explorer").bounds(), note)
        })
        .unwrap();
    assert_near(f32::from(note.center().x), f32::from(list.center().x));
    assert_near(f32::from(note.top() - list.top()), NOTE_GAP);
}

// AC 150 (Go to file)
// GIVEN a branch review without changed files
// WHEN secondary-p is pressed
// THEN no overlay opens
// AND the status bar says "No changed files"
#[gpui_kit::test]
async fn go_to_file_without_changed_files_says_so(cx: &mut TestAppContext) {
    let repo = TempDir::new().unwrap();
    git(repo.path(), &["init", "-q"]);
    write_file(repo.path(), "a.txt");
    git(repo.path(), &["add", "-A"]);
    git(repo.path(), &["commit", "-q", "-m", "Base"]);
    git(repo.path(), &["branch", "feature"]);
    let mut env = launch(
        cx,
        Launch {
            folder: Some(repo.path()),
            ..Default::default()
        },
        Core::state,
    )
    .await;
    click_id(cx, env.window, "target-picker");
    click_label(cx, env.window, "feature");
    env.state
        .wait_for(|s| branch_review(s).is_some())
        .await
        .unwrap();
    wait_for_text(cx, env.window, "No changed files").await;

    press(cx, env.window, "secondary-p");

    assert!(!is_open(cx, env.window));
    assert_eq!(
        status_message(cx, env.window).as_deref(),
        Some("No changed files")
    );
}

// AC 152 (a)
// GIVEN a pane showing a.txt and b.txt, no core behind it
// WHEN the active a.txt is marked viewed and next (v)
// THEN a.txt is collapsed at once
#[gpui_kit::test]
async fn mark_and_next_collapses_the_file_at_once(cx: &mut TestAppContext) {
    let harness = open_pane(cx).await;
    let review = pane_review(
        vec![added_file("a.txt"), added_file("b.txt")],
        &viewed_map(&[]),
    );
    harness.show(cx, &review, false);
    assert_eq!(harness.active(cx).as_deref(), Some("a.txt"));

    harness.mark_viewed_and_next(cx);

    assert!(harness.collapsed(cx, "a.txt"));
}

fn between_long_files() -> Review {
    pane_review(
        vec![
            added_file("a.txt"),
            file("b.txt", three_line_patch("b.txt"), true, "b-blob"),
            added_file("z.txt"),
        ],
        &viewed_map(&[]),
    )
}

// AC 152 (b)
// GIVEN a pane with b.txt's own header, expanded, at the top, between two long files
// WHEN the same files are shown again (a reload)
// THEN the header of b.txt is at the same place
// AND so is the header of z.txt under it
#[gpui_kit::test]
async fn a_reload_keeps_a_files_own_header_in_place(cx: &mut TestAppContext) {
    let harness = open_pane(cx).await;
    harness.show(cx, &between_long_files(), false);
    harness.jump(cx, "b.txt");
    settle_frames(cx, harness.window);
    assert!(!harness.collapsed(cx, "b.txt"));
    let header = toggle_y(cx, harness.window, "b.txt");
    let next = toggle_y(cx, harness.window, "z.txt");

    harness.show(cx, &between_long_files(), false);
    settle_frames(cx, harness.window);

    assert_near(toggle_y(cx, harness.window, "b.txt"), header);
    assert_near(toggle_y(cx, harness.window, "z.txt"), next);
}

fn short_last_file() -> Review {
    pane_review(
        vec![
            added_file("a.txt"),
            file("z.txt", three_line_patch("z.txt"), true, "z-blob"),
        ],
        &viewed_map(&[]),
    )
}

// AC 152 (c)
// GIVEN a jump to the short last file z.txt, which can't reach the top
// WHEN the same files are shown again (a reload)
// THEN z.txt is still the active file
#[gpui_kit::test]
async fn a_reload_keeps_a_jumped_to_last_file_active(cx: &mut TestAppContext) {
    let harness = open_pane(cx).await;
    harness.show(cx, &short_last_file(), false);
    harness.jump(cx, "z.txt");
    settle_frames(cx, harness.window);
    assert_eq!(harness.active(cx).as_deref(), Some("z.txt"));

    harness.show(cx, &short_last_file(), false);
    settle_frames(cx, harness.window);

    assert_eq!(harness.active(cx).as_deref(), Some("z.txt"));
}

// AC 152 (c, a resize)
// GIVEN a jump to the last of ten short files, which can't reach the top
// WHEN the window grows, so that another file ends up at the top
// THEN the last file is still the active one
#[gpui_kit::test]
async fn a_resize_after_a_jump_keeps_the_active_file(cx: &mut TestAppContext) {
    let harness = open_pane(cx).await;
    let names =
        ["b", "c", "d", "e", "f", "g", "h", "i", "j", "k"].map(|name| format!("{name}.txt"));
    let mut files = vec![added_file("a.txt")];
    files.extend(
        names
            .iter()
            .map(|name| file(name, three_line_patch(name), true, name)),
    );
    harness.show(cx, &pane_review(files, &viewed_map(&[])), false);
    let top = |cx: &mut TestAppContext| harness.top(cx, DiffSide::Modified).map(|(path, _)| path);
    cx.simulate_window_resize(harness.window, size(px(PANE_WIDTH), px(PANE_LOW)));
    settle_frames(cx, harness.window);
    harness.jump(cx, "k.txt");
    settle_frames(cx, harness.window);
    let before = top(cx);

    cx.simulate_window_resize(harness.window, size(px(PANE_WIDTH), px(PANE_HEIGHT)));
    settle_frames(cx, harness.window);

    assert_ne!(top(cx), before);
    assert_eq!(harness.active(cx).as_deref(), Some("k.txt"));
}

fn short_file_with_a_tail(tail: FileDiff) -> Review {
    pane_review(
        vec![
            added_file("a.txt"),
            file("x.txt", three_line_patch("x.txt"), true, "x-blob"),
            tail,
        ],
        &viewed_map(&[]),
    )
}

// AC 152 (c, a reload that makes the diff shorter)
// GIVEN the short file x.txt at the top and active, between a long file and a long tail
// WHEN a reload cuts the tail to one line, so that a.txt ends up at the top
// THEN x.txt is still the active file
#[gpui_kit::test]
async fn a_shortening_reload_keeps_the_active_file(cx: &mut TestAppContext) {
    let harness = open_pane(cx).await;
    harness.show(cx, &short_file_with_a_tail(added_file("z.txt")), false);
    harness.jump(cx, "x.txt");
    settle_frames(cx, harness.window);
    assert_eq!(harness.active(cx).as_deref(), Some("x.txt"));
    let top = harness.top(cx, DiffSide::Modified).map(|(path, _)| path);
    assert_eq!(top.as_deref(), Some("x.txt"));

    let cut = file("z.txt", one_line_patch("z.txt"), true, "z-blob");
    harness.show(cx, &short_file_with_a_tail(cut), false);
    settle_frames(cx, harness.window);

    let top = harness.top(cx, DiffSide::Modified).map(|(path, _)| path);
    assert_eq!(top.as_deref(), Some("a.txt"));
    assert_eq!(harness.active(cx).as_deref(), Some("x.txt"));
}

// AC 152 (d)
// GIVEN a jump to the short first file a.txt, already at the top
// WHEN pagedown scrolls past it into b.txt
// THEN the active file is b.txt
#[gpui_kit::test]
async fn the_active_file_follows_after_a_jump_to_the_top_file(cx: &mut TestAppContext) {
    let harness = open_pane(cx).await;
    let review = pane_review(
        vec![
            file("a.txt", three_line_patch("a.txt"), true, "a-blob"),
            added_file("b.txt"),
            added_file("z.txt"),
        ],
        &viewed_map(&[]),
    );
    harness.show(cx, &review, false);
    harness.jump(cx, "a.txt");
    settle_frames(cx, harness.window);
    assert_eq!(harness.active(cx).as_deref(), Some("a.txt"));

    press(cx, harness.window, "pagedown");

    let top = harness.top(cx, DiffSide::Modified).map(|(path, _)| path);
    assert_eq!(top.as_deref(), Some("b.txt"));
    assert_eq!(harness.active(cx).as_deref(), Some("b.txt"));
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

fn sheet_row_visible(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str) -> bool {
    cx.update_window(window, |_, window, _| {
        window
            .try_find_by_label(label)
            .is_some_and(|row| row.visible())
    })
    .unwrap()
}

// AC 31
// GIVEN a window with no project
// THEN the palette has "Switch project…"
// AND the palette has no "Switch review…" row
// AND no "Go to file" row
// Superseded 2026-12-23 (E27, Changed): the rows read "Switch project" and "Switch review", without the ellipsis
#[gpui_kit::test]
async fn switch_project_is_offered_without_a_project(cx: &mut TestAppContext) {
    let env = launch(cx, Launch::default(), Core::state).await;

    assert!(palette_has(cx, env.window, "switch", "Switch project"));
    assert!(!palette_has(cx, env.window, "switch", "Switch review"));
    assert!(!palette_has(cx, env.window, "go to file", "Go to file"));
}

// AC 32
// GIVEN the shortcut sheet is open
// WHEN up is pressed
// THEN "Keyboard shortcuts", the last row, is selected
// AND it is visible and inside the bounds of the palette
#[gpui_kit::test]
async fn up_selects_the_last_sheet_row(cx: &mut TestAppContext) {
    let env = launch(cx, Launch::default(), Core::state).await;
    press(cx, env.window, "?");

    press(cx, env.window, "up");

    assert_eq!(
        overlay_rows(cx, env.window).last().map(String::as_str),
        Some("Keyboard shortcuts")
    );
    let (selected, visible, inside) = cx
        .update_window(env.window, |_, window, _| {
            let palette = window.find("palette").bounds();
            let row = window
                .within("palette")
                .find_by_label("Keyboard shortcuts")
                .bounds();
            let row_selected = window
                .within("palette")
                .find_by_label("Keyboard shortcuts")
                .selected();
            (
                row_selected,
                palette.contains(&row.center()),
                row.top() >= palette.top() && row.bottom() <= palette.bottom(),
            )
        })
        .unwrap();
    assert_eq!(selected, Some(true));
    assert!(visible);
    assert!(inside);
}

// AC 33
// GIVEN the shortcut sheet is open
// WHEN the wheel is scrolled down over the list
// THEN "Keyboard shortcuts" is visible
// WHEN one more frame renders
// THEN "Keyboard shortcuts" is still visible
#[gpui_kit::test]
async fn wheel_reaches_the_last_sheet_row(cx: &mut TestAppContext) {
    let env = launch(cx, Launch::default(), Core::state).await;
    press(cx, env.window, "?");

    let mut steps = 0;
    while !sheet_row_visible(cx, env.window, "Keyboard shortcuts") && steps < SHEET_WHEEL_CAP {
        cx.update_window(env.window, |_, window, cx| {
            let at = window.find("palette").bounds().center();
            window.pointer_move(at, None, cx);
            let wheel = ScrollEvent {
                position: at,
                delta: ScrollDelta::Pixels(point(px(0.), px(-SHEET_WHEEL))),
                ..Default::default()
            };
            window.dispatch_event(wheel.to_platform_input(), cx);
        })
        .unwrap();
        settle_frames(cx, env.window);
        steps += 1;
    }
    assert!(
        sheet_row_visible(cx, env.window, "Keyboard shortcuts"),
        "after {steps} wheel steps"
    );

    settle(cx, env.window);
    assert!(
        sheet_row_visible(cx, env.window, "Keyboard shortcuts"),
        "after one more frame"
    );
}

// AC 35
// GIVEN the branch review and Go to file open
// WHEN the pointer rests on the Go to file row of src/a/x.rs
// THEN one more text "src/a/x.rs" is shown
#[gpui_kit::test]
async fn go_to_file_row_shows_its_whole_path_on_hover(cx: &mut TestAppContext) {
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
    let before = shown_count(cx, env.window, X);

    let at = cx
        .update_window(env.window, |_, window, _| {
            window.within("palette").find_by_label(X).bounds().center()
        })
        .unwrap();
    cx.update_window(env.window, |_, window, cx| {
        window.pointer_move(at, None, cx)
    })
    .unwrap();
    settle(cx, env.window);
    cx.executor().advance_clock(TOOLTIP_WAIT);
    settle_frames(cx, env.window);

    assert_eq!(shown_count(cx, env.window, X), before + 1);
}

// AC 51
// GIVEN the branch review shown
// THEN the palette has "Go to file"
#[gpui_kit::test]
async fn go_to_file_is_offered_with_a_review(cx: &mut TestAppContext) {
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

    assert!(palette_has(cx, env.window, "go to file", "Go to file"));
}
