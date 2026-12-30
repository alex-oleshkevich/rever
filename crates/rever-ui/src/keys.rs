use gpui_kit::base::TestTextExt as _;
use gpui_kit::component::h_flex;
use gpui_kit::component::kbd::Kbd;
use gpui_kit::{
    Action, App, Div, IntoElement, Keystroke, ParentElement as _, SharedString, Styled as _, div,
    px,
};

use crate::theme::Palette;

const KEYCAP_HEIGHT: f32 = 21.;
const KEYCAP_MIN_WIDTH: f32 = 20.;
const KEYCAP_PADDING: f32 = 5.;
const KEYCAP_BOTTOM_BORDER: f32 = 2.;
const KEYCAP_RADIUS: f32 = 4.;
const KEYCAP_TEXT_SIZE: f32 = 12.;
const KEYCAP_GAP: f32 = 3.;
const STROKE_GAP: f32 = 11.;

pub fn key_text(action: &dyn Action, cx: &App) -> Option<SharedString> {
    let keymap = cx.key_bindings();
    let keymap = keymap.borrow();
    let binding = keymap.bindings_for_action(action).next_back()?;
    let text = binding
        .keystrokes()
        .iter()
        .map(|keystroke| {
            Kbd::format(&Keystroke {
                modifiers: *keystroke.modifiers(),
                key: keystroke.key().into(),
                key_char: None,
            })
        })
        .collect::<Vec<_>>()
        .join(" ");

    Some(text.into())
}

pub fn hint(label: &str, action: &dyn Action, cx: &App) -> SharedString {
    match key_text(action, cx) {
        Some(keys) => format!("{label} ({keys})").into(),
        None => label.to_string().into(),
    }
}

pub(crate) fn keycap(key: SharedString, cx: &App) -> impl IntoElement + use<> {
    let palette = cx.global::<Palette>();

    div()
        .flex()
        .items_center()
        .justify_center()
        .h(px(KEYCAP_HEIGHT))
        .min_w(px(KEYCAP_MIN_WIDTH))
        .px(px(KEYCAP_PADDING))
        .bg(palette.panel)
        .border_1()
        .border_b(px(KEYCAP_BOTTOM_BORDER))
        .border_color(palette.line_strong)
        .rounded(px(KEYCAP_RADIUS))
        .text_size(px(KEYCAP_TEXT_SIZE))
        .text_color(palette.muted)
        .child(key.clone())
        .test_text(key)
}

// shortcut: a key named with a space ("Page Down") gets two caps
pub fn keycaps(keys: &str, cx: &App) -> Div {
    let strokes = keys.split(' ').map(|stroke| {
        // a trailing "+" is the plus key, not a separator
        let caps: Vec<&str> = match stroke.strip_suffix('+') {
            Some(modifiers) => modifiers.split_terminator('+').chain(["+"]).collect(),
            None => stroke.split('+').collect(),
        };

        h_flex().gap(px(KEYCAP_GAP)).children(
            caps.into_iter()
                .map(|key| keycap(key.to_string().into(), cx)),
        )
    });

    h_flex()
        .ml_auto()
        .flex_none()
        .gap(px(STROKE_GAP))
        .children(strokes)
}
