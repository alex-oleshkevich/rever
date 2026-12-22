use gpui_kit::base::TestTextExt as _;
use gpui_kit::component::command::{Command, CommandState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, BoxShadow, Div, Entity, Hsla, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, Styled as _, TestSupportExt as _, Window, deferred, div, point, px, relative,
};

use crate::theme::Palette;

const TOP: f32 = 48.;
const WIDTH: f32 = 544.;
const MAX_WIDTH: f32 = 0.9;
const RADIUS: f32 = 6.;
const SHADOW_OFFSET_Y: f32 = 12.;
const SHADOW_BLUR: f32 = 40.;
const MAX_HEIGHT: f32 = 0.5;
const LIST_HEIGHT: f32 = 384.;
const FOOTER_HEIGHT: f32 = 32.;
const FOOTER_PADDING: f32 = 10.;
const FOOTER_GAP: f32 = 6.;
const FOOTER_TEXT_SIZE: f32 = 12.;
const KEYCAP_HEIGHT: f32 = 21.;
const KEYCAP_MIN_WIDTH: f32 = 20.;
const KEYCAP_PADDING: f32 = 5.;
const KEYCAP_BOTTOM_BORDER: f32 = 2.;
const KEYCAP_RADIUS: f32 = 4.;
const KEYCAP_TEXT_SIZE: f32 = 11.;
const ROW_GAP: f32 = 8.;
const NOTE_PADDING_X: f32 = 12.;
const NOTE_PADDING_Y: f32 = 8.;
const KEYS_PADDING: f32 = 24.;
const KEYS_TEXT_SIZE: f32 = 12.;

pub fn palette(state: &Entity<CommandState>, window: &Window) -> Command {
    Command::new(state)
        .bordered(false)
        .large()
        .aria_label("Search")
        .placeholder("")
        .empty(|_, _, cx| {
            let text = "No matches";
            div()
                .px(px(NOTE_PADDING_X))
                .py(px(NOTE_PADDING_Y))
                .text_color(cx.global::<Palette>().faint)
                .child(text)
                .test_text(text)
        })
        .max_h(px(LIST_HEIGHT).min(window.viewport_size().height * MAX_HEIGHT))
}

pub fn palette_footer(command: Command, action: &'static str) -> Command {
    command.footer(move |state, _, cx| {
        if state.matched_count() == 0 {
            return div();
        }
        let colors = cx.global::<Palette>();
        let keycap = div()
            .flex()
            .items_center()
            .justify_center()
            .h(px(KEYCAP_HEIGHT))
            .min_w(px(KEYCAP_MIN_WIDTH))
            .px(px(KEYCAP_PADDING))
            .bg(colors.panel)
            .border_1()
            .border_b(px(KEYCAP_BOTTOM_BORDER))
            .border_color(colors.line_strong)
            .rounded(px(KEYCAP_RADIUS))
            .text_size(px(KEYCAP_TEXT_SIZE))
            .child("Enter")
            .test_text("Enter");

        div().child(
            h_flex()
                .id("palette-footer")
                .test_support()
                .h(px(FOOTER_HEIGHT))
                .px(px(FOOTER_PADDING))
                .gap(px(FOOTER_GAP))
                .justify_end()
                .border_t_1()
                .border_color(colors.line)
                .text_size(px(FOOTER_TEXT_SIZE))
                .text_color(colors.muted)
                .child(div().child(action).test_text(action))
                .child(keycap),
        )
    })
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
        .bg(colors.raised)
        .border_1()
        .border_color(colors.line_strong)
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

pub fn file_row(name: impl Into<SharedString>, folder: Option<SharedString>, cx: &App) -> Div {
    let colors = cx.global::<Palette>();
    let faint = colors.faint;
    let name = name.into();
    let name = div().child(name.clone()).test_text(name);
    row(name, None, false, colors.text, cx).when_some(folder, |row, folder| {
        row.child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(faint)
                .child(folder.clone())
                .test_text(folder),
        )
    })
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
    label: impl IntoElement,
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
                    .text_color(colors.muted)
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
