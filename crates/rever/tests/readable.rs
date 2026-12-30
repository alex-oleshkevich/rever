#![allow(clippy::disallowed_methods)]

use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::Duration,
};

use gpui_kit::base::test_support::texts;
use gpui_kit::test::{TestAppContextExt, TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Bounds, ElementId, Entity, MouseButton, Pixels, Point,
    SharedString, TestAppContext, WindowBounds, WindowOptions, px, size,
};
use rever::drafts::place_drafts;
use rever::review_pane::ReviewPane;
use rever::targets::active_review;
use rever::workspace::{Workspace, apply_settings, bind_keys};
use rever_core::{
    Anchor, Core, CoreConfig, Draft, DraftId, DraftInput, FileDiff, FileKind, FileStatus, JobId,
    LineRef, LineSide, Listing, Load, ProjectId, Review, ReviewId, Settings, Source, Stored,
    Target, UiMsg,
};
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
const WIDTH: f32 = 1400.;
const HEIGHT: f32 = 900.;
const UI_FONT: u16 = 14;
const CODE_FONT: u16 = 13;
const TOLERANCE: f32 = 1.;
const LINE_14: f32 = 23.;
const YOU_HEIGHT: f32 = 21.;
const BLOCK_WIDTH: f32 = 760.;
const COMMENT_ROW_HEIGHT: f32 = 33.15;
const ROW_TOLERANCE: f32 = 0.5;
const SUGGESTION_HEIGHT: f32 = 62.;
const NARROW_WIDTH: f32 = 800.;
const WIDE_WIDTH: f32 = 1280.;
const NAME_LETTERS: usize = 200;
const UI_ROUNDS: usize = 40;
const SAVE_POLL: Duration = Duration::from_millis(10);
const SAVE_ROUNDS: usize = 500;
const EXPAND_HEIGHT: f32 = 20.;
const GUTTER_HEIGHT: f32 = 20.8;
const VIEWED_HEIGHT: f32 = 28.;
const COLLAPSE_HEIGHT: f32 = 11.4;
const COLLAPSE_HEIGHT_LARGE: f32 = 45.7;
const DRAFT: u64 = 4;
const UI_TIMEOUT: Duration = Duration::from_secs(5);
const SIDEBAR_WIDTH: u16 = 240;
const DEEP_FOLDER: &str = "services/payments/internal/adapters";
const DEEP_FILE: &str = "services/payments/internal/adapters/stripe_client_adapter.rs";
const RENAMED_OLD: &str = "old/path.rs";
const RENAMED_NEW: &str = "new/renamed_path.rs";
const READY_ROUNDS: usize = 20;
const FRAMES: usize = 3;
const TOOLTIP_WAIT: Duration = Duration::from_millis(600);

struct Pane {
    window: AnyWindowHandle,
    pane: Entity<ReviewPane>,
}

fn init(cx: &mut TestAppContext, ui_font: u16, code_font: u16) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        rever_ui::init(METRICS, cx);
        let settings = Settings {
            ui_font_size: ui_font,
            code_font_size: code_font,
            ..Settings::default()
        };
        apply_settings(&settings, cx);
        bind_keys(cx);
    });
}

async fn open_pane(cx: &mut TestAppContext, ui_font: u16, code_font: u16) -> Pane {
    init(cx, ui_font, code_font);
    let (window, pane) = cx
        .update(|cx| {
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    Default::default(),
                    size(px(WIDTH), px(HEIGHT)),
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
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
    let pane = Pane { window, pane };
    pane.settle(cx);
    pane
}

impl Pane {
    fn settle(&self, cx: &mut TestAppContext) {
        cx.run_until_parked();
        cx.update_window(self.window, |_, window, cx| window.render_frame(cx))
            .unwrap();
    }

    fn show(&self, cx: &mut TestAppContext, review: &Review, settings: &Settings) {
        cx.update_window(self.window, |_, window, cx| {
            self.pane.update(cx, |pane, cx| {
                pane.show(review, settings, false, false, window, cx)
            });
        })
        .unwrap();
        for _ in 0..READY_ROUNDS {
            cx.run_until_parked();
            if cx.read(|cx| self.pane.read(cx).is_ready()) {
                break;
            }
        }
        assert!(cx.read(|cx| self.pane.read(cx).is_ready()));
        self.settle(cx);
        self.settle(cx);
    }

    fn show_drafts(&self, cx: &mut TestAppContext, review: &Review, drafts: &[Draft]) {
        let placed = place_drafts(&review.files, drafts);
        self.pane
            .update(cx, |pane, cx| pane.show_drafts(placed, cx));
        cx.run_until_parked();
        self.settle(cx);
    }

    fn bounds(&self, cx: &mut TestAppContext, id: impl Into<ElementId>) -> Bounds<Pixels> {
        let id = id.into();
        cx.update_window(self.window, |_, window, _| window.find(id).bounds())
            .unwrap()
    }

    fn label_bounds(&self, cx: &mut TestAppContext, label: &str) -> Bounds<Pixels> {
        cx.update_window(self.window, |_, window, _| {
            window.find_by_label(label).bounds()
        })
        .unwrap()
    }

    fn label_starting(
        &self,
        cx: &mut TestAppContext,
        prefix: &str,
        suffix: &str,
    ) -> Bounds<Pixels> {
        cx.update_window(self.window, |_, window, _| {
            window
                .elements()
                .into_iter()
                .find(|element| {
                    element
                        .label()
                        .is_some_and(|label| label.starts_with(prefix) && label.ends_with(suffix))
                })
                .map(|element| element.bounds())
                .expect("a label with that prefix and suffix")
        })
        .unwrap()
    }

    fn text_bounds(&self, cx: &mut TestAppContext, text: &str) -> Vec<Bounds<Pixels>> {
        cx.update_window(self.window, |_, window, _| {
            texts(window)
                .iter()
                .filter(|shown| shown.visible() && shown.text() == text)
                .map(|shown| shown.bounds())
                .collect()
        })
        .unwrap()
    }

    fn first_text(&self, cx: &mut TestAppContext, text: &str) -> Bounds<Pixels> {
        self.text_bounds(cx, text)
            .into_iter()
            .next()
            .unwrap_or_else(|| panic!("{text:?} is not drawn"))
    }

    fn block_text(&self, cx: &mut TestAppContext, text: &str) -> Bounds<Pixels> {
        let block = ElementId::from(("draft-block", DRAFT));
        cx.update_window(self.window, |_, window, _| {
            texts(window)
                .iter()
                .find(|shown| {
                    shown.visible() && shown.text() == text && shown.path().contains(&block)
                })
                .map(|shown| shown.bounds())
                .unwrap_or_else(|| panic!("{text:?} is not drawn in the draft"))
        })
        .unwrap()
    }

    fn texts_containing(&self, cx: &mut TestAppContext, part: &str) -> Vec<String> {
        cx.update_window(self.window, |_, window, _| {
            texts(window)
                .iter()
                .filter(|shown| shown.visible() && shown.text().contains(part))
                .map(|shown| shown.text().to_string())
                .collect()
        })
        .unwrap()
    }

    fn rest_on(&self, cx: &mut TestAppContext, at: Point<Pixels>) {
        cx.update_window(self.window, |_, window, cx| {
            window.pointer_move(at, None, cx)
        })
        .unwrap();
        self.settle(cx);
        cx.executor().advance_clock(TOOLTIP_WAIT);
        self.settle(cx);
    }

    fn text_center(&self, cx: &mut TestAppContext, text: &str) -> Point<Pixels> {
        self.first_text(cx, text).center()
    }
}

fn width(bounds: Bounds<Pixels>) -> f32 {
    f32::from(bounds.size.width)
}

fn height(bounds: Bounds<Pixels>) -> f32 {
    f32::from(bounds.size.height)
}

fn new_line(line: usize) -> String {
    format!("Select Modified line {line}")
}

fn file(path: &str, patch: String, full_context: bool) -> FileDiff {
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
        blob: "".into(),
    }
}

fn patch(path: &str, hunk: &str) -> String {
    format!(
        "diff --git a/{path} b/{path}\nindex 1111111..2222222 100644\n--- a/{path}\n+++ b/{path}\n{hunk}"
    )
}

fn p() -> FileDiff {
    let hunk = "@@ -1,12 +1,12 @@\n one\n-two\n+TWO\n three\n four\n five\n six\n seven\n eight\n nine\n ten\n eleven\n-twelve\n+TWELVE\n";
    file("src/a.rs", patch("src/a.rs", hunk), true)
}

fn folded() -> FileDiff {
    let mut hunk = String::from("@@ -1,42 +1,42 @@\n l1\n-l2\n+L2\n");
    for line in 3..=40 {
        hunk.push_str(&format!(" l{line}\n"));
    }
    hunk.push_str("-l41\n+L41\n l42\n");
    file("src/a.rs", patch("src/a.rs", &hunk), true)
}

fn review(id: u64, files: Vec<FileDiff>) -> Review {
    Review {
        review_id: ReviewId(id),
        project_id: ProjectId(0),
        target: Target::WorkingTree,
        load: Load::Ready,
        loaded: true,
        offline: None,
        files: files.into_iter().map(Arc::new).collect(),
        commits: Arc::from([]),
        expanded: Arc::from([]),
        history: Target::WorkingTree,
        viewed: Arc::default(),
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

fn draft(draft_id: u64, line: u32, quote: &str, body: &str) -> Draft {
    let at = LineRef {
        side: LineSide::New,
        line,
    };
    Draft {
        draft_id: DraftId(draft_id),
        anchor: Anchor::Line {
            path: "src/a.rs".into(),
            start: at,
            end: at,
        },
        quote: quote.into(),
        body: body.into(),
        sent: None,
        at: None,
        outdated: false,
    }
}

// Readable text, AC 1
// GIVEN src/a.rs with a fold between its two hunks, N unchanged lines
// WHEN the diff is shown at UI font 14
// THEN the button "Expand N unchanged lines" is 20 px high
#[gpui_kit::test]
async fn the_expand_button_is_20_px_high(cx: &mut TestAppContext) {
    let pane = open_pane(cx, UI_FONT, CODE_FONT).await;
    pane.show(cx, &review(1, vec![folded()]), &Settings::default());

    let button = pane.label_starting(cx, "Expand ", " unchanged lines");

    assert!(
        (height(button) - EXPAND_HEIGHT).abs() <= TOLERANCE,
        "{button:?}"
    );
}

// Readable text, AC 2
// GIVEN src/a.rs in the diff
// WHEN it is shown at UI font 14
// THEN "Collapse src/a.rs" is 20 px wide and 20 px high
// AND the drawn texts "a.rs" and "src" are 23 px high
#[gpui_kit::test]
async fn the_collapse_button_and_the_header_texts_are_sized(cx: &mut TestAppContext) {
    let pane = open_pane(cx, UI_FONT, CODE_FONT).await;
    pane.show(cx, &review(1, vec![p()]), &Settings::default());

    let button = pane.label_bounds(cx, "Collapse src/a.rs");
    assert!(
        (width(button) - EXPAND_HEIGHT).abs() <= TOLERANCE,
        "{button:?}"
    );
    assert!(
        (height(button) - EXPAND_HEIGHT).abs() <= TOLERANCE,
        "{button:?}"
    );
    for text in ["a.rs", "src"] {
        let drawn = pane.first_text(cx, text);
        assert!(
            (height(drawn) - LINE_14).abs() <= TOLERANCE,
            "{text}: {drawn:?}"
        );
    }
}

// Readable text, AC 3
// GIVEN src/a.rs in the diff
// WHEN it is shown at UI font 14
// THEN the gutter label of line 2 is 20.8 px high
// AND "viewed-src/a.rs" is 28 px high
#[gpui_kit::test]
async fn the_gutter_and_the_viewed_mark_are_sized(cx: &mut TestAppContext) {
    let pane = open_pane(cx, UI_FONT, CODE_FONT).await;
    pane.show(cx, &review(1, vec![p()]), &Settings::default());

    let gutter = pane.label_bounds(cx, &new_line(2));
    assert!(
        (height(gutter) - GUTTER_HEIGHT).abs() <= TOLERANCE,
        "{gutter:?}"
    );
    let viewed = pane.bounds(cx, "viewed-src/a.rs");
    assert!(
        (height(viewed) - VIEWED_HEIGHT).abs() <= TOLERANCE,
        "{viewed:?}"
    );
}

// Readable text, AC 4
// GIVEN src/a.rs in the diff
// WHEN the UI font is 8
// THEN "Collapse src/a.rs" is 11.4 px high
// AND the gutter label of line 2 is 20.8 px high
#[gpui_kit::test]
async fn the_collapse_button_follows_a_small_ui_font(cx: &mut TestAppContext) {
    let pane = open_pane(cx, 8, CODE_FONT).await;
    pane.show(cx, &review(1, vec![p()]), &Settings::default());

    let button = pane.label_bounds(cx, "Collapse src/a.rs");
    assert!(
        (height(button) - COLLAPSE_HEIGHT).abs() <= TOLERANCE,
        "{button:?}"
    );
    let gutter = pane.label_bounds(cx, &new_line(2));
    assert!(
        (height(gutter) - GUTTER_HEIGHT).abs() <= TOLERANCE,
        "{gutter:?}"
    );
}

// Readable text, AC 4
// GIVEN src/a.rs in the diff
// WHEN the UI font is 32
// THEN "Collapse src/a.rs" is 45.7 px high
// AND the gutter label of line 2 is 20.8 px high
#[gpui_kit::test]
async fn the_collapse_button_follows_a_large_ui_font(cx: &mut TestAppContext) {
    let pane = open_pane(cx, 32, CODE_FONT).await;
    pane.show(cx, &review(1, vec![p()]), &Settings::default());

    let button = pane.label_bounds(cx, "Collapse src/a.rs");
    assert!(
        (height(button) - COLLAPSE_HEIGHT_LARGE).abs() <= TOLERANCE,
        "{button:?}"
    );
    let gutter = pane.label_bounds(cx, &new_line(2));
    assert!(
        (height(gutter) - GUTTER_HEIGHT).abs() <= TOLERANCE,
        "{gutter:?}"
    );
}

// Readable text, AC 5
// GIVEN src/a.rs in the diff
// WHEN the toolbar is drawn
// THEN the toolbar's "+N" text starts at the x of the drawn file name "a.rs"
#[gpui_kit::test]
async fn the_toolbar_count_lines_up_with_the_file_name(cx: &mut TestAppContext) {
    let pane = open_pane(cx, UI_FONT, CODE_FONT).await;
    pane.show(cx, &review(1, vec![p()]), &Settings::default());

    let name = pane.first_text(cx, "a.rs");
    let count = cx
        .update_window(pane.window, |_, window, _| {
            texts(window)
                .iter()
                .find(|shown| {
                    shown.visible()
                        && shown.text().starts_with('+')
                        && shown.text()[1..].parse::<u32>().is_ok()
                })
                .map(|shown| shown.bounds())
                .expect("the toolbar's +N text")
        })
        .unwrap();

    assert!(
        (f32::from(count.left()) - f32::from(name.left())).abs() <= TOLERANCE,
        "count {count:?}, name {name:?}"
    );
}

// Readable text, AC 6
// GIVEN the draft "Why?" on new line 2 of src/a.rs
// WHEN the diff is shown at UI font 14
// THEN the draft's "You" text is 21 px high
// AND "draft-block" starts at the left edge of the review pane and is 760 px wide
#[gpui_kit::test]
async fn a_draft_block_reads_at_the_diff_size(cx: &mut TestAppContext) {
    let pane = open_pane(cx, UI_FONT, CODE_FONT).await;
    let review = review(1, vec![p()]);
    pane.show(cx, &review, &Settings::default());
    pane.show_drafts(cx, &review, &[draft(DRAFT, 2, "+TWO", "Why?")]);

    let you = pane.block_text(cx, "You");
    assert!((height(you) - YOU_HEIGHT).abs() <= TOLERANCE, "{you:?}");

    let block = pane.bounds(cx, ("draft-block", DRAFT));
    let edge = pane.bounds(cx, "review-pane");
    assert!(
        (f32::from(block.left()) - f32::from(edge.left())).abs() <= TOLERANCE,
        "block {block:?}, pane {edge:?}"
    );
    assert!(
        (width(block) - BLOCK_WIDTH).abs() <= TOLERANCE,
        "block {block:?}, pane {edge:?}"
    );
}

// Readable text, AC 16
// GIVEN a suggestion of two lines in code font 18
// WHEN the draft with the suggestion is drawn
// THEN its text is 62 px high: two lines of 27 and the padding
#[gpui_kit::test]
async fn a_suggestion_follows_the_code_font(cx: &mut TestAppContext) {
    let pane = open_pane(cx, UI_FONT, 18).await;
    let review = review(1, vec![p()]);
    pane.show(cx, &review, &Settings::default());
    pane.show_drafts(
        cx,
        &review,
        &[draft(
            DRAFT,
            2,
            "+TWO",
            "Why?\n\n```suggestion\nTWO\nTHREE\n```",
        )],
    );

    let suggestion = pane.block_text(cx, "TWO\nTHREE");
    assert!(
        (height(suggestion) - SUGGESTION_HEIGHT).abs() <= TOLERANCE,
        "{suggestion:?}"
    );
}

// Readable text, AC 14
// GIVEN src/a.rs in the diff
// WHEN the file name "a.rs" in the header is hovered
// THEN a tooltip shows "src/a.rs"
#[gpui_kit::test]
async fn the_header_tooltip_tells_the_whole_path(cx: &mut TestAppContext) {
    let pane = open_pane(cx, UI_FONT, CODE_FONT).await;
    pane.show(cx, &review(1, vec![p()]), &Settings::default());

    let at = pane.text_center(cx, "a.rs");
    let before = pane.texts_containing(cx, "src/a.rs").len();
    pane.rest_on(cx, at);

    assert_eq!(before, 0);
    assert_eq!(pane.texts_containing(cx, "src/a.rs").len(), 1);
}

// Readable text, AC 14 (rename)
// GIVEN src/old.rs renamed to src/new.rs in the diff
// WHEN the header's name is hovered
// THEN a tooltip shows "src/new.rs ← src/old.rs"
#[gpui_kit::test]
async fn the_header_tooltip_of_a_rename_shows_both_paths(cx: &mut TestAppContext) {
    let pane = open_pane(cx, UI_FONT, CODE_FONT).await;
    let hunk = "@@ -1,2 +1,2 @@\n one\n-two\n+TWO\n";
    let renamed = FileDiff {
        old_path: "src/old.rs".into(),
        new_path: "src/new.rs".into(),
        status: FileStatus::Renamed,
        ..file(
            "src/new.rs",
            format!(
                "diff --git a/src/old.rs b/src/new.rs\nsimilarity index 50%\nrename from src/old.rs\nrename to src/new.rs\nindex 1111111..2222222 100644\n--- a/src/old.rs\n+++ b/src/new.rs\n{hunk}"
            ),
            true,
        )
    };
    pane.show(cx, &review(1, vec![renamed]), &Settings::default());

    let at = pane.text_center(cx, "new.rs");
    pane.rest_on(cx, at);

    let tooltip = "src/new.rs \u{2190} src/old.rs";
    assert!(
        pane.texts_containing(cx, tooltip)
            .iter()
            .any(|text| text == tooltip)
    );
}

struct Shell {
    _root: TempDir,
    window: AnyWindowHandle,
    workspace: Entity<Workspace>,
}

#[allow(clippy::disallowed_types)]
fn git(repo: &Path, args: &[&str]) {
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
}

fn write(path: PathBuf, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn deep_repo(root: &Path) -> PathBuf {
    let repo = root.join("repo");
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["config", "user.email", "fixture@example.com"]);
    git(&repo, &["config", "user.name", "Fixture"]);
    write(repo.join(DEEP_FILE), "a\n");
    write(repo.join(RENAMED_OLD), "old\n");
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "base"]);
    git(&repo, &["checkout", "-q", "-b", "feature"]);
    write(repo.join(DEEP_FILE), "b\n");
    fs::create_dir_all(repo.join("new")).unwrap();
    git(&repo, &["mv", RENAMED_OLD, RENAMED_NEW]);
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "change"]);
    repo
}

async fn open_shell(
    cx: &mut TestAppContext,
    repo: &Path,
    drafts: &[DraftInput],
    code_font: u16,
    width: f32,
) -> Shell {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        rever_ui::init(METRICS, cx);
        let settings = Settings {
            code_font_size: code_font,
            ..Settings::default()
        };
        apply_settings(&settings, cx);
        bind_keys(cx);
    });
    let root = TempDir::new().unwrap();
    let config = CoreConfig {
        config_dir: root.path().join("config"),
        state_dir: root.path().join("state"),
        search_path: std::env::var_os("PATH"),
        home_dir: Some(root.path().join("home")),
        visual: None,
        editor: None,
        keyring: None,
        ssh: rever_core::SshConfig::default(),
    };
    fs::create_dir_all(&config.config_dir).unwrap();
    fs::create_dir_all(root.path().join("home")).unwrap();
    let core = Core::start(config).unwrap();
    core.send(UiMsg::OpenProject(Source::Local {
        path: repo.to_path_buf(),
    }));
    core.state()
        .wait_for(|state| {
            active_review(state)
                .is_some_and(|review| review.load == Load::Ready && review.stored == Stored::Loaded)
        })
        .await
        .unwrap();
    let project_id = core
        .state()
        .borrow()
        .active_project_id
        .unwrap_or(ProjectId(0));
    core.send(UiMsg::OpenReview(project_id, branch()));
    core.state()
        .wait_for(|state| {
            active_review(state).is_some_and(|review| {
                review.target == branch()
                    && review.load == Load::Ready
                    && review.stored == Stored::Loaded
                    && !review.files.is_empty()
            })
        })
        .await
        .unwrap();
    if !drafts.is_empty() {
        let mut sent_to = None;
        let mut saved = false;
        for _ in 0..UI_ROUNDS {
            let ready = core
                .state()
                .borrow()
                .reviews
                .values()
                .find(|review| {
                    review.target == branch()
                        && review.load == Load::Ready
                        && review.stored == Stored::Loaded
                })
                .map(|review| (review.review_id, review.drafts.len()));
            match ready {
                Some((review_id, 0)) if sent_to != Some(review_id) => {
                    for input in drafts {
                        core.send(UiMsg::SaveDraft(review_id, input.clone()));
                    }
                    sent_to = Some(review_id);
                }
                Some((_, count)) if count == drafts.len() => {
                    saved = true;
                    break;
                }
                _ => {}
            }
            thread::sleep(SAVE_POLL);
            cx.run_until_parked();
        }
        assert!(saved, "the drafts were not saved");
    }
    let mut layout = core.state().borrow().layout;
    layout.sidebar.size = SIDEBAR_WIDTH;
    core.send(UiMsg::SetLayout(layout));
    core.state()
        .wait_for(|state| state.layout.sidebar.size == SIDEBAR_WIDTH)
        .await
        .unwrap();

    let (window, workspace) = cx
        .update(|cx| {
            let mut options = rever_ui::window_options("rever", "rever", cx);
            options.window_bounds = Some(WindowBounds::Windowed(Bounds::new(
                Default::default(),
                size(px(width), px(HEIGHT)),
            )));
            gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| Workspace::new(core, window, cx))
            })
        })
        .await
        .unwrap();
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
    let shell = Shell {
        _root: root,
        window,
        workspace,
    };
    shell.until_ready(cx).await;
    shell
}

fn branch() -> Target {
    Target::Branch {
        base: "refs/heads/main".into(),
        head: "refs/heads/feature".into(),
    }
}

fn save_input() -> DraftInput {
    let at = LineRef {
        side: LineSide::New,
        line: 1,
    };
    DraftInput {
        draft_id: None,
        anchor: Anchor::Line {
            path: DEEP_FILE.into(),
            start: at,
            end: at,
        },
        quote: "+b".into(),
        body: "Why?".into(),
        at: None,
    }
}

impl Shell {
    async fn until_ready(&self, cx: &mut TestAppContext) {
        let workspace = self.workspace.clone();
        cx.wait_for(self.window, UI_TIMEOUT, move |_, app| {
            workspace.read(app).review_pane().read(app).is_ready()
        })
        .await;
        self.settle(cx);
    }

    fn settle(&self, cx: &mut TestAppContext) {
        for _ in 0..FRAMES {
            cx.run_until_parked();
            cx.update_window(self.window, |_, window, cx| {
                window.simulate_next_frame(cx);
                window.render_frame(cx);
            })
            .unwrap();
        }
    }

    fn click(&self, cx: &mut TestAppContext, id: impl Into<ElementId>) {
        let id = id.into();
        cx.update_window(self.window, |_, window, cx| window.click(id, cx))
            .unwrap();
        self.settle(cx);
    }

    fn press(&self, cx: &mut TestAppContext, key: &str) {
        cx.update_window(self.window, |_, window, cx| window.press(key, cx))
            .unwrap();
        self.settle(cx);
    }

    fn rest_on(&self, cx: &mut TestAppContext, id: impl Into<ElementId>) {
        let id = id.into();
        let at = cx
            .update_window(self.window, |_, window, _| {
                window.find(id.clone()).bounds().center()
            })
            .unwrap();
        self.rest_at(cx, at);
    }

    fn rest_at(&self, cx: &mut TestAppContext, at: Point<Pixels>) {
        cx.update_window(self.window, |_, window, cx| {
            window.pointer_move(at, None, cx)
        })
        .unwrap();
        self.settle(cx);
        cx.executor().advance_clock(TOOLTIP_WAIT);
        self.settle(cx);
    }

    fn click_at(&self, cx: &mut TestAppContext, at: Point<Pixels>) {
        cx.update_window(self.window, |_, window, cx| {
            window.pointer_move(at, None, cx);
            window.pointer_down(at, MouseButton::Left, cx);
            window.pointer_up(at, MouseButton::Left, cx);
        })
        .unwrap();
        self.settle(cx);
    }

    fn labels_starting(&self, cx: &mut TestAppContext, prefix: &str) -> Vec<String> {
        cx.update_window(self.window, |_, window, _| {
            window
                .elements()
                .iter()
                .filter_map(|element| element.label())
                .filter(|label| label.starts_with(prefix))
                .map(str::to_string)
                .collect()
        })
        .unwrap()
    }

    fn label_bounds(&self, cx: &mut TestAppContext, label: &str) -> Bounds<Pixels> {
        cx.update_window(self.window, |_, window, _| {
            window.find_by_label(label).bounds()
        })
        .unwrap()
    }

    fn wait_for_notice(&self, cx: &mut TestAppContext, prefix: &str) -> String {
        for _ in 0..SAVE_ROUNDS {
            self.settle(cx);
            if let Some(label) = self.labels_starting(cx, prefix).into_iter().next() {
                return label;
            }
            thread::sleep(SAVE_POLL);
        }
        panic!("no notice starting with {prefix:?}")
    }

    fn panel_toggles_right_edges(&self, cx: &mut TestAppContext) -> Vec<(String, f32)> {
        cx.update_window(self.window, |_, window, _| {
            window
                .elements()
                .iter()
                .filter_map(|element| {
                    let label = element.label()?;
                    label
                        .contains("panel")
                        .then(|| (label.to_string(), f32::from(element.bounds().right())))
                })
                .collect()
        })
        .unwrap()
    }

    fn text_bounds(&self, cx: &mut TestAppContext, text: &str) -> Vec<Bounds<Pixels>> {
        cx.update_window(self.window, |_, window, _| {
            texts(window)
                .iter()
                .filter(|shown| shown.visible() && shown.text() == text)
                .map(|shown| shown.bounds())
                .collect()
        })
        .unwrap()
    }

    fn new_text_since(
        &self,
        cx: &mut TestAppContext,
        text: &str,
        before: &[Bounds<Pixels>],
    ) -> bool {
        self.text_bounds(cx, text)
            .iter()
            .any(|bounds| !before.contains(bounds))
    }

    fn containing(&self, cx: &mut TestAppContext, part: &str) -> Vec<String> {
        cx.update_window(self.window, |_, window, _| {
            texts(window)
                .iter()
                .filter(|shown| shown.visible() && shown.text().contains(part))
                .map(|shown| shown.text().to_string())
                .collect()
        })
        .unwrap()
    }

    fn row_height(&self, cx: &mut TestAppContext, label: &str) -> f32 {
        cx.update_window(self.window, |_, window, _| {
            height(window.within("palette").find_by_label(label).bounds())
        })
        .unwrap()
    }

    fn label(&self, cx: &mut TestAppContext, id: impl Into<ElementId>) -> Option<String> {
        let id = id.into();
        cx.update_window(self.window, |_, window, _| {
            window
                .try_find(id)
                .and_then(|element| element.label().map(str::to_string))
        })
        .unwrap()
    }

    fn expand_to(&self, cx: &mut TestAppContext, path: &str) {
        let mut prefix = String::new();
        for part in path.split('/') {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(part);
            self.click(cx, SharedString::from(format!("entry-{prefix}")));
        }
    }
}

// Readable text, AC 8
// GIVEN the branch review
// WHEN the shortcut list is open
// THEN the row "Comment" is 33.15 px high, as on 2e0c15c
#[gpui_kit::test]
async fn the_shortcut_row_keeps_its_height(cx: &mut TestAppContext) {
    let root = TempDir::new().unwrap();
    let repo = deep_repo(root.path());
    let shell = open_shell(cx, &repo, &[], CODE_FONT, WIDE_WIDTH).await;

    shell.press(cx, "?");
    let comment = shell.row_height(cx, "Comment");

    assert!(
        (comment - COMMENT_ROW_HEIGHT).abs() <= ROW_TOLERANCE,
        "{comment}"
    );
}

// Readable text, AC 10
// GIVEN the branch review
// WHEN the window is drawn
// THEN the accessible label of "toggle-sidebar" is "Toggle files panel"
#[gpui_kit::test]
async fn the_sidebar_toggle_is_labelled_without_its_key(cx: &mut TestAppContext) {
    let root = TempDir::new().unwrap();
    let repo = deep_repo(root.path());
    let shell = open_shell(cx, &repo, &[], CODE_FONT, WIDE_WIDTH).await;

    assert_eq!(
        shell.label(cx, "toggle-sidebar").as_deref(),
        Some("Toggle files panel")
    );
}

// Readable text, AC 13
// GIVEN the branch review with services/payments/internal/adapters/stripe_client_adapter.rs and a 240 px sidebar
// WHEN the Changes row of the folder services/payments/internal/adapters is hovered
// THEN a tooltip shows the whole path
#[gpui_kit::test]
async fn a_folder_row_in_changes_tells_the_whole_path(cx: &mut TestAppContext) {
    let root = TempDir::new().unwrap();
    let repo = deep_repo(root.path());
    let shell = open_shell(cx, &repo, &[], CODE_FONT, WIDE_WIDTH).await;

    let before = shell.text_bounds(cx, DEEP_FOLDER);
    shell.rest_on(cx, SharedString::from(format!("change-{DEEP_FOLDER}")));

    assert!(
        shell.new_text_since(cx, DEEP_FOLDER, &before),
        "no tooltip with the whole path"
    );
}

// Readable text, AC 13
// GIVEN the branch review with services/payments/internal/adapters/stripe_client_adapter.rs and a 240 px sidebar
// WHEN the Explorer folder services/payments/internal/adapters is hovered
// THEN a tooltip shows the whole path
#[gpui_kit::test]
async fn a_folder_row_in_explorer_tells_the_whole_path(cx: &mut TestAppContext) {
    let root = TempDir::new().unwrap();
    let repo = deep_repo(root.path());
    let shell = open_shell(cx, &repo, &[], CODE_FONT, WIDE_WIDTH).await;

    shell.click(cx, "sidebar-tab-explorer");
    shell.expand_to(cx, DEEP_FOLDER);
    let before = shell.text_bounds(cx, DEEP_FOLDER);
    shell.rest_on(cx, SharedString::from(format!("entry-{DEEP_FOLDER}")));

    assert!(
        shell.new_text_since(cx, DEEP_FOLDER, &before),
        "no tooltip with the whole path"
    );
}

// Readable text, AC 15
// GIVEN the branch review where old/path.rs is renamed to new/renamed_path.rs
// WHEN the Changes row of the renamed file is hovered
// THEN a tooltip shows both paths
#[gpui_kit::test]
async fn a_renamed_row_in_changes_shows_both_paths(cx: &mut TestAppContext) {
    let root = TempDir::new().unwrap();
    let repo = deep_repo(root.path());
    let shell = open_shell(cx, &repo, &[], CODE_FONT, WIDE_WIDTH).await;

    shell.rest_on(cx, SharedString::from(format!("change-{RENAMED_NEW}")));

    let tooltip = shell
        .containing(cx, "renamed_path.rs")
        .into_iter()
        .find(|text| text.contains("old/path.rs"));
    assert!(tooltip.is_some());
}

fn answer_dialog(cx: &mut TestAppContext, answer: Option<PathBuf>) {
    cx.simulate_new_path_selection(|_| answer);
}

// Readable text, AC 12
// GIVEN the branch review with one draft, in a window 800 px wide
// WHEN "Save as…" is answered with a 200 letter file name in a folder that does not exist
// THEN a notice starts with "Couldn't save "
// AND the notice ends inside the window
// AND the toggles of the panels on the right end inside the window
// WHEN the notice is hovered
// THEN a tooltip is the notice followed by " (click to dismiss)"
// WHEN the notice is clicked
// THEN no notice starts with "Couldn't save "
#[gpui_kit::test]
async fn a_failed_save_notice_fits_and_explains_itself(cx: &mut TestAppContext) {
    let root = TempDir::new().unwrap();
    let repo = deep_repo(root.path());
    let shell = open_shell(cx, &repo, &[save_input()], CODE_FONT, NARROW_WIDTH).await;

    shell.click(cx, "export-review");
    shell.click(cx, "export-save");
    assert!(cx.did_prompt_for_new_path());
    let name = format!("{}.md", "a".repeat(NAME_LETTERS));
    answer_dialog(cx, Some(root.path().join("missing").join(name)));
    let notice = shell.wait_for_notice(cx, "Couldn't save ");
    assert!(notice.starts_with("Couldn't save "), "{notice}");

    let drawn = shell.label_bounds(cx, &notice);
    let edge = f32::from(drawn.right());
    assert!(edge <= NARROW_WIDTH + TOLERANCE, "notice ends at {edge} px");
    let toggles = shell.panel_toggles_right_edges(cx);
    assert!(!toggles.is_empty());
    for (label, right) in &toggles {
        assert!(
            *right <= NARROW_WIDTH + TOLERANCE,
            "{label} ends at {right} px"
        );
    }

    shell.rest_at(cx, drawn.center());
    let tooltip = format!("{notice} (click to dismiss)");
    assert!(shell.containing(cx, &tooltip).contains(&tooltip));

    shell.click_at(cx, drawn.center());
    assert!(shell.labels_starting(cx, "Couldn't save ").is_empty());
}
