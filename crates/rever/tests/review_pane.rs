#![allow(clippy::disallowed_methods)]

use std::{
    cell::RefCell,
    io,
    rc::Rc,
    sync::{Arc, Mutex},
};

use gpui_kit::base::test_support::texts;
use gpui_kit::component::diff::{
    DiffInlineUnit, DiffLinePosition, DiffLineRange, DiffMode, DiffSide,
};
use gpui_kit::test::{TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, ClipboardItem, Entity, Focusable as _, InputEvent as _,
    Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    ScrollDelta, ScrollEvent, TestAppContext, WindowBounds, WindowOptions, point, px, size,
};
use rever::review_pane::{Cursor, PaneEvent, ReviewPane, shown_mode};
use rever::workspace::apply_settings;
use rever_core::{
    DiffView, FileDiff, FileKind, FileStatus, Highlights, JobId, Listing, Load, Part, ProjectId,
    Review, ReviewId, Settings, Stored, Target, Theme, UiMsg,
};
use rever_ui::Metrics;
use tracing::Level;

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
const NARROW: f32 = 700.;
const CODE_X: f32 = 120.;
const HEIGHT: f32 = 900.;
const READY_ROUNDS: usize = 20;
const FULL_CONTEXT: u16 = 999;
const SENTINEL: &str = "sentinel";
const ABOVE_CLICKED: usize = 6;
const WHEEL_STEP: f32 = 10.;
const WHEEL_CAP: usize = 200;
const HALF_PANE: f32 = 500.;
const LONG_NAME_STEM: usize = 87;
const SHORT_NAME_STEM: usize = 40;
const FOLDER_PARTS: usize = 12;
const TOLERANCE: f32 = 1.;

struct Harness {
    window: AnyWindowHandle,
    pane: Entity<ReviewPane>,
    events: Rc<RefCell<Vec<UiMsg>>>,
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

    let harness = Harness {
        window,
        pane,
        events,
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

    fn begin(&self, cx: &mut TestAppContext, review: &Review, settings: &Settings, hide: bool) {
        cx.update_window(self.window, |_, window, cx| {
            self.pane.update(cx, |pane, cx| {
                pane.show(review, settings, hide, false, window, cx)
            });
        })
        .unwrap();
    }

    fn show(&self, cx: &mut TestAppContext, review: &Review, settings: &Settings) {
        self.show_hiding(cx, review, settings, false);
    }

    fn show_hiding(
        &self,
        cx: &mut TestAppContext,
        review: &Review,
        settings: &Settings,
        hide: bool,
    ) {
        self.begin(cx, review, settings, hide);
        self.wait_ready(cx);
    }

    fn wait_ready(&self, cx: &mut TestAppContext) {
        for _ in 0..READY_ROUNDS {
            cx.run_until_parked();
            if self.is_ready(cx) {
                break;
            }
        }
        assert!(self.is_ready(cx));
        self.settle(cx);
    }

    fn is_ready(&self, cx: &mut TestAppContext) -> bool {
        cx.read(|cx| self.pane.read(cx).is_ready())
    }

    fn diff(&self, cx: &mut TestAppContext) -> Entity<gpui_kit::component::diff::DiffState> {
        cx.read(|cx| self.pane.read(cx).diff().clone())
    }

    fn paths(&self, cx: &mut TestAppContext) -> Vec<String> {
        let diff = self.diff(cx);
        cx.read(|cx| {
            diff.read(cx)
                .files()
                .iter()
                .map(|file| file.path().to_string())
                .collect()
        })
    }

    fn languages(&self, cx: &mut TestAppContext) -> Vec<String> {
        let diff = self.diff(cx);
        cx.read(|cx| {
            diff.read(cx)
                .files()
                .iter()
                .map(|file| file.language().to_string())
                .collect()
        })
    }

    fn collapsed(&self, cx: &mut TestAppContext, path: &str) -> bool {
        let diff = self.diff(cx);
        cx.read(|cx| diff.read(cx).is_file_collapsed(path))
    }

    fn mode(&self, cx: &mut TestAppContext) -> (DiffMode, DiffMode) {
        let diff = self.diff(cx);
        cx.read(|cx| (self.pane.read(cx).mode(), diff.read(cx).mode()))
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

    // a real click: the pointer moves there first, and frames are drawn before the release
    fn slow_click_label(&self, cx: &mut TestAppContext, label: &str) {
        let at = cx
            .update_window(self.window, |_, window, _| {
                window.find_by_label(label).bounds().center()
            })
            .unwrap();
        for step in 0..3 {
            cx.update_window(self.window, |_, window, cx| match step {
                0 => window.pointer_move(at, None, cx),
                1 => window.pointer_down(at, MouseButton::Left, cx),
                _ => window.pointer_up(at, MouseButton::Left, cx),
            })
            .unwrap();
            self.settle(cx);
        }
    }

    fn seed_clipboard(&self, cx: &mut TestAppContext) {
        cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(SENTINEL.to_string())));
    }

    fn clipboard(&self, cx: &mut TestAppContext) -> String {
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .unwrap()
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

    fn hover_label(&self, cx: &mut TestAppContext, label: &str) {
        cx.update_window(self.window, |_, window, cx| {
            let center = window.find_by_label(label).bounds().center();
            window.pointer_move(center, None, cx);
        })
        .unwrap();
        self.settle(cx);
    }

    fn has_label(&self, cx: &mut TestAppContext, label: &str) -> bool {
        cx.update_window(self.window, |_, window, _| {
            window.try_find_by_label(label).is_some()
        })
        .unwrap()
    }

    fn resize(&self, cx: &mut TestAppContext, width: f32) {
        cx.simulate_window_resize(self.window, size(px(width), px(HEIGHT)));
        self.settle(cx);
        self.settle(cx);
    }

    // at the x of the fold chevrons: there a header opens the diff's menu, not its own
    fn chevron_column(&self, cx: &mut TestAppContext, y: Pixels) -> Point<Pixels> {
        cx.update_window(self.window, |_, window, _| {
            let chevron = window.find_by_label("Collapse lines.txt").bounds();
            point(chevron.center().x, y)
        })
        .unwrap()
    }

    fn rest_at(&self, cx: &mut TestAppContext, position: Point<Pixels>) {
        cx.update_window(self.window, |_, window, cx| {
            window.pointer_move(position, None, cx);
        })
        .unwrap();
        self.settle(cx);
    }

    fn label_under(
        &self,
        cx: &mut TestAppContext,
        position: Point<Pixels>,
        matches: impl Fn(&str) -> bool,
    ) -> bool {
        cx.update_window(self.window, |_, window, _| {
            window.elements().iter().any(|element| {
                let bounds = element.bounds();
                element.label().is_some_and(&matches)
                    && bounds.top() <= position.y
                    && position.y < bounds.bottom()
            })
        })
        .unwrap()
    }

    fn first_line_20(&self, cx: &mut TestAppContext) -> Point<Pixels> {
        cx.update_window(self.window, |_, window, _| {
            let elements = window.elements();
            let line = elements.iter().find(|element| {
                element.label().is_some_and(|label| {
                    label.starts_with("Select ") && label.ends_with(" line 20")
                })
            });
            line.unwrap().bounds().center()
        })
        .unwrap()
    }

    fn press(&self, cx: &mut TestAppContext, key: &str) {
        cx.update_window(self.window, |_, window, cx| window.press(key, cx))
            .unwrap();
        self.settle(cx);
        self.settle(cx);
    }

    fn on_code_line(&self, cx: &mut TestAppContext, position: Point<Pixels>) -> bool {
        self.label_under(cx, position, |label| {
            label.starts_with("Select ") && label.contains(" line ")
        })
    }

    // no pointer move: the pointer is where it last rested
    fn right_click_in_place(
        &self,
        cx: &mut TestAppContext,
        position: Point<Pixels>,
    ) -> (String, String) {
        cx.update_window(self.window, |_, window, cx| {
            window.pointer_down(position, MouseButton::Right, cx);
            window.pointer_up(position, MouseButton::Right, cx);
        })
        .unwrap();
        self.settle(cx);
        let diff = self.diff(cx);
        let selected = cx.update(|cx| diff.update(cx, |diff, cx| diff.selected_text(cx)));
        self.click_label(cx, "Copy");
        (selected, self.clipboard(cx))
    }

    fn events(&self) -> Vec<UiMsg> {
        self.events.borrow().clone()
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

fn l() -> FileDiff {
    file(
        "Cargo.lock",
        small_patch("Cargo.lock", " l1\n-l2\n+L2\n l3\n"),
        false,
        false,
    )
}

fn l_expanded() -> FileDiff {
    file(
        "Cargo.lock",
        "diff --git a/Cargo.lock b/Cargo.lock\nindex 1111111..2222222 100644\n--- a/Cargo.lock\n+++ b/Cargo.lock\n@@ -1,5 +1,5 @@\n l1\n-l2\n+L2\n l3\n l4\n l5\n".to_string(),
        true,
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

fn long_file(path: &str, total: usize, changed: usize) -> FileDiff {
    let mut patch = format!(
        "diff --git a/{path} b/{path}\nindex 1111111..2222222 100644\n--- a/{path}\n+++ b/{path}\n@@ -1,{total} +1,{total} @@\n"
    );
    for line in 1..=total {
        if line == changed {
            patch.push_str(&format!("-line {line}\n+LINE {line}\n"));
        } else {
            patch.push_str(&format!(" line {line}\n"));
        }
    }
    file(path, patch, true, false)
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

// GIVEN a ReviewPane in a 1400 by 900 window
// WHEN rs (src/a.rs, Cargo.lock folded, gen.js generated) is shown with Settings::default()
// THEN the pane is ready
// AND diff.files() paths are ["src/a.rs", "Cargo.lock", "gen.js"]
// AND src/a.rs is not collapsed, Cargo.lock and gen.js are collapsed
// AND diff.mode() is Unified, context_lines() is Some(3), inline_unit() is Some(Word)
#[gpui_kit::test]
async fn show_collapses_lockfiles_and_generated_files(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;

    harness.show(cx, &rs(), &Settings::default());

    assert!(harness.is_ready(cx));
    assert_eq!(harness.paths(cx), vec!["src/a.rs", "Cargo.lock", "gen.js"]);
    assert!(!harness.collapsed(cx, "src/a.rs"));
    assert!(harness.collapsed(cx, "Cargo.lock"));
    assert!(harness.collapsed(cx, "gen.js"));
    let diff = harness.diff(cx);
    cx.read(|cx| {
        let diff = diff.read(cx);
        assert_eq!(diff.mode(), DiffMode::Unified);
        assert_eq!(diff.context_lines(), Some(3));
        assert_eq!(diff.inline_unit(), Some(DiffInlineUnit::Word));
    });
}

// GIVEN a ReviewPane in a 1400 by 900 window
// WHEN rs is shown with collapse_generated off
// THEN gen.js is not collapsed
// AND Cargo.lock is collapsed
#[gpui_kit::test]
async fn collapse_generated_off_leaves_generated_open(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    let settings = Settings {
        collapse_generated: false,
        ..Settings::default()
    };

    harness.show(cx, &rs(), &settings);

    assert!(!harness.collapsed(cx, "gen.js"));
    assert!(harness.collapsed(cx, "Cargo.lock"));
}

// GIVEN a ReviewPane in a 1400 by 900 window
// WHEN rs is shown with diff_view Split and context_lines 5
// THEN diff.mode() is Split
// AND diff.context_lines() is Some(5)
#[gpui_kit::test]
async fn settings_pick_mode_and_context(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    let settings = Settings {
        diff_view: DiffView::Split,
        context_lines: 5,
        ..Settings::default()
    };

    harness.show(cx, &rs(), &settings);

    let diff = harness.diff(cx);
    cx.read(|cx| {
        assert_eq!(diff.read(cx).mode(), DiffMode::Split);
        assert_eq!(diff.read(cx).context_lines(), Some(5));
    });
}

// GIVEN a ReviewPane in a 1400 by 900 window
// AND rs, where each of the three files has one added and one removed line
// WHEN rs is shown
// THEN the labels "Unified" and "Split" exist
// AND the visible texts hold "+3" and "−3" (U+2212)
#[gpui_kit::test]
async fn toolbar_shows_totals_and_switch(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;

    harness.show(cx, &rs(), &Settings::default());

    assert!(harness.has_label(cx, "Unified"));
    assert!(harness.has_label(cx, "Split"));
    let shown = cx
        .update_window(harness.window, |_, window, _| {
            texts(window)
                .iter()
                .filter(|text| text.visible())
                .map(|text| text.text().to_string())
                .collect::<Vec<_>>()
        })
        .unwrap();
    assert!(shown.iter().any(|text| text == "+3"));
    assert!(shown.iter().any(|text| text == "\u{2212}3"));
}

// GIVEN rs shown in a ReviewPane
// WHEN "Expand Cargo.lock" is clicked
// THEN events is [UiMsg::ExpandFile(ReviewId(1), "Cargo.lock")]
// AND Cargo.lock is not collapsed
// WHEN "Collapse src/a.rs" and then "Expand src/a.rs" are clicked
// THEN no further event is emitted
#[gpui_kit::test]
async fn expanding_a_folded_file_asks_for_full_context(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    harness.show(cx, &rs(), &Settings::default());

    harness.click_label(cx, "Expand Cargo.lock");

    assert_eq!(
        harness.events(),
        vec![UiMsg::ExpandFile(ReviewId(1), "Cargo.lock".into())]
    );
    assert!(!harness.collapsed(cx, "Cargo.lock"));

    harness.click_label(cx, "Collapse src/a.rs");
    harness.click_label(cx, "Expand src/a.rs");

    assert_eq!(harness.events().len(), 1);
}

// GIVEN rs shown, "Expand Cargo.lock" clicked and "Collapse src/a.rs" clicked
// WHEN review(1, [A, L2, G]) is shown, a new Arc where L2 is Cargo.lock with full_context and a 5-line patch
// THEN the pane is ready
// AND src/a.rs is collapsed, Cargo.lock is not collapsed, gen.js is collapsed
// AND exactly one event was emitted
#[gpui_kit::test]
async fn reload_keeps_what_the_user_opened(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    harness.show(cx, &rs(), &Settings::default());
    harness.click_label(cx, "Expand Cargo.lock");
    harness.click_label(cx, "Collapse src/a.rs");

    harness.show(
        cx,
        &review(1, vec![a(), l_expanded(), g()]),
        &Settings::default(),
    );

    assert!(harness.is_ready(cx));
    assert!(harness.collapsed(cx, "src/a.rs"));
    assert!(!harness.collapsed(cx, "Cargo.lock"));
    assert!(harness.collapsed(cx, "gen.js"));
    assert_eq!(harness.events().len(), 1);
}

// GIVEN one file long.txt: a 200-line full-context patch with line 100 changed to LINE 100
// AND it is shown with room to scroll
// WHEN the diff scrolls to the modified line 150 and a frame renders
// AND review(1, <a new Arc of the same file>) is shown
// THEN top_visible_line(Modified) was Some before the reload
// AND it is the same position after the reload
#[gpui_kit::test]
async fn reload_keeps_the_scroll_position(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    let settings = Settings {
        context_lines: FULL_CONTEXT,
        ..Settings::default()
    };
    harness.show(
        cx,
        &review(1, vec![long_file("long.txt", 200, 100)]),
        &settings,
    );
    let diff = harness.diff(cx);
    cx.update(|cx| {
        diff.update(cx, |diff, cx| {
            diff.scroll_to_line(
                DiffLinePosition::new("long.txt", DiffSide::Modified, 150),
                cx,
            )
        })
    });
    harness.settle(cx);
    harness.settle(cx);
    let top = cx.read(|cx| diff.read(cx).top_visible_line(DiffSide::Modified));
    assert!(top.is_some());

    harness.show(
        cx,
        &review(1, vec![long_file("long.txt", 200, 100)]),
        &settings,
    );

    let diff = harness.diff(cx);
    harness.settle(cx);
    let top = top.unwrap();
    let after = cx
        .read(|cx| diff.read(cx).top_visible_line(DiffSide::Modified))
        .unwrap();
    assert_eq!(after.path(), top.path());
    assert!(
        after.line() <= top.line() && after.line() + 2 >= top.line(),
        "top {} after {}",
        top.line(),
        after.line()
    );
}

// GIVEN rs shown and "Collapse src/a.rs" clicked
// WHEN review(2, [A, L, G]) is shown
// THEN right after show returns, before parking, the pane is not ready
// AND once ready, src/a.rs is not collapsed
// AND Cargo.lock is collapsed
#[gpui_kit::test]
async fn a_new_review_starts_fresh(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    harness.show(cx, &rs(), &Settings::default());
    harness.click_label(cx, "Collapse src/a.rs");

    let fresh = review(2, vec![a(), l(), g()]);

    harness.begin(cx, &fresh, &Settings::default(), false);

    assert!(!harness.is_ready(cx));

    harness.wait_ready(cx);

    assert!(harness.is_ready(cx));
    assert!(!harness.collapsed(cx, "src/a.rs"));
    assert!(harness.collapsed(cx, "Cargo.lock"));
}

// GIVEN a ReviewPane in a 700 by 900 window
// WHEN rs is shown with diff_view Split
// THEN pane.mode() and diff.mode() are Unified
// WHEN the window is resized to 1400 wide
// THEN both are Split
// WHEN the window is resized back to 700 wide
// THEN both are Unified
#[gpui_kit::test]
async fn split_falls_back_while_narrow(cx: &mut TestAppContext) {
    let harness = open(cx, NARROW).await;
    let settings = Settings {
        diff_view: DiffView::Split,
        ..Settings::default()
    };

    harness.show(cx, &rs(), &settings);
    harness.settle(cx);
    harness.settle(cx);

    assert_eq!(harness.mode(cx), (DiffMode::Unified, DiffMode::Unified));

    harness.resize(cx, WIDE);

    assert_eq!(harness.mode(cx), (DiffMode::Split, DiffMode::Split));

    harness.resize(cx, NARROW);

    assert_eq!(harness.mode(cx), (DiffMode::Unified, DiffMode::Unified));
}

// GIVEN shown_mode
// WHEN asked Split at 759 px
// THEN it is Unified
// WHEN asked Split at 760 px
// THEN it is Split
// WHEN asked Unified at 2000 px
// THEN it is Unified
#[test]
fn shown_mode_table() {
    assert_eq!(shown_mode(DiffMode::Split, px(759.)), DiffMode::Unified);
    assert_eq!(shown_mode(DiffMode::Split, px(760.)), DiffMode::Split);
    assert_eq!(shown_mode(DiffMode::Unified, px(2000.)), DiffMode::Unified);
}

// GIVEN rs shown with Settings::default()
// WHEN ask_mode(Split) is called
// THEN diff.mode() is Split
// WHEN the same review is shown again with Settings::default()
// THEN diff.mode() is still Split
// WHEN it is shown with diff_view Split
// THEN diff.mode() is Split
// WHEN it is shown with diff_view Unified
// THEN diff.mode() is Unified
#[gpui_kit::test]
async fn diff_view_setting_applies_on_change_only(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    let rs = rs();
    harness.show(cx, &rs, &Settings::default());
    let split = Settings {
        diff_view: DiffView::Split,
        ..Settings::default()
    };
    let unified = Settings {
        diff_view: DiffView::Unified,
        ..Settings::default()
    };

    cx.update(|cx| {
        harness
            .pane
            .update(cx, |pane, cx| pane.ask_mode(DiffMode::Split, cx))
    });
    harness.settle(cx);
    harness.settle(cx);
    assert_eq!(harness.mode(cx).1, DiffMode::Split);

    harness.show(cx, &rs, &Settings::default());
    assert_eq!(harness.mode(cx).1, DiffMode::Split);

    harness.show(cx, &rs, &split);
    harness.settle(cx);
    assert_eq!(harness.mode(cx).1, DiffMode::Split);

    harness.show(cx, &rs, &unified);
    harness.settle(cx);
    assert_eq!(harness.mode(cx).1, DiffMode::Unified);
}

// GIVEN rs shown with Settings::default() and "Collapse src/a.rs" clicked
// WHEN the same Arc is shown with context_lines 5
// THEN diff.context_lines() is Some(5)
// AND the DiffState entity is the same one
// AND src/a.rs is still collapsed
#[gpui_kit::test]
async fn context_lines_setting_applies_at_once(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    let rs = rs();
    harness.show(cx, &rs, &Settings::default());
    harness.click_label(cx, "Collapse src/a.rs");
    let before = harness.diff(cx).entity_id();

    harness.show(
        cx,
        &rs,
        &Settings {
            context_lines: 5,
            ..Settings::default()
        },
    );

    let diff = harness.diff(cx);
    assert_eq!(cx.read(|cx| diff.read(cx).context_lines()), Some(5));
    assert_eq!(diff.entity_id(), before);
    assert!(harness.collapsed(cx, "src/a.rs"));
}

// GIVEN one file lines.txt: a 60-line full-context patch with line 30 changed to LINE 30
// AND it is shown with context_lines 99
// WHEN review-pane is hovered and right-clicked
// THEN the labels "Copy" and "Hide whitespace changes" exist
// Superseded 2026-12-23 (E11): THEN the labels "Comment", "Suggest change", "Copy" and "Hide whitespace changes" exist
// WHEN "Copy" is clicked
// THEN the clipboard holds one line of the new side plus exactly one trailing newline
// WHEN it is shown with hide_whitespace and review-pane is right-clicked again
// THEN the label "Show whitespace changes" exists
#[gpui_kit::test]
async fn right_click_copies_the_hovered_line(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    let review = review(1, vec![long_file("lines.txt", 60, 30)]);
    let settings = Settings {
        context_lines: 99,
        ..Settings::default()
    };
    harness.show(cx, &review, &settings);
    let diff = harness.diff(cx);
    harness.seed_clipboard(cx);
    cx.update(|cx| {
        diff.update(cx, |diff, cx| {
            diff.set_selected_lines(None, cx);
            diff.scroll_to_line(
                DiffLinePosition::new("lines.txt", DiffSide::Modified, 30 - ABOVE_CLICKED),
                cx,
            );
        })
    });
    harness.settle(cx);
    harness.settle(cx);

    harness.right_click_label(cx, "Select Modified line 30");

    assert!(harness.has_label(cx, "Comment"));
    assert!(harness.has_label(cx, "Suggest change"));
    assert!(harness.has_label(cx, "Copy"));
    assert!(harness.has_label(cx, "Hide whitespace changes"));

    harness.click_label(cx, "Copy");

    assert_eq!(harness.clipboard(cx), "LINE 30\n");

    cx.update(|cx| {
        diff.update(cx, |diff, cx| {
            diff.scroll_to_line(
                DiffLinePosition::new("lines.txt", DiffSide::Modified, 11 - ABOVE_CLICKED),
                cx,
            );
            diff.set_selected_lines(
                Some(DiffLineRange::new("lines.txt", DiffSide::Modified, 10, 12)),
                cx,
            );
        })
    });
    harness.settle(cx);
    harness.settle(cx);

    harness.right_click_label(cx, "Select Modified line 11");
    harness.click_label(cx, "Copy");

    assert_eq!(harness.clipboard(cx), "line 10\nline 11\nline 12\n");

    harness.show_hiding(cx, &review, &settings, true);
    cx.update(|cx| {
        diff.update(cx, |diff, cx| {
            diff.set_selected_lines(None, cx);
            diff.scroll_to_line(
                DiffLinePosition::new("lines.txt", DiffSide::Modified, 30 - ABOVE_CLICKED),
                cx,
            );
        })
    });
    harness.settle(cx);
    harness.settle(cx);

    harness.right_click_label(cx, "Select Modified line 30");

    assert!(harness.has_label(cx, "Show whitespace changes"));
}

// GIVEN a ReviewPane in a window with nothing focused
// WHEN rs is shown
// THEN the diff's focus handle is focused
#[gpui_kit::test]
async fn diff_takes_focus_when_shown(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;

    harness.show(cx, &rs(), &Settings::default());

    let diff = harness.diff(cx);
    let focused = cx
        .update_window(harness.window, |_, window, cx| {
            diff.focus_handle(cx).is_focused(window)
        })
        .unwrap();
    assert!(focused);
}

// GIVEN a ReviewPane in a 1400 by 900 window
// WHEN review(1, [A, BAD]) is shown, where BAD is bad.txt with the patch "not a patch"
// THEN the pane is ready
// AND diff.files() holds src/a.rs and no bad.txt
#[gpui_kit::test]
async fn unparsable_patch_is_left_out(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    let bad = file("bad.txt", "not a patch".to_string(), true, false);

    harness.show(cx, &review(1, vec![a(), bad]), &Settings::default());

    assert!(harness.is_ready(cx));
    let paths = harness.paths(cx);
    assert!(paths.contains(&"src/a.rs".to_string()));
    assert!(!paths.contains(&"bad.txt".to_string()));
}

// E7, AC 25
// GIVEN src/a.rs and fix.patch in one review
// WHEN the pane shows them
// THEN fix.patch is colored as a diff
// AND src/a.rs still as Rust
#[gpui_kit::test]
async fn patch_files_are_read_as_diffs(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    let patch = small_patch("fix.patch", " one\n-two\n+TWO\n three\n");

    harness.show(
        cx,
        &review(1, vec![file("fix.patch", patch, true, false), a()]),
        &Settings::default(),
    );

    assert!(harness.is_ready(cx));
    assert_eq!(harness.languages(cx), ["diff", "rust"]);
}

// AC 137
// GIVEN lines.txt shown with nothing selected
// WHEN the pointer moves from line 5 to line 6 below it, and line 6 is right-clicked
// THEN "Copy" is enabled and copies "line 6\n"
// WHEN the selection is cleared, the pointer moves from line 9 to line 8 above it, and line 8 is right-clicked
// THEN "Copy" copies "line 8\n"
// WHEN the selection is cleared, the pointer moves from line 1 to the header, and it is right-clicked there
// THEN "Copy" is disabled: a click on it leaves the clipboard alone
#[gpui_kit::test]
async fn copy_takes_the_line_the_pointer_moved_to(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    let settings = Settings {
        context_lines: 99,
        ..Settings::default()
    };
    harness.show(
        cx,
        &review(1, vec![long_file("lines.txt", 60, 30)]),
        &settings,
    );
    let diff = harness.diff(cx);
    let copied = |cx: &mut TestAppContext, from: &str, to: &str| {
        cx.update(|cx| diff.update(cx, |diff, cx| diff.set_selected_lines(None, cx)));
        harness.settle(cx);
        harness.seed_clipboard(cx);
        harness.hover_label(cx, from);
        harness.hover_label(cx, to);
        harness.right_click_label(cx, to);
        harness.click_label(cx, "Copy");
        harness.clipboard(cx)
    };

    let down = copied(cx, "Select Modified line 5", "Select Modified line 6");
    let up = copied(cx, "Select Modified line 9", "Select Modified line 8");
    let header = copied(cx, "Select Modified line 1", "Collapse lines.txt");

    assert_eq!(
        [down.as_str(), up.as_str(), header.as_str()],
        ["line 6\n", "line 8\n", SENTINEL]
    );
}

// AC 153
// GIVEN the pane shows review 1 with "src/a.rs", its diff focused
// WHEN review 2 with "Cargo.lock" is shown, and a frame is drawn before its patch is parsed
// THEN neither file's header is drawn
// AND once parsed "Cargo.lock" is drawn and its diff has the focus
#[gpui_kit::test]
async fn a_new_review_hides_the_old_diff_at_once(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    let shown = |cx: &mut TestAppContext, path: &str| {
        cx.update_window(harness.window, |_, window, _| {
            window.try_find(format!("viewed-{path}")).is_some()
        })
        .unwrap()
    };
    let focused = |cx: &mut TestAppContext| {
        let diff = harness.diff(cx);
        cx.update_window(harness.window, |_, window, cx| {
            diff.read(cx).focus_handle(cx).is_focused(window)
        })
        .unwrap()
    };
    let settings = Settings::default();
    harness.show(cx, &review(1, vec![a()]), &settings);
    let before = (shown(cx, "src/a.rs"), focused(cx));

    harness.begin(cx, &review(2, vec![l()]), &settings, false);
    cx.update_window(harness.window, |_, window, cx| window.render_frame(cx))
        .unwrap();
    let between = (shown(cx, "src/a.rs"), shown(cx, "Cargo.lock"));
    harness.wait_ready(cx);

    assert_eq!(before, (true, true));
    assert_eq!(between, (false, false));
    assert!(shown(cx, "Cargo.lock"));
    assert!(focused(cx));
}

async fn two_long_files(cx: &mut TestAppContext) -> Harness {
    let harness = open(cx, WIDE).await;
    let settings = Settings {
        context_lines: 99,
        ..Settings::default()
    };
    let files = vec![
        long_file("lines.txt", 60, 30),
        long_file("next.txt", 60, 30),
    ];
    harness.show(cx, &review(1, files), &settings);
    harness.seed_clipboard(cx);
    harness
}

// AC 155 (the wheel)
// GIVEN lines.txt and next.txt shown, the pointer resting on a code line of lines.txt
// WHEN the wheel brings the header of next.txt under it, the pointer not moved
// AND it is right-clicked there
// THEN nothing gets selected
// AND "Copy" is disabled: a click on it leaves the clipboard alone
#[gpui_kit::test]
async fn a_line_wheeled_away_from_the_pointer_is_not_copied(cx: &mut TestAppContext) {
    let harness = two_long_files(cx).await;
    let middle = cx
        .update_window(harness.window, |_, window, _| {
            window.find("review-body").bounds().center().y
        })
        .unwrap();
    let at = harness.chevron_column(cx, middle);
    harness.rest_at(cx, at);
    assert!(harness.on_code_line(cx, at));

    let header = |label: &str| label == "Collapse next.txt";
    for _ in 0..WHEEL_CAP {
        if harness.label_under(cx, at, header) {
            break;
        }
        cx.update_window(harness.window, |_, window, cx| {
            let wheel = ScrollEvent {
                position: at,
                delta: ScrollDelta::Pixels(point(px(0.), px(-WHEEL_STEP))),
                ..Default::default()
            };
            window.dispatch_event(wheel.to_platform_input(), cx);
        })
        .unwrap();
        harness.settle(cx);
    }
    assert!(harness.label_under(cx, at, header));

    let (selected, copied) = harness.right_click_in_place(cx, at);

    assert_eq!([selected.as_str(), copied.as_str()], ["", SENTINEL]);
}

// AC 155 (pagedown)
// GIVEN lines.txt and next.txt shown, the pointer resting on a code line of lines.txt
// WHEN pagedown brings the header of next.txt under it, the pointer not moved
// AND it is right-clicked there
// THEN nothing gets selected
// AND "Copy" is disabled: a click on it leaves the clipboard alone
#[gpui_kit::test]
async fn a_line_paged_away_from_the_pointer_is_not_copied(cx: &mut TestAppContext) {
    let harness = two_long_files(cx).await;
    let page_down = |cx: &mut TestAppContext| {
        cx.update_window(harness.window, |_, window, cx| window.press("pagedown", cx))
            .unwrap();
        harness.settle(cx);
        harness.settle(cx);
    };
    // a first pagedown finds where the header lands, then the diff goes back to the top
    page_down(cx);
    let landing = cx
        .update_window(harness.window, |_, window, _| {
            window
                .find_by_label("Collapse next.txt")
                .bounds()
                .center()
                .y
        })
        .unwrap();
    let diff = harness.diff(cx);
    cx.update(|cx| diff.update(cx, |diff, cx| diff.scroll_to_file("lines.txt", cx)));
    harness.settle(cx);
    harness.settle(cx);
    let at = harness.chevron_column(cx, landing);
    harness.rest_at(cx, at);
    assert!(harness.on_code_line(cx, at));

    page_down(cx);
    assert!(harness.label_under(cx, at, |label| label == "Collapse next.txt"));

    let (selected, copied) = harness.right_click_in_place(cx, at);

    assert_eq!([selected.as_str(), copied.as_str()], ["", SENTINEL]);
}

// where the pointer rests on line 20 of lines.txt, the short diff that follows has only empty space
async fn right_click_after_a_shorter_diff(cx: &mut TestAppContext, id: u64) -> (String, String) {
    let harness = two_long_files(cx).await;
    let at = harness.first_line_20(cx);
    harness.rest_at(cx, at);
    let patch = "diff --git a/lines.txt b/lines.txt\nindex 1111111..3333333 100644\n--- a/lines.txt\n+++ b/lines.txt\n@@ -18,5 +18,5 @@\n line 18\n line 19\n-line 20\n+LINE 20\n line 21\n line 22\n";
    let short = file("lines.txt", patch.to_string(), true, false);

    harness.show(cx, &review(id, vec![short]), &Settings::default());

    assert!(harness.has_label(cx, "Collapse lines.txt"));
    assert!(!harness.on_code_line(cx, at));
    harness.right_click_in_place(cx, at)
}

// AC 165 (another review)
// GIVEN the pointer resting on line 20 of lines.txt
// WHEN another review whose lines.txt is short is shown, and the empty space under the pointer is right-clicked
// THEN nothing gets selected
// AND "Copy" is disabled: a click on it leaves the clipboard alone
#[gpui_kit::test]
async fn another_review_forgets_the_hovered_line(cx: &mut TestAppContext) {
    let (selected, copied) = right_click_after_a_shorter_diff(cx, 2).await;

    assert_eq!([selected.as_str(), copied.as_str()], ["", SENTINEL]);
}

// AC 165 (a reload)
// GIVEN the pointer resting on line 20 of lines.txt
// WHEN the same review is reloaded with a short lines.txt, and the empty space under the pointer is right-clicked
// THEN nothing gets selected
// AND "Copy" is disabled: a click on it leaves the clipboard alone
#[gpui_kit::test]
async fn a_reload_forgets_the_hovered_line(cx: &mut TestAppContext) {
    let (selected, copied) = right_click_after_a_shorter_diff(cx, 1).await;

    assert_eq!([selected.as_str(), copied.as_str()], ["", SENTINEL]);
}

// E10, AC 47
// GIVEN the pointer resting on line 20 of lines.txt
// WHEN a key is pressed, and the line is right-clicked, the pointer not moved
// THEN "Copy" copies "line 20\n"
// WHEN the same is done again and "Open in editor" is clicked
// THEN the last event is OpenInEditor(ReviewId(1), "lines.txt", 20)
#[gpui_kit::test]
async fn a_right_click_after_a_key_is_about_the_line_under_the_pointer(cx: &mut TestAppContext) {
    let harness = two_long_files(cx).await;
    let at = harness.first_line_20(cx);
    harness.rest_at(cx, at);
    harness.press(cx, "shift");
    harness.press(cx, "escape");

    let (selected, copied) = harness.right_click_in_place(cx, at);

    assert_eq!(
        [selected.as_str(), copied.as_str()],
        ["line 20\n", "line 20\n"]
    );

    harness.press(cx, "escape");
    cx.update_window(harness.window, |_, window, cx| {
        window.pointer_down(at, MouseButton::Right, cx);
        window.pointer_up(at, MouseButton::Right, cx);
    })
    .unwrap();
    harness.settle(cx);
    harness.click_label(cx, "Open in editor");

    assert_eq!(
        harness.events().last(),
        Some(&UiMsg::OpenInEditor(ReviewId(1), "lines.txt".into(), 20))
    );
}

// E10, AC 48
// GIVEN ten files with folds, the pointer resting on a code line in the upper part of the pane
// WHEN pagedown brings a header, hunk or fold row under it, the pointer not moved
// AND it is right-clicked there
// THEN nothing gets selected
// AND "Copy" is disabled: a click on it leaves the clipboard alone
#[gpui_kit::test]
async fn a_line_paged_away_near_the_top_is_not_copied(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    let files = (0..10)
        .map(|ix| long_file(&format!("f{ix}.txt"), 60, 30))
        .collect();
    harness.show(cx, &review(1, files), &Settings::default());
    harness.seed_clipboard(cx);
    let body = cx
        .update_window(harness.window, |_, window, _| {
            window.find("review-body").bounds()
        })
        .unwrap();
    let rows = (15..75)
        .map(|step| point(body.center().x, body.top() + px(step as f32 * 4.)))
        .collect::<Vec<_>>();
    let before = rows
        .iter()
        .map(|&at| harness.on_code_line(cx, at))
        .collect::<Vec<_>>();
    harness.press(cx, "pagedown");
    let at = rows
        .iter()
        .zip(before)
        .find(|&(&at, code)| code && !harness.on_code_line(cx, at))
        .map(|(&at, _)| at)
        .unwrap();
    harness.press(cx, "pageup");
    harness.rest_at(cx, at);
    assert!(harness.on_code_line(cx, at));

    harness.press(cx, "pagedown");
    assert!(!harness.on_code_line(cx, at));

    let (selected, copied) = harness.right_click_in_place(cx, at);

    assert_eq!([selected.as_str(), copied.as_str()], ["", SENTINEL]);
}

// E10, AC 49
// GIVEN the cursor on line 3 of src/a.rs, the pointer resting on line 1
// WHEN shift-f10 is pressed
// THEN "Copy" copies "three\n"
// WHEN shift-f10 is pressed again and "Open in editor" is clicked
// THEN the last event is OpenInEditor(ReviewId(1), "src/a.rs", 3)
#[gpui_kit::test]
async fn a_menu_from_the_keyboard_is_about_the_cursors_line(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    harness.show(cx, &review(1, vec![a()]), &Settings::default());
    harness.seed_clipboard(cx);
    harness.hover_label(cx, "Select Modified line 1");
    for _ in 0..2 {
        cx.update(|cx| harness.pane.update(cx, |pane, cx| pane.move_line(true, cx)));
        harness.settle(cx);
    }

    harness.press(cx, "shift-f10");
    harness.click_label(cx, "Copy");
    let copied = harness.clipboard(cx);
    harness.press(cx, "shift-f10");
    harness.click_label(cx, "Open in editor");

    assert_eq!(copied, "three\n");
    assert_eq!(
        harness.events().last(),
        Some(&UiMsg::OpenInEditor(ReviewId(1), "src/a.rs".into(), 3))
    );
}

// E10, AC 52
// GIVEN review 2 with lines.txt and next.txt shown, its patches not parsed yet
// WHEN jump("next.txt") is called and the patches are parsed
// THEN next.txt is the active file, its header is at the top, and the cursor is in it
// WHEN the same happens with review 3, but review 4 is shown before the patches are parsed
// THEN lines.txt is the active file
#[gpui_kit::test]
async fn a_jump_before_the_diff_is_parsed_is_made_later(cx: &mut TestAppContext) {
    let harness = two_long_files(cx).await;
    let settings = Settings {
        context_lines: 99,
        ..Settings::default()
    };
    let files = || {
        vec![
            long_file("lines.txt", 60, 30),
            long_file("next.txt", 60, 30),
        ]
    };
    let jump = |cx: &mut TestAppContext| {
        assert!(!harness.is_ready(cx));
        harness
            .pane
            .update(cx, |pane, cx| pane.jump("next.txt", cx));
    };
    let active = |cx: &mut TestAppContext| {
        cx.read(|cx| harness.pane.read(cx).active_file().map(ToString::to_string))
    };

    harness.begin(cx, &review(2, files()), &settings, false);
    jump(cx);
    harness.wait_ready(cx);
    harness.settle(cx);

    assert_eq!(active(cx).as_deref(), Some("next.txt"));
    let (header, body) = cx
        .update_window(harness.window, |_, window, _| {
            let header = window.find_by_label("Collapse next.txt").bounds();
            (header, window.find("review-body").bounds())
        })
        .unwrap();
    assert!(header.center().y < body.top() + px(40.));
    let cursor = cx.read(|cx| harness.pane.read(cx).cursor().cloned());
    assert!(matches!(cursor, Some(Cursor::Line(line)) if line.path() == "next.txt"));

    harness.begin(cx, &review(3, files()), &settings, false);
    jump(cx);
    harness.begin(cx, &review(4, files()), &settings, false);
    harness.wait_ready(cx);
    harness.settle(cx);

    assert_eq!(active(cx).as_deref(), Some("lines.txt"));
}

// E10, AC 59
// GIVEN lines.txt, lines 4 to 9 selected with a click on number 4 and a Shift-click on number 9
// WHEN line 6 is right-clicked and "Copy" is clicked
// THEN the clipboard holds lines 4 to 9
// WHEN they are selected again, line 6 is right-clicked and "Open in editor" is clicked
// THEN OpenInEditor names line 4
// WHEN they are selected again, line 12, outside the selection, is right-clicked and "Copy" is clicked
// THEN the clipboard holds line 12
// Added 2026-12-23 (second review, AC 71)
// WHEN they are selected again and open_in_editor runs
// THEN OpenInEditor names line 4, and after move_line(true) line 10, the cursor's own
#[gpui_kit::test]
async fn the_line_menu_is_about_the_selection_it_was_opened_on(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    let settings = Settings {
        context_lines: 99,
        ..Settings::default()
    };
    let shown = review(1, vec![long_file("lines.txt", 60, 30)]);
    harness.show(cx, &shown, &settings);
    harness.seed_clipboard(cx);
    let number = |line: usize| format!("Select Modified line {line}");
    let at = |cx: &mut TestAppContext, line: usize| {
        cx.update_window(harness.window, |_, window, _| {
            window.find_by_label(&number(line)).bounds().center()
        })
        .unwrap()
    };
    let (first, last) = (at(cx, 4), at(cx, 9));
    let select = |cx: &mut TestAppContext| {
        cx.update_window(harness.window, |_, window, cx| {
            for (position, shift) in [(first, false), (last, true)] {
                let modifiers = Modifiers {
                    shift,
                    ..Modifiers::default()
                };
                window.dispatch_event(
                    MouseMoveEvent {
                        position,
                        pressed_button: None,
                        modifiers,
                    }
                    .to_platform_input(),
                    cx,
                );
                window.dispatch_event(
                    MouseDownEvent {
                        button: MouseButton::Left,
                        position,
                        modifiers,
                        click_count: 1,
                        first_mouse: false,
                    }
                    .to_platform_input(),
                    cx,
                );
                window.dispatch_event(
                    MouseUpEvent {
                        button: MouseButton::Left,
                        position,
                        modifiers,
                        click_count: 1,
                    }
                    .to_platform_input(),
                    cx,
                );
            }
        })
        .unwrap();
        harness.settle(cx);
    };
    select(cx);
    let lines = |from: usize, to: usize| {
        (from..=to)
            .map(|line| format!("line {line}\n"))
            .collect::<String>()
    };
    let selected = |cx: &mut TestAppContext| {
        let diff = harness.diff(cx);
        cx.update(|cx| diff.update(cx, |diff, cx| diff.selected_text(cx)))
    };
    assert_eq!(selected(cx), lines(4, 9));
    let row = (last.y - first.y) / 5.;
    let code = |line: usize| point(first.x + px(CODE_X), first.y + row * (line as f32 - 4.));

    harness.right_click_at(cx, code(6));
    harness.slow_click_label(cx, "Copy");

    assert_eq!(harness.clipboard(cx), lines(4, 9));

    select(cx);
    harness.right_click_at(cx, code(6));
    harness.slow_click_label(cx, "Open in editor");

    let opened = UiMsg::OpenInEditor(ReviewId(1), "lines.txt".into(), 4);
    assert_eq!(harness.events().last(), Some(&opened));

    select(cx);
    harness.right_click_at(cx, code(12));
    harness.slow_click_label(cx, "Copy");

    assert_eq!(harness.clipboard(cx), lines(12, 12));

    select(cx);
    for line in [4, 10] {
        cx.update(|cx| harness.pane.update(cx, |pane, cx| pane.open_in_editor(cx)));

        let opened = UiMsg::OpenInEditor(ReviewId(1), "lines.txt".into(), line);
        assert_eq!(harness.events().last(), Some(&opened));

        cx.update(|cx| harness.pane.update(cx, |pane, cx| pane.move_line(true, cx)));
        harness.settle(cx);
    }
}

// AC 156
// GIVEN review 1 shown with "src/a.rs" active
// WHEN review 2 is opened and, before its patch is parsed, v is pressed twice
// THEN nothing is marked, in either review
// Added 2026-12-22 (break-it run): review 2 holds "src/a.rs" too, and the pane says nothing while it parses
#[gpui_kit::test]
async fn v_marks_nothing_while_a_new_review_is_parsed(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    let settings = Settings::default();
    harness.show(cx, &review(1, vec![a()]), &settings);
    let active = cx.read(|cx| harness.pane.read(cx).active_file().cloned());
    assert_eq!(active.as_deref(), Some("src/a.rs"));

    let said = Rc::new(RefCell::new(Vec::new()));
    cx.update(|cx| {
        let said = said.clone();
        cx.subscribe(&harness.pane, move |_, event: &PaneEvent, _| {
            if let PaneEvent::Say(text) = event {
                said.borrow_mut().push(*text);
            }
        })
        .detach();
    });

    harness.begin(cx, &review(2, vec![a(), l()]), &settings, false);
    assert!(!harness.is_ready(cx));
    for _ in 0..2 {
        cx.update(|cx| {
            harness
                .pane
                .update(cx, |pane, cx| pane.mark_viewed_and_next(None, cx))
        });
    }
    harness.wait_ready(cx);

    assert_eq!(harness.events(), Vec::<UiMsg>::new());
    assert_eq!(*said.borrow(), Vec::<&str>::new());
}

fn drawn_text(harness: &Harness, cx: &mut TestAppContext, text: &str) -> gpui_kit::Bounds<Pixels> {
    cx.update_window(harness.window, |_, window, _| {
        texts(window)
            .iter()
            .find(|shown| shown.visible() && shown.text() == text)
            .map(|shown| shown.bounds())
            .unwrap_or_else(|| panic!("{text:?} is not drawn"))
    })
    .unwrap()
}

fn drawn_bounds(harness: &Harness, cx: &mut TestAppContext, id: &str) -> gpui_kit::Bounds<Pixels> {
    let id = id.to_string();
    cx.update_window(harness.window, |_, window, _| window.find(id).bounds())
        .unwrap()
}

// AC 161 (the name)
// GIVEN a changed file with a 90-character name in the folder "src", and "src/a.rs"
// WHEN the diff pane is 500 px wide
// THEN the long name is cut: narrower than in a wide pane, and it ends left of the viewed toggle
// AND the toggle lies inside the pane, as wide as in the header of "src/a.rs"
#[gpui_kit::test]
async fn a_long_name_in_a_header_is_cut_before_the_viewed_toggle(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    let name = format!("{}.rs", "n".repeat(LONG_NAME_STEM));
    assert_eq!(name.len(), 90);
    let path = format!("src/{name}");
    let long = file(
        &path,
        small_patch(&path, " one\n-two\n+TWO\n three\n"),
        true,
        false,
    );
    harness.show(cx, &review(1, vec![a(), long]), &Settings::default());
    let whole = drawn_text(&harness, cx, &name).size.width;

    harness.resize(cx, HALF_PANE);

    let pane = drawn_bounds(&harness, cx, "review-pane");
    let drawn = drawn_text(&harness, cx, &name);
    let toggle = drawn_bounds(&harness, cx, &format!("viewed-{path}"));
    let short = drawn_bounds(&harness, cx, "viewed-src/a.rs");
    assert!(pane.size.width <= px(HALF_PANE), "{pane:?}");
    assert!(
        toggle.left() >= pane.left() && toggle.right() <= pane.right(),
        "{toggle:?} {pane:?}"
    );
    assert!(
        (f32::from(toggle.size.width) - f32::from(short.size.width)).abs() <= TOLERANCE,
        "{toggle:?} {short:?}"
    );
    assert!(drawn.right() <= toggle.left(), "{drawn:?} {toggle:?}");
    assert!(drawn.size.width < whole, "{drawn:?} {whole:?}");
}

// AC 161 (the folder first)
// GIVEN a changed file whose 43-character name fits a 500 px pane alone, in a long folder
// WHEN the diff pane is 500 px wide
// THEN the name is whole: as wide as in a wide pane
// AND only the folder is cut, and it ends left of the viewed toggle
#[gpui_kit::test]
async fn a_header_cuts_the_folder_before_the_name(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    let name = format!("{}.rs", "n".repeat(SHORT_NAME_STEM));
    let folder = ["folder"; FOLDER_PARTS].join("/");
    let path = format!("{folder}/{name}");
    let deep = file(
        &path,
        small_patch(&path, " one\n-two\n+TWO\n three\n"),
        true,
        false,
    );
    harness.show(cx, &review(1, vec![deep]), &Settings::default());
    let whole_name = drawn_text(&harness, cx, &name).size.width;
    let whole_folder = drawn_text(&harness, cx, &folder).size.width;

    harness.resize(cx, HALF_PANE);

    let drawn_name = drawn_text(&harness, cx, &name);
    let drawn_folder = drawn_text(&harness, cx, &folder);
    let toggle = drawn_bounds(&harness, cx, &format!("viewed-{path}"));
    assert!(
        (f32::from(drawn_name.size.width) - f32::from(whole_name)).abs() <= TOLERANCE,
        "{drawn_name:?} {whole_name:?}"
    );
    assert!(
        drawn_folder.size.width < whole_folder,
        "{drawn_folder:?} {whole_folder:?}"
    );
    assert!(
        drawn_folder.right() <= toggle.left(),
        "{drawn_folder:?} {toggle:?}"
    );
    assert!(toggle.right() <= px(HALF_PANE), "{toggle:?}");
}

// E27 AC 38
// GIVEN a ReviewPane in a 1400 by 900 window
// WHEN rs (src/a.rs, Cargo.lock folded, gen.js generated) is shown with Settings::default()
// THEN the drawn "+3" and the drawn "a.rs" start within 1 px of each other
#[gpui_kit::test]
async fn the_totals_start_where_the_header_name_starts(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    harness.show(cx, &rs(), &Settings::default());

    let totals = drawn_text(&harness, cx, "+3");
    let name = drawn_text(&harness, cx, "a.rs");

    assert!(
        (f32::from(totals.left() - name.left())).abs() <= TOLERANCE,
        "{totals:?} {name:?}"
    );
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl Log {
    fn count(&self, cached: bool) -> usize {
        let text = String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned();
        let flag = format!("cached={cached}");
        text.lines()
            .filter(|line| line.contains("highlighted") && line.contains(&flag))
            .count()
    }

    fn clear(&self) {
        self.0.lock().unwrap().clear();
    }
}

impl io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

// E7, AC 12
// GIVEN a DEBUG log subscriber without ANSI as this thread's default
// AND one text colored twice through a Highlights of its own, then the log emptied
// WHEN the dark theme is applied and rs is shown, with src/a.rs collapsed by a click
// THEN 4 highlighted lines are cached=false and none cached=true
// WHEN rs is shown again, as a new Arc of equal files
// THEN 4 are cached=false and 4 cached=true
// WHEN the dark theme with ui_font_size 16 is applied
// THEN still 4 and 4
// WHEN the light theme with ui_font_size 16 is applied
// THEN 4 and 8
// AND the diff keeps its entity and src/a.rs stays collapsed
// WHEN review 2 with the same files is shown
// THEN 8 and 8
#[gpui_kit::test]
async fn a_review_is_colored_once(cx: &mut TestAppContext) {
    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(move || writer.clone())
        .with_ansi(false)
        .with_max_level(Level::DEBUG)
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let own = Highlights::default();
    own.highlight("rust", "fn main() {}");
    own.highlight("rust", "fn main() {}");
    // another test in this process may have switched the line off for this callsite
    tracing::callsite::rebuild_interest_cache();
    log.clear();

    let harness = open(cx, WIDE).await;
    let dark = Settings {
        theme: Theme::Dark,
        ..Settings::default()
    };
    cx.update(|cx| apply_settings(&dark, cx));
    harness.show(cx, &rs(), &dark);
    harness.click_label(cx, "Collapse src/a.rs");
    let counts = || (log.count(false), log.count(true));
    assert_eq!(counts(), (4, 0));

    harness.show(cx, &rs(), &dark);
    assert_eq!(counts(), (4, 4));

    let dark_large = Settings {
        theme: Theme::Dark,
        ui_font_size: 16,
        ..Settings::default()
    };
    cx.update(|cx| apply_settings(&dark_large, cx));
    harness.settle(cx);
    harness.settle(cx);
    assert_eq!(counts(), (4, 4));

    let diff = harness.diff(cx).entity_id();
    let light_large = Settings {
        theme: Theme::Light,
        ui_font_size: 16,
        ..Settings::default()
    };
    cx.update(|cx| apply_settings(&light_large, cx));
    harness.settle(cx);
    harness.settle(cx);
    assert_eq!(counts(), (4, 8));
    assert_eq!(harness.diff(cx).entity_id(), diff);
    assert!(harness.collapsed(cx, "src/a.rs"));

    harness.show(cx, &review(2, vec![a(), l(), g()]), &light_large);
    assert_eq!(counts(), (8, 8));
}

// AC 32i
// GIVEN the Staged view with src/a.rs, and a jump to Cargo.lock waiting for the Unstaged view
// WHEN the Staged view is shown once more, as a state sent before the switch does
// THEN the pane says nothing and src/a.rs stays active
// WHEN the Unstaged view arrives with both files
// THEN Cargo.lock is active
#[gpui_kit::test]
async fn a_waiting_jump_skips_a_state_of_the_old_view(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    let settings = Settings::default();
    let staged = Review {
        part: Part::Staged,
        ..review(1, vec![a()])
    };
    harness.show(cx, &staged, &settings);
    let said = Rc::new(RefCell::new(Vec::new()));
    cx.update(|cx| {
        let said = said.clone();
        cx.subscribe(&harness.pane, move |_, event: &PaneEvent, _| {
            if let PaneEvent::Say(text) = event {
                said.borrow_mut().push(*text);
            }
        })
        .detach();
        harness.pane.update(cx, |pane, cx| {
            pane.jump_when(Part::Unstaged, "Cargo.lock".into(), cx)
        });
    });
    let active = |cx: &mut TestAppContext| {
        cx.read(|cx| harness.pane.read(cx).active_file().map(ToString::to_string))
    };

    harness.show(cx, &staged, &settings);
    assert_eq!(*said.borrow(), Vec::<&str>::new());
    assert_eq!(active(cx).as_deref(), Some("src/a.rs"));

    let unstaged = Review {
        part: Part::Unstaged,
        ..review(1, vec![a(), l()])
    };
    harness.show(cx, &unstaged, &settings);
    assert_eq!(*said.borrow(), Vec::<&str>::new());
    assert_eq!(active(cx).as_deref(), Some("Cargo.lock"));
}

// AC 38i
// GIVEN the Staged view with src/a.rs
// WHEN the Unstaged view of the same review arrives with Cargo.lock and the generated gen.js too
// THEN both start collapsed, as on the first load, and src/a.rs stays open
#[gpui_kit::test]
async fn a_generated_file_starts_collapsed_after_a_view_switch(cx: &mut TestAppContext) {
    let harness = open(cx, WIDE).await;
    let settings = Settings::default();
    let staged = Review {
        part: Part::Staged,
        ..review(1, vec![a()])
    };
    harness.show(cx, &staged, &settings);

    let unstaged = Review {
        part: Part::Unstaged,
        ..review(1, vec![a(), l(), g()])
    };
    harness.show(cx, &unstaged, &settings);

    assert_eq!(
        ["src/a.rs", "Cargo.lock", "gen.js"].map(|path| harness.collapsed(cx, path)),
        [false, true, true]
    );
}
