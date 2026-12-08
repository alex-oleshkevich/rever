use gpui_kit::base::TestTextExt as _;
use gpui_kit::component::command::{Command, CommandState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, BoxShadow, Div, Entity, Hsla, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, Styled as _, TestSupportExt as _, Window, deferred, div, point, px, relative,
};

use crate::theme::Palette;

const TOP: f32 = 64.;
const WIDTH: f32 = 560.;
const MAX_WIDTH: f32 = 0.9;
const RADIUS: f32 = 6.;
const SHADOW_OFFSET_Y: f32 = 6.;
const SHADOW_BLUR: f32 = 24.;
const MAX_HEIGHT: f32 = 0.5;
const ROW_GAP: f32 = 8.;
const KEYS_PADDING: f32 = 24.;
const KEYS_TEXT_SIZE: f32 = 12.;

pub fn palette(state: &Entity<CommandState>, window: &Window) -> Command {
    Command::new(state)
        .bordered(false)
        .large()
        .aria_label("Search")
        .placeholder("")
        .empty(|_, _, _| div())
        .max_h(window.viewport_size().height * MAX_HEIGHT)
}

pub fn palette_layer(
    palette: Command,
    on_dismiss: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    let colors = cx.global::<Palette>();

    let frame = div()
        .id("palette")
        .test_support()
        .w(px(WIDTH))
        .max_w(relative(MAX_WIDTH))
        .bg(colors.panel)
        .border_1()
        .border_color(colors.line)
        .rounded(px(RADIUS))
        .shadow(vec![BoxShadow {
            color: colors.shadow,
            offset: point(px(0.), px(SHADOW_OFFSET_Y)),
            blur_radius: px(SHADOW_BLUR),
            spread_radius: px(0.),
            inset: false,
        }])
        .overflow_hidden()
        .occlude()
        .on_mouse_down_out(move |_, window, cx| on_dismiss(window, cx))
        .child(palette);

    deferred(
        div()
            .absolute()
            .top(px(TOP))
            .w_full()
            .flex()
            .justify_center()
            .child(frame),
    )
}

pub fn option_row(label: impl Into<SharedString>, keys: Option<SharedString>, cx: &App) -> Div {
    let colors = cx.global::<Palette>();
    row(label.into(), keys, false, colors.text, cx)
}

pub fn disabled_option_row(
    label: impl Into<SharedString>,
    keys: Option<SharedString>,
    cx: &App,
) -> Div {
    let colors = cx.global::<Palette>();
    row(label.into(), keys, false, colors.faint, cx)
}

pub fn shortcut_row(label: impl Into<SharedString>, keys: SharedString, cx: &App) -> Div {
    let colors = cx.global::<Palette>();
    row(label.into(), Some(keys), true, colors.text, cx)
}

fn row(
    label: SharedString,
    keys: Option<SharedString>,
    mono: bool,
    label_color: Hsla,
    cx: &App,
) -> Div {
    let colors = cx.global::<Palette>();

    h_flex()
        .flex_1()
        .min_w_0()
        .gap(px(ROW_GAP))
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_base()
                .text_color(label_color)
                .child(label),
        )
        .when_some(keys, |row, keys| {
            row.child(
                div()
                    .ml_auto()
                    .pl(px(KEYS_PADDING))
                    .text_color(colors.faint)
                    .text_size(px(KEYS_TEXT_SIZE))
                    .whitespace_nowrap()
                    .when(mono, |keys| {
                        keys.font_family(cx.theme().mono_font_family.clone())
                    })
                    .child(keys.clone())
                    .test_text(keys),
            )
        })
}
