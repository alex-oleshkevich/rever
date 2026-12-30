#![allow(clippy::disallowed_methods)]

use std::{cell::RefCell, collections::BTreeMap, rc::Rc, sync::Arc};

use gpui_kit::component::diff::{DiffLinePosition, DiffLineRange, DiffMode, DiffSide, DiffState};
use gpui_kit::test::{TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Bounds, Context, Entity, InputEvent as _, MouseButton,
    Pixels, Point, ScrollDelta, ScrollEvent, SharedString, TestAppContext, WindowBounds,
    WindowOptions, point, px, size,
};
use rever::nav::nav_lines;
use rever::review_pane::{Cursor, PaneEvent, ReviewPane};
use rever_core::{
    FileDiff, FileKind, FileStatus, JobId, Listing, Load, ProjectId, Review, ReviewId, Settings,
    Stored, Target, UiMsg,
};
use rever_ui::Metrics;

const METRICS: Metrics = Metrics {
    title_bar: px(34.),
    status_bar: px(30.),
    panel_head: px(32.),
    control: px(28.),
    window_control_width: px(46.),
    window_min: size(px(800.), px(500.)),
    window_initial: size(px(1280.), px(800.)),
};

const WIDE: f32 = 1400.;
const HEIGHT: f32 = 900.;
const READY_ROUNDS: usize = 20;
const FULL_CONTEXT: u16 = 999;
const WHEEL_STEP: f32 = 10.;
const WHEEL_CAP: usize = 400;
const BLOCK_HEAD: usize = 10;
const BLOCK: usize = 40;
const BLOCK_TAIL: usize = 60;
const BELOW_TOP: usize = 15;
// the kit measures the pinned header without its 1 px lower border
const EDGE: Pixels = px(1.5);
const LANE_INSET: f32 = 8.;

struct Harness {
    window: AnyWindowHandle,
    pane: Entity<ReviewPane>,
    events: Rc<RefCell<Vec<UiMsg>>>,
    active: Rc<RefCell<Vec<Option<SharedString>>>>,
}

async fn open(cx: &mut TestAppContext, width: f32) -> Harness {
    cx.update(|cx| {
        gpui_kit::init(cx);
        rever_ui::init(METRICS, cx);
        rever::workspace::apply_settings(&Settings::default(), cx);
        rever::workspace::bind_keys(cx);
    });

    let (window, pane) = cx
        .update(|cx| {
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(gpui_kit::Bounds::new(
                    Default::default(),
                    size(px(width), px(HEIGHT)),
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
    let active = Rc::new(RefCell::new(Vec::new()));
    cx.update(|cx| {
        let active = active.clone();
        cx.subscribe(&pane, move |_, event: &PaneEvent, _| {
            if let PaneEvent::Active(path) = event {
                active.borrow_mut().push(path.clone())
            }
        })
        .detach();
    });

    let harness = Harness {
        window,
        pane,
        events,
        active,
    };
    harness.settle(cx);
    harness
}

impl Harness {
    fn settle(&self, cx: &mut TestAppContext) {
        cx.run_until_parked();
        cx.update_window(self.window, |_, window, cx| window.render_frame(cx))
            .unwrap();
    }

    fn show(&self, cx: &mut TestAppContext, review: &Review, settings: &Settings) {
        self.show_with(cx, review, settings, false);
    }

    fn show_with(
        &self,
        cx: &mut TestAppContext,
        review: &Review,
        settings: &Settings,
        hide_viewed: bool,
    ) {
        cx.update_window(self.window, |_, window, cx| {
            self.pane.update(cx, |pane, cx| {
                pane.show(review, settings, false, hide_viewed, window, cx)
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

    fn diff(&self, cx: &mut TestAppContext) -> Entity<DiffState> {
        cx.read(|cx| self.pane.read(cx).diff().clone())
    }

    fn collapsed(&self, cx: &mut TestAppContext, path: &str) -> bool {
        let diff = self.diff(cx);
        cx.read(|cx| diff.read(cx).is_file_collapsed(path))
    }

    fn cursor(&self, cx: &mut TestAppContext) -> Option<Cursor> {
        cx.read(|cx| self.pane.read(cx).cursor().cloned())
    }

    fn act(
        &self,
        cx: &mut TestAppContext,
        motion: impl FnOnce(&mut ReviewPane, &mut Context<ReviewPane>),
    ) {
        self.pane.update(cx, motion);
        self.settle(cx);
    }

    fn line(&self, cx: &mut TestAppContext, forward: bool) {
        self.act(cx, |pane, cx| pane.move_line(forward, cx));
    }

    fn change(&self, cx: &mut TestAppContext, forward: bool) {
        self.act(cx, |pane, cx| pane.move_change(forward, cx));
    }

    fn file(&self, cx: &mut TestAppContext, forward: bool) {
        self.act(cx, |pane, cx| pane.move_file(forward, cx));
    }

    fn open_editor(&self, cx: &mut TestAppContext) {
        self.act(cx, |pane, cx| pane.open_in_editor(cx));
    }

    fn top(&self, cx: &mut TestAppContext, side: DiffSide) -> Option<DiffLinePosition> {
        let diff = self.diff(cx);
        cx.read(|cx| diff.read(cx).top_visible_line(side))
    }

    fn top_line(&self, cx: &mut TestAppContext, side: DiffSide) -> usize {
        self.top(cx, side).unwrap().line()
    }

    fn scroll_to(&self, cx: &mut TestAppContext, path: &'static str, line: usize) {
        let diff = self.diff(cx);
        cx.update(|cx| {
            diff.update(cx, |diff, cx| {
                diff.scroll_to_line(DiffLinePosition::new(path, DiffSide::Modified, line), cx)
            })
        });
        self.settle(cx);
        self.settle(cx);
    }

    fn wheel_until(&self, cx: &mut TestAppContext, side: DiffSide, line: usize) {
        let at = cx
            .update_window(self.window, |_, window, _| {
                window.find("review-body").bounds().center()
            })
            .unwrap();
        for _ in 0..WHEEL_CAP {
            if self.top(cx, side).is_some_and(|top| top.line() >= line) {
                return;
            }
            cx.update_window(self.window, |_, window, cx| {
                window.pointer_move(at, None, cx);
                let wheel = ScrollEvent {
                    position: at,
                    delta: ScrollDelta::Pixels(point(px(0.), px(-WHEEL_STEP))),
                    ..Default::default()
                };
                window.dispatch_event(wheel.to_platform_input(), cx);
            })
            .unwrap();
            self.settle(cx);
        }
        panic!("line {line} never came to the top");
    }

    fn click_label(&self, cx: &mut TestAppContext, label: &str) {
        cx.update_window(self.window, |_, window, cx| {
            let center = window.find_by_label(label).bounds().center();
            window.pointer_down(center, MouseButton::Left, cx);
            window.pointer_up(center, MouseButton::Left, cx);
        })
        .unwrap();
        self.settle(cx);
    }

    fn right_click_at(&self, cx: &mut TestAppContext, position: Point<Pixels>) {
        cx.update_window(self.window, |_, window, cx| {
            window.pointer_move(position, None, cx);
            window.pointer_down(position, MouseButton::Right, cx);
            window.pointer_up(position, MouseButton::Right, cx);
        })
        .unwrap();
        self.settle(cx);
    }

    fn right_click_label(&self, cx: &mut TestAppContext, label: &str) {
        let position = cx
            .update_window(self.window, |_, window, _| {
                window.find_by_label(label).bounds().center()
            })
            .unwrap();
        self.right_click_at(cx, position);
    }

    fn label_y(&self, cx: &mut TestAppContext, label: &str) -> Pixels {
        cx.update_window(self.window, |_, window, _| {
            window.find_by_label(label).bounds().center().y
        })
        .unwrap()
    }

    fn has_label(&self, cx: &mut TestAppContext, label: &str) -> bool {
        cx.update_window(self.window, |_, window, _| {
            window.try_find_by_label(label).is_some()
        })
        .unwrap()
    }

    fn has_cursor_bar(&self, cx: &mut TestAppContext) -> bool {
        cx.update_window(self.window, |_, window, _| {
            window.try_find("cursor-bar").is_some()
        })
        .unwrap()
    }

    fn bounds_of(&self, cx: &mut TestAppContext, id: &'static str) -> Bounds<Pixels> {
        cx.update_window(self.window, |_, window, _| window.find(id).bounds())
            .unwrap()
    }

    // top to bottom: a label can be drawn once per file, or twice for a pinned header
    fn all_labelled(&self, cx: &mut TestAppContext, label: &str) -> Vec<Bounds<Pixels>> {
        let mut found: Vec<Bounds<Pixels>> = cx
            .update_window(self.window, |_, window, _| {
                window
                    .elements()
                    .iter()
                    .filter(|element| element.label() == Some(label))
                    .map(|element| element.bounds())
                    .collect()
            })
            .unwrap();
        found.sort_by(|a, b| f32::from(a.top()).total_cmp(&f32::from(b.top())));
        found
    }

    fn bars(&self, cx: &mut TestAppContext) -> Vec<Bounds<Pixels>> {
        cx.update_window(self.window, |_, window, _| {
            window
                .find_all("cursor-bar")
                .iter()
                .map(|bar| bar.bounds())
                .collect()
        })
        .unwrap()
    }

    // the frames after a motion may scroll once more
    fn assert_bar_in_view(&self, cx: &mut TestAppContext, note: &str) {
        for _ in 0..3 {
            self.settle(cx);
        }
        let bars = self.bars(cx);
        assert_eq!(bars.len(), 1, "{note}: bars at {bars:?}");
        let body = self.bounds_of(cx, "review-body");
        let row = bars[0].size.height;
        let covered = cx
            .update_window(self.window, |_, window, _| {
                window
                    .elements()
                    .iter()
                    .filter(|element| {
                        element
                            .label()
                            .is_some_and(|label| label.starts_with("Collapse "))
                    })
                    .map(|chevron| chevron.bounds().center().y)
                    .filter(|&y| y < body.top() + row)
                    .map(|y| y + (y - body.top()))
                    .fold(body.top(), Pixels::max)
            })
            .unwrap();
        assert!(
            bars[0].top() >= covered - EDGE && bars[0].bottom() <= body.bottom() + EDGE,
            "{note}: the bar spans {:?} to {:?}, the view {covered:?} to {:?}",
            bars[0].top(),
            bars[0].bottom(),
            body.bottom()
        );
    }

    fn mode(&self, cx: &mut TestAppContext, mode: DiffMode) {
        self.act(cx, |pane, cx| pane.ask_mode(mode, cx));
    }

    fn active_file(&self, cx: &mut TestAppContext) -> Option<SharedString> {
        cx.read(|cx| self.pane.read(cx).active_file().cloned())
    }

    fn sent_active(&self, path: &str) -> usize {
        self.active
            .borrow()
            .iter()
            .filter(|sent| sent.as_ref().is_some_and(|sent| &**sent == path))
            .count()
    }

    fn marked(&self) -> Vec<UiMsg> {
        self.events
            .borrow()
            .iter()
            .filter(|event| matches!(event, UiMsg::MarkViewed(..)))
            .cloned()
            .collect()
    }

    fn last_event(&self) -> Option<UiMsg> {
        self.events.borrow().last().cloned()
    }
}

fn file(path: &str, patch: String, full_context: bool, generated: bool) -> FileDiff {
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
        generated,
        full_context,
        blob: "".into(),
    }
}

fn small_patch(path: &str, lines: &str) -> String {
    format!(
        "diff --git a/{path} b/{path}\nindex 1111111..2222222 100644\n--- a/{path}\n+++ b/{path}\n@@ -1,3 +1,3 @@\n{lines}"
    )
}

fn a() -> FileDiff {
    file(
        "src/a.rs",
        small_patch("src/a.rs", " one\n-two\n+TWO\n three\n"),
        true,
        false,
    )
}

fn b() -> FileDiff {
    file(
        "src/b.rs",
        small_patch("src/b.rs", " b1\n-b2\n+B2\n b3\n"),
        true,
        false,
    )
}

fn l() -> FileDiff {
    file(
        "Cargo.lock",
        small_patch("Cargo.lock", " l1\n-l2\n+L2\n l3\n"),
        false,
        false,
    )
}

fn g() -> FileDiff {
    file(
        "gen.js",
        small_patch("gen.js", " g1\n-g2\n+G2\n g3\n"),
        false,
        true,
    )
}

fn changes(path: &str, total: usize, at: &[usize]) -> FileDiff {
    let mut patch = format!(
        "diff --git a/{path} b/{path}\nindex 1111111..2222222 100644\n--- a/{path}\n+++ b/{path}\n@@ -1,{total} +1,{total} @@\n"
    );
    for line in 1..=total {
        if at.contains(&line) {
            patch.push_str(&format!("-line {line}\n+LINE {line}\n"));
        } else {
            patch.push_str(&format!(" line {line}\n"));
        }
    }
    file(path, patch, true, false)
}

fn long_file(path: &str, total: usize, changed: usize) -> FileDiff {
    changes(path, total, &[changed])
}

fn two() -> FileDiff {
    changes("two.rs", 30, &[5, 20])
}

fn added(path: &str, n: usize) -> FileDiff {
    let mut patch = format!(
        "diff --git a/{path} b/{path}\nindex 1111111..2222222 100644\n--- a/{path}\n+++ b/{path}\n@@ -0,0 +1,{n} @@\n"
    );
    for line in 1..=n {
        patch.push_str(&format!("+line {line}\n"));
    }
    file(path, patch, true, false)
}

fn bin() -> FileDiff {
    file(
        "bin.dat",
        "diff --git a/bin.dat b/bin.dat\nindex 1111111..2222222 100644\nBinary files a/bin.dat and b/bin.dat differ\n".into(),
        true,
        false,
    )
}

fn ins() -> FileDiff {
    file(
        "s.rs",
        "diff --git a/s.rs b/s.rs\n--- a/s.rs\n+++ b/s.rs\n@@ -1,3 +1,4 @@\n a\n+new\n b\n c\n"
            .into(),
        true,
        false,
    )
}

fn blocks() -> FileDiff {
    block(BLOCK_HEAD, BLOCK, BLOCK_TAIL)
}

fn block(head: usize, size: usize, tail: usize) -> FileDiff {
    let path = "blocks.rs";
    let total = head + size + tail;
    let mut patch = format!(
        "diff --git a/{path} b/{path}\nindex 1111111..2222222 100644\n--- a/{path}\n+++ b/{path}\n@@ -1,{total} +1,{total} @@\n"
    );
    for line in 1..=head {
        patch.push_str(&format!(" line {line}\n"));
    }
    for line in head + 1..=head + size {
        patch.push_str(&format!("-old {line}\n"));
    }
    for line in head + 1..=head + size {
        patch.push_str(&format!("+new {line}\n"));
    }
    for line in head + size + 1..=total {
        patch.push_str(&format!(" line {line}\n"));
    }
    file(path, patch, true, false)
}

fn one_and_two() -> Review {
    review(1, vec![added("one.txt", 3), added("two.txt", 3)])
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

fn rs() -> Review {
    review(1, vec![a(), l(), g()])
}

fn full_context() -> Settings {
    Settings {
        context_lines: FULL_CONTEXT,
        ..Settings::default()
    }
}

fn context_99() -> Settings {
    Settings {
        context_lines: 99,
        ..Settings::default()
    }
}

fn line(path: &'static str, side: DiffSide, line: usize) -> Option<Cursor> {
    Some(Cursor::Line(DiffLinePosition::new(path, side, line)))
}

fn new_side(path: &'static str, number: usize) -> Option<Cursor> {
    line(path, DiffSide::Modified, number)
}

fn old_side(path: &'static str, number: usize) -> Option<Cursor> {
    line(path, DiffSide::Original, number)
}

fn path_of(cursor: &Option<Cursor>) -> String {
    match cursor {
        Some(Cursor::Line(position)) => position.path().to_string(),
        Some(Cursor::File(path)) => path.to_string(),
        None => String::new(),
    }
}

// AC 17
// GIVEN a pane in a 1400 by 900 window
// WHEN rs (src/a.rs, Cargo.lock folded, gen.js generated) is shown
// THEN cursor() is the Original line 2 of src/a.rs
// AND top_visible_line(Modified) is line 1 of src/a.rs
#[gpui_kit::test]
async fn a_loaded_review_puts_the_cursor_on_the_first_change(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;

    harness.show(cx, &rs(), &Settings::default());

    assert_eq!(harness.cursor(cx), old_side("src/a.rs", 2));
    assert_eq!(
        harness.top(cx, DiffSide::Modified),
        Some(DiffLinePosition::new("src/a.rs", DiffSide::Modified, 1))
    );
}

// AC 18
// GIVEN a review of only Cargo.lock (folded) and gen.js (generated)
// WHEN it is shown
// THEN cursor() is None
// WHEN move_line(true)
// THEN cursor() is still None
#[gpui_kit::test]
async fn folded_and_generated_files_give_no_cursor(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;

    harness.show(cx, &review(1, vec![l(), g()]), &Settings::default());

    assert_eq!(harness.cursor(cx), None);

    harness.line(cx, true);

    assert_eq!(harness.cursor(cx), None);
}

// AC 19
// GIVEN rs shown
// WHEN move_line(true) three times
// THEN the cursor is (Modified,2), (Modified,3), (Modified,3) in "src/a.rs"
#[gpui_kit::test]
async fn j_steps_down_and_stays_at_the_last_line(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    harness.show(cx, &rs(), &Settings::default());

    for expected in [2, 3, 3] {
        harness.line(cx, true);

        assert_eq!(harness.cursor(cx), new_side("src/a.rs", expected));
    }
}

// AC 20
// GIVEN rs shown
// WHEN move_line(false) twice
// THEN the cursor is (Modified,1), (Modified,1) in "src/a.rs"
#[gpui_kit::test]
async fn k_steps_up_and_stays_at_the_first_line(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    harness.show(cx, &rs(), &Settings::default());

    for expected in [1, 1] {
        harness.line(cx, false);

        assert_eq!(harness.cursor(cx), new_side("src/a.rs", expected));
    }
}

// AC 21
// GIVEN review(1, [a, b]) shown
// WHEN move_line(true) three times
// THEN the cursor is ("src/b.rs", Modified, 1)
// WHEN move_line(false)
// THEN the cursor is ("src/a.rs", Modified, 3)
#[gpui_kit::test]
async fn j_and_k_cross_files(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    harness.show(cx, &review(1, vec![a(), b()]), &Settings::default());

    for _ in 0..3 {
        harness.line(cx, true);
    }

    assert_eq!(harness.cursor(cx), new_side("src/b.rs", 1));

    harness.line(cx, false);

    assert_eq!(harness.cursor(cx), new_side("src/a.rs", 3));
}

// AC 22
// GIVEN two.rs, 30 lines with changes at 5 and 20, at context 3
// WHEN move_line(true) five times
// THEN the cursor is (Modified,5), (Modified,6), (Modified,7), (Modified,8), (Modified,17)
// WHEN move_line(false)
// THEN the cursor is (Modified,8)
#[gpui_kit::test]
async fn j_skips_a_fold(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    harness.show(cx, &review(1, vec![two()]), &Settings::default());

    for expected in [5, 6, 7, 8, 17] {
        harness.line(cx, true);

        assert_eq!(harness.cursor(cx), new_side("two.rs", expected));
    }

    harness.line(cx, false);

    assert_eq!(harness.cursor(cx), new_side("two.rs", 8));
}

// AC 22a
// GIVEN review(1, [a, b]) shown
// WHEN src/a.rs, the cursor's file, is collapsed
// AND move_line(true)
// THEN src/a.rs is still collapsed
// AND the cursor is ("src/b.rs", Modified, 1)
#[gpui_kit::test]
async fn a_cursor_in_a_collapsed_file_does_not_reopen_it(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    harness.show(cx, &review(1, vec![a(), b()]), &Settings::default());
    let diff = harness.diff(cx);
    cx.update(|cx| {
        diff.update(cx, |diff, cx| diff.set_file_collapsed("src/a.rs", true, cx));
    });
    harness.settle(cx);

    harness.line(cx, true);

    assert!(harness.collapsed(cx, "src/a.rs"));
    assert_eq!(harness.cursor(cx), new_side("src/b.rs", 1));
}

// AC 22b (a motion)
// GIVEN review(1, [one.txt, two.txt]), three added lines each, both whole in view
// WHEN move_line(true) until the cursor is in "two.txt"
// THEN active_file() is "two.txt" and one Active(Some("two.txt")) was sent
// AND a step within one file sends no Active
// WHEN mark_viewed_and_next(None)
// THEN the mark goes to "two.txt"
#[gpui_kit::test]
async fn a_motion_makes_the_cursors_file_active(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    harness.show(cx, &one_and_two(), &Settings::default());
    harness.active.borrow_mut().clear();

    harness.line(cx, true);

    assert_eq!(*harness.active.borrow(), Vec::<Option<SharedString>>::new());

    harness.line(cx, true);
    harness.line(cx, true);

    assert_eq!(harness.cursor(cx), new_side("two.txt", 1));
    assert_eq!(harness.active_file(cx), Some("two.txt".into()));
    assert_eq!(harness.sent_active("two.txt"), 1);

    harness.active.borrow_mut().clear();
    harness.line(cx, true);

    assert_eq!(*harness.active.borrow(), Vec::<Option<SharedString>>::new());

    harness.act(cx, |pane, cx| pane.mark_viewed_and_next(None, cx));

    assert_eq!(
        harness.marked(),
        [UiMsg::MarkViewed(ReviewId(1), "two.txt".into(), true)]
    );
}

// AC 22c
// GIVEN one.txt (60 added lines), the generated gen.txt (30) and last.txt (60), all expanded
// WHEN move_change(true) goes from one.txt to last.txt, so that the header of gen.txt is at the top
// THEN active_file() is "last.txt", and gen.txt was never sent as active
#[gpui_kit::test]
async fn a_header_scrolled_to_the_top_by_a_motion_is_not_active(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    let generated = FileDiff {
        generated: true,
        ..added("gen.txt", 30)
    };
    let settings = Settings {
        collapse_generated: false,
        ..Settings::default()
    };
    let files = vec![added("one.txt", 60), generated, added("last.txt", 60)];
    harness.show(cx, &review(1, files), &settings);
    harness.active.borrow_mut().clear();

    harness.change(cx, true);
    harness.settle(cx);

    assert_eq!(harness.cursor(cx), new_side("last.txt", 1));
    assert_eq!(
        harness.top(cx, DiffSide::Modified).unwrap().path(),
        "gen.txt"
    );
    assert_eq!(harness.active_file(cx), Some("last.txt".into()));
    assert_eq!(
        *harness.active.borrow(),
        [Some(SharedString::from("last.txt"))]
    );
}

// AC 22b (a click)
// GIVEN review(1, [one.txt, two.txt]), three added lines each, both whole in view
// WHEN "Select Modified line 2" of "two.txt" is clicked
// THEN active_file() is "two.txt" and one Active(Some("two.txt")) was sent
// WHEN mark_viewed_and_next(None)
// THEN the mark goes to "two.txt"
#[gpui_kit::test]
async fn a_click_makes_the_cursors_file_active(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    harness.show(cx, &one_and_two(), &Settings::default());
    harness.active.borrow_mut().clear();
    let labelled = harness.all_labelled(cx, "Select Modified line 2");
    assert_eq!(labelled.len(), 2);
    let at = labelled[1].center();

    cx.update_window(harness.window, |_, window, cx| {
        window.pointer_down(at, MouseButton::Left, cx);
        window.pointer_up(at, MouseButton::Left, cx);
    })
    .unwrap();
    harness.settle(cx);

    assert_eq!(harness.cursor(cx), new_side("two.txt", 2));
    assert_eq!(harness.active_file(cx), Some("two.txt".into()));
    assert_eq!(harness.sent_active("two.txt"), 1);

    harness.act(cx, |pane, cx| pane.mark_viewed_and_next(None, cx));

    assert_eq!(
        harness.marked(),
        [UiMsg::MarkViewed(ReviewId(1), "two.txt".into(), true)]
    );
}

// AC 23
// GIVEN review(1, [two, a]) shown, lines 6 to 7 of two.rs selected
// WHEN move_change(true)
// THEN diff.selected_lines() is None
#[gpui_kit::test]
async fn a_motion_clears_the_selection(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    harness.show(cx, &review(1, vec![two(), a()]), &Settings::default());
    let diff = harness.diff(cx);
    cx.update(|cx| {
        diff.update(cx, |diff, cx| {
            diff.set_selected_lines(
                Some(DiffLineRange::new("two.rs", DiffSide::Modified, 6, 7)),
                cx,
            )
        })
    });
    harness.settle(cx);
    assert!(cx.read(|cx| diff.read(cx).selected_lines().is_some()));

    harness.change(cx, true);

    assert_eq!(cx.read(|cx| diff.read(cx).selected_lines()), None);
}

// AC 23a
// GIVEN review(1, [two, a, b]) with two.rs viewed, shown with hide_viewed
// WHEN move_change(true) three times, then move_line(false) forty times
// THEN no cursor after any step is in "two.rs"
// AND every visited cursor is in "src/a.rs" or "src/b.rs"
// AND two.rs is still collapsed
#[gpui_kit::test]
async fn motions_skip_a_hidden_viewed_file(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    let viewed_two = FileDiff {
        blob: "t1".into(),
        ..two()
    };
    let mut shown = review(1, vec![viewed_two, a(), b()]);
    shown.viewed = Arc::new(BTreeMap::from([(Arc::from("two.rs"), Arc::from("t1"))]));
    harness.show_with(cx, &shown, &Settings::default(), true);

    let mut visited = vec![harness.cursor(cx)];
    for _ in 0..3 {
        harness.change(cx, true);
        visited.push(harness.cursor(cx));
    }
    for _ in 0..40 {
        harness.line(cx, false);
        visited.push(harness.cursor(cx));
    }

    for cursor in &visited {
        let path = path_of(cursor);
        assert!(
            path == "src/a.rs" || path == "src/b.rs",
            "cursor in {path:?}"
        );
    }
    assert!(harness.collapsed(cx, "two.rs"));
}

// AC 24
// GIVEN review(1, [two, a, Cargo.lock, gen.js]) shown
// WHEN move_change(true) three times
// THEN the cursor is ("two.rs", Original, 20), ("src/a.rs", Original, 2), ("two.rs", Original, 5)
// WHEN move_change(false)
// THEN the cursor is ("src/a.rs", Original, 2)
#[gpui_kit::test]
async fn n_and_p_wrap_over_changes(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    harness.show(
        cx,
        &review(1, vec![two(), a(), l(), g()]),
        &Settings::default(),
    );

    for expected in [
        old_side("two.rs", 20),
        old_side("src/a.rs", 2),
        old_side("two.rs", 5),
    ] {
        harness.change(cx, true);

        assert_eq!(harness.cursor(cx), expected);
    }

    harness.change(cx, false);

    assert_eq!(harness.cursor(cx), old_side("src/a.rs", 2));
}

// AC 24a
// GIVEN src/a.rs, the generated gen.js and src/b.rs, all three expanded
// WHEN the review is shown, then move_change(true) three times
// THEN the cursor is in src/a.rs, src/b.rs, src/a.rs, src/b.rs: never in gen.js
#[gpui_kit::test]
async fn n_skips_an_expanded_generated_file(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    let settings = Settings {
        collapse_generated: false,
        ..Settings::default()
    };
    harness.show(cx, &review(1, vec![g(), a(), b()]), &settings);
    assert!(!harness.collapsed(cx, "gen.js"));

    let mut visited = vec![path_of(&harness.cursor(cx))];
    for _ in 0..3 {
        harness.change(cx, true);
        visited.push(path_of(&harness.cursor(cx)));
    }

    assert_eq!(visited, ["src/a.rs", "src/b.rs", "src/a.rs", "src/b.rs"]);
}

// AC 25
// GIVEN rs shown
// WHEN move_change(false)
// THEN the cursor is ("src/a.rs", Original, 2)
// Added 2026-12-22 (code review): the cursor starts one line lower, so a "p" that does nothing fails
#[gpui_kit::test]
async fn p_with_one_change_stays_on_it(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    harness.show(cx, &rs(), &Settings::default());
    harness.line(cx, true);
    harness.line(cx, true);
    assert_eq!(harness.cursor(cx), new_side("src/a.rs", 3));

    harness.change(cx, false);

    assert_eq!(harness.cursor(cx), old_side("src/a.rs", 2));
}

// AC 26
// GIVEN rs shown
// WHEN move_file(true) three times, then move_file(false)
// THEN after 1 Cargo.lock is open and the cursor is ("Cargo.lock", Original, 2)
// AND after 2 the cursor is ("gen.js", Original, 2)
// AND after 3 the cursor is ("src/a.rs", Original, 2)
// AND after 4 the cursor is ("gen.js", Original, 2)
#[gpui_kit::test]
async fn brackets_walk_files_and_open_folded_ones(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    harness.show(cx, &rs(), &Settings::default());

    harness.file(cx, true);

    assert!(!harness.collapsed(cx, "Cargo.lock"));
    assert_eq!(harness.cursor(cx), old_side("Cargo.lock", 2));

    harness.file(cx, true);

    assert_eq!(harness.cursor(cx), old_side("gen.js", 2));

    harness.file(cx, true);

    assert_eq!(harness.cursor(cx), old_side("src/a.rs", 2));

    harness.file(cx, false);

    assert_eq!(harness.cursor(cx), old_side("gen.js", 2));
}

// AC 26a
// GIVEN rs shown
// WHEN pane.jump("gen.js")
// THEN the cursor is ("gen.js", Original, 2)
#[gpui_kit::test]
async fn a_jump_moves_the_cursor(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    harness.show(cx, &rs(), &Settings::default());

    harness.act(cx, |pane, cx| pane.jump("gen.js", cx));

    assert_eq!(harness.cursor(cx), old_side("gen.js", 2));
}

// AC 27
// GIVEN review(1, [a, bin.dat (binary)]) shown
// WHEN move_file(true)
// THEN cursor() is the file "bin.dat"
// WHEN open_in_editor
// THEN the last event is OpenInEditor(ReviewId(1), "bin.dat", 1)
#[gpui_kit::test]
async fn a_binary_file_is_a_file_cursor_and_opens_at_line_one(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    harness.show(cx, &review(1, vec![a(), bin()]), &Settings::default());

    harness.file(cx, true);

    assert_eq!(harness.cursor(cx), Some(Cursor::File("bin.dat".into())));

    harness.open_editor(cx);

    assert_eq!(
        harness.last_event(),
        Some(UiMsg::OpenInEditor(ReviewId(1), "bin.dat".into(), 1))
    );
}

// AC 28, AC 29
// GIVEN an added file of 200 lines, big.txt
// WHEN move_line(true) sixty times
// THEN the cursor is ("big.txt", Modified, 61)
// AND the top line is between 21 and 61
// WHEN move_line(false) sixty times
// THEN the cursor is ("big.txt", Modified, 1)
// AND the top line is 1
#[gpui_kit::test]
async fn j_and_k_scroll_the_cursor_into_view(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    harness.show(
        cx,
        &review(1, vec![added("big.txt", 200)]),
        &Settings::default(),
    );

    for _ in 0..60 {
        harness.line(cx, true);
    }

    assert_eq!(harness.cursor(cx), new_side("big.txt", 61));
    let top = harness.top_line(cx, DiffSide::Modified);
    assert!((21..=61).contains(&top), "top line {top}");

    for _ in 0..60 {
        harness.line(cx, false);
    }

    assert_eq!(harness.cursor(cx), new_side("big.txt", 1));
    assert_eq!(harness.top_line(cx, DiffSide::Modified), 1);
}

// AC 29a
// GIVEN an added file of 200 lines after move_line(true) sixty times, its header pinned
// WHEN move_line(false) sixty times
// THEN after every step the cursor bar's top is at or below the bottom of the pinned header
// AND its bottom is at or above the pane's bottom
#[gpui_kit::test]
async fn k_keeps_the_cursor_below_the_pinned_header(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    harness.show(
        cx,
        &review(1, vec![added("big.txt", 200)]),
        &Settings::default(),
    );
    // the pinned copy is the same bar as the row, so its bottom is this far below its chevron
    let chevron = harness.all_labelled(cx, "Collapse big.txt")[0];
    let below_chevron = harness.bounds_of(cx, "file-header").bottom() - chevron.center().y;
    for _ in 0..60 {
        harness.line(cx, true);
    }
    assert!(harness.top_line(cx, DiffSide::Modified) > 1);

    for step in 1..=60 {
        harness.line(cx, false);

        let chevrons = harness.all_labelled(cx, "Collapse big.txt");
        let header_bottom = chevrons.last().unwrap().center().y + below_chevron;
        let bar = harness.bounds_of(cx, "cursor-bar");
        let pane_bottom = harness.bounds_of(cx, "review-body").bottom();
        assert!(
            bar.top() >= header_bottom - EDGE && bar.bottom() <= pane_bottom + EDGE,
            "step {step}: the bar spans {:?} to {:?}, the header ends at {header_bottom:?}, the pane at {pane_bottom:?}",
            bar.top(),
            bar.bottom()
        );
    }
}

// AC 29c
// GIVEN an added file of 200 lines after move_line(true) sixty times, so the cursor is near the bottom
// WHEN move_line(false) twenty times
// THEN after every step the top line is the same
// AND the cursor bar is one row higher
#[gpui_kit::test]
async fn k_moves_the_cursor_before_it_scrolls(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    harness.show(
        cx,
        &review(1, vec![added("big.txt", 200)]),
        &Settings::default(),
    );
    for _ in 0..60 {
        harness.line(cx, true);
    }
    let top = harness.top_line(cx, DiffSide::Modified);
    let mut bar = harness.bounds_of(cx, "cursor-bar").top();
    assert!(top > 1);

    for step in 1..=20 {
        harness.line(cx, false);

        assert_eq!(harness.top_line(cx, DiffSide::Modified), top, "step {step}");
        let next = harness.bounds_of(cx, "cursor-bar").top();
        assert!(
            next < bar,
            "step {step}: the bar went from {bar:?} to {next:?}"
        );
        bar = next;
    }
}

// AC 29b
// GIVEN a file with 40 removed lines and then 40 added ones, a removed line wheeled to the top
// WHEN a removed line in the middle of the pane is clicked and move_line(true)
// THEN the cursor is one line down and nothing scrolls
// WHEN an added line is wheeled to the top
// AND an added line in the middle of the pane is clicked and move_line(true)
// THEN the cursor is one line down and nothing scrolls
#[gpui_kit::test]
async fn j_inside_a_changed_block_does_not_scroll(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    harness.show(cx, &review(1, vec![blocks()]), &full_context());

    for side in [DiffSide::Original, DiffSide::Modified] {
        harness.wheel_until(cx, side, BLOCK_HEAD + BLOCK / 4);
        let clicked = harness.top_line(cx, side) + BELOW_TOP;
        let label = format!("Select {side:?} line {clicked}");
        harness.click_label(cx, &label);
        assert_eq!(harness.cursor(cx), line("blocks.rs", side, clicked));
        let before = harness.all_labelled(cx, &label);

        harness.line(cx, true);

        assert_eq!(harness.cursor(cx), line("blocks.rs", side, clicked + 1));
        assert_eq!(
            harness.all_labelled(cx, &label),
            before,
            "{side:?} scrolled"
        );
    }
}

// AC 30
// GIVEN far.txt, 200 lines with changes at 50 and 150, at context 999
// WHEN move_change(true)
// THEN the cursor is ("far.txt", Original, 150)
// AND the top line t has t <= 140 and 150 - t < 41
// Added 2026-12-22 (code review): the cursor bar is in the middle half of the pane
#[gpui_kit::test]
async fn n_centers_a_far_change(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    harness.show(
        cx,
        &review(1, vec![changes("far.txt", 200, &[50, 150])]),
        &full_context(),
    );

    harness.change(cx, true);

    assert_eq!(harness.cursor(cx), old_side("far.txt", 150));
    let top = harness.top_line(cx, DiffSide::Modified);
    assert!(top <= 140 && 150 - top < 41, "top line {top}");
    let bar = harness.bounds_of(cx, "cursor-bar").center().y;
    let body = harness.bounds_of(cx, "review-body");
    let quarter = body.size.height / 4.;
    assert!(
        bar > body.top() + quarter && bar < body.bottom() - quarter,
        "the bar is at {bar:?} in {body:?}"
    );
}

// AC 50
// GIVEN one.txt with 3 added lines, 30 viewed files, and last.txt with 60 added lines
// WHEN move_line(true) from line 3 of one.txt
// THEN the cursor is in last.txt, and its bar lies inside the pane, below the pinned header
// WHEN the review is shown afresh and move_change(true) goes from one.txt to last.txt
// THEN the same holds
#[gpui_kit::test]
async fn collapsed_files_between_two_changes_are_scrolled_past(cx: &mut TestAppContext) {
    let viewed = (0..30)
        .map(|ix| Arc::<str>::from(format!("m{ix:02}.txt")))
        .collect::<Vec<_>>();
    let mut files = vec![added("one.txt", 3)];
    files.extend(viewed.iter().map(|path| FileDiff {
        blob: "seen".into(),
        ..added(path, 3)
    }));
    files.push(added("last.txt", 60));
    let harness = open(cx, WIDE).await;

    for (id, by_change) in [(1, false), (2, true)] {
        let mut shown = review(id, files.clone());
        shown.viewed = Arc::new(
            viewed
                .iter()
                .map(|path| (path.clone(), Arc::from("seen")))
                .collect(),
        );
        harness.show(cx, &shown, &Settings::default());
        assert!(harness.collapsed(cx, "m00.txt"));

        if by_change {
            harness.change(cx, true);
        } else {
            for _ in 0..3 {
                harness.line(cx, true);
            }
        }

        assert_eq!(harness.cursor(cx), new_side("last.txt", 1));
        let bar = harness.bounds_of(cx, "cursor-bar");
        let body = harness.bounds_of(cx, "review-body");
        assert!(
            bar.top() >= body.top() && bar.bottom() <= body.bottom(),
            "by change: {by_change}, the bar spans {:?} to {:?}, the pane {:?} to {:?}",
            bar.top(),
            bar.bottom(),
            body.top(),
            body.bottom()
        );
    }
}

// AC 56
// GIVEN one.txt (30 added lines), three binary files and last.txt (60 added lines), all expanded
// WHEN move_line(true) goes to line 20 of last.txt, then move_line(false) back up to one.txt
// THEN after every step the bar lies inside the pane, below the pinned header
#[gpui_kit::test]
async fn the_cursor_stays_in_view_past_binary_files(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    let binary = |path: &str| FileDiff {
        new_path: path.into(),
        patch: bin().patch.replace("bin.dat", path).into(),
        ..bin()
    };
    let files = vec![
        added("one.txt", 30),
        binary("a.dat"),
        binary("b.dat"),
        binary("c.dat"),
        added("last.txt", 60),
    ];
    harness.show(cx, &review(1, files), &Settings::default());

    for (forward, end) in [(true, ("last.txt", 20)), (false, ("one.txt", 1))] {
        let end = new_side(end.0, end.1);
        for step in 1..=60 {
            if harness.cursor(cx) == end {
                break;
            }
            harness.line(cx, forward);
            let at = harness.cursor(cx);
            harness.assert_bar_in_view(cx, &format!("forward {forward}, step {step}, {at:?}"));
        }
        assert_eq!(harness.cursor(cx), end);
    }
}

// AC 56a
// GIVEN far.txt, 200 lines with changes at 5 and 190, its fold of 178 lines opened with a click
// WHEN move_change(true) goes to line 190, and move_change(false) back to line 5
// THEN the bar lies inside the pane each time
// WHEN move_line(true) goes to line 187, the first one below the opened fold
// THEN the same holds after every step
#[gpui_kit::test]
async fn the_cursor_stays_in_view_past_an_opened_fold(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    harness.show(
        cx,
        &review(1, vec![changes("far.txt", 200, &[5, 190])]),
        &Settings::default(),
    );
    harness.click_label(cx, "Expand 178 unchanged lines");
    assert!(!harness.has_label(cx, "Expand 178 unchanged lines"));

    for (forward, line) in [(true, 190), (false, 5)] {
        harness.change(cx, forward);

        assert_eq!(harness.cursor(cx), old_side("far.txt", line));
        harness.assert_bar_in_view(cx, &format!("change at {line}"));
    }
    for step in 1..=5 {
        harness.line(cx, true);

        harness.assert_bar_in_view(cx, &format!("step {step}"));
    }
}

// AC 66
// GIVEN far.txt, 300 lines with changes at 5 and 190, its fold of 178 lines opened with a click, last.txt below it
// AND the cursor on line 190, line 175 of the opened fold at the top
// WHEN move_line(true) goes on, three times
// THEN the view doesn't scroll, and the bar goes down each time
#[gpui_kit::test]
async fn j_below_an_opened_fold_does_not_scroll(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    let files = vec![changes("far.txt", 300, &[5, 190]), added("last.txt", 60)];
    harness.show(cx, &review(1, files), &Settings::default());
    harness.click_label(cx, "Expand 178 unchanged lines");
    harness.change(cx, true);
    harness.scroll_to(cx, "far.txt", 175);
    harness.assert_bar_in_view(cx, "before");
    let top = harness.top_line(cx, DiffSide::Modified);

    for step in 1..=3 {
        let bar = harness.bars(cx)[0].top();

        harness.line(cx, true);

        harness.assert_bar_in_view(cx, &format!("step {step}"));
        assert_eq!(harness.top_line(cx, DiffSide::Modified), top, "step {step}");
        assert!(harness.bars(cx)[0].top() > bar, "step {step}");
    }
}

// AC 67
// GIVEN far.txt, 200 lines with changes at 5 and 190, its fold of 178 lines opened with a click
// WHEN move_line(true), a frame and move_change(true) come so fast that the first check runs after the second motion
// THEN the bar lies inside the pane
#[gpui_kit::test]
async fn an_older_check_does_not_use_up_the_next_one(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    harness.show(
        cx,
        &review(1, vec![changes("far.txt", 200, &[5, 190])]),
        &Settings::default(),
    );
    harness.click_label(cx, "Expand 178 unchanged lines");

    cx.update_window(harness.window, |_, window, cx| {
        harness.pane.update(cx, |pane, cx| pane.move_line(true, cx));
        window.render_frame(cx);
        harness
            .pane
            .update(cx, |pane, cx| pane.move_change(true, cx));
    })
    .unwrap();

    assert_eq!(harness.cursor(cx), old_side("far.txt", 190));
    harness.assert_bar_in_view(cx, "after both");
}

// AC 68
// GIVEN blocks.rs with lines 11 to 70 changed, in split view, line 20 at the top and the cursor on the added line 35
// WHEN move_line(true) goes on, five times
// THEN the view doesn't scroll, and the bar goes down each time
// WHEN it goes on to line 80
// THEN after every step the bar lies inside the pane, and the top line grew by one at most
#[gpui_kit::test]
async fn j_in_split_view_scrolls_line_by_line(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    harness.show(cx, &review(1, vec![block(10, 60, 60)]), &full_context());
    harness.mode(cx, DiffMode::Split);
    harness.wheel_until(cx, DiffSide::Modified, 20);
    harness.click_label(cx, "Select Modified line 35");
    let mut top = harness.top_line(cx, DiffSide::Modified);

    for line in 36..=80 {
        let bar = harness.bars(cx)[0].top();

        harness.line(cx, true);

        assert_eq!(harness.cursor(cx), new_side("blocks.rs", line));
        harness.assert_bar_in_view(cx, &format!("line {line}"));
        let now = harness.top_line(cx, DiffSide::Modified);
        if line <= 40 {
            assert_eq!(now, top, "line {line}");
            assert!(harness.bars(cx)[0].top() > bar, "line {line}");
        }
        assert!(
            (top..=top + 1).contains(&now),
            "line {line}: {top} to {now}"
        );
        top = now;
    }
}

// AC 57
// GIVEN one.txt and two.txt, the view brought back to line 1 of one.txt with move_line
// WHEN the view switches to split and back
// THEN each time the header of one.txt is the top row, and the bar lies inside the pane
#[gpui_kit::test]
async fn a_switched_view_keeps_the_header_at_the_top(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    let files = vec![added("one.txt", 80), added("two.txt", 80)];
    harness.show(cx, &review(1, files), &Settings::default());
    for _ in 0..45 {
        harness.line(cx, true);
    }
    for _ in 0..45 {
        harness.line(cx, false);
    }
    assert_eq!(harness.cursor(cx), new_side("one.txt", 1));

    for mode in [DiffMode::Split, DiffMode::Unified] {
        harness.mode(cx, mode);

        harness.assert_bar_in_view(cx, &format!("{mode:?}"));
    }
}

// AC 57a
// GIVEN blocks.rs in unified view, its header pinned and the cursor on the first added line of a changed block
// WHEN the view switches to split and back
// THEN the bar lies inside the pane each time
#[gpui_kit::test]
async fn a_switched_view_keeps_the_cursor_in_view(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    harness.show(cx, &review(1, vec![blocks()]), &full_context());
    for _ in 0..BLOCK {
        harness.line(cx, true);
    }
    harness.assert_bar_in_view(cx, "before");

    for mode in [DiffMode::Split, DiffMode::Unified] {
        harness.mode(cx, mode);

        harness.assert_bar_in_view(cx, &format!("{mode:?}"));
    }
}

// AC 57a
// GIVEN blocks.rs with lines 41 and 42 changed, the cursor on line 43 below them, the removed line 42 at the top
// WHEN the view switches to split, where the two added lines no longer lie between them
// THEN the bar isn't under the pinned header
#[gpui_kit::test]
async fn a_switched_view_keeps_the_cursor_out_of_the_header(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    harness.show(cx, &review(1, vec![block(40, 2, 60)]), &full_context());
    for _ in 0..4 {
        harness.line(cx, true);
    }
    assert_eq!(harness.cursor(cx), new_side("blocks.rs", 43));
    harness.wheel_until(cx, DiffSide::Original, 42);
    harness.assert_bar_in_view(cx, "before");

    harness.mode(cx, DiffMode::Split);

    harness.assert_bar_in_view(cx, "split");
}

// AC 57
// GIVEN two.txt, the second file, with its header as the top row, the cursor on line 5
// WHEN the view switches to split and back
// THEN the bar is where it was each time: the header and the hunk heading are still above it
#[gpui_kit::test]
async fn a_switched_view_keeps_its_place_below_a_header(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    let files = vec![added("one.txt", 80), added("two.txt", 80)];
    harness.show(cx, &review(1, files), &Settings::default());
    harness.file(cx, true);
    for _ in 0..4 {
        harness.line(cx, true);
    }
    assert_eq!(harness.cursor(cx), new_side("two.txt", 5));
    let top = harness.bars(cx)[0].top();

    for mode in [DiffMode::Split, DiffMode::Unified] {
        harness.mode(cx, mode);
        harness.settle(cx);

        let bar = harness.bars(cx)[0].top();
        assert!((bar - top).abs() <= EDGE, "{mode:?}: {bar:?}, not {top:?}");
    }
}

// AC 56b
// GIVEN far.txt, 300 lines, the cursor on line 5
// WHEN the wheel turns by 1500 px before the frame after move_line(true)
// THEN the view stays where the wheel left it, with no bar in it
#[gpui_kit::test]
async fn the_wheel_wins_over_a_motion(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    harness.show(
        cx,
        &review(1, vec![long_file("far.txt", 300, 5)]),
        &full_context(),
    );
    let at = harness.bounds_of(cx, "review-body").center();

    cx.update_window(harness.window, |_, window, cx| {
        // a pointer move draws a frame
        window.pointer_move(at, None, cx);
        harness.pane.update(cx, |pane, cx| pane.move_line(true, cx));
        let wheel = ScrollEvent {
            position: at,
            delta: ScrollDelta::Pixels(point(px(0.), px(-1500.))),
            ..Default::default()
        };
        window.dispatch_event(wheel.to_platform_input(), cx);
    })
    .unwrap();
    for _ in 0..3 {
        harness.settle(cx);
    }

    assert!(harness.top_line(cx, DiffSide::Modified) > 50);
    assert!(!harness.has_cursor_bar(cx));
}

// AC 56b
// GIVEN far.txt, 200 lines with changes at 5 and 190, its fold of 178 lines opened with a click
// WHEN the mouse is pressed before the frame after move_change(true)
// THEN the view doesn't scroll once more under the press, so line 190 is not in it
#[gpui_kit::test]
async fn a_press_wins_over_a_motion(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    harness.show(
        cx,
        &review(1, vec![changes("far.txt", 200, &[5, 190])]),
        &Settings::default(),
    );
    harness.click_label(cx, "Expand 178 unchanged lines");
    let at = harness.bounds_of(cx, "review-body").center();

    cx.update_window(harness.window, |_, window, cx| {
        harness
            .pane
            .update(cx, |pane, cx| pane.move_change(true, cx));
        window.pointer_down(at, MouseButton::Left, cx);
    })
    .unwrap();
    for _ in 0..3 {
        harness.settle(cx);
    }

    assert_eq!(harness.cursor(cx), old_side("far.txt", 190));
    assert!(!harness.has_cursor_bar(cx));
}

// AC 58
// GIVEN one.txt, the binary bin.dat and last.txt
// WHEN move_file(true) goes to bin.dat
// THEN the bar is drawn inside its header, left of the name
// WHEN move_line(true) follows
// THEN the bar is on line 1 of last.txt, and no header has one
// Added 2026-12-23 (live test, AC 58b): the bar ends 3 px before the name
#[gpui_kit::test]
async fn a_cursor_on_a_file_is_drawn_in_its_header(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    let files = vec![added("one.txt", 3), bin(), added("last.txt", 60)];
    harness.show(cx, &review(1, files), &Settings::default());

    harness.file(cx, true);
    harness.settle(cx);

    assert_eq!(harness.cursor(cx), Some(Cursor::File("bin.dat".into())));
    let bars = harness.bars(cx);
    let header = harness.bounds_of(cx, "header-bin.dat");
    assert!(
        !bars.is_empty()
            && bars.iter().all(|bar| {
                bar.top() >= header.top() - EDGE
                    && bar.bottom() <= header.bottom() + EDGE
                    && bar.left() <= header.left()
                    && bar.size.width == px(2.)
            }),
        "bars at {bars:?}, the header at {header:?}"
    );
    assert_eq!(header.left() - bars[0].right(), px(3.));

    harness.line(cx, true);

    assert_eq!(harness.cursor(cx), new_side("last.txt", 1));
    harness.assert_bar_in_view(cx, "after the binary file");
}

// AC 58a
// GIVEN one.txt and last.txt, the cursor on line 2 of one.txt
// WHEN one.txt is collapsed with its chevron
// THEN the cursor is still line 2, and its bar is drawn in the header of one.txt
// WHEN it is expanded again
// THEN the one bar is on the line
#[gpui_kit::test]
async fn a_cursor_in_a_collapsed_file_is_drawn_in_its_header(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    let files = vec![added("one.txt", 3), added("last.txt", 60)];
    harness.show(cx, &review(1, files), &Settings::default());
    harness.line(cx, true);

    harness.click_label(cx, "Collapse one.txt");

    assert!(harness.collapsed(cx, "one.txt"));
    assert_eq!(harness.cursor(cx), new_side("one.txt", 2));
    let header = harness.bounds_of(cx, "header-one.txt");
    let bars = harness.bars(cx);
    assert!(
        !bars.is_empty()
            && bars
                .iter()
                .all(|bar| bar.top() >= header.top() - EDGE
                    && bar.bottom() <= header.bottom() + EDGE),
        "bars at {bars:?}, the header at {header:?}"
    );

    harness.click_label(cx, "Expand one.txt");

    let bars = harness.bars(cx);
    let header = harness.bounds_of(cx, "header-one.txt");
    assert_eq!(bars.len(), 1);
    assert!(bars[0].top() >= header.bottom() - EDGE);
}

// AC 63
// GIVEN Cargo.lock, which starts collapsed, and src/a.rs
// WHEN the review is shown
// THEN active_file() is "src/a.rs", where the cursor is, also after two more frames
// WHEN mark_viewed_and_next(None)
// THEN the mark goes to "src/a.rs"
#[gpui_kit::test]
async fn a_loaded_review_starts_in_the_cursors_file(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;

    harness.show(cx, &review(1, vec![l(), a(), b()]), &Settings::default());

    assert_eq!(harness.cursor(cx), old_side("src/a.rs", 2));
    assert_eq!(harness.active_file(cx), Some("src/a.rs".into()));
    harness.settle(cx);
    harness.settle(cx);
    assert_eq!(harness.active_file(cx), Some("src/a.rs".into()));

    harness.act(cx, |pane, cx| pane.mark_viewed_and_next(None, cx));

    assert_eq!(
        harness.marked(),
        [UiMsg::MarkViewed(ReviewId(1), "src/a.rs".into(), true)]
    );
}

// AC 64
// GIVEN an added file of 200 lines, big.txt, and where the bar is right after loading
// WHEN move_line(true) sixty times, then move_line(false) sixty times
// THEN the bar is where it was: the hunk heading above line 1 is in view again
#[gpui_kit::test]
async fn k_to_the_first_line_shows_the_heading_above_it(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    let shown = review(1, vec![added("big.txt", 200)]);
    harness.show(cx, &shown, &Settings::default());
    let start = harness.bounds_of(cx, "cursor-bar").top();

    for forward in [true, false] {
        for _ in 0..60 {
            harness.line(cx, forward);
        }
    }
    harness.settle(cx);

    let bar = harness.bounds_of(cx, "cursor-bar").top();
    assert!(
        (bar - start).abs() <= EDGE,
        "the bar is at {bar:?}, at first it was at {start:?}"
    );
}

// AC 65
// GIVEN src/a.rs, the viewed two.rs and src/b.rs, viewed files hidden
// WHEN move_file(true) twice
// THEN the cursor goes to src/b.rs and back to src/a.rs, two.rs stays collapsed, and no HideViewed is sent
// WHEN viewed files aren't hidden and move_file(true) goes on from src/a.rs
// THEN the cursor goes to two.rs
#[gpui_kit::test]
async fn the_file_keys_skip_hidden_viewed_files(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    let viewed_two = FileDiff {
        blob: "t1".into(),
        ..two()
    };
    let mut shown = review(1, vec![a(), viewed_two, b()]);
    shown.viewed = Arc::new(BTreeMap::from([(Arc::from("two.rs"), Arc::from("t1"))]));
    harness.show_with(cx, &shown, &Settings::default(), true);

    for expected in ["src/b.rs", "src/a.rs"] {
        harness.file(cx, true);

        assert_eq!(path_of(&harness.cursor(cx)), expected);
        assert!(harness.collapsed(cx, "two.rs"));
    }
    let sent = harness.events.borrow().clone();
    assert!(
        !sent
            .iter()
            .any(|event| matches!(event, UiMsg::HideViewed(_))),
        "{sent:?}"
    );

    harness.show_with(cx, &shown, &Settings::default(), false);
    harness.file(cx, true);

    assert_eq!(path_of(&harness.cursor(cx)), "two.rs");
}

// AC 30a
// GIVEN s.rs with one inserted line, at context 99, split view
// WHEN the line "Select Original line 2" is right-clicked and "Open in editor" is clicked
// THEN the last event is OpenInEditor(ReviewId(1), "s.rs", 3)
// WHEN "Select Original line 2" is clicked and move_line(true)
// THEN the cursor is ("s.rs", Modified, 4)
#[gpui_kit::test]
async fn a_split_left_cell_opens_the_new_line(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    harness.show(cx, &review(1, vec![ins()]), &context_99());
    harness.act(cx, |pane, cx| pane.ask_mode(DiffMode::Split, cx));
    harness.settle(cx);

    harness.right_click_label(cx, "Select Original line 2");
    harness.click_label(cx, "Open in editor");

    assert_eq!(
        harness.last_event(),
        Some(UiMsg::OpenInEditor(ReviewId(1), "s.rs".into(), 3))
    );

    harness.click_label(cx, "Select Original line 2");
    harness.line(cx, true);

    assert_eq!(harness.cursor(cx), new_side("s.rs", 4));
}

// AC 31
// GIVEN rs shown
// WHEN open_in_editor
// THEN the last event is OpenInEditor(ReviewId(1), "src/a.rs", 2)
#[gpui_kit::test]
async fn open_in_editor_sends_the_cursor_line(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    harness.show(cx, &rs(), &Settings::default());

    harness.open_editor(cx);

    assert_eq!(
        harness.last_event(),
        Some(UiMsg::OpenInEditor(ReviewId(1), "src/a.rs".into(), 2))
    );
}

// AC 32
// GIVEN rs shown
// THEN an element "cursor-bar" exists
#[gpui_kit::test]
async fn the_cursor_has_a_bar(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;

    harness.show(cx, &rs(), &Settings::default());

    assert!(harness.has_cursor_bar(cx));
}

// AC 32 (no cursor)
// GIVEN review(1, [Cargo.lock, gen.js]) shown, which has no cursor
// THEN no element "cursor-bar" exists
#[gpui_kit::test]
async fn no_cursor_no_bar(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;

    harness.show(cx, &review(1, vec![l(), g()]), &Settings::default());

    assert!(!harness.has_cursor_bar(cx));
}

// AC 33
// GIVEN lines.txt, 60 lines with line 30 changed, at context 99, scrolled to line 30
// WHEN "Select Modified line 31" is clicked
// THEN cursor() is the Modified line 31 of lines.txt
#[gpui_kit::test]
async fn a_click_on_a_line_sets_the_cursor(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    harness.show(
        cx,
        &review(1, vec![long_file("lines.txt", 60, 30)]),
        &context_99(),
    );
    harness.scroll_to(cx, "lines.txt", 30);

    harness.click_label(cx, "Select Modified line 31");

    assert_eq!(harness.cursor(cx), new_side("lines.txt", 31));
}

// AC 33
// GIVEN lines.txt, 60 lines with line 30 changed, the cursor on Original line 30
// WHEN the gap between line number and sign is clicked on the row of Modified line 31
// THEN cursor() is the Modified line 31 of lines.txt
#[gpui_kit::test]
async fn a_click_beside_the_line_number_sets_the_cursor(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    harness.show(
        cx,
        &review(1, vec![long_file("lines.txt", 60, 30)]),
        &context_99(),
    );
    harness.scroll_to(cx, "lines.txt", 30);
    let at = cx
        .update_window(harness.window, |_, window, _| {
            let lane = window.find("cursor-bar").bounds();
            let row = window.find_by_label("Select Modified line 31").bounds();
            Point::new(lane.left() + px(LANE_INSET), row.center().y)
        })
        .unwrap();

    cx.update_window(harness.window, |_, window, cx| {
        window.pointer_move(at, None, cx);
        window.pointer_down(at, MouseButton::Left, cx);
        window.pointer_up(at, MouseButton::Left, cx);
    })
    .unwrap();
    harness.settle(cx);

    assert_eq!(harness.cursor(cx), new_side("lines.txt", 31));
}

// AC 33a
// GIVEN lines.txt, 60 lines with line 30 changed, at the default context 3
// WHEN every "Select Modified line {N}" for N in 1..=60 is looked for
// THEN the found N are [27, 28, 29, 30, 31, 32, 33]
// AND they equal the Modified lines nav_lines marks shown
#[gpui_kit::test]
async fn nav_lines_shows_what_the_kit_shows(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    let lines = long_file("lines.txt", 60, 30);
    harness.show(cx, &review(1, vec![lines.clone()]), &Settings::default());
    let diff = harness.diff(cx);
    let min_collapsed = cx.read(|cx| diff.read(cx).min_collapsed_lines());

    let rendered: Vec<usize> = (1..=60)
        .filter(|n| harness.has_label(cx, &format!("Select Modified line {n}")))
        .collect();
    let shown: Vec<usize> = nav_lines(&"lines.txt".into(), &lines.patch, Some(3), min_collapsed)
        .iter()
        .filter(|line| line.shown && line.position.side() == DiffSide::Modified)
        .map(|line| line.position.line())
        .collect();

    assert_eq!(rendered, [27, 28, 29, 30, 31, 32, 33]);
    assert_eq!(shown, rendered);
}

// AC 34
// GIVEN lines.txt at context 99, scrolled to line 30
// WHEN "Select Modified line 30" is right-clicked and "Open in editor" is clicked
// THEN the last event is OpenInEditor(ReviewId(1), "lines.txt", 30)
// WHEN the header of lines.txt is right-clicked
// THEN the menu holds "Mark as viewed", "Open in editor", "Copy path" in that order
// Superseded 2026-12-23 (E11): the menu holds "Comment on file" first, then the same three in that order
// WHEN "Open in editor" is clicked
// THEN the last event is OpenInEditor(ReviewId(1), "lines.txt", 1)
#[gpui_kit::test]
async fn the_line_and_header_menus_open_in_the_editor(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    harness.show(
        cx,
        &review(1, vec![long_file("lines.txt", 60, 30)]),
        &context_99(),
    );
    harness.scroll_to(cx, "lines.txt", 30);

    harness.right_click_label(cx, "Select Modified line 30");
    harness.click_label(cx, "Open in editor");

    assert_eq!(
        harness.last_event(),
        Some(UiMsg::OpenInEditor(ReviewId(1), "lines.txt".into(), 30))
    );

    let diff = harness.diff(cx);
    cx.update(|cx| diff.update(cx, |diff, cx| diff.scroll_to_file("lines.txt", cx)));
    harness.settle(cx);
    harness.settle(cx);
    let header = cx
        .update_window(harness.window, |_, window, _| {
            window.find("file-header").bounds().center()
        })
        .unwrap();
    harness.right_click_at(cx, header);

    let comment = harness.label_y(cx, "Comment on file");
    let viewed = harness.label_y(cx, "Mark as viewed");
    let editor = harness.label_y(cx, "Open in editor");
    let copy = harness.label_y(cx, "Copy path");
    assert!(comment < viewed && viewed < editor && editor < copy);

    harness.click_label(cx, "Open in editor");

    assert_eq!(
        harness.last_event(),
        Some(UiMsg::OpenInEditor(ReviewId(1), "lines.txt".into(), 1))
    );
}

// AC 35
// GIVEN rs shown and move_line(true)
// WHEN rs is shown again with new Arcs
// THEN the cursor is ("src/a.rs", Modified, 2)
// WHEN review(1, [b]) is shown
// THEN the cursor is ("src/b.rs", Original, 2)
#[gpui_kit::test]
async fn a_reload_keeps_the_cursor_while_its_line_exists(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    harness.show(cx, &rs(), &Settings::default());
    harness.line(cx, true);

    harness.show(cx, &rs(), &Settings::default());

    assert_eq!(harness.cursor(cx), new_side("src/a.rs", 2));

    harness.show(cx, &review(1, vec![b()]), &Settings::default());

    assert_eq!(harness.cursor(cx), old_side("src/b.rs", 2));
}

// AC 36
// GIVEN rs shown and move_line(true)
// WHEN review(2, [a]) is shown
// THEN the cursor is ("src/a.rs", Original, 2)
#[gpui_kit::test]
async fn a_new_review_resets_the_cursor(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    harness.show(cx, &rs(), &Settings::default());
    harness.line(cx, true);

    harness.show(cx, &review(2, vec![a()]), &Settings::default());

    assert_eq!(harness.cursor(cx), old_side("src/a.rs", 2));
}

// AC 36b
// GIVEN rs shown and move_line(true)
// WHEN the selection is cleared and "Select Modified line 3" is clicked
// THEN the cursor is ("src/a.rs", Modified, 3)
#[gpui_kit::test]
async fn a_selected_line_becomes_the_cursor(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    harness.show(cx, &rs(), &Settings::default());
    harness.line(cx, true);
    let diff = harness.diff(cx);
    cx.update(|cx| diff.update(cx, |diff, cx| diff.set_selected_lines(None, cx)));

    harness.click_label(cx, "Select Modified line 3");

    assert_eq!(harness.cursor(cx), new_side("src/a.rs", 3));
}

// AC 69
// GIVEN a.txt and b.txt, the header of a.txt at the top, the cursor moved into b.txt
// WHEN the same review comes again without b.txt
// THEN active_file() is a.txt, the cursor's file
#[gpui_kit::test]
async fn a_dropped_file_does_not_stay_active(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    let files = vec![added("a.txt", 3), added("b.txt", 60)];
    harness.show(cx, &review(1, files), &Settings::default());
    for _ in 0..3 {
        harness.line(cx, true);
    }
    assert_eq!(harness.active_file(cx).as_deref(), Some("b.txt"));

    harness.show(
        cx,
        &review(1, vec![added("a.txt", 3)]),
        &Settings::default(),
    );

    assert_eq!(harness.cursor(cx), new_side("a.txt", 1));
    assert_eq!(harness.active_file(cx).as_deref(), Some("a.txt"));
}

// AC 70
// GIVEN one.txt with 3 lines and x.txt with 60, the cursor on line 60 of x.txt
// WHEN the same review comes again with 20 lines in x.txt
// THEN the cursor is on line 1 of x.txt, the first change of its own file
#[gpui_kit::test]
async fn a_cursor_whose_line_is_gone_stays_in_its_file(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    let files = |lines: usize| vec![added("one.txt", 3), added("x.txt", lines)];
    harness.show(cx, &review(1, files(60)), &Settings::default());
    harness.file(cx, true);
    for _ in 1..60 {
        harness.line(cx, true);
    }
    assert_eq!(harness.cursor(cx), new_side("x.txt", 60));

    harness.show(cx, &review(1, files(20)), &Settings::default());

    assert_eq!(harness.cursor(cx), new_side("x.txt", 1));
}

// AC 39a
// GIVEN a modified file with 40 removed lines and then 40 added ones
// WHEN the wheel puts a removed line in the middle of the block at the top
// AND the same files are shown again as new Arcs
// THEN top_visible_line(Original) is the same line as before, within one row
// WHEN the wheel puts an added line in the middle of the added block at the top
// AND the same files are shown again as new Arcs
// THEN top_visible_line(Modified) is the same line as before, within one row
#[gpui_kit::test]
async fn a_reload_keeps_the_top_line_inside_a_changed_block(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    let settings = full_context();
    harness.show(cx, &review(1, vec![blocks()]), &settings);

    for side in [DiffSide::Original, DiffSide::Modified] {
        harness.wheel_until(cx, side, BLOCK_HEAD + BLOCK / 2);
        let before = harness.top_line(cx, side);

        harness.show(cx, &review(1, vec![blocks()]), &settings);

        let after = harness.top_line(cx, side);
        assert!(
            before.abs_diff(after) <= 1,
            "{side:?} top {before} after {after}"
        );
    }
}
