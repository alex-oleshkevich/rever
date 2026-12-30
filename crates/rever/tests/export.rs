#![allow(clippy::disallowed_methods)]

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use gpui_kit::base::test_support::texts;
use gpui_kit::component::diff::{DiffLinePosition, DiffSide};
use gpui_kit::test::{TestAppContextExt, TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, ElementId, Entity, Focusable as _, MouseButton,
    Pixels, Point, Role, ScrollDelta, TestAppContext, Window, point, px, size,
};
use rever::review_pane::{Cursor, ReviewPane};
use rever::targets::active_review;
use rever::workspace::{Workspace, apply_settings, bind_keys};
use rever_core::{
    Anchor, Core, CoreConfig, Draft, DraftInput, LineRef, LineSide, Load, Settings, Source, State,
    Stored, Target, UiMsg,
};
use rever_testkit::{FixtureRepo, clean_repo, sidebar_repo};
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
const FILE_POLL: Duration = Duration::from_millis(10);
const MESSAGE_EXPIRY: Duration = Duration::from_secs(60);
const FRAMES: usize = 3;
const TAB_CAP: usize = 60;
const BIG_LINES: usize = 200;
const WHEEL_FAR: f32 = 2000.;
const X: &str = "src/a/x.rs";
const C: &str = "src/c.rs";
const GONE: &str = "old/gone.rs";
const EXPORTED: &str = "# Review: feature\n\n## src/a/x.rs:2\n\n```\n+x2\n```\n\nWhy?\n";

#[derive(Clone, Copy, PartialEq)]
enum Start {
    NoProject,
    Branch,
    BrokenBranch,
    NoSingleKeys,
    Big,
}

struct Env {
    root: TempDir,
    repo: FixtureRepo,
    window: AnyWindowHandle,
    workspace: Entity<Workspace>,
    state: Box<dyn Fn() -> Arc<State>>,
}

fn branch() -> Target {
    Target::Branch {
        base: "refs/heads/main".into(),
        head: "refs/heads/feature".into(),
    }
}

fn draft(path: &str, line: u32, quote: &str, body: &str) -> DraftInput {
    let end = LineRef {
        side: LineSide::New,
        line,
    };
    DraftInput {
        draft_id: None,
        anchor: Anchor::Line {
            path: path.into(),
            start: end,
            end,
        },
        quote: quote.into(),
        body: body.into(),
        at: None,
    }
}

fn why() -> DraftInput {
    draft(X, 2, "+x2", "Why?")
}

fn stale() -> DraftInput {
    draft(GONE, 1, "+x", "Stale")
}

fn config(root: &Path) -> CoreConfig {
    let config = CoreConfig {
        config_dir: root.join("config"),
        state_dir: root.join("state"),
        search_path: std::env::var_os("PATH"),
        home_dir: Some(root.join("home")),
        visual: None,
        editor: None,
        keyring: None,
        ssh: rever_core::SshConfig::default(),
    };
    fs::create_dir_all(&config.config_dir).unwrap();
    fs::create_dir_all(root.join("home")).unwrap();
    config
}

async fn wait_review(core: &Core, target: Target) {
    core.state()
        .wait_for(|state| {
            active_review(state).is_some_and(|review| {
                review.target == target
                    && review.load == Load::Ready
                    && review.stored == Stored::Loaded
                    && !review.files.is_empty()
            })
        })
        .await
        .unwrap();
}

async fn open_project(core: &Core, path: &Path) {
    core.send(UiMsg::OpenProject(Source::Local {
        path: path.to_path_buf(),
    }));
    wait_review(core, Target::WorkingTree).await;
}

async fn open_branch(core: &Core, path: &Path) {
    open_project(core, path).await;
    let project_id = core.state().borrow().active_project_id.unwrap();
    core.send(UiMsg::OpenReview(project_id, branch()));
    wait_review(core, branch()).await;
}

#[allow(clippy::disallowed_types)]
fn git(repo: &Path, args: &[&str]) -> String {
    let no_config = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", no_config)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}");
    String::from_utf8(output.stdout).unwrap()
}

async fn launch(cx: &mut TestAppContext, start: Start, drafts: &[DraftInput]) -> Env {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        rever_ui::init(METRICS, cx);
        apply_settings(&Settings::default(), cx);
        bind_keys(cx);
    });

    let repo = if start == Start::Big {
        let repo = clean_repo();
        let big: String = (1..=BIG_LINES).map(|n| format!("line {n}\n")).collect();
        fs::write(repo.path().join("big.txt"), big).unwrap();
        repo
    } else {
        sidebar_repo()
    };
    let root = TempDir::new().unwrap();
    let config = config(root.path());
    if start == Start::NoSingleKeys {
        let settings = config.config_dir.join("settings.toml");
        fs::write(settings, "single_key_shortcuts = false\n").unwrap();
    }
    let core = Core::start(config).unwrap();
    match start {
        Start::NoProject => {}
        Start::Big => open_project(&core, repo.path()).await,
        _ => open_branch(&core, repo.path()).await,
    }

    if !drafts.is_empty() {
        let review_id = active_review(&core.state().borrow()).unwrap().review_id;
        for input in drafts {
            core.send(UiMsg::SaveDraft(review_id, input.clone()));
        }
        core.state()
            .wait_for(|state| {
                active_review(state).is_some_and(|review| review.drafts.len() == drafts.len())
            })
            .await
            .unwrap();
    }

    if start == Start::BrokenBranch {
        git(repo.path(), &["update-ref", "-d", "refs/heads/feature"]);
        let project_id = core.state().borrow().active_project_id.unwrap();
        core.send(UiMsg::OpenReview(project_id, branch()));
        core.state()
            .wait_for(|state| {
                active_review(state).is_some_and(|review| matches!(review.load, Load::Failed(_)))
            })
            .await
            .unwrap();
    }

    let receiver = core.state();
    let state = Box::new(move || receiver.borrow().clone());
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
        repo,
        window,
        workspace,
        state,
    };
    // an inactive window gives gpui's focus listeners empty paths
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
    settle_frames(cx, window);
    if matches!(start, Start::Branch | Start::NoSingleKeys | Start::Big) {
        env.until_ready(cx).await;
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
        cx.run_until_parked();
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
    settle_frames(cx, window);
}

fn click(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<ElementId>) {
    let id = id.into();
    cx.update_window(window, |_, window, cx| window.click(id, cx))
        .unwrap();
    settle_frames(cx, window);
}

fn click_point(cx: &mut TestAppContext, window: AnyWindowHandle, at: Point<Pixels>) {
    cx.update_window(window, |_, window, cx| {
        window.pointer_move(at, None, cx);
        window.pointer_down(at, MouseButton::Left, cx);
        window.pointer_up(at, MouseButton::Left, cx);
    })
    .unwrap();
    settle_frames(cx, window);
}

fn has_id(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<ElementId>) -> bool {
    let id = id.into();
    cx.update_window(window, |_, window, _| window.try_find(id).is_some())
        .unwrap()
}

fn bounds_of(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    id: impl Into<ElementId>,
) -> Bounds<Pixels> {
    let id = id.into();
    cx.update_window(window, |_, window, _| window.find(id).bounds())
        .unwrap()
}

fn label_of(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    id: impl Into<ElementId>,
) -> Option<String> {
    let id = id.into();
    cx.update_window(window, |_, window, _| {
        window
            .try_find(id)
            .and_then(|element| element.label().map(str::to_string))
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

fn texts_in(window: &Window, bounds: Bounds<Pixels>) -> Vec<String> {
    texts(window)
        .iter()
        .filter(|shown| shown.visible() && bounds.contains(&shown.bounds().center()))
        .map(|shown| shown.text().to_string())
        .collect()
}

fn rows(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<(String, Vec<String>)> {
    cx.update_window(window, |_, window, _| {
        let found = window
            .within("palette")
            .find_all_by_role(Role::ListBoxOption);
        found
            .iter()
            .map(|row| {
                // the diff's texts lie under the overlay's rows, so bounds alone would take them too
                let shown = texts(window)
                    .iter()
                    .filter(|shown| shown.visible() && shown.path().starts_with(row.path()))
                    .map(|shown| shown.text().to_string())
                    .collect();
                (row.label().unwrap_or_default().to_string(), shown)
            })
            .collect()
    })
    .unwrap()
}

fn palette_has(cx: &mut TestAppContext, window: AnyWindowHandle, query: &str, label: &str) -> bool {
    press(cx, window, "secondary-shift-p");
    assert!(has_id(cx, window, "palette"));
    input(cx, window, query);
    let found = rows(cx, window).iter().any(|(shown, _)| shown == label);
    press(cx, window, "escape");
    found
}

fn run_command(cx: &mut TestAppContext, window: AnyWindowHandle, query: &str) {
    press(cx, window, "secondary-shift-p");
    input(cx, window, query);
    press(cx, window, "enter");
}

fn status_message(cx: &mut TestAppContext, window: AnyWindowHandle) -> Option<String> {
    label_of(cx, window, "status-message")
}

fn clipboard(cx: &mut TestAppContext) -> Option<String> {
    cx.read_from_clipboard().and_then(|item| item.text())
}

fn focused(cx: &mut TestAppContext, window: AnyWindowHandle, id: ElementId) -> Option<bool> {
    cx.update_window(window, |_, window, _| {
        window.try_find(id).and_then(|element| element.focused())
    })
    .unwrap()
}

fn tab_to(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<ElementId>) {
    let id = id.into();
    assert!(has_id(cx, window, id.clone()), "{id:?} is not drawn");
    for _ in 0..TAB_CAP {
        if focused(cx, window, id.clone()) == Some(true) {
            return;
        }
        press(cx, window, "tab");
    }
    panic!("tab never reached {id:?}");
}

fn pick_target(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str) {
    click(cx, window, "target-picker");
    let at = cx
        .update_window(window, |_, window, _| {
            window
                .find_all_by_role(Role::ListBoxOption)
                .iter()
                .find(|row| row.label() == Some(label))
                .map(|row| row.bounds().center())
                .expect("the target in the picker")
        })
        .unwrap();
    click_point(cx, window, at);
}

fn read_when_written(path: &Path, expected: &str) -> Option<String> {
    let started = Instant::now();
    loop {
        let text = fs::read_to_string(path).ok();
        if text.as_deref() == Some(expected) || started.elapsed() > UI_TIMEOUT {
            return text;
        }
        thread::sleep(FILE_POLL);
    }
}

impl Env {
    async fn until(&self, cx: &mut TestAppContext, ready: impl Fn(&mut Window, &mut App) -> bool) {
        cx.wait_for(self.window, UI_TIMEOUT, ready).await;
        settle_frames(cx, self.window);
    }

    async fn until_ready(&self, cx: &mut TestAppContext) {
        self.until(cx, |_, app| self.pane(app).read(app).is_ready())
            .await;
    }

    async fn until_bodies(&self, cx: &mut TestAppContext, expected: &[&str]) {
        self.until(cx, |_, _| self.bodies() == expected).await;
    }

    async fn until_target(&self, cx: &mut TestAppContext, target: impl Fn(&Target) -> bool) {
        self.until(cx, |_, app| {
            active_review(&(self.state)()).is_some_and(|review| {
                target(&review.target)
                    && review.load == Load::Ready
                    && review.stored == Stored::Loaded
            }) && self.pane(app).read(app).is_ready()
        })
        .await;
    }

    fn pane(&self, app: &App) -> Entity<ReviewPane> {
        self.workspace.read(app).review_pane().clone()
    }

    fn drafts(&self) -> Vec<Draft> {
        active_review(&(self.state)())
            .map(|review| review.drafts.to_vec())
            .unwrap_or_default()
    }

    fn bodies(&self) -> Vec<String> {
        self.drafts()
            .iter()
            .map(|draft| draft.body.to_string())
            .collect()
    }

    fn viewed(&self) -> usize {
        active_review(&(self.state)()).map_or(0, |review| review.viewed.len())
    }

    fn cursor(&self, cx: &mut TestAppContext) -> Option<Cursor> {
        cx.read(|app| self.pane(app).read(app).cursor().cloned())
    }

    fn diff_focused(&self, cx: &mut TestAppContext) -> bool {
        cx.update_window(self.window, |_, window, app| {
            let diff = self.pane(app).read(app).diff().clone();
            diff.focus_handle(app).is_focused(window)
        })
        .unwrap()
    }

    fn composer(&self, cx: &mut TestAppContext) -> Option<(String, bool)> {
        cx.update_window(self.window, |_, window, app| {
            let pane = self.pane(app);
            let text = pane.read(app).composer_text()?.clone();
            Some((
                text.read(app).value().to_string(),
                text.read(app).focus_handle(app).is_focused(window),
            ))
        })
        .unwrap()
    }

    fn compose(&self, cx: &mut TestAppContext, text: &str) {
        assert_eq!(self.composer(cx), None);
        press(cx, self.window, "c");
        assert_eq!(self.composer(cx), Some((String::new(), true)));
        input(cx, self.window, text);
        assert_eq!(self.composer(cx), Some((text.to_string(), true)));
    }

    fn wheel_away(&self, cx: &mut TestAppContext) {
        cx.update_window(self.window, |_, window, cx| {
            window.scroll(
                "review-body",
                ScrollDelta::Pixels(point(px(0.), px(-WHEEL_FAR))),
                cx,
            )
        })
        .unwrap();
        settle_frames(cx, self.window);
        assert!(!has_id(cx, self.window, "add-comment"));
    }

    fn composer_row_visible(&self, cx: &mut TestAppContext) -> bool {
        cx.update_window(self.window, |_, window, _| {
            let pane = window.find("review-pane").bounds();
            ["add-comment", "cancel-comment"].iter().all(|id| {
                window.try_find(*id).is_some_and(|button| {
                    button.bounds().top() >= pane.top() && button.bounds().bottom() <= pane.bottom()
                })
            })
        })
        .unwrap()
    }

    fn pane_width(&self, cx: &mut TestAppContext) -> Pixels {
        bounds_of(cx, self.window, "review-pane").size.width
    }

    fn open_export(&self, cx: &mut TestAppContext) {
        click(cx, self.window, "export-review");
    }

    #[allow(clippy::disallowed_types)]
    fn close(self, cx: &mut TestAppContext) -> (TempDir, FixtureRepo) {
        let Env {
            root,
            repo,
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
        (root, repo)
    }
}

// AC 53a
// GIVEN a draft on x.rs:2
// WHEN Tab reaches its "Delete" and enter is pressed
// THEN the draft leaves state
// AND the status bar offers "Draft deleted"
// AND the diff has the focus
#[gpui_kit::test]
async fn deleting_a_draft_from_the_keyboard_returns_the_focus_to_the_diff(cx: &mut TestAppContext) {
    let env = launch(cx, Start::Branch, &[why()]).await;
    let id = env.drafts()[0].draft_id.0;
    assert!(!has_id(cx, env.window, "undo-comment"));

    tab_to(cx, env.window, ("delete-draft", id));
    assert!(!env.diff_focused(cx));
    press(cx, env.window, "enter");
    env.until_bodies(cx, &[]).await;

    assert_eq!(
        label_of(cx, env.window, "undo-comment").as_deref(),
        Some("Draft deleted")
    );
    assert!(env.diff_focused(cx));
}

async fn typing_after_the_composer_scrolled_away(
    cx: &mut TestAppContext,
    tab_to_cancel: bool,
    key: &str,
    expected: &str,
) {
    let env = launch(cx, Start::Big, &[]).await;
    env.compose(cx, "a");
    let marks = Rc::new(RefCell::new(0));
    let pane = cx.read(|app| env.pane(app));
    cx.update(|cx| {
        let marks = marks.clone();
        cx.subscribe(&pane, move |_, message: &UiMsg, _| {
            if matches!(message, UiMsg::MarkViewed(..)) {
                *marks.borrow_mut() += 1;
            }
        })
        .detach();
    });
    if tab_to_cancel {
        tab_to(cx, env.window, "cancel-comment");
        assert_eq!(env.composer(cx), Some(("a".to_string(), false)));
    }
    env.wheel_away(cx);

    input(cx, env.window, key);

    assert_eq!(env.composer(cx), Some((expected.to_string(), true)));
    assert!(env.composer_row_visible(cx));
    assert!(!has_id(cx, env.window, "palette"));
    assert_eq!(*marks.borrow(), 0);
    assert_eq!(env.viewed(), 0);
}

// AC 60
// GIVEN a composer on new 1 of big.txt holding "a", wheeled 2000 px out of view
// WHEN "b" is typed
// THEN the text is "ab", it has the focus and its row is visible
#[gpui_kit::test]
async fn typing_returns_to_a_composer_that_scrolled_away(cx: &mut TestAppContext) {
    typing_after_the_composer_scrolled_away(cx, false, "b", "ab").await;
}

// AC 60
// GIVEN a composer on new 1 of big.txt holding "a", wheeled 2000 px out of view
// WHEN "v" is typed
// THEN the text is "av"
// AND no file is marked viewed
#[gpui_kit::test]
async fn a_shortcut_letter_typed_at_a_scrolled_away_composer_is_text(cx: &mut TestAppContext) {
    typing_after_the_composer_scrolled_away(cx, false, "v", "av").await;
}

// AC 60a
// GIVEN a composer holding "a" with Tab on "Cancel", wheeled 2000 px out of view
// WHEN "b" is typed
// THEN the text is still "ab"
#[gpui_kit::test]
async fn typing_returns_after_cancel_had_the_focus(cx: &mut TestAppContext) {
    typing_after_the_composer_scrolled_away(cx, true, "b", "ab").await;
}

// AC 60, added 2026-12-23 (break-it run x4)
// GIVEN a composer on new 1 of big.txt holding "a", wheeled 2000 px out of view
// WHEN enter is pressed
// THEN the composer is back with the focus and its text is still "a"
#[gpui_kit::test]
async fn enter_only_returns_to_a_composer_that_scrolled_away(cx: &mut TestAppContext) {
    let env = launch(cx, Start::Big, &[]).await;
    env.compose(cx, "a");
    env.wheel_away(cx);

    // unlike `press`, this sends "\n" along with the key, as macOS does
    cx.simulate_keystrokes(env.window, "enter");
    settle_frames(cx, env.window);

    assert_eq!(env.composer(cx), Some(("a".to_string(), true)));
    assert!(env.composer_row_visible(cx));
}

// AC 60b
// GIVEN a composer holding "a", wheeled 2000 px out of view
// WHEN "?" is typed
// THEN the text is "a?"
// AND no shortcut sheet opens
#[gpui_kit::test]
async fn a_question_mark_at_a_scrolled_away_composer_opens_no_sheet(cx: &mut TestAppContext) {
    typing_after_the_composer_scrolled_away(cx, false, "?", "a?").await;
}

// AC 60c
// GIVEN the composer focused
// WHEN secondary-k z is pressed
// THEN zen mode toggles and the composer's text still has the focus
// WHEN "Toggle zen mode" is run from the command palette
// THEN zen mode toggles again and the composer's text still has the focus
#[gpui_kit::test]
async fn zen_mode_leaves_the_composer_the_focus(cx: &mut TestAppContext) {
    let env = launch(cx, Start::Big, &[]).await;
    env.compose(cx, "a");
    let normal = env.pane_width(cx);

    press(cx, env.window, "secondary-k");
    press(cx, env.window, "z");

    let zen = env.pane_width(cx);
    assert!(zen > normal);
    assert_eq!(env.composer(cx), Some(("a".to_string(), true)));

    run_command(cx, env.window, "Toggle zen mode");

    assert_eq!(env.pane_width(cx), normal);
    assert_eq!(env.composer(cx), Some(("a".to_string(), true)));
}

// AC 63
// GIVEN no project
// THEN there is no "Export review" button
#[gpui_kit::test]
async fn there_is_no_export_button_without_a_project(cx: &mut TestAppContext) {
    let env = launch(cx, Start::NoProject, &[]).await;

    assert!(!has_id(cx, env.window, "export-review"));
}

fn export_button(cx: &mut TestAppContext, window: AnyWindowHandle) -> (String, Vec<String>) {
    cx.update_window(window, |_, window, _| {
        let button = window.find("export-review");
        (
            button.label().unwrap_or_default().to_string(),
            texts_in(window, button.bounds()),
        )
    })
    .unwrap()
}

// AC 63
// GIVEN the branch review without drafts
// THEN the title bar has the "Export review" button, with no count
#[gpui_kit::test]
async fn a_review_has_the_export_button(cx: &mut TestAppContext) {
    let env = launch(cx, Start::Branch, &[]).await;

    let (label, shown) = export_button(cx, env.window);

    assert!(label.starts_with("Export review"), "{label}");
    assert!(
        !shown.iter().any(|text| text == "0" || text == "1"),
        "{shown:?}"
    );
}

// AC 97
// GIVEN a window whose buttons the desktop draws
// THEN "Export review" ends 8 px before the window's right edge
#[gpui_kit::test]
async fn the_export_button_keeps_its_distance_from_the_window_edge(cx: &mut TestAppContext) {
    let env = launch(cx, Start::Branch, &[]).await;

    let right = bounds_of(cx, env.window, "export-review").right();
    let edge = cx
        .update_window(env.window, |_, window, _| window.viewport_size().width)
        .unwrap();

    assert!(
        (f32::from(edge - right) - 8.).abs() <= 1.,
        "{right:?} of {edge:?}"
    );
}

// AC 63
// GIVEN the branch review with one draft
// THEN the "Export review" button shows "1"
#[gpui_kit::test]
async fn the_export_button_counts_the_drafts(cx: &mut TestAppContext) {
    let env = launch(cx, Start::Branch, &[why()]).await;

    let (label, shown) = export_button(cx, env.window);

    assert!(label.starts_with("Export review"), "{label}");
    assert!(shown.iter().any(|text| text == "1"), "{shown:?}");
}

// AC 64
// GIVEN the branch review without drafts
// WHEN "Export review" is clicked
// THEN the popover says "No comments to export"
// AND it has no "Copy"
#[gpui_kit::test]
async fn the_export_popover_without_drafts_has_no_buttons(cx: &mut TestAppContext) {
    let env = launch(cx, Start::Branch, &[]).await;
    assert!(!has_text(cx, env.window, "No comments to export"));

    env.open_export(cx);

    assert!(has_text(cx, env.window, "No comments to export"));
    assert!(!has_id(cx, env.window, "export-copy"));
    assert!(!has_id(cx, env.window, "export-save"));
}

// AC 65
// GIVEN one draft "Why?" on x.rs:2
// WHEN "Export review" is clicked and enter is pressed
// THEN the clipboard holds the markdown
// AND the status bar says "Review copied", the popover is closed and the diff has the focus
#[gpui_kit::test]
async fn enter_in_the_export_popover_copies_the_markdown(cx: &mut TestAppContext) {
    let env = launch(cx, Start::Branch, &[why()]).await;
    env.open_export(cx);
    assert!(has_id(cx, env.window, "export-copy"));
    assert_eq!(clipboard(cx), None);

    press(cx, env.window, "enter");

    assert_eq!(clipboard(cx).as_deref(), Some(EXPORTED));
    assert_eq!(
        status_message(cx, env.window).as_deref(),
        Some("Review copied")
    );
    assert!(!has_id(cx, env.window, "export-copy"));
    assert!(env.diff_focused(cx));
}

fn answer_dialog(cx: &mut TestAppContext, answer: Option<PathBuf>) -> PathBuf {
    let mut folder = None;
    cx.simulate_new_path_selection(|directory| {
        folder = Some(directory.to_path_buf());
        answer
    });
    folder.unwrap()
}

// AC 66
// GIVEN one draft "Why?" on x.rs:2 and the export popover
// WHEN "Save as…" is clicked and the dialog answers <scratch>/review.md
// THEN the dialog's folder was the config's home_dir
// AND the file holds the markdown, the status bar says "Saving review.md"
// AND `git status --porcelain` in the repo is unchanged
#[gpui_kit::test]
async fn save_as_writes_the_markdown_to_the_chosen_file(cx: &mut TestAppContext) {
    let env = launch(cx, Start::Branch, &[why()]).await;
    let before = git(env.repo.path(), &["status", "--porcelain"]);
    let target = env.root.path().join("review.md");
    env.open_export(cx);

    click(cx, env.window, "export-save");
    assert!(cx.did_prompt_for_new_path());
    let folder = answer_dialog(cx, Some(target.clone()));
    settle_frames(cx, env.window);

    assert_eq!(folder, env.root.path().join("home"));
    assert_eq!(
        status_message(cx, env.window).as_deref(),
        Some("Saving review.md")
    );
    assert_eq!(
        read_when_written(&target, EXPORTED).as_deref(),
        Some(EXPORTED)
    );
    assert_eq!(git(env.repo.path(), &["status", "--porcelain"]), before);
}

// AC 67
// GIVEN the save dialog opened from the export popover
// WHEN it answers None
// THEN no file is written, there is no message and the diff has the focus
#[gpui_kit::test]
async fn a_cancelled_save_dialog_writes_nothing(cx: &mut TestAppContext) {
    let env = launch(cx, Start::Branch, &[why()]).await;
    let before = git(env.repo.path(), &["status", "--porcelain"]);
    env.open_export(cx);
    let message = status_message(cx, env.window);
    click(cx, env.window, "export-save");
    assert!(cx.did_prompt_for_new_path());

    answer_dialog(cx, None);
    settle_frames(cx, env.window);

    assert_eq!(status_message(cx, env.window), message);
    assert_eq!(
        fs::read_dir(env.root.path().join("home")).unwrap().count(),
        0
    );
    assert_eq!(git(env.repo.path(), &["status", "--porcelain"]), before);
    assert!(env.diff_focused(cx));
}

// AC 68
// GIVEN drafts on x.rs:2 and on new 1 of old/gone.rs, which is not in the diff
// WHEN the export popover is opened
// THEN it shows "Not in this diff" and "gone.rs:1"
// WHEN Tab reaches that draft's "Delete" and enter is pressed
// THEN that draft leaves state and the popover stays open
// AND escape closes it
#[gpui_kit::test]
async fn a_draft_outside_the_diff_is_deleted_from_the_popover(cx: &mut TestAppContext) {
    let env = launch(cx, Start::Branch, &[why(), stale()]).await;
    let id = env.drafts()[1].draft_id.0;
    assert!(!has_text(cx, env.window, "Not in this diff"));
    env.open_export(cx);
    assert!(has_text(cx, env.window, "Not in this diff"));
    assert!(has_text(cx, env.window, "gone.rs:1"));

    tab_to(cx, env.window, ("delete-draft", id));
    press(cx, env.window, "enter");
    env.until_bodies(cx, &["Why?"]).await;

    assert!(!has_text(cx, env.window, "Not in this diff"));
    assert!(has_id(cx, env.window, "export-copy"));
    press(cx, env.window, "escape");
    assert!(!has_id(cx, env.window, "export-copy"));
}

// AC 68a
// GIVEN the draft on old/gone.rs alone
// WHEN the popover is opened, Tab reaches its "Delete" and enter is pressed
// THEN the draft is gone, the popover is closed and the diff has the focus
#[gpui_kit::test]
async fn deleting_the_last_draft_closes_the_popover(cx: &mut TestAppContext) {
    let env = launch(cx, Start::Branch, &[stale()]).await;
    let id = env.drafts()[0].draft_id.0;
    env.open_export(cx);
    assert!(has_id(cx, env.window, "export-copy"));

    tab_to(cx, env.window, ("delete-draft", id));
    press(cx, env.window, "enter");
    env.until_bodies(cx, &[]).await;

    assert!(!has_id(cx, env.window, "export-copy"));
    assert!(!has_text(cx, env.window, "No comments to export"));
    assert!(env.diff_focused(cx));
}

// AC 68b
// GIVEN a draft on x.rs:2, the feature ref deleted and the same target opened again, so the load fails
// WHEN the export popover is opened
// THEN the markdown holds the draft
// AND there is no "Not in this diff"
#[gpui_kit::test]
async fn a_failed_load_lists_no_draft_as_gone(cx: &mut TestAppContext) {
    let env = launch(cx, Start::BrokenBranch, &[why()]).await;

    env.open_export(cx);

    let markdown = cx
        .update_window(env.window, |_, window, _| {
            window
                .find_all_by_role(Role::MultilineTextInput)
                .iter()
                .filter_map(|text| text.value().map(str::to_string))
                .collect::<Vec<_>>()
        })
        .unwrap();
    assert_eq!(markdown.len(), 1, "{markdown:?}");
    assert!(
        markdown[0].contains("## src/a/x.rs:2") && markdown[0].contains("Why?"),
        "{markdown:?}"
    );
    assert!(!has_text(cx, env.window, "Not in this diff"));
}

// AC 69
// GIVEN a composer with "a" and then the export popover, without drafts
// WHEN escape is pressed
// THEN the popover is closed and the composer's text has the focus
#[gpui_kit::test]
async fn escape_closes_the_empty_popover_and_returns_to_the_composer(cx: &mut TestAppContext) {
    let env = launch(cx, Start::Branch, &[]).await;
    env.compose(cx, "a");
    env.open_export(cx);
    assert!(has_text(cx, env.window, "No comments to export"));

    press(cx, env.window, "escape");

    assert!(!has_text(cx, env.window, "No comments to export"));
    assert_eq!(env.composer(cx), Some(("a".to_string(), true)));
}

// AC 69
// GIVEN a composer with "a" and then the export popover, with a draft
// WHEN escape is pressed
// THEN the popover is closed and the composer's text has the focus
#[gpui_kit::test]
async fn escape_closes_the_popover_and_returns_to_the_composer(cx: &mut TestAppContext) {
    let env = launch(cx, Start::Branch, &[draft("src/b.rs", 2, "+b2", "Other")]).await;
    env.compose(cx, "a");
    env.open_export(cx);
    assert!(has_id(cx, env.window, "export-copy"));

    press(cx, env.window, "escape");

    assert!(!has_id(cx, env.window, "export-copy"));
    assert_eq!(env.composer(cx), Some(("a".to_string(), true)));
}

// AC 70
// GIVEN the composer focused
// WHEN the palette is opened from it and closed
// THEN the text has the focus
// WHEN the empty title bar is clicked
// THEN the text has the focus
#[gpui_kit::test]
async fn the_palette_and_a_title_bar_click_keep_the_composer_focus(cx: &mut TestAppContext) {
    let env = launch(cx, Start::Branch, &[]).await;
    env.compose(cx, "a");

    press(cx, env.window, "secondary-shift-p");
    assert_eq!(env.composer(cx), Some(("a".to_string(), false)));
    press(cx, env.window, "escape");
    assert_eq!(env.composer(cx), Some(("a".to_string(), true)));

    let picker = bounds_of(cx, env.window, "target-picker");
    let export = bounds_of(cx, env.window, "export-review");
    assert!(picker.right() < export.left());
    let empty = point((picker.right() + export.left()) / 2., picker.center().y);
    click_point(cx, env.window, empty);

    assert_eq!(env.composer(cx), Some(("a".to_string(), true)));
}

// AC 71
// GIVEN "Why?" typed in the composer
// WHEN another target is picked
// THEN the status bar says "Comment kept as a draft"
// WHEN the first target is picked again
// THEN the draft is there
#[gpui_kit::test]
async fn picking_a_target_keeps_the_typed_text_as_a_draft(cx: &mut TestAppContext) {
    let env = launch(cx, Start::Branch, &[]).await;
    env.compose(cx, "Why?");
    assert!(env.drafts().is_empty());

    pick_target(cx, env.window, "Uncommitted changes");

    assert_eq!(
        status_message(cx, env.window).as_deref(),
        Some("Comment kept as a draft")
    );
    env.until_target(cx, |target| *target == Target::WorkingTree)
        .await;
    assert!(env.drafts().is_empty());

    pick_target(cx, env.window, "feature");
    env.until_target(cx, |target| *target == branch()).await;

    env.until_bodies(cx, &["Why?"]).await;
    let id = env.drafts()[0].draft_id.0;
    assert!(has_id(cx, env.window, ("draft-block", id)));
}

// AC 72
// GIVEN "Why?" typed in the composer
// WHEN the newest commit is unchecked in History
// THEN the new review has the draft
// AND the status bar says "Comment kept as a draft"
#[gpui_kit::test]
async fn unchecking_a_commit_keeps_the_typed_text_as_a_draft(cx: &mut TestAppContext) {
    let env = launch(cx, Start::Branch, &[]).await;
    env.compose(cx, "Why?");
    click(cx, env.window, "sidebar-tab-history");
    let newest = active_review(&(env.state)()).unwrap().commits[0]
        .sha
        .clone();
    assert!(env.drafts().is_empty());

    click(cx, env.window, format!("check-{newest}"));

    assert_eq!(
        status_message(cx, env.window).as_deref(),
        Some("Comment kept as a draft")
    );
    env.until_target(cx, |target| matches!(target, Target::Range { .. }))
        .await;
    assert_eq!(env.bodies(), ["Why?"]);
}

// AC 73
// GIVEN "Why?" typed in the composer
// WHEN the window is removed and a new core starts on the same dirs
// THEN the draft is there
#[gpui_kit::test]
async fn closing_the_window_keeps_the_typed_text_as_a_draft(cx: &mut TestAppContext) {
    let env = launch(cx, Start::Branch, &[]).await;
    env.compose(cx, "Why?");
    assert!(env.drafts().is_empty());

    let (root, repo) = env.close(cx);
    let core = Core::start(config(root.path())).unwrap();
    open_branch(&core, repo.path()).await;

    let state = core.state().borrow().clone();
    let bodies: Vec<&str> = active_review(&state)
        .unwrap()
        .drafts
        .iter()
        .map(|draft| &*draft.body)
        .collect();
    assert_eq!(bodies, ["Why?"]);
}

fn discard_why(cx: &mut TestAppContext, env: &Env) {
    env.compose(cx, "Why?");
    assert!(!has_id(cx, env.window, "undo-comment"));
    press(cx, env.window, "escape");
    assert_eq!(env.composer(cx), None);
    assert_eq!(
        label_of(cx, env.window, "undo-comment").as_deref(),
        Some("Comment discarded")
    );
}

// AC 74
// GIVEN the composer with "Why?" cancelled with escape
// THEN the undo note "Comment discarded" has the tooltip "Put it back"
// WHEN it is clicked
// THEN there is a draft "Why?" and no note
#[gpui_kit::test]
async fn the_undo_note_brings_back_a_discarded_comment(cx: &mut TestAppContext) {
    let env = launch(cx, Start::Branch, &[]).await;
    discard_why(cx, &env);
    let tooltip = cx
        .update_window(env.window, |_, window, _| {
            window
                .find("undo-comment")
                .description()
                .map(str::to_string)
        })
        .unwrap();
    assert_eq!(tooltip.as_deref(), Some("Put it back"));
    assert!(env.drafts().is_empty());

    click(cx, env.window, "undo-comment");

    env.until_bodies(cx, &["Why?"]).await;
    assert!(!has_id(cx, env.window, "undo-comment"));
}

// AC 74
// GIVEN a draft deleted with its "Delete"
// WHEN the undo note "Draft deleted" is clicked
// THEN the draft is back and there is no note
#[gpui_kit::test]
async fn the_undo_note_brings_back_a_deleted_draft(cx: &mut TestAppContext) {
    let env = launch(cx, Start::Branch, &[why()]).await;
    let id = env.drafts()[0].draft_id.0;
    click(cx, env.window, ("delete-draft", id));
    env.until_bodies(cx, &[]).await;
    assert_eq!(
        label_of(cx, env.window, "undo-comment").as_deref(),
        Some("Draft deleted")
    );

    click(cx, env.window, "undo-comment");

    env.until_bodies(cx, &["Why?"]).await;
    assert!(!has_id(cx, env.window, "undo-comment"));
}

// AC 74, added 2026-12-23 (break-it run x8)
// GIVEN the undo note after escape with "Why?"
// WHEN another comment is saved
// THEN there is no note
#[gpui_kit::test]
async fn saving_another_comment_drops_the_undo_note(cx: &mut TestAppContext) {
    let env = launch(cx, Start::Branch, &[]).await;
    discard_why(cx, &env);

    env.compose(cx, "Other");
    press(cx, env.window, "secondary-enter");
    env.until_bodies(cx, &["Other"]).await;

    assert!(!has_id(cx, env.window, "undo-comment"));
}

// AC 74
// GIVEN the undo note after escape with "Why?"
// WHEN the target changes
// THEN there is no note
#[gpui_kit::test]
async fn a_target_change_drops_the_undo_note(cx: &mut TestAppContext) {
    let env = launch(cx, Start::Branch, &[]).await;
    discard_why(cx, &env);

    pick_target(cx, env.window, "Uncommitted changes");
    env.until_target(cx, |target| *target == Target::WorkingTree)
        .await;

    assert!(!has_id(cx, env.window, "undo-comment"));
}

fn new_line(path: &'static str, line: usize) -> Option<Cursor> {
    Some(Cursor::Line(DiffLinePosition::new(
        path,
        DiffSide::Modified,
        line,
    )))
}

fn two_drafts() -> [DraftInput; 2] {
    [
        draft(X, 2, "+x2", "First line\nsecond line"),
        draft(C, 5, "+c5", "Other"),
    ]
}

// AC 75
// GIVEN drafts on x.rs:2 and c.rs:5
// WHEN "Go to thread…" is run
// THEN its rows are the first body lines with their locations
// WHEN the second row is chosen
// THEN the cursor is on that draft
#[gpui_kit::test]
async fn go_to_thread_moves_the_cursor_to_the_chosen_draft(cx: &mut TestAppContext) {
    let env = launch(cx, Start::Branch, &two_drafts()).await;
    assert_eq!(env.cursor(cx), new_line(X, 2));

    run_command(cx, env.window, "Go to thread");

    let shown = rows(cx, env.window);
    assert_eq!(shown.len(), 2, "{shown:?}");
    for ((label, row), expected) in shown
        .iter()
        .zip([["First line", "x.rs:2"], ["Other", "c.rs:5"]])
    {
        for text in expected {
            assert!(
                row.iter().any(|shown| shown == text),
                "{text} in {row:?}, label {label:?}"
            );
        }
        assert!(
            !row.iter().any(|shown| shown.contains("second line")),
            "{row:?}"
        );
    }

    press(cx, env.window, "down");
    press(cx, env.window, "enter");

    assert!(!has_id(cx, env.window, "palette"));
    assert_eq!(env.cursor(cx), new_line(C, 5));
}

// AC 76
// GIVEN the branch review without drafts
// THEN the palette has "Export review" and no "Go to thread…"
#[gpui_kit::test]
async fn the_palette_has_no_go_to_thread_without_drafts(cx: &mut TestAppContext) {
    let env = launch(cx, Start::Branch, &[]).await;

    assert!(palette_has(
        cx,
        env.window,
        "Export review",
        "Export review"
    ));
    assert!(!palette_has(
        cx,
        env.window,
        "Go to thread",
        "Go to thread…"
    ));
}

// AC 76
// GIVEN no project
// THEN the palette has no "Export review"
#[gpui_kit::test]
async fn the_palette_has_no_export_without_a_project(cx: &mut TestAppContext) {
    let env = launch(cx, Start::NoProject, &[]).await;

    assert!(!palette_has(
        cx,
        env.window,
        "Export review",
        "Export review"
    ));
}

// AC 77
// GIVEN a draft that is not in the diff
// WHEN it is chosen in "Go to thread…"
// THEN the export popover is open
#[gpui_kit::test]
async fn go_to_a_draft_outside_the_diff_opens_the_export_popover(cx: &mut TestAppContext) {
    let env = launch(cx, Start::Branch, &[stale()]).await;
    run_command(cx, env.window, "Go to thread");
    assert!(!has_id(cx, env.window, "export-copy"));

    press(cx, env.window, "enter");

    assert!(has_id(cx, env.window, "export-copy"));
    assert!(has_text(cx, env.window, "Not in this diff"));
}

fn sheet_keys(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    query: &str,
    label: &str,
) -> Vec<String> {
    press(cx, window, "?");
    input(cx, window, query);
    let mut keys: Vec<String> = rows(cx, window)
        .into_iter()
        .filter(|(shown, _)| shown == label)
        .map(|(_, texts)| {
            texts
                .into_iter()
                .filter(|text| text != label)
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    keys.sort();
    press(cx, window, "escape");
    keys
}

// AC 78
// GIVEN a window on Linux
// WHEN the shortcut sheet is open
// THEN it has "Next or previous thread" "Shift+N / Shift+P", "Comment" "C", "Suggest change" "S",
// "Comment" "Ctrl+Enter" and "Cancel" "Esc"
#[cfg(target_os = "linux")]
#[gpui_kit::test]
async fn the_shortcut_sheet_lists_the_comment_keys(cx: &mut TestAppContext) {
    let env = launch(cx, Start::Branch, &[]).await;

    assert_eq!(
        sheet_keys(cx, env.window, "thread", "Next or previous thread"),
        ["Shift+N / Shift+P"]
    );
    assert_eq!(
        sheet_keys(cx, env.window, "Comment", "Comment"),
        ["C", "Ctrl+Enter"]
    );
    assert_eq!(
        sheet_keys(cx, env.window, "Suggest", "Suggest change"),
        ["S"]
    );
    assert_eq!(sheet_keys(cx, env.window, "Cancel", "Cancel"), ["Esc"]);
}

// AC 79
// GIVEN README.md open from the Explorer
// WHEN a draft is chosen in "Go to thread…"
// THEN the file view closes and the cursor is on the draft
#[gpui_kit::test]
async fn go_to_thread_closes_the_file_view(cx: &mut TestAppContext) {
    let env = launch(cx, Start::Branch, &[draft(C, 5, "+c5", "Other")]).await;
    click(cx, env.window, "sidebar-tab-explorer");
    env.until(cx, |window, _| window.try_find("entry-README.md").is_some())
        .await;
    click(cx, env.window, "entry-README.md");
    env.until(cx, |window, _| window.try_find("file-view").is_some())
        .await;
    assert_ne!(env.cursor(cx), new_line(C, 5));

    run_command(cx, env.window, "Go to thread");
    press(cx, env.window, "enter");

    env.until(cx, |window, _| window.try_find("file-view").is_none())
        .await;
    assert_eq!(env.cursor(cx), new_line(C, 5));
}

// AC 80
// GIVEN the save dialog opened from the export popover of the branch review
// WHEN the target changes and then the dialog answers
// THEN the file holds the text from the click
#[gpui_kit::test]
async fn the_export_keeps_the_text_of_the_click(cx: &mut TestAppContext) {
    let env = launch(cx, Start::Branch, &[why()]).await;
    let target = env.root.path().join("review.md");
    env.open_export(cx);
    click(cx, env.window, "export-save");
    assert!(cx.did_prompt_for_new_path());

    pick_target(cx, env.window, "Uncommitted changes");
    env.until_target(cx, |target| *target == Target::WorkingTree)
        .await;
    answer_dialog(cx, Some(target.clone()));
    settle_frames(cx, env.window);

    assert_eq!(
        read_when_written(&target, EXPORTED).as_deref(),
        Some(EXPORTED)
    );
}

// AC 86
// GIVEN the branch review with the diff focused, the cursor on new line 2 of x.rs and no composer
// WHEN c is pressed
// THEN the composer is open, empty, and its text has the focus
// WHEN escape is pressed, then s
// THEN the composer holds a suggestion of the line
#[gpui_kit::test]
async fn c_and_s_in_the_diff_open_the_composer(cx: &mut TestAppContext) {
    let env = launch(cx, Start::Branch, &[]).await;
    assert!(env.diff_focused(cx));
    assert_eq!(env.cursor(cx), new_line(X, 2));
    assert_eq!(env.composer(cx), None);

    press(cx, env.window, "c");
    assert_eq!(env.composer(cx), Some((String::new(), true)));
    press(cx, env.window, "escape");
    assert_eq!(env.composer(cx), None);
    press(cx, env.window, "s");

    assert_eq!(
        env.composer(cx),
        Some(("```suggestion\nx2\n```".to_string(), true))
    );
}

// AC 86
// GIVEN drafts on x.rs:2 and c.rs:5, the cursor on x.rs:2, and a composer opened and closed
// WHEN shift-n, shift-n and shift-p are pressed
// THEN the cursor goes to c.rs:5, wraps to x.rs:2 and wraps back to c.rs:5
#[gpui_kit::test]
async fn shift_n_and_shift_p_walk_the_drafts_and_wrap(cx: &mut TestAppContext) {
    let env = launch(cx, Start::Branch, &two_drafts()).await;
    press(cx, env.window, "c");
    press(cx, env.window, "escape");
    assert_eq!(env.composer(cx), None);
    assert_eq!(env.cursor(cx), new_line(X, 2));

    press(cx, env.window, "shift-n");
    assert_eq!(env.cursor(cx), new_line(C, 5));
    press(cx, env.window, "shift-n");
    assert_eq!(env.cursor(cx), new_line(X, 2));
    press(cx, env.window, "shift-p");
    assert_eq!(env.cursor(cx), new_line(C, 5));
}

// AC 86
// GIVEN the branch review with the focus in the Changes tree
// WHEN c is pressed
// THEN the composer is open, empty, and its text has the focus
#[gpui_kit::test]
async fn c_in_the_changes_tree_opens_the_composer(cx: &mut TestAppContext) {
    let env = launch(cx, Start::Branch, &[]).await;
    press(cx, env.window, "secondary-shift-e");
    assert!(!env.diff_focused(cx));
    assert_eq!(env.composer(cx), None);

    press(cx, env.window, "c");

    assert_eq!(env.composer(cx), Some((String::new(), true)));
}

// AC 86
// GIVEN README.md open from the Explorer
// WHEN c is pressed
// THEN no composer opens
#[gpui_kit::test]
async fn c_over_a_plain_file_opens_nothing(cx: &mut TestAppContext) {
    let env = launch(cx, Start::Branch, &[]).await;
    click(cx, env.window, "sidebar-tab-explorer");
    env.until(cx, |window, _| window.try_find("entry-README.md").is_some())
        .await;
    click(cx, env.window, "entry-README.md");
    env.until(cx, |window, _| window.try_find("file-view").is_some())
        .await;

    press(cx, env.window, "c");

    assert_eq!(env.composer(cx), None);
    assert!(has_id(cx, env.window, "file-view"));
}

// AC 86
// GIVEN single_key_shortcuts = false and the branch review with the diff focused
// WHEN c is pressed
// THEN no composer opens
#[gpui_kit::test]
async fn c_opens_nothing_without_single_key_shortcuts(cx: &mut TestAppContext) {
    let env = launch(cx, Start::NoSingleKeys, &[]).await;
    assert!(!(env.state)().settings.single_key_shortcuts);
    assert!(env.diff_focused(cx));
    assert_eq!(env.cursor(cx), new_line(X, 2));

    press(cx, env.window, "c");

    assert_eq!(env.composer(cx), None);
}

// AC 88
// GIVEN "Review copied" in the status bar
// WHEN a draft is deleted and the first message then expires
// THEN "Draft deleted" keeps its left edge
#[gpui_kit::test]
async fn the_undo_note_stays_put_when_a_message_expires(cx: &mut TestAppContext) {
    let env = launch(cx, Start::Branch, &[why()]).await;
    let id = env.drafts()[0].draft_id.0;
    env.open_export(cx);
    press(cx, env.window, "enter");
    click(cx, env.window, ("delete-draft", id));
    assert_eq!(
        status_message(cx, env.window).as_deref(),
        Some("Review copied")
    );
    assert_eq!(
        label_of(cx, env.window, "undo-comment").as_deref(),
        Some("Draft deleted")
    );
    let left = bounds_of(cx, env.window, "undo-comment").left();

    cx.executor().advance_clock(MESSAGE_EXPIRY);
    settle_frames(cx, env.window);

    assert_eq!(status_message(cx, env.window), None);
    assert_eq!(bounds_of(cx, env.window, "undo-comment").left(), left);
}

fn gone_range() -> DraftInput {
    DraftInput {
        draft_id: None,
        anchor: Anchor::Line {
            path: GONE.into(),
            start: LineRef {
                side: LineSide::Old,
                line: 1,
            },
            end: LineRef {
                side: LineSide::New,
                line: 2,
            },
        },
        quote: "-a\n+b".into(),
        body: "Stale\nand more".into(),
        at: None,
    }
}

fn content(drafts: Vec<Draft>) -> Vec<(Anchor, Arc<str>, Arc<str>)> {
    drafts
        .into_iter()
        .map(|draft| (draft.anchor, draft.quote, draft.body))
        .collect()
}

// AC 89
// GIVEN the export popover with a draft on x.rs:2 and one that is not in the diff
// WHEN "Delete" on the latter's row and then the status bar's "Draft deleted" are clicked
// THEN the draft is back with the same anchor, quote and body
#[gpui_kit::test]
async fn a_draft_deleted_from_the_popover_can_be_put_back(cx: &mut TestAppContext) {
    let env = launch(cx, Start::Branch, &[why(), gone_range()]).await;
    let before = content(env.drafts());
    let id = env.drafts()[1].draft_id.0;
    env.open_export(cx);
    assert!(!has_id(cx, env.window, "undo-comment"));

    click(cx, env.window, ("delete-draft", id));
    env.until_bodies(cx, &["Why?"]).await;
    assert_eq!(
        label_of(cx, env.window, "undo-comment").as_deref(),
        Some("Draft deleted")
    );
    click(cx, env.window, "undo-comment");

    env.until_bodies(cx, &["Why?", "Stale\nand more"]).await;
    assert_eq!(content(env.drafts()), before);
    assert!(!has_id(cx, env.window, "undo-comment"));
}

// AC 89
// GIVEN the export popover whose only draft is not in the diff
// WHEN its "Delete" closes the popover and the status bar's "Draft deleted" is clicked
// THEN the draft is back with the same anchor, quote and body
#[gpui_kit::test]
async fn the_last_draft_deleted_from_the_popover_can_be_put_back(cx: &mut TestAppContext) {
    let env = launch(cx, Start::Branch, &[gone_range()]).await;
    let before = content(env.drafts());
    let id = env.drafts()[0].draft_id.0;
    env.open_export(cx);

    click(cx, env.window, ("delete-draft", id));
    env.until_bodies(cx, &[]).await;
    assert!(!has_id(cx, env.window, "export-copy"));
    assert_eq!(
        label_of(cx, env.window, "undo-comment").as_deref(),
        Some("Draft deleted")
    );
    click(cx, env.window, "undo-comment");

    env.until_bodies(cx, &["Stale\nand more"]).await;
    assert_eq!(content(env.drafts()), before);
}

// opens the sheet from the palette and clicks the row that shows `key`
fn run_sheet_row(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    query: &str,
    label: &str,
    key: &str,
) {
    run_command(cx, window, "Keyboard shortcuts");
    input(cx, window, query);
    let at = cx
        .update_window(window, |_, window, _| {
            let rows = window
                .within("palette")
                .find_all_by_role(Role::ListBoxOption);
            rows.iter()
                .find(|row| {
                    row.label() == Some(label)
                        && texts(window).iter().any(|shown| {
                            shown.path().starts_with(row.path()) && shown.text() == key
                        })
                })
                .map(|row| row.bounds().center())
                .expect("the row in the shortcut sheet")
        })
        .unwrap();
    click_point(cx, window, at);
    assert!(!has_id(cx, window, "palette"));
}

// AC 94
// GIVEN a composer with "x"
// WHEN the row "Comment" of "Comment box" is run from the shortcut sheet
// THEN the draft is saved and the focus is in the diff
#[cfg(target_os = "linux")]
#[gpui_kit::test]
async fn the_sheet_comment_row_saves_the_draft(cx: &mut TestAppContext) {
    let env = launch(cx, Start::Branch, &[]).await;
    env.compose(cx, "x");

    run_sheet_row(cx, env.window, "Comment", "Comment", "Ctrl+Enter");

    env.until_bodies(cx, &["x"]).await;
    assert_eq!(env.composer(cx), None);
    assert!(env.diff_focused(cx));
}

// AC 94
// GIVEN a composer with "x"
// WHEN the row "Cancel" is run from the shortcut sheet
// THEN "Comment discarded" shows and the focus is in the diff
#[cfg(target_os = "linux")]
#[gpui_kit::test]
async fn the_sheet_cancel_row_discards_the_comment(cx: &mut TestAppContext) {
    let env = launch(cx, Start::Branch, &[]).await;
    env.compose(cx, "x");

    run_sheet_row(cx, env.window, "Cancel", "Cancel", "Esc");

    assert_eq!(env.composer(cx), None);
    assert_eq!(
        label_of(cx, env.window, "undo-comment").as_deref(),
        Some("Comment discarded")
    );
    assert!(env.diff_focused(cx));
    assert!(env.drafts().is_empty());
}

// AC 94
// GIVEN no composer
// WHEN the rows "Comment" and "Cancel" of "Comment box" are run from the shortcut sheet
// THEN each only closes the sheet
#[cfg(target_os = "linux")]
#[gpui_kit::test]
async fn the_sheet_comment_box_rows_do_nothing_without_a_composer(cx: &mut TestAppContext) {
    let env = launch(cx, Start::Branch, &[]).await;
    let message = status_message(cx, env.window);

    for (label, key) in [("Comment", "Ctrl+Enter"), ("Cancel", "Esc")] {
        run_sheet_row(cx, env.window, label, label, key);

        assert_eq!(env.composer(cx), None, "{label}");
        assert!(env.drafts().is_empty(), "{label}");
        assert!(!has_id(cx, env.window, "undo-comment"), "{label}");
        assert_eq!(status_message(cx, env.window), message, "{label}");
        assert!(env.diff_focused(cx), "{label}");
    }
}

// AC 95
// GIVEN a composer with "x" and the focus moved to the Changes tree
// WHEN the sidebar is hidden and j is pressed
// THEN the text is still "x" and the diff has the focus
#[gpui_kit::test]
async fn hiding_the_sidebar_leaves_the_composer_alone(cx: &mut TestAppContext) {
    let env = launch(cx, Start::Branch, &[]).await;
    env.compose(cx, "x");
    press(cx, env.window, "secondary-shift-e");
    assert_eq!(env.composer(cx), Some(("x".to_string(), false)));
    assert!(!env.diff_focused(cx));

    press(cx, env.window, "secondary-b");
    assert!(!has_id(cx, env.window, "sidebar-tab-changes"));
    press(cx, env.window, "j");

    assert_eq!(env.composer(cx), Some(("x".to_string(), false)));
    assert!(env.diff_focused(cx));
}

// AC 95
// GIVEN a composer with "x" and the focus in README.md, opened as a plain file
// WHEN the file is closed and j is pressed
// THEN the text is still "x" and the diff has the focus
#[gpui_kit::test]
async fn closing_a_plain_file_leaves_the_composer_alone(cx: &mut TestAppContext) {
    let env = launch(cx, Start::Branch, &[]).await;
    env.compose(cx, "x");
    click(cx, env.window, "sidebar-tab-explorer");
    env.until(cx, |window, _| window.try_find("entry-README.md").is_some())
        .await;
    click(cx, env.window, "entry-README.md");
    env.until(cx, |window, _| window.try_find("file-view").is_some())
        .await;
    let file = bounds_of(cx, env.window, "file-view").center();
    click_point(cx, env.window, file);
    assert_eq!(env.composer(cx), Some(("x".to_string(), false)));
    assert!(!env.diff_focused(cx));

    click(cx, env.window, "close-file");
    env.until(cx, |window, _| window.try_find("file-view").is_none())
        .await;
    press(cx, env.window, "j");

    assert_eq!(env.composer(cx), Some(("x".to_string(), false)));
    assert!(env.diff_focused(cx));
}
