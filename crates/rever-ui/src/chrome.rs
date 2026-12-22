use gpui_kit::base::TestTextExt as _;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, IconNamed, Selectable as _, Sizable as _, TitleBar, h_flex,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, Decorations, Div, ElementId, Hsla, InteractiveElement as _, ParentElement as _,
    SharedString, Styled as _, Window, WindowControlArea, div, px,
};

use crate::Metrics;
use crate::theme::Palette;

const RADIUS: f32 = 5.;
const ICON_SIZE: f32 = 14.;
const CARET_SIZE: f32 = 10.;
const GAP: f32 = 4.;
const TITLE_BAR_PADDING: f32 = 12.;
const WINDOW_CONTROLS_MARGIN: f32 = 8.;
const PICKER_PADDING: f32 = 8.;
pub(crate) const PICKER_MAX_WIDTH: f32 = 640.;
const TEXT_BUTTON_PADDING: f32 = 10.;
const TAB_HEIGHT: f32 = 24.;
const TAB_PADDING: f32 = 6.;
const NOTICE_HEIGHT: f32 = 20.;
const NOTICE_PADDING: f32 = 6.;
const STATUS_TEXT_SIZE: f32 = 12.;
const PANEL_PADDING: f32 = 8.;
const PANEL_TITLE_PADDING: f32 = 4.;
const EMPTY_GAP: f32 = 8.;
pub const EMPTY_MAX_WIDTH: f32 = 480.;
const SEPARATOR_PADDING: f32 = 2.;
const NOTE_GAP: f32 = 6.;
const DETAIL_TEXT_SIZE: f32 = 12.;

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

fn window_control(
    id: &'static str,
    icon: IconName,
    hover: Hsla,
    hover_foreground: Hsla,
    palette: Palette,
    metrics: Metrics,
    cx: &App,
) -> Button {
    ghost(id, palette.muted, hover_foreground, hover, hover, cx)
        .rounded(px(0.))
        .px_0()
        .w(metrics.window_control_width)
        .h(metrics.title_bar)
        .child(Icon::new(icon).size(px(ICON_SIZE)))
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
    let metrics = *cx.global::<Metrics>();
    let hidden =
        cfg!(target_os = "macos") || matches!(window.window_decorations(), Decorations::Server);
    let maximize = if window.is_maximized() {
        IconName::WindowRestore
    } else {
        IconName::WindowMaximize
    };

    let supported = window.window_controls();

    h_flex().when(!hidden, |controls| {
        controls
            .ml(px(WINDOW_CONTROLS_MARGIN))
            .when(supported.minimize, |controls| {
                controls.child(
                    window_control(
                        "window-minimize",
                        IconName::WindowMinimize,
                        palette.hover,
                        palette.text,
                        palette,
                        metrics,
                        cx,
                    )
                    .window_control_area(WindowControlArea::Min)
                    .on_click(|_, window, _| window.minimize_window()),
                )
            })
            .when(supported.maximize, |controls| {
                controls.child(
                    window_control(
                        "window-maximize",
                        maximize,
                        palette.hover,
                        palette.text,
                        palette,
                        metrics,
                        cx,
                    )
                    .window_control_area(WindowControlArea::Max)
                    .on_click(|_, window, _| window.zoom_window()),
                )
            })
            .child(
                window_control(
                    "window-close",
                    IconName::WindowClose,
                    palette.close_hover,
                    palette.on_close_hover,
                    palette,
                    metrics,
                    cx,
                )
                .window_control_area(WindowControlArea::Close)
                .on_click(|_, window, _| window.remove_window()),
            )
    })
}

pub fn picker(id: impl Into<ElementId>, label: impl Into<SharedString>, cx: &App) -> Button {
    let palette = cx.global::<Palette>();
    let label = label.into();

    ghost(
        id,
        palette.text,
        palette.text,
        palette.hover,
        palette.hover,
        cx,
    )
    .px(px(PICKER_PADDING))
    .max_w(px(PICKER_MAX_WIDTH))
    .accessibility_label(label.clone())
    .child(
        h_flex()
            .min_w_0()
            .gap(px(GAP))
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_base()
                    .child(label),
            )
            .child(
                Icon::new(IconName::ChevronDown)
                    .size(px(CARET_SIZE))
                    .text_color(palette.faint),
            ),
    )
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
    .toggled(selected)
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

pub fn notice_button(id: impl Into<ElementId>, label: impl Into<SharedString>, cx: &App) -> Button {
    let palette = cx.global::<Palette>();
    let label = label.into();

    ghost(
        id,
        palette.error,
        palette.error,
        palette.hover,
        palette.hover,
        cx,
    )
    .h(px(NOTICE_HEIGHT))
    .px(px(NOTICE_PADDING))
    .accessibility_label(label.clone())
    .child(div().text_size(px(STATUS_TEXT_SIZE)).child(label))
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
        .text_color(cx.global::<Palette>().muted)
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
                .text_color(palette.text)
                .child(text.clone())
                .test_text(text),
        )
}

pub fn title_separator(cx: &App) -> Div {
    div()
        .px(px(SEPARATOR_PADDING))
        .text_color(cx.global::<Palette>().faint)
        .child("/")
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

pub fn error_detail(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_size(px(DETAIL_TEXT_SIZE))
        .font_family(cx.theme().mono_font_family.clone())
        .text_color(cx.global::<Palette>().error)
        .child(text.into())
}
