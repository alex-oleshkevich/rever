use gpui_kit::base::TestTextExt as _;
use gpui_kit::component::command::{Command, CommandState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, BoxShadow, Div, Entity, Hsla, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, Styled as _, TestSupportExt as _, Window, deferred, div, point, px, relative,
};

use crate::keys::keycap;
use crate::rem_scope::kit_rem;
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
const ROW_GAP: f32 = 8.;
const NOTE_PADDING_X: f32 = 12.;
const NOTE_PADDING_Y: f32 = 8.;
const KEYS_PADDING: f32 = 24.;
const KEYS_TEXT_SIZE: f32 = 12.;
const SCROLLBAR_SPACE: f32 = 8.;
// the kit's py_1p5 around a row
const ITEM_PADDING_REMS: f32 = 0.375;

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
                .child(keycap("Enter".into(), cx)),
        )
    })
}

pub fn palette_layer(
    palette: impl IntoElement,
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
    row(label.into(), keys, false, colors.text, colors.muted, cx)
}

pub fn command_row(label: impl Into<SharedString>, keys: Option<SharedString>, cx: &App) -> Div {
    let colors = cx.global::<Palette>();
    row(label.into(), keys, false, colors.text, colors.faint, cx).pr(px(SCROLLBAR_SPACE))
}

pub fn file_row(name: impl Into<SharedString>, folder: Option<SharedString>, cx: &App) -> Div {
    let color = cx.global::<Palette>().text;
    named_row(name.into(), folder, color, cx)
}

pub(crate) fn named_row(
    name: SharedString,
    folder: Option<SharedString>,
    name_color: Hsla,
    cx: &App,
) -> Div {
    let faint = cx.global::<Palette>().faint;
    let name = div().child(name.clone()).test_text(name);

    row(name, None, false, name_color, faint, cx).when_some(folder, |row, folder| {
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
    row(label.into(), keys, false, colors.faint, colors.muted, cx)
}

pub fn shortcut_row(label: impl Into<SharedString>, keys: SharedString, cx: &App) -> Div {
    let colors = cx.global::<Palette>();
    // the list is drawn at the kit's rem for its headings; the row gives back the extra padding
    let extra = (kit_rem(cx) - cx.theme().font_size) * ITEM_PADDING_REMS;
    row(
        label.into(),
        Some(keys),
        true,
        colors.text,
        colors.faint,
        cx,
    )
    .my(-extra)
    .pr(px(SCROLLBAR_SPACE))
}

fn row(
    label: impl IntoElement,
    keys: Option<SharedString>,
    mono: bool,
    label_color: Hsla,
    keys_color: Hsla,
    cx: &App,
) -> Div {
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
                .text_size(cx.theme().font_size)
                .text_color(label_color)
                .child(label),
        )
        .when_some(keys, |row, keys| {
            row.child(
                div()
                    .ml_auto()
                    .pl(px(KEYS_PADDING))
                    .text_color(keys_color)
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
