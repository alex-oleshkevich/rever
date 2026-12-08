#![allow(clippy::disallowed_methods)]

use std::{cell::RefCell, rc::Rc, sync::Arc};

use gpui_kit::base::test_support::texts;
use gpui_kit::component::diff::{
    DiffInlineUnit, DiffLinePosition, DiffLineRange, DiffMode, DiffSide,
};
use gpui_kit::test::{TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, ClipboardItem, Entity, Focusable as _, MouseButton, Pixels,
    Point, TestAppContext, WindowBounds, WindowOptions, px, size,
};
use rever::review_pane::{ReviewPane, shown_mode};
use rever_core::{
    DiffView, FileDiff, FileKind, FileStatus, Load, ProjectId, Review, ReviewId, Settings, Target,
    UiMsg,
};
use rever_ui::Metrics;

const METRICS: Metrics = Metrics {
    title_bar: px(38.),
    status_bar: px(28.),
    panel_head: px(36.),
    control: px(26.),
    window_control_width: px(44.),
    window_min: size(px(800.), px(500.)),
    window_initial: size(px(1280.), px(800.)),
};

const WIDE: f32 = 1400.;
const NARROW: f32 = 700.;
const HEIGHT: f32 = 900.;
const READY_ROUNDS: usize = 20;
const FULL_CONTEXT: u16 = 999;
const SENTINEL: &str = "sentinel";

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
            self.pane
                .update(cx, |pane, cx| pane.show(review, settings, hide, window, cx));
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

    fn press(&self, cx: &mut TestAppContext, key: &str) {
        cx.update_window(self.window, |_, window, cx| window.press(key, cx))
            .unwrap();
        self.settle(cx);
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

    fn right_click_id(&self, cx: &mut TestAppContext, id: &'static str) {
        let position = cx
            .update_window(self.window, |_, window, _| {
                window.find(id).bounds().center()
            })
            .unwrap();
        self.right_click_at(cx, position);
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
        files: files.into_iter().map(Arc::new).collect(),
        commits: Arc::from([]),
        expanded: Arc::from([]),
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
// AND after the reload it is in the same file
// AND its line is at most the earlier line and at least two lines before it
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
// AND it is shown with context_lines 99 and the clipboard holds a sentinel
// WHEN the selection is cleared, the pointer hovers the row of new-side line 30 and right-clicks
// THEN the labels "Copy" and "Hide whitespace changes" exist
// WHEN "Copy" is clicked with the mouse
// THEN the clipboard is exactly "LINE 30\n"
// WHEN new-side lines 10 to 12 are selected, and the pointer right-clicks the row of line 11
// AND "Copy" is clicked
// THEN the clipboard is exactly "line 10\nline 11\nline 12\n"
// WHEN the clipboard holds the sentinel again and the file header row is right-clicked
// AND "Copy" is clicked
// THEN the clipboard still holds the sentinel
// WHEN it is shown with hide_whitespace and a row is right-clicked again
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
                DiffLinePosition::new("lines.txt", DiffSide::Modified, 30),
                cx,
            );
        })
    });
    harness.settle(cx);
    harness.settle(cx);

    harness.right_click_label(cx, "Select Modified line 30");

    assert!(harness.has_label(cx, "Copy"));
    assert!(harness.has_label(cx, "Hide whitespace changes"));

    harness.click_label(cx, "Copy");

    assert_eq!(harness.clipboard(cx), "LINE 30\n");

    cx.update(|cx| {
        diff.update(cx, |diff, cx| {
            diff.scroll_to_line(
                DiffLinePosition::new("lines.txt", DiffSide::Modified, 11),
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

    cx.update(|cx| {
        diff.update(cx, |diff, cx| {
            diff.set_selected_lines(None, cx);
            diff.scroll_to_file("lines.txt", cx);
        })
    });
    harness.seed_clipboard(cx);
    harness.settle(cx);
    harness.settle(cx);

    harness.right_click_id(cx, "file-header");
    harness.click_label(cx, "Copy");

    assert_eq!(harness.clipboard(cx), SENTINEL);

    harness.press(cx, "escape");
    harness.show_hiding(cx, &review, &settings, true);
    harness.right_click_id(cx, "file-header");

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
