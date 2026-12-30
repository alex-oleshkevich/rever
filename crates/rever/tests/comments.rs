use std::{cell::Cell, cell::RefCell, collections::BTreeMap, rc::Rc, sync::Arc};

use gpui_kit::base::test_support::texts;
use gpui_kit::component::diff::{DiffLinePosition, DiffLineRange, DiffMode, DiffSide, DiffState};
use gpui_kit::component::input::TextareaState;
use gpui_kit::test::{TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Bounds, ClipboardItem, ElementId, Entity, Focusable as _,
    MouseButton, Pixels, Point, ScrollDelta, TestAppContext, WindowBounds, WindowOptions, point,
    px, size,
};
use rever::drafts::{Place, place_drafts};
use rever::review_pane::{Cursor, PaneEvent, ReviewPane};
use rever::workspace::ToggleDiffMode;
use rever_core::{
    Anchor, Draft, DraftId, DraftInput, FileDiff, FileKind, FileStatus, JobId, LineRef, LineSide,
    Listing, Load, ProjectId, Review, ReviewId, Settings, Stored, Target, UiMsg,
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

const WIDTH: f32 = 1400.;
const HEIGHT: f32 = 900.;
const READY_ROUNDS: usize = 20;
const FRAMES: usize = 3;
const TAB_CAP: usize = 60;
const ENTERS: usize = 8;
const BIG_LINES: usize = 200;
const ALL_CONTEXT: u16 = 99;
const TOLERANCE: Pixels = px(1.);
const DRAFT: u64 = 4;
const DRAG_LINES: usize = 12;
const DRAG_MOVES: u8 = 4;
const PRESS_X: f32 = 1.;
const INSIDE_X: f32 = 9.;
const RELEASE_X: f32 = 25.;
const ABOVE_BUTTON: f32 = 30.;
const PIN_SCROLL: f32 = 300.;
const HEADER_DRAG: f32 = 40.;

#[derive(Clone, Debug, PartialEq)]
enum Note {
    Said(&'static str),
    Discarded(&'static str, UiMsg),
}

struct Harness {
    window: AnyWindowHandle,
    pane: Entity<ReviewPane>,
    events: Rc<RefCell<Vec<UiMsg>>>,
    notes: Rc<RefCell<Vec<Note>>>,
}

fn init(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        rever_ui::init(METRICS, cx);
        rever::workspace::apply_settings(&Settings::default(), cx);
        rever::workspace::bind_keys(cx);
    });
}

async fn new_window(cx: &mut TestAppContext) -> Harness {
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
    // an inactive window gives focus listeners empty paths
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();

    let events = Rc::new(RefCell::new(Vec::new()));
    cx.update(|cx| {
        let events = events.clone();
        cx.subscribe(&pane, move |_, event: &UiMsg, _| {
            events.borrow_mut().push(event.clone())
        })
        .detach();
    });
    let notes = Rc::new(RefCell::new(Vec::new()));
    cx.update(|cx| {
        let notes = notes.clone();
        cx.subscribe(&pane, move |_, event: &PaneEvent, _| {
            let note = match event {
                PaneEvent::Say(text) => Note::Said(text),
                PaneEvent::Discarded(label, message) => Note::Discarded(label, message.clone()),
                PaneEvent::Active(_) | PaneEvent::Change { .. } => return,
            };
            notes.borrow_mut().push(note)
        })
        .detach();
    });

    let harness = Harness {
        window,
        pane,
        events,
        notes,
    };
    harness.settle(cx);
    harness
}

async fn open(cx: &mut TestAppContext) -> Harness {
    init(cx);
    new_window(cx).await
}

async fn shown(cx: &mut TestAppContext, review: &Review, settings: &Settings) -> Harness {
    let harness = open(cx).await;
    harness.show(cx, review, settings);
    harness
}

impl Harness {
    fn settle(&self, cx: &mut TestAppContext) {
        cx.run_until_parked();
        cx.update_window(self.window, |_, window, cx| window.render_frame(cx))
            .unwrap();
    }

    fn frames(&self, cx: &mut TestAppContext) {
        for _ in 0..FRAMES {
            cx.run_until_parked();
            cx.update_window(self.window, |_, window, cx| {
                window.simulate_next_frame(cx);
                window.render_frame(cx);
            })
            .unwrap();
        }
    }

    fn show(&self, cx: &mut TestAppContext, review: &Review, settings: &Settings) {
        self.show_hiding(cx, review, settings, false);
    }

    fn show_hiding(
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

    // no forced frame after these: a missing redraw has to show
    fn show_drafts(&self, cx: &mut TestAppContext, review: &Review, drafts: &[Draft]) {
        let placed = place_drafts(&review.files, drafts);
        self.pane
            .update(cx, |pane, cx| pane.show_drafts(placed, cx));
        cx.run_until_parked();
    }

    fn comment(&self, cx: &mut TestAppContext, suggest: bool) {
        cx.update_window(self.window, |_, window, cx| {
            self.pane
                .update(cx, |pane, cx| pane.comment(suggest, window, cx));
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn keys(&self, cx: &mut TestAppContext, keys: &str) {
        cx.simulate_keystrokes(self.window, keys);
        cx.run_until_parked();
    }

    fn input(&self, cx: &mut TestAppContext, text: &str) {
        cx.update_window(self.window, |_, window, cx| window.input(text, cx))
            .unwrap();
        cx.run_until_parked();
    }

    fn down(&self, cx: &mut TestAppContext, times: usize) {
        for _ in 0..times {
            self.pane.update(cx, |pane, cx| pane.move_line(true, cx));
            self.settle(cx);
        }
    }

    fn thread(&self, cx: &mut TestAppContext, forward: bool) {
        self.pane
            .update(cx, |pane, cx| pane.move_thread(forward, cx));
        self.settle(cx);
    }

    fn cursor(&self, cx: &mut TestAppContext) -> Option<Cursor> {
        cx.read(|cx| self.pane.read(cx).cursor().cloned())
    }

    fn diff(&self, cx: &mut TestAppContext) -> Entity<DiffState> {
        cx.read(|cx| self.pane.read(cx).diff().clone())
    }

    fn mode(&self, cx: &mut TestAppContext) -> DiffMode {
        cx.read(|cx| self.pane.read(cx).mode())
    }

    fn collapsed(&self, cx: &mut TestAppContext, path: &str) -> bool {
        let diff = self.diff(cx);
        cx.read(|cx| diff.read(cx).is_file_collapsed(path))
    }

    fn diff_focused(&self, cx: &mut TestAppContext) -> bool {
        let diff = self.diff(cx);
        cx.update_window(self.window, |_, window, cx| {
            diff.focus_handle(cx).is_focused(window)
        })
        .unwrap()
    }

    fn composer(&self, cx: &mut TestAppContext) -> Option<Entity<TextareaState>> {
        cx.read(|cx| self.pane.read(cx).composer_text().cloned())
    }

    fn text(&self, cx: &mut TestAppContext) -> String {
        let text = self.composer(cx).expect("a composer");
        cx.read(|cx| text.read(cx).value().to_string())
    }

    fn text_focused(&self, cx: &mut TestAppContext) -> bool {
        let text = self.composer(cx).expect("a composer");
        cx.update_window(self.window, |_, window, cx| {
            text.read(cx).focus_handle(cx).is_focused(window)
        })
        .unwrap()
    }

    fn drawn(&self, cx: &mut TestAppContext, id: impl Into<ElementId>) -> bool {
        let id = id.into();
        cx.update_window(self.window, |_, window, _| window.try_find(id).is_some())
            .unwrap()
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

    fn has_label(&self, cx: &mut TestAppContext, label: &str) -> bool {
        cx.update_window(self.window, |_, window, _| {
            window.try_find_by_label(label).is_some()
        })
        .unwrap()
    }

    fn hover(&self, cx: &mut TestAppContext, label: &str) {
        let at = self.label_bounds(cx, label).center();
        cx.update_window(self.window, |_, window, cx| {
            window.pointer_move(at, None, cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn press_at(&self, cx: &mut TestAppContext, at: Point<Pixels>, button: MouseButton) {
        cx.update_window(self.window, |_, window, cx| {
            window.pointer_move(at, None, cx);
            window.pointer_down(at, button, cx);
            window.pointer_up(at, button, cx);
        })
        .unwrap();
        self.settle(cx);
    }

    fn click(&self, cx: &mut TestAppContext, label: &str) {
        let at = self.label_bounds(cx, label).center();
        self.press_at(cx, at, MouseButton::Left);
    }

    fn right_click(&self, cx: &mut TestAppContext, label: &str) {
        let at = self.label_bounds(cx, label).center();
        self.press_at(cx, at, MouseButton::Right);
    }

    fn right_click_header(&self, cx: &mut TestAppContext, id: &'static str) {
        let at = self.bounds(cx, id).center();
        self.press_at(cx, at, MouseButton::Right);
    }

    // x counts from the code column, which starts where the "+" ends
    fn code_point(&self, cx: &mut TestAppContext, line: usize, x: f32) -> Point<Pixels> {
        self.hover(cx, &new_line(line));
        let code = self.label_bounds(cx, &add_at(line)).right();
        point(
            code + px(x),
            self.label_bounds(cx, &new_line(line)).center().y,
        )
    }

    fn drag(&self, cx: &mut TestAppContext, from: Point<Pixels>, to: Point<Pixels>) {
        cx.update_window(self.window, |_, window, cx| {
            window.pointer_move(from, None, cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(self.window, |_, window, cx| {
            window.pointer_down(from, MouseButton::Left, cx);
        })
        .unwrap();
        cx.run_until_parked();
        for step in 1..=DRAG_MOVES {
            let part = f32::from(step) / f32::from(DRAG_MOVES);
            let at = point(
                from.x + (to.x - from.x) * part,
                from.y + (to.y - from.y) * part,
            );
            cx.update_window(self.window, |_, window, cx| {
                window.pointer_move(at, Some(MouseButton::Left), cx);
            })
            .unwrap();
            cx.run_until_parked();
        }
        cx.update_window(self.window, |_, window, cx| {
            window.pointer_up(to, MouseButton::Left, cx);
        })
        .unwrap();
        self.settle(cx);
    }

    fn marked(&self, cx: &mut TestAppContext) -> String {
        let diff = self.diff(cx);
        cx.read(|cx| diff.read(cx).selected_text(cx))
    }

    fn selected_path(&self, cx: &mut TestAppContext) -> Option<String> {
        let diff = self.diff(cx);
        cx.read(|cx| {
            let range = diff.read(cx).selected_lines();
            range.map(|range| range.path().to_string())
        })
    }

    fn click_id(&self, cx: &mut TestAppContext, id: impl Into<ElementId>) {
        let id = id.into();
        cx.update_window(self.window, |_, window, cx| window.click(id, cx))
            .unwrap();
        self.settle(cx);
    }

    fn tab_to(&self, cx: &mut TestAppContext, id: (&'static str, u64)) {
        for _ in 0..TAB_CAP {
            self.keys(cx, "tab");
            self.settle(cx);
            let focused = cx
                .update_window(self.window, |_, window, _| window.find(id).focused())
                .unwrap();
            if focused == Some(true) {
                return;
            }
        }
        panic!("Tab never reached {id:?}");
    }

    fn block_texts(&self, cx: &mut TestAppContext) -> Vec<String> {
        let block = ElementId::from(("draft-block", DRAFT));
        cx.update_window(self.window, |_, window, _| {
            texts(window)
                .iter()
                .filter(|text| text.visible() && text.path().contains(&block))
                .map(|text| text.text().to_string())
                .collect()
        })
        .unwrap()
    }

    fn assert_buttons_in_pane(&self, cx: &mut TestAppContext, note: &str) {
        let pane = self.bounds(cx, "review-pane");
        for id in ["add-comment", "cancel-comment"] {
            assert!(self.drawn(cx, id), "{note}: {id} is not drawn");
            let button = self.bounds(cx, id);
            assert!(
                button.top() >= pane.top() && button.bottom() <= pane.bottom(),
                "{note}: {id} spans {:?} to {:?}, the pane {:?} to {:?}",
                button.top(),
                button.bottom(),
                pane.top(),
                pane.bottom()
            );
        }
    }

    fn assert_between_lines(
        &self,
        cx: &mut TestAppContext,
        id: impl Into<ElementId>,
        above: usize,
    ) {
        self.settle(cx);
        let block = self.bounds(cx, id);
        let top = self.label_bounds(cx, &new_line(above));
        let bottom = self.label_bounds(cx, &new_line(above + 1));
        assert!(
            block.top() >= top.bottom() - TOLERANCE && block.bottom() <= bottom.top() + TOLERANCE,
            "the block spans {:?} to {:?}, the gap {:?} to {:?}",
            block.top(),
            block.bottom(),
            top.bottom(),
            bottom.top()
        );
    }

    fn events(&self) -> Vec<UiMsg> {
        self.events.borrow().clone()
    }

    fn notes(&self) -> Vec<Note> {
        self.notes.borrow().clone()
    }
}

fn new_line(line: usize) -> String {
    format!("Select Modified line {line}")
}

fn add_at(line: usize) -> String {
    format!("Add annotation to line {line}")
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

fn p_without_line_2() -> FileDiff {
    let hunk = "@@ -9,4 +9,4 @@\n nine\n ten\n eleven\n-twelve\n+TWELVE\n";
    file("src/a.rs", patch("src/a.rs", hunk), true)
}

fn lockfile() -> FileDiff {
    let hunk = "@@ -1,3 +1,3 @@\n l1\n-l2\n+L2\n l3\n";
    file("Cargo.lock", patch("Cargo.lock", hunk), false)
}

fn generated() -> FileDiff {
    let hunk = "@@ -1,3 +1,3 @@\n g1\n-g2\n+G2\n g3\n";
    FileDiff {
        generated: true,
        ..file("gen.js", patch("gen.js", hunk), false)
    }
}

fn added(path: &str, n: usize) -> FileDiff {
    let mut hunk = format!("@@ -0,0 +1,{n} @@\n");
    for line in 1..=n {
        hunk.push_str(&format!("+line {line}\n"));
    }
    file(path, patch(path, &hunk), true)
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

fn all_context() -> Settings {
    Settings {
        context_lines: ALL_CONTEXT,
        ..Settings::default()
    }
}

fn cursor_at(side: DiffSide, line: usize) -> Option<Cursor> {
    Some(Cursor::Line(DiffLinePosition::new("src/a.rs", side, line)))
}

fn old(line: u32) -> LineRef {
    LineRef {
        side: LineSide::Old,
        line,
    }
}

fn new(line: u32) -> LineRef {
    LineRef {
        side: LineSide::New,
        line,
    }
}

fn on_lines(start: LineRef, end: LineRef) -> Anchor {
    Anchor::Line {
        path: "src/a.rs".into(),
        start,
        end,
    }
}

fn save(draft_id: Option<u64>, anchor: Anchor, quote: &str, body: &str) -> UiMsg {
    UiMsg::SaveDraft(
        ReviewId(1),
        DraftInput {
            draft_id: draft_id.map(DraftId),
            anchor,
            quote: quote.into(),
            body: body.into(),
            at: None,
        },
    )
}

fn save_on_two(draft_id: Option<u64>, body: &str) -> UiMsg {
    save(draft_id, on_lines(new(2), new(2)), "+TWO", body)
}

fn draft(draft_id: u64, line: u32, quote: &str, body: &str) -> Draft {
    Draft {
        draft_id: DraftId(draft_id),
        anchor: on_lines(new(line), new(line)),
        quote: quote.into(),
        body: body.into(),
        sent: None,
        at: None,
        outdated: false,
    }
}

async fn composing(cx: &mut TestAppContext) -> Harness {
    let harness = shown(cx, &review(1, vec![p()]), &Settings::default()).await;
    harness.down(cx, 1);
    assert_eq!(harness.cursor(cx), cursor_at(DiffSide::Modified, 2));
    harness.comment(cx, false);
    harness
}

async fn with_draft(cx: &mut TestAppContext, shown_draft: Draft) -> (Harness, Review) {
    let review = review(1, vec![p()]);
    let harness = shown(cx, &review, &Settings::default()).await;
    harness.show_drafts(cx, &review, &[shown_draft]);
    (harness, review)
}

// AC 38
// GIVEN P shown, the cursor on new 2
// WHEN c
// THEN composer_text() is Some and the text has the focus
// AND "add-comment" and "cancel-comment" exist
#[gpui_kit::test]
async fn c_opens_a_focused_composer(cx: &mut TestAppContext) {
    let harness = shown(cx, &review(1, vec![p()]), &Settings::default()).await;
    harness.down(cx, 1);
    assert_eq!(harness.cursor(cx), cursor_at(DiffSide::Modified, 2));
    assert!(harness.composer(cx).is_none());
    assert!(!harness.drawn(cx, "add-comment"));

    harness.comment(cx, false);

    assert!(harness.composer(cx).is_some());
    assert!(harness.text_focused(cx));
    assert!(harness.drawn(cx, "add-comment"));
    assert!(harness.drawn(cx, "cancel-comment"));
}

// AC 38a
// GIVEN P and a folded Cargo.lock shown with stored Loading
// WHEN c, s, the pointer on new 3, and the line and header menus are used
// THEN no composer opens and nothing is emitted
// AND there is no "Add annotation to line 3"
// AND "Comment", "Suggest change" and "Comment on file" are disabled
// WHEN the same review is shown with stored Loaded and c
// THEN the composer opens
// Added 2026-12-23 (review 1): a disabled row leaves the menu open, an enabled one closes it
#[gpui_kit::test]
async fn nothing_opens_before_the_state_file_is_read(cx: &mut TestAppContext) {
    let loaded = review(1, vec![p(), lockfile()]);
    let loading = Review {
        stored: Stored::Loading,
        ..loaded.clone()
    };
    let harness = shown(cx, &loading, &all_context()).await;
    harness.down(cx, 1);

    harness.comment(cx, false);
    assert!(harness.composer(cx).is_none(), "c");
    harness.comment(cx, true);
    assert!(harness.composer(cx).is_none(), "s");

    harness.hover(cx, &new_line(3));
    assert!(!harness.has_label(cx, &add_at(3)));

    for row in ["Comment", "Suggest change"] {
        harness.right_click(cx, &new_line(3));
        harness.click(cx, row);
        assert!(harness.has_label(cx, "Copy"), "{row} closed the menu");
        assert!(harness.composer(cx).is_none(), "{row}");
        harness.keys(cx, "escape");
        harness.settle(cx);
        assert!(!harness.has_label(cx, "Copy"));
    }
    harness.right_click_header(cx, "header-Cargo.lock");
    harness.click(cx, "Comment on file");
    assert!(harness.has_label(cx, "Copy path"), "the menu closed");
    assert!(harness.composer(cx).is_none(), "Comment on file");
    harness.keys(cx, "escape");
    harness.settle(cx);

    assert_eq!(harness.events(), Vec::<UiMsg>::new());
    assert_eq!(harness.notes(), Vec::<Note>::new());

    harness.show(cx, &loaded, &all_context());
    harness.comment(cx, false);

    assert!(harness.composer(cx).is_some());
    harness.hover(cx, &new_line(2));
    harness.hover(cx, &new_line(3));
    assert!(harness.has_label(cx, &add_at(3)));

    harness.right_click_header(cx, "header-Cargo.lock");
    harness.click(cx, "Comment on file");
    assert!(!harness.has_label(cx, "Copy path"));
}

// AC 38b
// GIVEN big.txt with 200 added lines, the lowest line wholly inside the pane clicked
// WHEN c, then enter 8 times
// THEN "add-comment" and "cancel-comment" lie inside "review-pane" every time
// WHEN in a fresh pane "+" is clicked on that line
// THEN both lie inside "review-pane"
#[gpui_kit::test]
async fn a_composer_opened_low_scrolls_into_view(cx: &mut TestAppContext) {
    let big = review(1, vec![added("big.txt", BIG_LINES)]);
    let harness = shown(cx, &big, &Settings::default()).await;
    let pane = harness.bounds(cx, "review-pane");
    let lowest = cx
        .update_window(harness.window, |_, window, _| {
            window
                .elements()
                .iter()
                .filter(|element| element.bounds().bottom() <= pane.bottom())
                .filter_map(|element| {
                    element
                        .label()?
                        .strip_prefix("Select Modified line ")?
                        .parse::<usize>()
                        .ok()
                })
                .max()
        })
        .unwrap()
        .unwrap();
    harness.click(cx, &new_line(lowest));
    assert!(!harness.drawn(cx, "add-comment"));

    harness.comment(cx, false);
    harness.frames(cx);

    harness.assert_buttons_in_pane(cx, "opened with c");
    for enter in 1..=ENTERS {
        harness.keys(cx, "enter");
        harness.assert_buttons_in_pane(cx, &format!("enter {enter}"));
    }

    let fresh = new_window(cx).await;
    fresh.show(cx, &big, &Settings::default());
    fresh.hover(cx, &new_line(lowest));
    fresh.click(cx, &add_at(lowest));
    fresh.frames(cx);

    fresh.assert_buttons_in_pane(cx, "opened with +");
}

// AC 39
// GIVEN a composer on new 2
// WHEN "Why?" is typed and secondary-enter pressed
// THEN the last event is SaveDraft(1, {None, new 2, "+TWO", "Why?"})
// AND the composer is gone and the diff has the focus
#[gpui_kit::test]
async fn secondary_enter_saves_the_draft(cx: &mut TestAppContext) {
    let harness = composing(cx).await;
    harness.input(cx, "Why?");
    assert_eq!(harness.events(), Vec::<UiMsg>::new());
    assert!(!harness.diff_focused(cx));

    harness.keys(cx, "secondary-enter");

    assert_eq!(harness.events().last(), Some(&save_on_two(None, "Why?")));
    assert!(harness.composer(cx).is_none());
    assert!(!harness.drawn(cx, "add-comment"));
    assert!(harness.diff_focused(cx));
}

// AC 40
// GIVEN a composer with "a"
// WHEN enter
// THEN the text holds "\n"
// AND there is no event
#[gpui_kit::test]
async fn enter_adds_a_newline(cx: &mut TestAppContext) {
    let harness = composing(cx).await;
    harness.input(cx, "a");
    assert_eq!(harness.text(cx), "a");

    harness.keys(cx, "enter");

    assert!(harness.text(cx).contains('\n'), "{:?}", harness.text(cx));
    assert_eq!(harness.events(), Vec::<UiMsg>::new());
    assert_eq!(harness.notes(), Vec::<Note>::new());
}

// AC 41
// GIVEN a composer on new 2 with "Why?"
// WHEN escape
// THEN the composer is gone and the diff has the focus
// AND Discarded("Comment discarded", SaveDraft(1, {None, new 2, "+TWO", "Why?"}))
#[gpui_kit::test]
async fn escape_offers_the_discarded_text_back(cx: &mut TestAppContext) {
    let harness = composing(cx).await;
    harness.input(cx, "Why?");

    harness.keys(cx, "escape");

    assert!(harness.composer(cx).is_none());
    assert!(!harness.drawn(cx, "add-comment"));
    assert!(harness.diff_focused(cx));
    assert_eq!(
        harness.notes(),
        vec![Note::Discarded(
            "Comment discarded",
            save_on_two(None, "Why?")
        )]
    );
    assert_eq!(harness.events(), Vec::<UiMsg>::new());
}

// AC 42
// GIVEN a composer with a blank text
// WHEN escape
// THEN the composer is gone
// AND there are no events
#[gpui_kit::test]
async fn escape_on_a_blank_composer_says_nothing(cx: &mut TestAppContext) {
    let harness = composing(cx).await;
    assert!(harness.drawn(cx, "add-comment"));

    harness.keys(cx, "escape");

    assert!(harness.composer(cx).is_none());
    assert!(!harness.drawn(cx, "add-comment"));
    assert_eq!(harness.events(), Vec::<UiMsg>::new());
    assert_eq!(harness.notes(), Vec::<Note>::new());
}

// AC 43
// GIVEN the cursor on new 2
// WHEN s
// THEN the text is "```suggestion\nTWO\n```"
#[gpui_kit::test]
async fn s_opens_with_a_suggestion(cx: &mut TestAppContext) {
    let harness = shown(cx, &review(1, vec![p()]), &Settings::default()).await;
    harness.down(cx, 1);
    assert_eq!(harness.cursor(cx), cursor_at(DiffSide::Modified, 2));

    harness.comment(cx, true);

    assert_eq!(harness.text(cx), "```suggestion\nTWO\n```");
}

// AC 44
// GIVEN the rows old 2 to new 3 selected
// WHEN c, "x" and save
// THEN the anchor is old 2 to new 3
// AND the composer, and then the draft's block, sit under new line 3
#[gpui_kit::test]
async fn a_range_is_commented_under_its_last_line(cx: &mut TestAppContext) {
    let review = review(1, vec![p()]);
    let harness = shown(cx, &review, &Settings::default()).await;
    let diff = harness.diff(cx);
    cx.update(|cx| {
        diff.update(cx, |diff, cx| {
            let range = DiffLineRange::new("src/a.rs", DiffSide::Original, 2, 3)
                .with_end_side(DiffSide::Modified);
            diff.set_selected_lines(Some(range), cx);
        })
    });
    harness.settle(cx);

    harness.comment(cx, false);

    harness.assert_between_lines(cx, "add-comment", 3);

    harness.input(cx, "x");
    harness.keys(cx, "secondary-enter");

    let anchor = on_lines(old(2), new(3));
    let quote = "-two\n+TWO\n three";
    assert_eq!(
        harness.events(),
        vec![save(None, anchor.clone(), quote, "x")]
    );

    let saved = Draft {
        draft_id: DraftId(DRAFT),
        anchor,
        quote: quote.into(),
        body: "x".into(),
        sent: None,
        at: None,
        outdated: false,
    };
    harness.show_drafts(cx, &review, &[saved]);

    harness.assert_between_lines(cx, ("draft-block", DRAFT), 3);
}

// AC 45
// GIVEN the cursor on old 2
// WHEN s
// THEN there is no composer
// AND Say("Suggestions go on new or unchanged lines")
#[gpui_kit::test]
async fn s_on_a_deleted_line_is_refused(cx: &mut TestAppContext) {
    let harness = shown(cx, &review(1, vec![p()]), &Settings::default()).await;
    assert_eq!(harness.cursor(cx), cursor_at(DiffSide::Original, 2));

    harness.comment(cx, true);

    assert!(harness.composer(cx).is_none());
    assert_eq!(
        harness.notes(),
        vec![Note::Said("Suggestions go on new or unchanged lines")]
    );
    assert_eq!(harness.events(), Vec::<UiMsg>::new());
}

// AC 46
// GIVEN P with every line shown
// WHEN the pointer is on new 2, then moves down to new 3
// THEN "Add annotation to line 3" exists and a click on it opens the composer
// WHEN the pointer is on new 7
// THEN there is no "Add annotation to line 7"
#[gpui_kit::test]
async fn plus_follows_the_pointer_only_inside_hunks(cx: &mut TestAppContext) {
    let harness = shown(cx, &review(1, vec![p()]), &all_context()).await;
    assert!(!harness.has_label(cx, &add_at(3)));

    harness.hover(cx, &new_line(2));
    harness.hover(cx, &new_line(3));

    assert!(harness.has_label(cx, &add_at(3)));
    harness.click(cx, &add_at(3));
    assert!(harness.composer(cx).is_some());

    harness.hover(cx, &new_line(7));

    assert!(!harness.has_label(cx, &add_at(7)));
}

async fn menu_enables(cx: &mut TestAppContext, target: &str, row: &str) -> bool {
    let harness = new_window(cx).await;
    harness.show(cx, &review(1, vec![p()]), &all_context());
    harness.hover(cx, &new_line(2));
    harness.right_click(cx, target);

    let rows = [
        "Comment",
        "Suggest change",
        "Copy",
        "Open in editor",
        "Hide whitespace changes",
    ]
    .map(|label| harness.label_bounds(cx, label).top());
    assert!(
        rows.is_sorted_by(|a, b| a < b),
        "{target}: rows at {rows:?}"
    );
    assert!(harness.composer(cx).is_none());

    harness.click(cx, row);
    let closed = !harness.has_label(cx, "Copy");
    assert_eq!(harness.composer(cx).is_some(), closed, "{target}: {row}");
    closed
}

// AC 47
// GIVEN the pointer on new 2
// WHEN new 3, old 2 and new 7 are right-clicked
// THEN the rows are "Comment", "Suggest change", "Copy", "Open in editor", "Hide whitespace changes"
// AND on new 3 "Comment" and "Suggest change" are enabled
// AND on old 2 "Suggest change" is disabled
// AND on new 7 both are disabled
// Added 2026-12-23 (review 1): enabled means the click closes the menu, disabled that it stays open
#[gpui_kit::test]
async fn the_line_menu_offers_what_the_line_takes(cx: &mut TestAppContext) {
    init(cx);
    let targets = [
        (new_line(3), (true, true)),
        ("Select Original line 2".to_string(), (true, false)),
        (new_line(7), (false, false)),
    ];

    for (target, expected) in targets {
        let comment = menu_enables(cx, &target, "Comment").await;
        let suggest = menu_enables(cx, &target, "Suggest change").await;

        assert_eq!((comment, suggest), expected, "{target}");
    }
}

// AC 48
// GIVEN a composer on new 2 with "Why?"
// WHEN "+" is clicked on new 3
// THEN SaveDraft with "Why?" is emitted
// AND a blank composer is on new 3
#[gpui_kit::test]
async fn plus_elsewhere_keeps_the_text_as_a_draft(cx: &mut TestAppContext) {
    let harness = composing(cx).await;
    harness.input(cx, "Why?");
    assert_eq!(harness.events(), Vec::<UiMsg>::new());

    harness.hover(cx, &new_line(3));
    harness.click(cx, &add_at(3));

    assert_eq!(harness.events(), vec![save_on_two(None, "Why?")]);
    assert_eq!(harness.text(cx), "");
    harness.assert_between_lines(cx, "add-comment", 3);

    harness.input(cx, "x");
    harness.keys(cx, "secondary-enter");

    assert_eq!(
        harness.events().last(),
        Some(&save(None, on_lines(new(3), new(3)), " three", "x"))
    );
}

// AC 49
// GIVEN the cursor on new 7, outside the hunks
// WHEN c
// THEN Say("Comments go on changed lines and the 3 lines around them")
// GIVEN every file collapsed and no cursor
// WHEN c
// THEN Say("No line to comment on")
#[gpui_kit::test]
async fn c_without_a_commentable_line_says_why(cx: &mut TestAppContext) {
    let harness = shown(cx, &review(1, vec![p()]), &all_context()).await;
    harness.down(cx, 6);
    assert_eq!(harness.cursor(cx), cursor_at(DiffSide::Modified, 7));

    harness.comment(cx, false);

    assert!(harness.composer(cx).is_none());
    assert_eq!(
        harness.notes(),
        vec![Note::Said(
            "Comments go on changed lines and the 3 lines around them"
        )]
    );

    harness.show(
        cx,
        &review(2, vec![lockfile(), generated()]),
        &all_context(),
    );
    assert_eq!(harness.cursor(cx), None);

    harness.comment(cx, false);

    assert!(harness.composer(cx).is_none());
    assert_eq!(harness.notes()[1..], [Note::Said("No line to comment on")]);
    assert_eq!(harness.events(), Vec::<UiMsg>::new());
}

// AC 50
// GIVEN a collapsed Cargo.lock
// WHEN its header menu's "Comment on file" is clicked
// THEN that row was the first one and the composer is drawn under the header
// WHEN "x" is typed and saved
// THEN SaveDraft with File { "Cargo.lock" } and the quote ""
#[gpui_kit::test]
async fn comment_on_file_works_on_a_collapsed_file(cx: &mut TestAppContext) {
    let review = review(1, vec![p(), lockfile()]);
    let harness = shown(cx, &review, &Settings::default()).await;
    assert!(harness.collapsed(cx, "Cargo.lock"));

    harness.right_click_header(cx, "header-Cargo.lock");

    let first = harness.label_bounds(cx, "Comment on file").top();
    assert!(first < harness.label_bounds(cx, "Mark as viewed").top());

    harness.click(cx, "Comment on file");

    assert!(harness.collapsed(cx, "Cargo.lock"));
    assert!(harness.drawn(cx, "add-comment"));
    let header = harness.bounds(cx, "header-Cargo.lock");
    assert!(harness.bounds(cx, "add-comment").top() >= header.bottom() - TOLERANCE);

    harness.input(cx, "x");
    harness.keys(cx, "secondary-enter");

    let anchor = Anchor::File {
        path: "Cargo.lock".into(),
    };
    assert_eq!(harness.events().last(), Some(&save(None, anchor, "", "x")));
}

// AC 51
// GIVEN P shown
// WHEN show_drafts gets "Why?\n\n```suggestion\nTWO\n```" on new 2
// THEN the block holds the texts "You", "Pending", "Why?" and "TWO"
// AND the labels "Edit" and "Delete"
// AND no "a.rs:2"
#[gpui_kit::test]
async fn a_draft_block_shows_its_text_and_buttons(cx: &mut TestAppContext) {
    let review = review(1, vec![p()]);
    let harness = shown(cx, &review, &Settings::default()).await;
    assert!(!harness.drawn(cx, ("draft-block", DRAFT)));

    let body = "Why?\n\n```suggestion\nTWO\n```";
    harness.show_drafts(cx, &review, &[draft(DRAFT, 2, "+TWO", body)]);

    let shown = harness.block_texts(cx);
    for text in ["You", "Pending", "Why?", "TWO"] {
        assert!(shown.iter().any(|drawn| drawn == text), "{text}: {shown:?}");
    }
    assert!(
        !shown.iter().any(|drawn| drawn.contains("a.rs:2")),
        "{shown:?}"
    );
    cx.update_window(harness.window, |_, window, _| {
        let block = window.within(("draft-block", DRAFT));
        assert!(block.try_find_by_label("Edit").is_some());
        assert!(block.try_find_by_label("Delete").is_some());
    })
    .unwrap();
}

// AC 52
// GIVEN the draft "Why?" on new 2
// WHEN "Edit", "!" is typed and saved
// THEN the draft's text is hidden while editing
// AND SaveDraft with Some(4) and "Why?!"
// WHEN "Edit", then escape
// THEN the block is back and there is no event
#[gpui_kit::test]
async fn editing_replaces_the_block_with_the_composer(cx: &mut TestAppContext) {
    let (harness, _) = with_draft(cx, draft(DRAFT, 2, "+TWO", "Why?")).await;
    let shows_body = |texts: Vec<String>| texts.iter().any(|text| text == "Why?");
    assert!(shows_body(harness.block_texts(cx)));

    harness.click_id(cx, ("edit-draft", DRAFT));

    assert!(!shows_body(harness.block_texts(cx)));
    assert_eq!(harness.text(cx), "Why?");
    assert!(harness.text_focused(cx));

    harness.input(cx, "!");
    harness.keys(cx, "secondary-enter");

    assert_eq!(harness.events(), vec![save_on_two(Some(DRAFT), "Why?!")]);

    harness.settle(cx);
    harness.click_id(cx, ("edit-draft", DRAFT));
    assert!(!shows_body(harness.block_texts(cx)));

    harness.keys(cx, "escape");

    assert!(harness.composer(cx).is_none());
    assert!(shows_body(harness.block_texts(cx)));
    assert_eq!(harness.events().len(), 1);
    assert_eq!(harness.notes(), Vec::<Note>::new());
}

// AC 52, added 2026-12-23 (break-it run x3)
// GIVEN the drafts "Why?" and "Really?", both on new 2
// WHEN "Edit" is clicked on the first, then on the second
// THEN the composer holds "Really?" and the first block is back
#[gpui_kit::test]
async fn editing_the_other_draft_of_a_line_switches_to_it(cx: &mut TestAppContext) {
    let (harness, review) = with_draft(cx, draft(DRAFT, 2, "+TWO", "Why?")).await;
    harness.show_drafts(
        cx,
        &review,
        &[
            draft(DRAFT, 2, "+TWO", "Why?"),
            draft(DRAFT + 1, 2, "+TWO", "Really?"),
        ],
    );
    harness.click_id(cx, ("edit-draft", DRAFT));
    assert_eq!(harness.text(cx), "Why?");

    harness.click_id(cx, ("edit-draft", DRAFT + 1));

    assert_eq!(harness.text(cx), "Really?");
    assert!(harness.block_texts(cx).iter().any(|text| text == "Why?"));
    assert_eq!(harness.events(), Vec::<UiMsg>::new());
}

// AC 53
// GIVEN the draft "Why?" on new 2
// WHEN Tab to "Delete", enter
// THEN DeleteDraft(1, 4)
// AND Discarded("Draft deleted", SaveDraft with id None)
// Superseded by AC 14b of E17: Discarded("Draft deleted", RestoreDraft(1, the whole draft))
#[gpui_kit::test]
async fn delete_by_keyboard_offers_the_draft_back(cx: &mut TestAppContext) {
    let (harness, _) = with_draft(cx, draft(DRAFT, 2, "+TWO", "Why?")).await;
    harness.settle(cx);
    harness.tab_to(cx, ("delete-draft", DRAFT));
    assert_eq!(harness.events(), Vec::<UiMsg>::new());

    cx.update_window(harness.window, |_, window, cx| window.press("enter", cx))
        .unwrap();
    cx.run_until_parked();

    assert_eq!(
        harness.events(),
        vec![UiMsg::DeleteDraft(ReviewId(1), DraftId(DRAFT))]
    );
    assert_eq!(
        harness.notes(),
        vec![Note::Discarded(
            "Draft deleted",
            UiMsg::RestoreDraft(ReviewId(1), draft(DRAFT, 2, "+TWO", "Why?"))
        )]
    );
}

// AC 54
// GIVEN a draft on new 2 whose quote is "+Two", placed as File
// WHEN it is shown
// THEN the block shows "a.rs:2"
// AND it sits under the header, above line 1
#[gpui_kit::test]
async fn a_draft_whose_line_changed_sits_under_the_header(cx: &mut TestAppContext) {
    let moved = draft(DRAFT, 2, "+Two", "Why?");
    let (harness, review) = with_draft(cx, moved.clone()).await;
    assert!(matches!(
        place_drafts(&review.files, &[moved])[0].place,
        Place::File(_)
    ));

    let shown = harness.block_texts(cx);
    assert!(shown.iter().any(|text| text == "a.rs:2"), "{shown:?}");
    harness.settle(cx);
    let block = harness.bounds(cx, ("draft-block", DRAFT));
    let header = harness.bounds(cx, "header-src/a.rs");
    assert!(block.top() >= header.bottom() - TOLERANCE);
    assert!(block.bottom() <= harness.label_bounds(cx, &new_line(1)).top() + TOLERANCE);
}

// AC 55
// GIVEN drafts on new 2 and new 12, the cursor on new 2
// WHEN shift-n, shift-n, shift-p
// THEN the cursor is new 12, new 2 (wraps), new 12
#[gpui_kit::test]
async fn thread_keys_walk_the_drafts_and_wrap(cx: &mut TestAppContext) {
    let review = review(1, vec![p()]);
    let harness = shown(cx, &review, &Settings::default()).await;
    harness.show_drafts(
        cx,
        &review,
        &[
            draft(DRAFT, 2, "+TWO", "Why?"),
            draft(DRAFT + 1, 12, "+TWELVE", "And?"),
        ],
    );
    harness.down(cx, 1);
    assert_eq!(harness.cursor(cx), cursor_at(DiffSide::Modified, 2));

    harness.thread(cx, true);
    assert_eq!(harness.cursor(cx), cursor_at(DiffSide::Modified, 12));

    harness.thread(cx, true);
    assert_eq!(harness.cursor(cx), cursor_at(DiffSide::Modified, 2));

    harness.thread(cx, false);
    assert_eq!(harness.cursor(cx), cursor_at(DiffSide::Modified, 12));
}

// AC 56
// GIVEN a draft in src/a.rs, the file collapsed with its chevron
// WHEN shift-n
// THEN the file is expanded and the cursor on the line
#[gpui_kit::test]
async fn a_thread_jump_expands_a_collapsed_file(cx: &mut TestAppContext) {
    let (harness, _) = with_draft(cx, draft(DRAFT, 2, "+TWO", "Why?")).await;
    harness.click(cx, "Collapse src/a.rs");
    assert!(harness.collapsed(cx, "src/a.rs"));

    harness.thread(cx, true);

    assert!(!harness.collapsed(cx, "src/a.rs"));
    assert_eq!(harness.cursor(cx), cursor_at(DiffSide::Modified, 2));
}

// AC 56
// GIVEN a draft in src/a.rs, the file viewed and hidden
// WHEN shift-n
// THEN the file is expanded and the cursor on the line
// AND HideViewed(false) was sent
#[gpui_kit::test]
async fn a_thread_jump_shows_a_hidden_viewed_file(cx: &mut TestAppContext) {
    let viewed = FileDiff {
        blob: "t1".into(),
        ..p()
    };
    let mut review = review(1, vec![viewed, added("src/b.rs", 3)]);
    review.viewed = Arc::new(BTreeMap::from([(Arc::from("src/a.rs"), Arc::from("t1"))]));
    let harness = open(cx).await;
    harness.show_hiding(cx, &review, &Settings::default(), true);
    harness.show_drafts(cx, &review, &[draft(DRAFT, 2, "+TWO", "Why?")]);
    assert!(harness.collapsed(cx, "src/a.rs"));
    assert!(!harness.events().contains(&UiMsg::HideViewed(false)));

    harness.thread(cx, true);

    assert!(!harness.collapsed(cx, "src/a.rs"));
    assert_eq!(harness.cursor(cx), cursor_at(DiffSide::Modified, 2));
    assert!(harness.events().contains(&UiMsg::HideViewed(false)));
}

// AC 57
// GIVEN P without drafts
// WHEN shift-n
// THEN Say("No comments in this diff")
#[gpui_kit::test]
async fn a_thread_key_without_drafts_says_so(cx: &mut TestAppContext) {
    let harness = shown(cx, &review(1, vec![p()]), &Settings::default()).await;

    harness.thread(cx, true);

    assert_eq!(
        harness.notes(),
        vec![Note::Said("No comments in this diff")]
    );
}

// AC 58
// GIVEN a composer with "Why?"
// WHEN the review reloads with the same lines
// THEN the composer and its text are still there
#[gpui_kit::test]
async fn a_reload_with_the_same_lines_keeps_the_composer(cx: &mut TestAppContext) {
    let harness = composing(cx).await;
    harness.input(cx, "Why?");
    let before = harness.composer(cx).unwrap().entity_id();

    harness.show(cx, &review(1, vec![p()]), &Settings::default());

    assert_eq!(harness.composer(cx).unwrap().entity_id(), before);
    assert_eq!(harness.text(cx), "Why?");
    assert!(harness.drawn(cx, "add-comment"));
    assert_eq!(harness.events(), Vec::<UiMsg>::new());
    assert_eq!(harness.notes(), Vec::<Note>::new());
}

// AC 58a
// GIVEN a draft on new 2 with the quote "+Two", placed File, being edited
// WHEN the review reloads with the same lines
// THEN the composer and its text are still there
// AND there is no event
#[gpui_kit::test]
async fn a_reload_keeps_the_composer_of_a_draft_under_the_header(cx: &mut TestAppContext) {
    let moved = draft(DRAFT, 2, "+Two", "Why?");
    let (harness, _) = with_draft(cx, moved.clone()).await;
    harness.settle(cx);
    harness.click_id(cx, ("edit-draft", DRAFT));
    let before = harness.composer(cx).unwrap().entity_id();

    let reloaded = review(1, vec![p()]);
    harness.show(cx, &reloaded, &Settings::default());
    harness.show_drafts(cx, &reloaded, &[moved]);
    harness.settle(cx);

    assert_eq!(harness.composer(cx).unwrap().entity_id(), before);
    assert_eq!(harness.text(cx), "Why?");
    assert!(harness.drawn(cx, "add-comment"));
    assert_eq!(harness.events(), Vec::<UiMsg>::new());
    assert_eq!(harness.notes(), Vec::<Note>::new());
}

// AC 59
// GIVEN a composer on new 2 with "Why?"
// WHEN the reload drops new 2
// THEN SaveDraft with "Why?"
// AND Say("Comment kept as a draft")
#[gpui_kit::test]
async fn a_reload_without_the_line_keeps_the_text_as_a_draft(cx: &mut TestAppContext) {
    let harness = composing(cx).await;
    harness.input(cx, "Why?");

    harness.show(
        cx,
        &review(1, vec![p_without_line_2()]),
        &Settings::default(),
    );

    assert!(harness.composer(cx).is_none());
    assert!(!harness.drawn(cx, "add-comment"));
    assert_eq!(harness.events(), vec![save_on_two(None, "Why?")]);
    assert_eq!(harness.notes(), vec![Note::Said("Comment kept as a draft")]);
}

// AC 61
// GIVEN the diff focused, where u toggles the diff mode, then a composer
// WHEN u is typed in the composer
// THEN the text holds "u"
// AND the mode is unchanged
#[gpui_kit::test]
async fn u_typed_in_the_composer_is_text(cx: &mut TestAppContext) {
    let harness = shown(cx, &review(1, vec![p()]), &Settings::default()).await;
    let toggles = Rc::new(Cell::new(0));
    cx.update(|cx| {
        let toggles = toggles.clone();
        cx.on_action(move |_: &ToggleDiffMode, _| toggles.set(toggles.get() + 1));
    });
    harness.keys(cx, "u");
    assert_eq!(toggles.get(), 1);
    harness.down(cx, 1);
    harness.comment(cx, false);
    let mode = harness.mode(cx);

    harness.keys(cx, "u");

    assert_eq!(harness.text(cx), "u");
    assert_eq!(toggles.get(), 1);
    assert_eq!(harness.mode(cx), mode);
}

// AC 62
// GIVEN a composer on new 2, blurred by a click in the diff
// WHEN c on the same line
// THEN the same text entity has the focus
#[gpui_kit::test]
async fn c_on_the_same_line_returns_to_the_composer(cx: &mut TestAppContext) {
    let harness = composing(cx).await;
    harness.input(cx, "x");
    let before = harness.composer(cx).unwrap().entity_id();

    harness.click(cx, &new_line(2));
    assert!(!harness.text_focused(cx));

    harness.comment(cx, false);

    assert_eq!(harness.composer(cx).unwrap().entity_id(), before);
    assert!(harness.text_focused(cx));
    assert_eq!(harness.text(cx), "x");
    assert_eq!(harness.events(), Vec::<UiMsg>::new());
}

async fn dragged(cx: &mut TestAppContext, upward: bool) -> (Harness, String, Point<Pixels>) {
    let harness = new_window(cx).await;
    let lines = review(1, vec![added("src/a.rs", DRAG_LINES)]);
    harness.show(cx, &lines, &Settings::default());
    let two = harness.code_point(cx, 2, PRESS_X);
    let three = harness.code_point(cx, 3, RELEASE_X);
    let inside = point(two.x + px(INSIDE_X - PRESS_X), three.y);
    let (from, to) = if upward { (three, two) } else { (two, three) };

    harness.drag(cx, from, to);

    let marked = harness.marked(cx);
    let whole = "line 2\nline 3";
    assert!(
        marked.contains('\n') && marked != whole && whole.contains(&marked),
        "marked {marked:?}"
    );
    (harness, marked, inside)
}

fn save_lines(first: u32, last: u32, quote: &str) -> UiMsg {
    save(None, on_lines(new(first), new(last)), quote, "x")
}

// AC 87
// GIVEN the pointer pressed on the text of new 2, dragged to the text of new 3 and released
// WHEN c, "x" and save
// THEN the anchor is new 2 to new 3 and the composer sits under new 3
// AND the same when dragged upward
#[gpui_kit::test]
async fn c_after_a_drag_over_text_comments_the_marked_lines(cx: &mut TestAppContext) {
    init(cx);
    for upward in [false, true] {
        let (harness, ..) = dragged(cx, upward).await;

        harness.comment(cx, false);

        assert!(harness.drawn(cx, "add-comment"), "upward {upward}");
        harness.assert_between_lines(cx, "add-comment", 3);
        harness.input(cx, "x");
        harness.keys(cx, "secondary-enter");
        assert_eq!(
            harness.events(),
            vec![save_lines(2, 3, "+line 2\n+line 3")],
            "upward {upward}"
        );
    }
}

// AC 87
// GIVEN that drag, downward or upward
// WHEN s
// THEN the suggestion holds both lines
#[gpui_kit::test]
async fn s_after_a_drag_over_text_suggests_both_lines(cx: &mut TestAppContext) {
    init(cx);
    for upward in [false, true] {
        let (harness, ..) = dragged(cx, upward).await;

        harness.comment(cx, true);

        assert_eq!(
            harness.text(cx),
            "```suggestion\nline 2\nline 3\n```",
            "upward {upward}"
        );
    }
}

// AC 87
// GIVEN that drag, downward or upward
// WHEN the marked text is right-clicked and "Copy" clicked
// THEN the clipboard holds exactly the marked characters
#[gpui_kit::test]
async fn copy_after_a_drag_copies_the_marked_characters(cx: &mut TestAppContext) {
    init(cx);
    for upward in [false, true] {
        let (harness, marked, inside) = dragged(cx, upward).await;
        cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string("sentinel".into())));

        harness.press_at(cx, inside, MouseButton::Right);
        harness.click(cx, "Copy");

        let copied = cx.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(copied, Some(marked), "upward {upward}");
    }
}

// AC 87a
// GIVEN that drag
// WHEN the marked text is right-clicked and "Comment" clicked
// THEN the range is new 2 to new 3
#[gpui_kit::test]
async fn the_menu_comment_after_a_drag_takes_the_marked_lines(cx: &mut TestAppContext) {
    init(cx);
    let (harness, _, inside) = dragged(cx, false).await;

    harness.press_at(cx, inside, MouseButton::Right);
    harness.click(cx, "Comment");
    harness.input(cx, "x");
    harness.keys(cx, "secondary-enter");

    assert_eq!(harness.events(), vec![save_lines(2, 3, "+line 2\n+line 3")]);
}

// AC 87a
// GIVEN that drag
// WHEN the marked text is right-clicked and "Open in editor" clicked
// THEN it opens line 2
#[gpui_kit::test]
async fn open_in_editor_after_a_drag_opens_its_first_line(cx: &mut TestAppContext) {
    init(cx);
    let (harness, _, inside) = dragged(cx, false).await;

    harness.press_at(cx, inside, MouseButton::Right);
    harness.click(cx, "Open in editor");

    assert_eq!(
        harness.events(),
        vec![UiMsg::OpenInEditor(ReviewId(1), "src/a.rs".into(), 2)]
    );
}

// AC 87a
// GIVEN that drag
// WHEN j
// THEN the cursor moves on from new 3, where the pointer was released
#[gpui_kit::test]
async fn j_after_a_drag_goes_on_from_the_release(cx: &mut TestAppContext) {
    init(cx);
    let (harness, ..) = dragged(cx, false).await;

    harness.down(cx, 1);

    assert_eq!(harness.cursor(cx), cursor_at(DiffSide::Modified, 4));
}

// AC 87b
// GIVEN that drag
// WHEN new 7 is clicked, then c
// THEN the comment is on new 7 alone
#[gpui_kit::test]
async fn a_click_after_a_drag_drops_the_marked_lines(cx: &mut TestAppContext) {
    init(cx);
    let (harness, _, inside) = dragged(cx, false).await;
    let seven = harness.label_bounds(cx, &new_line(7)).center().y;

    harness.press_at(cx, point(inside.x, seven), MouseButton::Left);
    harness.comment(cx, false);
    harness.input(cx, "x");
    harness.keys(cx, "secondary-enter");

    assert_eq!(harness.events(), vec![save_lines(7, 7, "+line 7")]);
}

// Readable text, AC 19
// GIVEN src/a.rs with 12 added lines, the cursor on new 1 and nothing selected
// WHEN the code of new 3 is clicked
// THEN the cursor is on new 3
// WHEN c
// THEN the comment is on new 3
#[gpui_kit::test]
async fn a_click_on_the_code_moves_the_cursor(cx: &mut TestAppContext) {
    let review = review(1, vec![added("src/a.rs", DRAG_LINES)]);
    let harness = shown(cx, &review, &Settings::default()).await;
    let code = harness.code_point(cx, 3, INSIDE_X);

    harness.press_at(cx, code, MouseButton::Left);

    let clicked = Cursor::Line(DiffLinePosition::new("src/a.rs", DiffSide::Modified, 3));
    assert_eq!(harness.cursor(cx), Some(clicked));

    harness.comment(cx, false);
    harness.input(cx, "x");
    harness.keys(cx, "secondary-enter");

    assert_eq!(harness.events(), vec![save_lines(3, 3, "+line 3")]);
}

// Readable text, AC 20
// GIVEN src/a.rs with 12 added lines, a composer with "a word" on new 2
// WHEN the pointer crosses new 5 and then drags over the composer's text
// THEN the cursor is still on new 2
#[gpui_kit::test]
async fn a_drag_in_the_composer_leaves_the_cursor(cx: &mut TestAppContext) {
    let review = review(1, vec![added("src/a.rs", DRAG_LINES)]);
    let harness = shown(cx, &review, &Settings::default()).await;
    harness.click(cx, &new_line(2));
    harness.comment(cx, false);
    harness.input(cx, "a word");
    harness.settle(cx);
    harness.hover(cx, &new_line(5));

    let button = harness.bounds(cx, "add-comment");
    let from = point(
        button.left() + px(INSIDE_X),
        button.top() - px(ABOVE_BUTTON),
    );
    harness.drag(cx, from, point(from.x + px(RELEASE_X), from.y));

    assert_eq!(harness.cursor(cx), cursor_at(DiffSide::Modified, 2));
    assert!(harness.composer(cx).is_some());
}

// Readable text, AC 21
// GIVEN src/a.rs with 200 added lines, the cursor on new 1, scrolled so that the header is pinned
// WHEN the pointer is dragged 40 px down from the file's name in that header
// THEN the cursor is still on new 1
#[gpui_kit::test]
async fn a_drag_from_the_pinned_header_leaves_the_cursor(cx: &mut TestAppContext) {
    let review = review(1, vec![added("src/a.rs", BIG_LINES)]);
    let harness = shown(cx, &review, &Settings::default()).await;
    harness.click(cx, &new_line(1));
    cx.update_window(harness.window, |_, window, cx| {
        let down = ScrollDelta::Pixels(point(px(0.), px(-PIN_SCROLL)));
        window.scroll("review-body", down, cx);
    })
    .unwrap();
    harness.settle(cx);

    let name = harness.bounds(cx, "header-src/a.rs");
    let from = point(name.left() + px(INSIDE_X), name.center().y);
    harness.drag(cx, from, point(from.x, from.y + px(HEADER_DRAG)));

    assert_eq!(harness.cursor(cx), cursor_at(DiffSide::Modified, 1));
}

// Readable text, AC 22
// GIVEN src/a.rs
// WHEN a line, then the file header is right-clicked
// THEN "Copy" and "Copy path" are rows of the same height
#[gpui_kit::test]
async fn the_header_menu_has_the_rows_of_the_line_menu(cx: &mut TestAppContext) {
    let harness = shown(cx, &review(1, vec![p()]), &Settings::default()).await;

    harness.right_click(cx, &new_line(2));
    let line = harness.label_bounds(cx, "Copy").size.height;
    harness.keys(cx, "escape");
    harness.settle(cx);
    harness.right_click_header(cx, "header-src/a.rs");
    let header = harness.label_bounds(cx, "Copy path").size.height;

    assert_eq!(header, line);
}

// AC 90
// GIVEN a line number clicked in a.txt
// WHEN v, or a jump to b.txt, then c
// THEN no line of a.txt is selected any more
// AND the composer is on b.txt
#[gpui_kit::test]
async fn a_jump_leaves_the_other_files_selection(cx: &mut TestAppContext) {
    init(cx);
    for by_v in [true, false] {
        let harness = new_window(cx).await;
        let files = review(1, vec![added("a.txt", 3), added("b.txt", 3)]);
        harness.show(cx, &files, &Settings::default());
        let number = cx
            .update_window(harness.window, |_, window, _| {
                window.find_all_by_label(&new_line(2))[0].bounds().center()
            })
            .unwrap();
        harness.press_at(cx, number, MouseButton::Left);
        assert_eq!(harness.selected_path(cx).as_deref(), Some("a.txt"));

        harness.pane.update(cx, |pane, cx| {
            if by_v {
                pane.mark_viewed_and_next(None, cx);
            } else {
                pane.jump("b.txt", cx);
            }
        });
        harness.settle(cx);

        assert_ne!(
            harness.selected_path(cx).as_deref(),
            Some("a.txt"),
            "by v {by_v}"
        );
        harness.comment(cx, false);
        harness.input(cx, "x");
        harness.keys(cx, "secondary-enter");
        let anchor = Anchor::Line {
            path: "b.txt".into(),
            start: new(1),
            end: new(1),
        };
        assert_eq!(
            harness.events().last(),
            Some(&save(None, anchor, "+line 1", "x")),
            "by v {by_v}"
        );
    }
}

// AC 92
// GIVEN "Edit" open on a draft under the header, anchor new 2, quote "+Two"
// WHEN c on today's new 2, "x" and save
// THEN a new draft with today's quote is saved
// AND the old one is unchanged and shown again
#[gpui_kit::test]
async fn c_on_a_changed_line_starts_a_new_draft(cx: &mut TestAppContext) {
    let (harness, _) = with_draft(cx, draft(DRAFT, 2, "+Two", "Why?")).await;
    harness.down(cx, 1);
    harness.click_id(cx, ("edit-draft", DRAFT));
    assert_eq!(harness.cursor(cx), cursor_at(DiffSide::Modified, 2));
    assert_eq!(harness.text(cx), "Why?");

    harness.comment(cx, false);

    assert_eq!(harness.text(cx), "");
    harness.input(cx, "x");
    harness.keys(cx, "secondary-enter");
    assert_eq!(harness.events(), vec![save_on_two(None, "x")]);
    harness.settle(cx);
    let shown = harness.block_texts(cx);
    assert!(shown.iter().any(|text| text == "Why?"), "{shown:?}");
}

// AC 93
// GIVEN a draft with a one-line suggestion, then one with an empty suggestion
// WHEN each is drawn
// THEN the empty one is a strip at least one line high: its block is no lower
#[gpui_kit::test]
async fn an_empty_suggestion_is_drawn_one_line_high(cx: &mut TestAppContext) {
    let review = review(1, vec![p()]);
    let harness = shown(cx, &review, &Settings::default()).await;
    let mut height = |body: &str| {
        harness.show_drafts(cx, &review, &[draft(DRAFT, 2, "+TWO", body)]);
        harness.settle(cx);
        harness.bounds(cx, ("draft-block", DRAFT)).size.height
    };

    let one_line = height("```suggestion\nTWO\n```");
    let empty = height("```suggestion\n```");

    assert!(
        empty >= one_line - TOLERANCE,
        "empty {empty:?}, one line {one_line:?}"
    );
}
