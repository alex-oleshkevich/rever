use gpui_kit::base::{ObservedElement, Tab, TestSupportExt as _, TestTextExt as _};
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{
    ActiveTheme as _, FocusableExt as _, Icon, IconName, IconNamed, Selectable as _, Sizable as _,
    TitleBar, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, BoxShadow, Decorations, Div, ElementId, FontWeight, Hsla, InteractiveElement as _,
    IntoElement, ParentElement as _, SharedString, Stateful, Styled as _, Window,
    WindowControlArea, div, px, transparent_black,
};

use crate::Metrics;
use crate::keys::keycaps;
use crate::theme::Palette;

const RADIUS: f32 = 5.;
const ICON_SIZE: f32 = 14.;
const GAP: f32 = 4.;
const TITLE_BAR_PADDING: f32 = 8.;
const WINDOW_CONTROLS_MARGIN: f32 = 8.;
const WINDOW_CONTROL_SIZE: f32 = 22.;
const WINDOW_CONTROL_ICON_SIZE: f32 = 12.;
const WINDOW_CONTROLS_PADDING: f32 = 10.;
const WINDOW_CONTROLS_GAP: f32 = 8.;
const NO_CONTROLS_WIDTH: f32 = 6.;
const PICKER_PADDING: f32 = 8.;
const PICKER_GAP: f32 = 6.;
const PICKER_TRIGGER_MAX_WIDTH: f32 = 360.;
pub(crate) const PICKER_MAX_WIDTH: f32 = 640.;
const TEXT_BUTTON_PADDING: f32 = 10.;
const PRIMARY_PADDING: f32 = 12.;
const TAB_HEIGHT: f32 = 24.;
const TAB_PADDING: f32 = 9.;
const PAGE_TAB_HEIGHT: f32 = 32.;
const PAGE_TAB_PADDING: f32 = 10.;
const SEGMENT_HEIGHT: f32 = 24.;
const SEGMENT_PADDING: f32 = 9.;
const SEGMENT_TEXT_SIZE: f32 = 12.;
const SEGMENT_CORNER: f32 = 4.;
const SEGMENT_MAX_WIDTH: f32 = 240.;
const FOCUS_RING_WIDTH: f32 = 2.;
const START_ROW_HEIGHT: f32 = 32.;
const START_ROW_PADDING: f32 = 10.;
const START_ROW_GAP: f32 = 10.;
const FAILED_PADDING: f32 = 24.;
const FAILED_GAP: f32 = 4.;
const NOTICE_HEIGHT: f32 = 20.;
const NOTICE_PADDING: f32 = 6.;
const STATUS_TEXT_SIZE: f32 = 12.;
const PANEL_PADDING: f32 = 8.;
const PANEL_TITLE_PADDING: f32 = 4.;
const EMPTY_GAP: f32 = 8.;
pub const EMPTY_MAX_WIDTH: f32 = 480.;
const NOTE_GAP: f32 = 6.;
const SETTING_ROW_PADDING: f32 = 16.;
const SETTING_ROW_GAP: f32 = 16.;
const SETTING_CONTROLS_GAP: f32 = 6.;
const SETTING_DESCRIPTION_SIZE: f32 = 12.;

fn ghost(
    id: impl Into<ElementId>,
    foreground: Hsla,
    hover_foreground: Hsla,
    hover: Hsla,
    active: Hsla,
    cx: &App,
) -> Button {
    let variant = ButtonCustomVariant::new(cx)
        .foreground(foreground)
        .hover_foreground(hover_foreground)
        .hover(hover)
        .active(active);

    Button::new(id)
        .custom(variant)
        .rounded(px(RADIUS))
        .h(cx.global::<Metrics>().control)
}

pub fn inset_ring(color: Hsla) -> Vec<BoxShadow> {
    vec![
        BoxShadow::new(px(0.), px(0.), color)
            .spread_radius(px(FOCUS_RING_WIDTH))
            .inset(),
    ]
}

// the ring is inset: an ancestor that clips would cut the kit's outer one
fn inset_focus_ring(button: Button, color: Hsla) -> Button {
    button
        .focus_ring(false)
        .focus_visible(move |style| style.shadow(inset_ring(color)))
}

fn window_control(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    hover: Hsla,
    hover_foreground: Hsla,
    cx: &App,
) -> Button {
    let palette = cx.global::<Palette>();

    if cfg!(target_os = "windows") {
        let metrics = cx.global::<Metrics>();
        return ghost(id, palette.muted, hover_foreground, hover, hover, cx)
            .rounded(px(0.))
            .px_0()
            .w(metrics.window_control_width)
            .h(metrics.title_bar)
            .child(Icon::new(icon).size(px(ICON_SIZE)));
    }

    ghost(
        id,
        palette.muted,
        palette.text,
        palette.active,
        palette.active,
        cx,
    )
    .bg(palette.hover)
    .size(px(WINDOW_CONTROL_SIZE))
    .px_0()
    .rounded_full()
    .child(Icon::new(icon).size(px(WINDOW_CONTROL_ICON_SIZE)))
    .tooltip(label)
    .accessibility_label(label)
}

pub fn title_bar(cx: &App) -> TitleBar {
    let palette = cx.global::<Palette>();

    TitleBar::new()
        .window_controls(false)
        .h(cx.global::<Metrics>().title_bar)
        .bg(palette.chrome)
        .when(!cfg!(target_os = "macos"), |bar| {
            bar.pl(px(TITLE_BAR_PADDING))
        })
}

pub fn window_controls(window: &Window, cx: &App) -> Div {
    let palette = *cx.global::<Palette>();
    let hidden =
        cfg!(target_os = "macos") || matches!(window.window_decorations(), Decorations::Server);
    let (maximize_icon, maximize_label) = if window.is_maximized() {
        (IconName::WindowRestore, "Restore")
    } else {
        (IconName::WindowMaximize, "Maximize")
    };
    let control =
        |id, icon, label| window_control(id, icon, label, palette.hover, palette.text, cx);

    let supported = window.window_controls();

    h_flex()
        .when(hidden, |controls| controls.w(px(NO_CONTROLS_WIDTH)))
        .when(!hidden, |controls| {
            controls
                .map(|controls| {
                    if cfg!(target_os = "windows") {
                        controls.ml(px(WINDOW_CONTROLS_MARGIN))
                    } else {
                        controls
                            .px(px(WINDOW_CONTROLS_PADDING))
                            .gap(px(WINDOW_CONTROLS_GAP))
                    }
                })
                .when(supported.minimize, |controls| {
                    controls.child(
                        control("window-minimize", IconName::WindowMinimize, "Minimize")
                            .window_control_area(WindowControlArea::Min)
                            .on_click(|_, window, _| window.minimize_window()),
                    )
                })
                .when(supported.maximize, |controls| {
                    controls.child(
                        control("window-maximize", maximize_icon, maximize_label)
                            .window_control_area(WindowControlArea::Max)
                            .on_click(|_, window, _| window.zoom_window()),
                    )
                })
                .child(
                    window_control(
                        "window-close",
                        IconName::WindowClose,
                        "Close",
                        palette.close_hover,
                        palette.on_close_hover,
                        cx,
                    )
                    .window_control_area(WindowControlArea::Close)
                    .on_click(|_, window, _| window.remove_window()),
                )
        })
}

fn picker_trigger(
    id: impl Into<ElementId>,
    icon: Option<SharedString>,
    label: SharedString,
    foreground: Hsla,
    cx: &App,
) -> Button {
    let palette = cx.global::<Palette>();

    ghost(
        id,
        foreground,
        palette.text,
        palette.hover,
        palette.hover,
        cx,
    )
    .px(px(PICKER_PADDING))
    .max_w(px(PICKER_TRIGGER_MAX_WIDTH))
    .accessibility_label(label.clone())
    .child(
        h_flex()
            .min_w_0()
            .gap(px(PICKER_GAP))
            .when_some(icon, |row, icon| {
                row.child(Icon::empty().path(icon).size(px(ICON_SIZE)).flex_none())
            })
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_base()
                    .child(label),
            ),
    )
}

pub fn picker(id: impl Into<ElementId>, label: impl Into<SharedString>, cx: &App) -> Button {
    let foreground = cx.global::<Palette>().text;
    picker_trigger(id, None, label.into(), foreground, cx)
}

pub fn muted_picker(
    id: impl Into<ElementId>,
    icon: impl Into<SharedString>,
    label: impl Into<SharedString>,
    cx: &App,
) -> Button {
    let foreground = cx.global::<Palette>().muted;
    picker_trigger(id, Some(icon.into()), label.into(), foreground, cx)
}

pub fn icon_button(
    id: impl Into<ElementId>,
    icon: impl IconNamed,
    selected: bool,
    cx: &App,
) -> Button {
    let palette = cx.global::<Palette>();
    let foreground = if selected {
        palette.text
    } else {
        palette.muted
    };
    let control = cx.global::<Metrics>().control;

    ghost(
        id,
        foreground,
        palette.text,
        palette.hover,
        palette.active,
        cx,
    )
    .size(control)
    .px_0()
    .selected(selected)
    .child(Icon::new(icon).size(px(ICON_SIZE)))
}

pub fn text_button(id: impl Into<ElementId>, label: impl Into<SharedString>, cx: &App) -> Button {
    let palette = cx.global::<Palette>();
    let label = label.into();

    ghost(
        id,
        palette.muted,
        palette.text,
        palette.hover,
        palette.hover,
        cx,
    )
    .px(px(TEXT_BUTTON_PADDING))
    .accessibility_label(label.clone())
    .child(div().text_base().child(label))
}

pub fn primary_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    cx: &App,
) -> Button {
    let label = label.into();

    Button::new(id)
        .primary()
        .rounded(px(RADIUS))
        .px(px(PRIMARY_PADDING))
        .h(cx.global::<Metrics>().control)
        .accessibility_label(label.clone())
        .child(div().text_base().child(label))
}

pub fn outline_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    cx: &App,
) -> Button {
    let palette = cx.global::<Palette>();
    let label = label.into();
    // the kit draws a custom variant's border in its base color, on hover too
    let variant = ButtonCustomVariant::new(cx)
        .color(palette.line_strong)
        .foreground(palette.text)
        .hover(palette.hover)
        .active(palette.active);

    Button::new(id)
        .custom(variant)
        .bg(transparent_black())
        .border_1()
        .rounded(px(RADIUS))
        .h(cx.global::<Metrics>().control)
        .px(px(TEXT_BUTTON_PADDING))
        .accessibility_label(label.clone())
        .child(div().min_w_0().truncate().text_base().child(label))
}

pub fn notice_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    color: Hsla,
    cx: &App,
) -> Button {
    let palette = cx.global::<Palette>();
    let label = label.into();

    ghost(id, color, color, palette.hover, palette.hover, cx)
        .h(px(NOTICE_HEIGHT))
        .px(px(NOTICE_PADDING))
        .accessibility_label(label.clone())
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_size(px(STATUS_TEXT_SIZE))
                .child(label),
        )
}

pub fn tab_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    cx: &App,
) -> Button {
    let palette = cx.global::<Palette>();
    let label = label.into();
    let foreground = if selected {
        palette.text
    } else {
        palette.muted
    };
    ghost(
        id,
        foreground,
        palette.text,
        palette.hover,
        palette.active,
        cx,
    )
    .h(px(TAB_HEIGHT))
    .px(px(TAB_PADDING))
    .selected(selected)
    .accessibility_label(label.clone())
    .child(div().text_base().child(label))
}

pub fn page_tab(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    cx: &App,
) -> Tab {
    let palette = cx.global::<Palette>();
    let label = label.into();

    Tab::new(id)
        .selected(selected)
        .h(px(PAGE_TAB_HEIGHT))
        .w_full()
        .px(px(PAGE_TAB_PADDING))
        .rounded(px(RADIUS))
        .justify_start()
        .text_color(palette.muted)
        .when(selected, |tab| {
            tab.bg(palette.accent_soft).text_color(palette.text)
        })
        .when(!selected, |tab| {
            tab.hover(|style| style.bg(palette.hover).text_color(palette.text))
        })
        .focus_visible(|style| style.shadow(inset_ring(palette.accent)))
        .accessibility_label(label.clone())
        .child(div().text_base().child(label.clone()).test_text(label))
}

pub fn segment_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    pressed: bool,
    cx: &App,
) -> Button {
    let palette = cx.global::<Palette>();
    let label = label.into();
    let foreground = if pressed { palette.text } else { palette.muted };
    let hover = if pressed {
        transparent_black()
    } else {
        palette.hover
    };
    let button = ghost(id, foreground, foreground, hover, palette.active, cx);

    inset_focus_ring(button, palette.accent)
        .h(px(SEGMENT_HEIGHT))
        .max_w(px(SEGMENT_MAX_WIDTH))
        .px_0()
        .selected(pressed)
        .toggled(pressed)
        .accessibility_label(label.clone())
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .px(px(SEGMENT_PADDING))
                .text_size(px(SEGMENT_TEXT_SIZE))
                .child(label.clone())
                .test_text(label),
        )
}

pub fn setting_row(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    description: impl Into<SharedString>,
    controls: impl IntoElement,
    cx: &App,
) -> ObservedElement<Stateful<Div>> {
    let palette = cx.global::<Palette>();
    let label = label.into();
    let description = description.into();

    let text = v_flex()
        .child(
            div()
                .min_w_0()
                .text_base()
                .text_color(palette.text)
                .child(label.clone())
                .test_text(label),
        )
        .child(
            div()
                .min_w_0()
                .text_size(px(SETTING_DESCRIPTION_SIZE))
                .text_color(palette.muted)
                .child(description.clone())
                .test_text(description),
        );
    setting_frame(id, text, controls, cx)
}

// a row of a settings page around a caller's own text
pub fn setting_frame(
    id: impl Into<ElementId>,
    text: Div,
    controls: impl IntoElement,
    cx: &App,
) -> ObservedElement<Stateful<Div>> {
    h_flex()
        .id(id)
        .test_support()
        .flex_none()
        .w_full()
        .py(px(SETTING_ROW_PADDING))
        .gap(px(SETTING_ROW_GAP))
        .border_b_1()
        .border_color(cx.global::<Palette>().line)
        .child(text.flex_1().min_w_0())
        .child(h_flex().gap(px(SETTING_CONTROLS_GAP)).child(controls))
}

// `Stateful<Div>` outside test builds; tests find the group by its id
pub fn segment_group(
    id: impl Into<ElementId>,
    buttons: Vec<Button>,
    cx: &App,
) -> ObservedElement<Stateful<Div>> {
    let line = cx.global::<Palette>().line_strong;
    let last = buttons.len().saturating_sub(1);
    let group = h_flex()
        .id(id)
        .test_support()
        .flex_none()
        .border_1()
        .border_color(line)
        .rounded(px(RADIUS));

    buttons
        .into_iter()
        .enumerate()
        .fold(group, |group, (index, button)| {
            group
                .when(index > 0, |group| {
                    group.child(div().flex_none().w(px(1.)).h(px(SEGMENT_HEIGHT)).bg(line))
                })
                .child(
                    button
                        .rounded(px(0.))
                        .when(index == 0, |button| {
                            button
                                .rounded_tl(px(SEGMENT_CORNER))
                                .rounded_bl(px(SEGMENT_CORNER))
                        })
                        .when(index == last, |button| {
                            button
                                .rounded_tr(px(SEGMENT_CORNER))
                                .rounded_br(px(SEGMENT_CORNER))
                        }),
                )
        })
}

pub fn start_row(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    keys: Option<SharedString>,
    cx: &App,
) -> Button {
    let palette = cx.global::<Palette>();
    let label = label.into();
    let button = ghost(
        id,
        palette.text,
        palette.text,
        palette.hover,
        palette.active,
        cx,
    );

    inset_focus_ring(button, palette.accent)
        .w_full()
        .h(px(START_ROW_HEIGHT))
        .px(px(START_ROW_PADDING))
        .accessibility_label(label.clone())
        // a kit button centers its content
        .child(
            h_flex()
                .w_full()
                .gap(px(START_ROW_GAP))
                .child(div().text_base().child(label.clone()).test_text(label))
                .when_some(keys, |row, keys| row.child(keycaps(&keys, cx))),
        )
}

pub fn panel_head(cx: &App) -> Div {
    let metrics = cx.global::<Metrics>();

    h_flex()
        .h(metrics.panel_head)
        .px(px(PANEL_PADDING))
        .gap(px(GAP))
        .flex_none()
        .border_b_1()
        .border_color(cx.global::<Palette>().line)
}

pub fn panel_title(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .px(px(PANEL_TITLE_PADDING))
        .text_base()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.global::<Palette>().text)
        .child(text.into())
}

pub fn status_bar(cx: &App) -> Div {
    let palette = cx.global::<Palette>();

    h_flex()
        .h(cx.global::<Metrics>().status_bar)
        .px(px(PANEL_PADDING))
        .gap(px(GAP))
        .flex_none()
        .bg(palette.chrome)
        .border_t_1()
        .border_color(palette.line)
        .text_size(px(STATUS_TEXT_SIZE))
        .text_color(palette.muted)
}

pub fn empty_state(text: impl Into<SharedString>, cx: &App) -> Div {
    let palette = cx.global::<Palette>();
    let text = text.into();

    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap(px(EMPTY_GAP))
        .text_base()
        .text_center()
        .text_color(palette.muted)
        .child(
            div()
                .max_w(px(EMPTY_MAX_WIDTH))
                .child(text.clone())
                .test_text(text),
        )
}

pub fn status_note(text: impl Into<SharedString>, cx: &App) -> Div {
    let text = text.into();

    h_flex()
        .gap(px(NOTE_GAP))
        .px(px(NOTICE_PADDING))
        .whitespace_nowrap()
        .child(Spinner::new().xsmall().color(cx.global::<Palette>().faint))
        .child(div().child(text.clone()).test_text(text))
}

pub fn failed_state(
    title: impl Into<SharedString>,
    detail: impl Into<SharedString>,
    cx: &App,
) -> Div {
    let palette = cx.global::<Palette>();
    let title = title.into();
    let detail = detail.into();

    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .p(px(FAILED_PADDING))
        .gap(px(FAILED_GAP))
        .text_base()
        .text_center()
        .child(
            div()
                .text_color(palette.error)
                .child(title.clone())
                .test_text(title),
        )
        .child(
            div()
                .font_family(cx.theme().mono_font_family.clone())
                .text_color(palette.muted)
                .child(detail.clone())
                .test_text(detail),
        )
}
