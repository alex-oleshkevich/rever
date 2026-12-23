use gpui_kit::component::theme::ThemeMode;
use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{
    AnyElement, App, AppContext, Bounds, Context, Decorations, IntoElement, ParentElement, Pixels,
    Render, Styled, TestAppContext, Tiling, Window, WindowHandle, div, px, size,
};
use rever_ui::{
    Metrics, Palette, apply_theme, muted_picker, notice_button, outline_button, picker,
    segment_button, segment_group, start_row, window_controls,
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
const COLUMN_WIDTH: f32 = 440.;
const PICKER_WIDTH: f32 = 360.;
const LONG_LABEL_LENGTH: usize = 200;
const ICON: &str = "icons/folder-closed.svg";
const TOLERANCE: f32 = 1.;
const SEGMENT_HEIGHT: f32 = 24.;
const SEGMENT_GROUP_HEIGHT: f32 = 26.;
const SEGMENT_GAP: f32 = 1.;
const OUTLINE_HEIGHT: f32 = 28.;
const NOTICE_HEIGHT: f32 = 20.;
const START_ROW_HEIGHT: f32 = 32.;
const CONTROL_SIZE: f32 = 22.;
const CONTROL_GAP: f32 = 8.;

type Content = fn(&mut Window, &mut App) -> AnyElement;

struct Host(Content);

impl Render for Host {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child((self.0)(window, cx))
    }
}

fn open(cx: &mut TestAppContext, content: Content) -> WindowHandle<Host> {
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
    let window = cx.open_window(size(px(WINDOW_WIDTH), px(WINDOW_HEIGHT)), move |_, _| {
        Host(content)
    });
    settle(cx, window);
    window
}

fn settle(cx: &mut TestAppContext, window: WindowHandle<Host>) {
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| window.render_frame(cx))
        .unwrap();
}

fn read<R>(cx: &mut TestAppContext, window: WindowHandle<Host>, f: impl FnOnce(&Window) -> R) -> R {
    cx.update_window(window.into(), |_, window, _| f(window))
        .unwrap()
}

fn segments(_: &mut Window, cx: &mut App) -> AnyElement {
    segment_group(
        "g",
        vec![
            segment_button("a", "A", true, cx),
            segment_button("b", "B", false, cx),
        ],
        cx,
    )
    .into_any_element()
}

fn controls(_: &mut Window, cx: &mut App) -> AnyElement {
    div()
        .w(px(COLUMN_WIDTH))
        .flex()
        .flex_col()
        .child(outline_button("o", "Retry", cx))
        .child(notice_button("n", "Unsaved", Palette::dark().error, cx))
        .child(start_row("s", "Open folder…", Some("Ctrl+O".into()), cx))
        .into_any_element()
}

fn long_pickers(_: &mut Window, cx: &mut App) -> AnyElement {
    let label = "a".repeat(LONG_LABEL_LENGTH);
    div()
        .flex()
        .flex_col()
        .child(picker("p", label.clone(), cx))
        .child(muted_picker("m", ICON, label, cx))
        .into_any_element()
}

fn bar(window: &mut Window, cx: &mut App) -> AnyElement {
    window_controls(window, cx).into_any_element()
}

fn width(bounds: Bounds<Pixels>) -> f32 {
    f32::from(bounds.size.width)
}

fn height(bounds: Bounds<Pixels>) -> f32 {
    f32::from(bounds.size.height)
}

// E27, AC 12
// GIVEN the dark theme
// WHEN segment_group "g" holding segment_button "a" (pressed) and "b" is drawn
// THEN "a" and "b" are 24 px high
// AND "g" is 26 px high
// AND "b" starts 1 px after "a" ends
// AND "a" is toggled
// AND "b" is not toggled
#[gpui_kit::test]
fn segment_group_is_one_bordered_row(cx: &mut TestAppContext) {
    let window = open(cx, segments);

    let (a, b, group) = read(cx, window, |window| {
        (window.find("a"), window.find("b"), window.find("g"))
    });

    assert!((height(a.bounds()) - SEGMENT_HEIGHT).abs() <= TOLERANCE);
    assert!((height(b.bounds()) - SEGMENT_HEIGHT).abs() <= TOLERANCE);
    assert!((height(group.bounds()) - SEGMENT_GROUP_HEIGHT).abs() <= TOLERANCE);
    let gap = f32::from(b.bounds().left()) - f32::from(a.bounds().right());
    assert!((gap - SEGMENT_GAP).abs() <= TOLERANCE, "gap {gap} px");
    assert_eq!(a.checked(), Some(true));
    assert_ne!(b.checked(), Some(true));
}

// E27, AC 13
// GIVEN the dark theme and a 440 px column
// WHEN outline_button "o", notice_button "n" and start_row "s" are drawn in it
// THEN "o" is 28 px high
// AND "n" is 20 px high
// AND "s" is 32 px high
// AND "s" is 440 px wide
#[gpui_kit::test]
fn buttons_have_their_heights(cx: &mut TestAppContext) {
    let window = open(cx, controls);

    let (outline, notice, start) = read(cx, window, |window| {
        (window.find("o"), window.find("n"), window.find("s"))
    });

    assert!((height(outline.bounds()) - OUTLINE_HEIGHT).abs() <= TOLERANCE);
    assert!((height(notice.bounds()) - NOTICE_HEIGHT).abs() <= TOLERANCE);
    assert!((height(start.bounds()) - START_ROW_HEIGHT).abs() <= TOLERANCE);
    assert!((width(start.bounds()) - COLUMN_WIDTH).abs() <= TOLERANCE);
}

// E27, AC 14
// GIVEN the dark theme
// WHEN picker "p" and muted_picker "m" with a 200 letter label are drawn
// THEN "p" is 360 px wide
// AND "m" is 360 px wide
#[gpui_kit::test]
fn pickers_are_360_px_wide_at_most(cx: &mut TestAppContext) {
    let window = open(cx, long_pickers);

    let (picker, muted) = read(cx, window, |window| (window.find("p"), window.find("m")));

    assert!((width(picker.bounds()) - PICKER_WIDTH).abs() <= TOLERANCE);
    assert!((width(muted.bounds()) - PICKER_WIDTH).abs() <= TOLERANCE);
}

// E27, AC 17
// GIVEN Linux and the test window's server decorations
// WHEN the decorations change to client
// AND window_controls are drawn
// THEN three 22 by 22 px buttons are drawn, 8 px apart
// AND their descriptions are "Minimize", "Maximize" and "Close"
#[cfg(target_os = "linux")]
#[gpui_kit::test]
fn window_controls_are_round_buttons_on_linux(cx: &mut TestAppContext) {
    let window = open(cx, bar);
    cx.simulate_window_decorations_change(
        window.into(),
        Decorations::Client {
            tiling: Tiling::default(),
        },
    );
    settle(cx, window);

    let [minimize, maximize, close] = read(cx, window, |window| {
        ["Minimize", "Maximize", "Close"].map(|description| {
            window
                .elements()
                .into_iter()
                .find(|element| element.description() == Some(description))
                .unwrap()
        })
    });

    for control in [&minimize, &maximize, &close] {
        assert!((width(control.bounds()) - CONTROL_SIZE).abs() <= TOLERANCE);
        assert!((height(control.bounds()) - CONTROL_SIZE).abs() <= TOLERANCE);
    }
    let first_gap = f32::from(maximize.bounds().left()) - f32::from(minimize.bounds().right());
    let second_gap = f32::from(close.bounds().left()) - f32::from(maximize.bounds().right());
    assert!(
        (first_gap - CONTROL_GAP).abs() <= TOLERANCE,
        "{first_gap} px"
    );
    assert!(
        (second_gap - CONTROL_GAP).abs() <= TOLERANCE,
        "{second_gap} px"
    );
}
