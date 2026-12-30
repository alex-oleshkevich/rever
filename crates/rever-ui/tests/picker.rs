use std::{cell::RefCell, rc::Rc};

use gpui_kit::base::{TestTextExt as _, test_support};
use gpui_kit::component::button::Button;
use gpui_kit::component::theme::ThemeMode;
use gpui_kit::test::{TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::{
    AppContext, Context, Entity, IntoElement, MouseButton, ParentElement, Render, Styled,
    Subscription, TestAppContext, Window, WindowHandle, div, px, size,
};
use rever_ui::{
    Metrics, Palette, PickerItem, PickerPicked, PickerRows, PickerSection, PickerState,
    apply_theme, picker_popover,
};

const METRICS: Metrics = Metrics {
    title_bar: px(34.),
    status_bar: px(30.),
    panel_head: px(32.),
    control: px(28.),
    window_control_width: px(46.),
    window_min: size(px(800.), px(500.)),
    window_initial: size(px(1280.), px(800.)),
};
const WINDOW_WIDTH: f32 = 1280.;
const WINDOW_HEIGHT: f32 = 800.;
const UI_FONT_SIZE: f32 = 14.;
const CODE_FONT_SIZE: f32 = 13.;
const DETAIL_GAP: f32 = 8.;
const POPOVER_MIN_WIDTH: f32 = 220.;
const POPOVER_MAX_WIDTH: f32 = 640.;
const POPOVER_PADDING: f32 = 5.;
const TOLERANCE: f32 = 1.;
const LABELS: [&str; 4] = ["alpha", "beta", "gamma", "delta"];

struct Host {
    picker: Entity<PickerState>,
    sections: Vec<Vec<PickerItem>>,
    rows: Option<PickerRows>,
    _subscriptions: Vec<Subscription>,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(picker_popover(
            "p",
            Button::new("trigger").label("pick"),
            &self.picker,
            self.rows
                .clone()
                .unwrap_or_else(|| self.sections.clone().into()),
            cx,
        ))
    }
}

fn item(label: &'static str) -> PickerItem {
    PickerItem {
        label: label.into(),
        detail: None,
        current: false,
    }
}

type Picked = Rc<RefCell<Vec<PickerPicked>>>;

fn open(cx: &mut TestAppContext) -> (WindowHandle<Host>, Entity<PickerState>, Picked) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        rever_ui::init(METRICS, cx);
        apply_theme(
            ThemeMode::Dark,
            Palette::dark(),
            px(UI_FONT_SIZE),
            px(CODE_FONT_SIZE),
            cx,
        );
    });
    let picked = Picked::default();
    let window = cx.open_window(size(px(WINDOW_WIDTH), px(WINDOW_HEIGHT)), {
        let picked = picked.clone();
        move |window, cx| {
            let picker = cx.new(|cx| PickerState::new(window, cx));
            let _subscriptions = vec![
                cx.observe(&picker, |_, _, cx| cx.notify()),
                cx.subscribe(&picker, move |_, _, event: &PickerPicked, _| {
                    picked.borrow_mut().push(*event)
                }),
            ];
            Host {
                picker,
                sections: vec![
                    vec![item("alpha"), item("beta"), item("gamma")],
                    vec![item("delta")],
                ],
                rows: None,
                _subscriptions,
            }
        }
    });
    let picker = window.read_with(cx, |host, _| host.picker.clone()).unwrap();
    settle(cx, window);

    (window, picker, picked)
}

fn settle(cx: &mut TestAppContext, window: WindowHandle<Host>) {
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| window.render_frame(cx))
        .unwrap();
}

fn set_open(
    cx: &mut TestAppContext,
    window: WindowHandle<Host>,
    picker: &Entity<PickerState>,
    open: bool,
) {
    cx.update_window(window.into(), |_, window, cx| {
        picker.update(cx, |picker, cx| picker.set_open(open, window, cx));
    })
    .unwrap();
    settle(cx, window);
}

fn input(cx: &mut TestAppContext, window: WindowHandle<Host>, text: &str) {
    cx.update_window(window.into(), |_, window, cx| window.input(text, cx))
        .unwrap();
    settle(cx, window);
}

fn press(cx: &mut TestAppContext, window: WindowHandle<Host>, key: &str) {
    cx.update_window(window.into(), |_, window, cx| window.press(key, cx))
        .unwrap();
    settle(cx, window);
}

fn click_row(cx: &mut TestAppContext, window: WindowHandle<Host>, label: &str) {
    cx.update_window(window.into(), |_, window, cx| {
        let center = window.find_by_label(label).bounds().center();
        window.pointer_down(center, MouseButton::Left, cx);
        window.pointer_up(center, MouseButton::Left, cx);
    })
    .unwrap();
    settle(cx, window);
}

fn has_row(cx: &mut TestAppContext, window: WindowHandle<Host>, label: &str) -> bool {
    cx.update_window(window.into(), |_, window, _| {
        window.try_find_by_label(label).is_some()
    })
    .unwrap()
}

fn right_edge(cx: &mut TestAppContext, window: WindowHandle<Host>, text: &str) -> f32 {
    cx.update_window(window.into(), |_, window, _| {
        let snapshots = test_support::texts(window);
        let snapshot = snapshots
            .iter()
            .find(|snapshot| snapshot.text() == text)
            .unwrap();
        f32::from(snapshot.bounds().right())
    })
    .unwrap()
}

fn left_edge(cx: &mut TestAppContext, window: WindowHandle<Host>, text: &str) -> f32 {
    cx.update_window(window.into(), |_, window, _| {
        let snapshots = test_support::texts(window);
        let snapshot = snapshots
            .iter()
            .find(|snapshot| snapshot.text() == text)
            .unwrap();
        f32::from(snapshot.bounds().left())
    })
    .unwrap()
}

fn is_open(cx: &mut TestAppContext, picker: &Entity<PickerState>) -> bool {
    cx.update(|cx| picker.read(cx).is_open())
}

// GIVEN a host rendering picker_popover with the sections [alpha, beta, gamma] and [delta]
// AND the picker opened with set_open(true)
// WHEN "bet" is typed and enter is pressed
// THEN exactly one PickerPicked { section: 0, row: 1 } was emitted
// AND is_open() is false
#[gpui_kit::test]
fn filter_then_enter_picks_unfiltered_index(cx: &mut TestAppContext) {
    let (window, picker, picked) = open(cx);
    set_open(cx, window, &picker, true);
    assert!(is_open(cx, &picker));
    for label in LABELS {
        assert!(has_row(cx, window, label), "missing row {label:?}");
    }

    input(cx, window, "bet");
    press(cx, window, "enter");

    assert_eq!(*picked.borrow(), [PickerPicked { section: 0, row: 1 }]);
    assert!(!is_open(cx, &picker));
}

// GIVEN the same host with the picker closed
// WHEN the picker is opened with set_open(true) and the row "delta" is clicked
// THEN exactly one PickerPicked { section: 1, row: 0 } was emitted
// AND is_open() is false
#[gpui_kit::test]
fn click_picks_row(cx: &mut TestAppContext) {
    let (window, picker, picked) = open(cx);
    set_open(cx, window, &picker, true);

    click_row(cx, window, "delta");

    assert_eq!(*picked.borrow(), [PickerPicked { section: 1, row: 0 }]);
    assert!(!is_open(cx, &picker));
}

// GIVEN the same host with the picker open
// WHEN escape is pressed
// THEN is_open() is false
// AND no PickerPicked was emitted
#[gpui_kit::test]
fn escape_closes_without_pick(cx: &mut TestAppContext) {
    let (window, picker, picked) = open(cx);
    set_open(cx, window, &picker, true);
    assert!(is_open(cx, &picker));

    press(cx, window, "escape");

    assert!(!is_open(cx, &picker));
    assert!(picked.borrow().is_empty());
}

// GIVEN the same host with the picker open
// WHEN "zzz" is typed
// THEN no row is shown
// WHEN enter is pressed
// THEN no PickerPicked was emitted
#[gpui_kit::test]
fn no_match_picks_nothing(cx: &mut TestAppContext) {
    let (window, picker, picked) = open(cx);
    set_open(cx, window, &picker, true);

    input(cx, window, "zzz");

    for label in LABELS {
        assert!(!has_row(cx, window, label), "row {label:?} still shown");
    }

    press(cx, window, "enter");

    assert!(picked.borrow().is_empty());
}

// GIVEN the same host with the picker opened with set_open(true)
// WHEN "del" is typed and enter is pressed
// THEN exactly one PickerPicked { section: 1, row: 0 } was emitted
// (section 0 has no match and is hidden, yet the index stays unfiltered)
#[gpui_kit::test]
fn filter_hides_empty_section(cx: &mut TestAppContext) {
    let (window, picker, picked) = open(cx);
    set_open(cx, window, &picker, true);

    input(cx, window, "del");
    assert!(!has_row(cx, window, "alpha"));
    press(cx, window, "enter");

    assert_eq!(*picked.borrow(), [PickerPicked { section: 1, row: 0 }]);
}

// GIVEN a host whose one section holds "one" (detail "d1", current) and "two" (detail "d2", not current)
// WHEN the picker is opened with set_open(true)
// THEN the detail "d1" ends 20 px (the kit's xsmall check) left of where the detail "d2" ends, each within 1 px
// Superseded 2026-12-23 (E27, Changed): the check takes no space; AC 10 below
// E27, AC 10
// GIVEN the same host whose one section holds "one" (detail "d1", current) and "two" (detail "d2")
// WHEN the picker is opened with set_open(true)
// THEN the detail "d1" starts 8 px after the label "one" ends, each within 1 px
// AND the detail "d2" starts 8 px after the label "two" ends, each within 1 px
#[gpui_kit::test]
fn detail_starts_8_px_after_its_label(cx: &mut TestAppContext) {
    let (window, picker, _) = open(cx);
    window
        .update(cx, |host, _, _| {
            host.sections = vec![vec![
                PickerItem {
                    label: "one".into(),
                    detail: Some("d1".into()),
                    current: true,
                },
                PickerItem {
                    label: "two".into(),
                    detail: Some("d2".into()),
                    current: false,
                },
            ]];
        })
        .unwrap();

    set_open(cx, window, &picker, true);

    for (label, detail) in [("one", "d1"), ("two", "d2")] {
        let gap = left_edge(cx, window, detail) - right_edge(cx, window, label);
        assert!(
            (gap - DETAIL_GAP).abs() <= TOLERANCE,
            "{label:?} to {detail:?} is {gap} px"
        );
    }
}

// E27, AC 11
// GIVEN a picker with the rows "api" and "api" and the details "~/src" and "~/work"
// WHEN it is opened
// THEN the rows are labelled "api ~/src" and "api ~/work"
// WHEN "src/ap" is typed
// THEN only the row "api ~/src" is shown
#[gpui_kit::test]
fn filter_matches_the_detail(cx: &mut TestAppContext) {
    let (window, picker, _) = open(cx);
    reopen_with(
        cx,
        window,
        &picker,
        vec![
            ["~/src", "~/work"]
                .map(|folder| PickerItem {
                    label: "api".into(),
                    detail: Some(folder.into()),
                    current: false,
                })
                .to_vec(),
        ],
    );
    assert!(has_row(cx, window, "api ~/src"));
    assert!(has_row(cx, window, "api ~/work"));

    input(cx, window, "src/ap");

    assert!(has_row(cx, window, "api ~/src"));
    assert!(!has_row(cx, window, "api ~/work"));
}

struct Plain(&'static str);

impl Render for Plain {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().flex().child(
            div()
                .flex_none()
                .text_size(px(UI_FONT_SIZE))
                .child(self.0)
                .test_text(self.0),
        )
    }
}

fn shaped_width(cx: &mut TestAppContext, text: &'static str) -> f32 {
    let window = cx.open_window(size(px(WINDOW_WIDTH), px(WINDOW_HEIGHT)), move |_, _| {
        Plain(text)
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        test_support::texts(window)
            .iter()
            .find(|snapshot| snapshot.text() == text)
            .map(|snapshot| f32::from(snapshot.bounds().size.width))
            .expect("the label is shaped")
    })
    .unwrap()
}

fn popover_width(cx: &mut TestAppContext, window: WindowHandle<Host>) -> f32 {
    cx.update_window(window.into(), |_, window, _| {
        // The popover's own padding (p_3) surrounds the command list and is not observable.
        f32::from(window.find("command").bounds().size.width) + 2. * POPOVER_PADDING
    })
    .unwrap()
}

fn row_insets(cx: &mut TestAppContext, window: WindowHandle<Host>, label: &str) -> f32 {
    cx.update_window(window.into(), |_, window, _| {
        let command = window.find("command").bounds();
        let row = window.find_by_label(label).bounds();
        f32::from((row.left() - command.left()) + (command.right() - row.right()))
    })
    .unwrap()
}

fn reopen_with(
    cx: &mut TestAppContext,
    window: WindowHandle<Host>,
    picker: &Entity<PickerState>,
    sections: Vec<Vec<PickerItem>>,
) {
    set_open(cx, window, picker, false);
    window
        .update(cx, |host, _, _| host.sections = sections)
        .unwrap();
    set_open(cx, window, picker, true);
}

// AC 129
// GIVEN a picker with only short labels
// WHEN it is opened
// THEN the popover is 220 px wide
// GIVEN the picker closed, then one 24-character label with a detail
// WHEN it is opened
// THEN the popover is more than 220 px and less than 480 px
// AND the popover is at least the label's shaped width at the UI size plus the observed insets
// GIVEN the picker closed, then one 200-character label
// WHEN it is opened
// THEN the popover is 480 px wide
// Superseded 2026-12-22 (second live test): the cap is 640 px, not 480 px (AC 146)
#[gpui_kit::test]
fn popover_width_follows_the_longest_label(cx: &mut TestAppContext) {
    let (window, picker, _) = open(cx);
    set_open(cx, window, &picker, true);
    let short = popover_width(cx, window);
    assert!((short - POPOVER_MIN_WIDTH).abs() <= TOLERANCE, "{short} px");

    let medium_label = "abcdefghijklmnopqrstuvwx";
    reopen_with(
        cx,
        window,
        &picker,
        vec![vec![PickerItem {
            label: medium_label.into(),
            detail: Some("detail".into()),
            current: false,
        }]],
    );
    let medium = popover_width(cx, window);
    let shaped = shaped_width(cx, medium_label);
    let insets = row_insets(cx, window, &format!("{medium_label} detail"));
    assert!(
        medium > POPOVER_MIN_WIDTH && medium < POPOVER_MAX_WIDTH,
        "{medium} px"
    );
    assert!(
        medium >= shaped + insets + 2. * POPOVER_PADDING,
        "{medium} px is narrower than the label ({shaped} px) and its insets ({insets} px)"
    );

    let very_long = "x".repeat(200);
    reopen_with(
        cx,
        window,
        &picker,
        vec![vec![PickerItem {
            label: very_long.as_str().into(),
            detail: None,
            current: false,
        }]],
    );
    let capped = popover_width(cx, window);
    assert!(
        (capped - POPOVER_MAX_WIDTH).abs() <= TOLERANCE,
        "{capped} px"
    );
}

fn reopen_rows(
    cx: &mut TestAppContext,
    window: WindowHandle<Host>,
    picker: &Entity<PickerState>,
    rows: PickerRows,
) {
    set_open(cx, window, picker, false);
    window
        .update(cx, |host, _, _| host.rows = Some(rows))
        .unwrap();
    set_open(cx, window, picker, true);
}

fn row_height(cx: &mut TestAppContext, window: WindowHandle<Host>, label: &str) -> f32 {
    cx.update_window(window.into(), |_, window, _| {
        f32::from(window.find_by_label(label).bounds().size.height)
    })
    .unwrap()
}

fn text_height(cx: &mut TestAppContext, window: WindowHandle<Host>, text: &str) -> Option<f32> {
    cx.update_window(window.into(), |_, window, _| {
        test_support::texts(window)
            .iter()
            .find(|snapshot| snapshot.visible() && snapshot.text() == text)
            .map(|snapshot| f32::from(snapshot.bounds().size.height))
    })
    .unwrap()
}

// AC 48
// GIVEN a picker with the rows alpha and beta, then the same rows under the heading "Local"
// WHEN each is opened
// THEN each row has the same height in both, within 1 px
#[gpui_kit::test]
fn rows_keep_their_height_under_a_heading(cx: &mut TestAppContext) {
    let (window, picker, _) = open(cx);
    // as in the app; at the default 16 px both lists would have the same rem
    cx.update_window(window.into(), |_, window, _| {
        window.set_rem_size(px(UI_FONT_SIZE))
    })
    .unwrap();
    let [plain, headed] = [None, Some("Local")].map(|heading| {
        let rows = PickerRows {
            sections: vec![PickerSection {
                heading: heading.map(Into::into),
                items: vec![item("alpha"), item("beta")],
            }],
            note: None,
        };
        reopen_rows(cx, window, &picker, rows);
        ["alpha", "beta"].map(|label| row_height(cx, window, label))
    });

    for (plain, headed) in plain.into_iter().zip(headed) {
        assert!(
            (plain - headed).abs() <= TOLERANCE,
            "{plain} px without a heading, {headed} px under one"
        );
    }
}

// AC 51
// GIVEN a picker with one row alpha and a note of 200 characters
// WHEN it is opened
// THEN the note shows, on more than one line
// WHEN "zz" is typed
// THEN the note still shows and "No matches" shows
// WHEN enter is pressed
// THEN nothing was picked
#[gpui_kit::test]
fn the_note_stays_while_typing(cx: &mut TestAppContext) {
    let (window, picker, picked) = open(cx);
    let noted = |note: &str| PickerRows {
        sections: vec![PickerSection {
            heading: None,
            items: vec![item("alpha")],
        }],
        note: Some(note.to_string().into()),
    };
    reopen_rows(cx, window, &picker, noted("short"));
    let line = text_height(cx, window, "short").expect("the short note shows");

    let note = "word ".repeat(40);
    reopen_rows(cx, window, &picker, noted(&note));
    let height = text_height(cx, window, &note).expect("the note shows");
    assert!(height > 1.5 * line, "{height} px, one line is {line} px");

    input(cx, window, "zz");

    assert!(text_height(cx, window, &note).is_some());
    assert!(text_height(cx, window, "No matches").is_some());

    press(cx, window, "enter");

    assert!(picked.borrow().is_empty());
}

// AC 52
// GIVEN a picker with one section a, b, and the highlight moved down to b
// WHEN the section becomes x, a, b and enter is pressed
// THEN PickerPicked { section: 0, row: 2 } was emitted
#[gpui_kit::test]
fn the_highlight_follows_its_row(cx: &mut TestAppContext) {
    let (window, picker, picked) = open(cx);
    reopen_with(cx, window, &picker, vec![vec![item("a"), item("b")]]);
    press(cx, window, "down");

    window
        .update(cx, |host, _, cx| {
            host.sections = vec![vec![item("x"), item("a"), item("b")]];
            cx.notify();
        })
        .unwrap();
    settle(cx, window);
    settle(cx, window);
    press(cx, window, "enter");

    assert_eq!(*picked.borrow(), [PickerPicked { section: 0, row: 2 }]);
}

// AC 58
// GIVEN a picker with the rows a, b, c, the highlight on c, closed without picking
// WHEN it is opened again and enter is pressed
// THEN PickerPicked { section: 0, row: 0 } was emitted
#[gpui_kit::test]
fn reopening_starts_at_the_first_row(cx: &mut TestAppContext) {
    let (window, picker, picked) = open(cx);
    let rows = || vec![vec![item("a"), item("b"), item("c")]];
    reopen_with(cx, window, &picker, rows());
    press(cx, window, "down");
    press(cx, window, "down");
    press(cx, window, "escape");
    assert!(!is_open(cx, &picker));

    reopen_with(cx, window, &picker, rows());
    press(cx, window, "enter");

    assert_eq!(*picked.borrow(), [PickerPicked { section: 0, row: 0 }]);
}
