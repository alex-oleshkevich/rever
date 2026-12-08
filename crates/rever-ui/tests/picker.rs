use std::{cell::RefCell, rc::Rc};

use gpui_kit::base::test_support;
use gpui_kit::component::button::Button;
use gpui_kit::component::theme::ThemeMode;
use gpui_kit::test::{TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::{
    AppContext, Context, Entity, IntoElement, MouseButton, ParentElement, Render, Styled,
    Subscription, TestAppContext, Window, WindowHandle, div, px, size,
};
use rever_ui::{
    Metrics, Palette, PickerItem, PickerPicked, PickerState, apply_theme, picker_popover,
};

const METRICS: Metrics = Metrics {
    title_bar: px(38.),
    status_bar: px(28.),
    panel_head: px(36.),
    control: px(26.),
    window_control_width: px(44.),
    window_min: size(px(800.), px(500.)),
    window_initial: size(px(1280.), px(800.)),
};
const WINDOW_WIDTH: f32 = 1280.;
const WINDOW_HEIGHT: f32 = 800.;
const UI_FONT_SIZE: f32 = 14.;
const CODE_FONT_SIZE: f32 = 13.;
const CHECK_WIDTH: f32 = 20.;
const TOLERANCE: f32 = 1.;
const LABELS: [&str; 4] = ["alpha", "beta", "gamma", "delta"];

struct Host {
    picker: Entity<PickerState>,
    sections: Vec<Vec<PickerItem>>,
    _subscriptions: Vec<Subscription>,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(picker_popover(
            "p",
            Button::new("trigger").label("pick"),
            &self.picker,
            self.sections.clone(),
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
#[gpui_kit::test]
fn current_row_with_detail_shows_the_check(cx: &mut TestAppContext) {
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

    let shift = right_edge(cx, window, "d2") - right_edge(cx, window, "d1");
    assert!(
        (shift - CHECK_WIDTH).abs() <= TOLERANCE,
        "detail moved {shift} px"
    );
}
