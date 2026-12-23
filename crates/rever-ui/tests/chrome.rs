use gpui_kit::base::test_support::texts;
use gpui_kit::component::theme::ThemeMode;
use gpui_kit::test::{TestQueryExt, TestSupportExt, TestWindowExt};
use gpui_kit::{
    AnyElement, App, AppContext, Bounds, Context, Decorations, InteractiveElement, IntoElement,
    KeyBinding, ParentElement, Pixels, Render, Styled, TestAppContext, Tiling, Window,
    WindowHandle, div, px, rems, size,
};
use rever_ui::{
    Metrics, Palette, apply_theme, hint, keycaps, kit_rem, muted_picker, notice_button,
    outline_button, page_tab, picker, rem_scope, segment_button, segment_group, setting_row,
    start_row, window_controls,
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
const KEYCAP_HEIGHT: f32 = 21.;
const SCOPED_REM: f32 = 20.;
const SCOPED_BOX_HEIGHT: f32 = 40.;
const KIT_REM_AT_14: f32 = 16.;
const TAB_COLUMN_WIDTH: f32 = 173.;
const TAB_HEIGHT: f32 = 32.;
const TAB_TEXT_INSET: f32 = 10.;
const ROW_COLUMN_WIDTH: f32 = 566.;
const ROW_MIN_HEIGHT: f32 = 64.;
const ROW_CONTROL_WIDTH: f32 = 160.;
const ROW_CONTROL_HEIGHT: f32 = 28.;
const ROW_WORDS: usize = 40;
const SEGMENT_CAP_WIDTH: f32 = 240.;
const SEGMENT_NARROW_LIMIT: f32 = 100.;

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

fn keys_row(_: &mut Window, cx: &mut App) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .child(div().id("keys").test_support().child(keycaps("Ctrl+O", cx)))
        .into_any_element()
}

fn scoped(_: &mut Window, _: &mut App) -> AnyElement {
    rem_scope(px(SCOPED_REM), div().id("box").test_support().h(rems(2.))).into_any_element()
}

gpui_kit::actions!(test_hint, [MarkViewed, Unbound]);

// Readable text, AC 9
// GIVEN "v" is bound to MarkViewed and Unbound has no binding
// WHEN hint is asked for "Mark as viewed" with MarkViewed
// THEN it is "Mark as viewed (V)"
// WHEN hint is asked for "Mark as viewed" with Unbound
// THEN it is "Mark as viewed"
#[gpui_kit::test]
fn hint_adds_the_key_when_there_is_one(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.bind_keys([KeyBinding::new("v", MarkViewed, None)]);

        assert_eq!(
            hint("Mark as viewed", &MarkViewed, cx),
            "Mark as viewed (V)"
        );
        assert_eq!(hint("Mark as viewed", &Unbound, cx), "Mark as viewed");
    });
}

// Readable text, AC 11
// GIVEN a keycap row "Ctrl+O"
// WHEN it is drawn at UI font 14
// THEN the keycap row is 21 px high
#[gpui_kit::test]
async fn a_keycap_is_21_px_high(cx: &mut TestAppContext) {
    let window = open(cx, keys_row);

    let keys = read(cx, window, |window| window.find("keys").bounds());

    assert!(
        (height(keys) - KEYCAP_HEIGHT).abs() <= TOLERANCE,
        "{keys:?}"
    );
}

// Readable text, New (kit_rem)
// GIVEN the dark theme at UI font 14
// WHEN kit_rem is asked
// THEN it is 16 px
#[gpui_kit::test]
async fn kit_rem_is_16_over_14_of_the_ui_font(cx: &mut TestAppContext) {
    open(cx, controls);

    let rem = cx.update(|cx| f32::from(kit_rem(cx)));

    assert!((rem - KIT_REM_AT_14).abs() <= 0.01, "{rem} px");
}

// Readable text, New (rem_scope)
// GIVEN a box of 2 rems in rem_scope with rem 20 px
// WHEN it is drawn
// THEN the box is 40 px high
#[gpui_kit::test]
async fn rem_scope_draws_its_child_with_its_rem(cx: &mut TestAppContext) {
    let window = open(cx, scoped);

    let boxed = read(cx, window, |window| window.find("box").bounds());

    assert!(
        (height(boxed) - SCOPED_BOX_HEIGHT).abs() <= TOLERANCE,
        "{boxed:?}"
    );
}

fn tabs(_: &mut Window, cx: &mut App) -> AnyElement {
    div()
        .w(px(TAB_COLUMN_WIDTH))
        .flex()
        .flex_col()
        .child(page_tab("p", "Appearance", true, cx))
        .child(page_tab("q", "Diff", false, cx))
        .into_any_element()
}

fn control_box(id: &'static str) -> impl IntoElement {
    div()
        .id(id)
        .test_support()
        .w(px(ROW_CONTROL_WIDTH))
        .h(px(ROW_CONTROL_HEIGHT))
}

fn short_row(_: &mut Window, cx: &mut App) -> AnyElement {
    div()
        .w(px(ROW_COLUMN_WIDTH))
        .flex()
        .flex_col()
        .child(setting_row("r", "Theme", "Short.", control_box("c"), cx))
        .into_any_element()
}

fn long_and_short_rows(_: &mut Window, cx: &mut App) -> AnyElement {
    div()
        .w(px(ROW_COLUMN_WIDTH))
        .flex()
        .flex_col()
        .child(setting_row(
            "r",
            "Theme",
            "word ".repeat(ROW_WORDS),
            control_box("c"),
            cx,
        ))
        .child(setting_row("s", "Theme", "Short.", control_box("d"), cx))
        .into_any_element()
}

fn long_and_narrow_segments(_: &mut Window, cx: &mut App) -> AnyElement {
    div()
        .flex()
        .child(segment_button(
            "s",
            "a".repeat(LONG_LABEL_LENGTH),
            false,
            cx,
        ))
        .child(segment_button("t", "User", false, cx))
        .into_any_element()
}

// AC 8
// GIVEN the dark theme and a 173 px column
// WHEN page_tab "p", selected and labelled "Appearance", and page_tab "q", labelled "Diff", are drawn in it
// THEN "p" and "q" are 32 px high
// AND "p" and "q" are 173 px wide
// AND "p" is selected
// AND "q" is not selected
// AND the text "Appearance" starts 10 px right of "p"'s left edge
#[gpui_kit::test]
async fn page_tabs_fill_the_column(cx: &mut TestAppContext) {
    let window = open(cx, tabs);

    let (p, q, label) = read(cx, window, |window| {
        let label = texts(window)
            .into_iter()
            .find(|shown| shown.text() == "Appearance")
            .unwrap();
        (window.find("p"), window.find("q"), label.bounds())
    });

    for tab in [&p, &q] {
        assert!((height(tab.bounds()) - TAB_HEIGHT).abs() <= TOLERANCE);
        assert!((width(tab.bounds()) - TAB_COLUMN_WIDTH).abs() <= TOLERANCE);
    }
    assert_eq!(p.selected(), Some(true));
    assert_ne!(q.selected(), Some(true));
    let inset = f32::from(label.left()) - f32::from(p.bounds().left());
    assert!((inset - TAB_TEXT_INSET).abs() <= TOLERANCE, "{inset} px");
}

// AC 9
// GIVEN the dark theme and a 566 px column
// WHEN setting_row "r", labelled "Theme" with the description "Short.", and a 160 x 28 box "c" are drawn in it
// THEN "r" is 566 px wide
// AND "r" is at least 64 px high
// AND "c" ends at "r"'s right edge
#[gpui_kit::test]
async fn setting_row_fills_the_column(cx: &mut TestAppContext) {
    let window = open(cx, short_row);

    let (row, control) = read(cx, window, |window| (window.find("r"), window.find("c")));

    assert!((width(row.bounds()) - ROW_COLUMN_WIDTH).abs() <= TOLERANCE);
    assert!(height(row.bounds()) >= ROW_MIN_HEIGHT, "{:?}", row.bounds());
    let gap = f32::from(row.bounds().right()) - f32::from(control.bounds().right());
    assert!(gap.abs() <= TOLERANCE, "{gap} px");
}

// AC 10
// GIVEN the dark theme and a 566 px column
// WHEN setting_row "r", with the description "word " 40 times, and a 160 x 28 box "c" are drawn in it
// AND setting_row "s", with the description "Short." and a 160 x 28 box "d", is drawn under it
// THEN "c" is 160 px wide
// AND "c" ends at "r"'s right edge
// AND "r" is higher than "s", which is the AC 9 row
#[gpui_kit::test]
async fn long_description_wraps_and_keeps_the_control(cx: &mut TestAppContext) {
    let window = open(cx, long_and_short_rows);

    let (row, control, short) = read(cx, window, |window| {
        (window.find("r"), window.find("c"), window.find("s"))
    });

    assert!((width(control.bounds()) - ROW_CONTROL_WIDTH).abs() <= TOLERANCE);
    let gap = f32::from(row.bounds().right()) - f32::from(control.bounds().right());
    assert!(gap.abs() <= TOLERANCE, "{gap} px");
    assert!(
        height(row.bounds()) > height(short.bounds()),
        "{:?} vs {:?}",
        row.bounds(),
        short.bounds()
    );
}

// AC 11
// GIVEN the dark theme
// WHEN segment_button "s", labelled with 200 letters "a", and segment_button "t", labelled "User", are drawn in a row
// THEN "s" is 240 px wide
// AND the text of "s" has 200 letters
// AND "t" is narrower than 100 px
#[gpui_kit::test]
async fn segment_buttons_cap_their_width(cx: &mut TestAppContext) {
    let window = open(cx, long_and_narrow_segments);

    let (long, narrow, has_label) = read(cx, window, |window| {
        let label = "a".repeat(LONG_LABEL_LENGTH);
        (
            window.find("s"),
            window.find("t"),
            texts(window).iter().any(|shown| shown.text() == label),
        )
    });

    assert!((width(long.bounds()) - SEGMENT_CAP_WIDTH).abs() <= TOLERANCE);
    assert!(has_label);
    assert!(width(narrow.bounds()) < SEGMENT_NARROW_LIMIT);
}
