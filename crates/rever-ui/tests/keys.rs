use gpui_kit::base::test_support::texts;
use gpui_kit::component::theme::ThemeMode;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    AppContext, Context, IntoElement, KeyBinding, Render, TestAppContext, Window, px, size,
};
use rever_ui::{Palette, apply_theme, key_text, keycaps};

gpui_kit::actions!(test_keys, [One, Two, Three, Four, Five, Six, Seven, Eight]);

const UI_FONT_SIZE: f32 = 14.;
const CODE_FONT_SIZE: f32 = 13.;
const KEYCAP_HEIGHT: f32 = 21.;

// GIVEN gpui_kit is initialized
// AND, with no context, "ctrl-shift-p" is bound to One, "ctrl-k z" to Two, "?" to Three,
// "ctrl-`" to Four and "alt-enter" to Five
// WHEN key_text is asked for each action
// THEN One is "Ctrl-Shift-P", Two is "Ctrl-K Z", Three is "?", Four is "Ctrl-`"
// AND Five is "Alt-Enter"
// Superseded 2026-12-23 (E27, Changed): THEN One is "Ctrl+Shift+P", Two is "Ctrl+K Z", Four is "Ctrl+`", Five is "Alt+Enter"
#[cfg(not(target_os = "macos"))]
#[gpui_kit::test]
fn key_text_formats_modifiers_and_chords(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.bind_keys([
            KeyBinding::new("ctrl-shift-p", One, None),
            KeyBinding::new("ctrl-k z", Two, None),
            KeyBinding::new("?", Three, None),
            KeyBinding::new("ctrl-`", Four, None),
            KeyBinding::new("alt-enter", Five, None),
        ]);

        assert_eq!(key_text(&One, cx), Some("Ctrl+Shift+P".into()));
        assert_eq!(key_text(&Two, cx), Some("Ctrl+K Z".into()));
        assert_eq!(key_text(&Three, cx), Some("?".into()));
        assert_eq!(key_text(&Four, cx), Some("Ctrl+`".into()));
        assert_eq!(key_text(&Five, cx), Some("Alt+Enter".into()));
    });
}

// GIVEN gpui_kit is initialized
// AND Six has no binding
// WHEN key_text is asked for Six
// THEN it is None
#[gpui_kit::test]
fn key_text_is_none_when_unbound(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);

        assert_eq!(key_text(&Six, cx), None);
    });
}

// GIVEN gpui_kit is initialized
// AND "ctrl-a" and then "ctrl-alt-a" are bound to Seven
// WHEN key_text is asked for Seven
// THEN it is "Ctrl-Alt-A"
// Superseded 2026-12-23 (E27, Changed): THEN it is "Ctrl+Alt+A"
#[cfg(not(target_os = "macos"))]
#[gpui_kit::test]
fn key_text_shows_the_last_binding(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.bind_keys([KeyBinding::new("ctrl-a", Seven, None)]);
        cx.bind_keys([KeyBinding::new("ctrl-alt-a", Seven, None)]);

        assert_eq!(key_text(&Seven, cx), Some("Ctrl+Alt+A".into()));
    });
}

// E27, AC 8
// GIVEN gpui_kit is initialized
// AND "v" is bound to Eight
// WHEN key_text is asked for Eight
// THEN it is "V"
#[gpui_kit::test]
fn key_text_capitalizes_a_single_key(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.bind_keys([KeyBinding::new("v", Eight, None)]);

        assert_eq!(key_text(&Eight, cx), Some("V".into()));
    });
}

struct Caps(&'static str);

impl Render for Caps {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        keycaps(self.0, cx)
    }
}

fn drawn_caps(cx: &mut TestAppContext, keys: &'static str) -> Vec<String> {
    cx.update(|cx| {
        gpui_kit::init(cx);
        apply_theme(
            ThemeMode::Dark,
            Palette::dark(),
            px(UI_FONT_SIZE),
            px(CODE_FONT_SIZE),
            cx,
        );
    });
    let window = cx.open_window(size(px(400.), px(100.)), move |_, _| Caps(keys));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let mut caps = texts(window);
        caps.sort_by(|a, b| a.bounds().left().partial_cmp(&b.bounds().left()).unwrap());
        caps.dedup_by(|a, b| a.bounds() == b.bounds());
        for cap in &caps {
            assert_eq!(f32::from(cap.bounds().size.height), KEYCAP_HEIGHT);
        }
        caps.iter().map(|cap| cap.text().to_string()).collect()
    })
    .unwrap()
}

// E27, AC 8
// GIVEN the dark theme
// WHEN keycaps("Ctrl+K Z") is drawn
// THEN the caps "Ctrl", "K" and "Z" are shown from left to right
// AND no cap is "+"
// AND each cap is 21 px high
#[cfg(target_os = "linux")]
#[gpui_kit::test]
fn keycaps_split_a_chord_into_caps(cx: &mut TestAppContext) {
    assert_eq!(drawn_caps(cx, "Ctrl+K Z"), ["Ctrl", "K", "Z"]);
}

// E27, AC 8
// GIVEN the dark theme
// WHEN keycaps("Ctrl++") is drawn
// THEN the caps "Ctrl" and "+" are shown
#[cfg(target_os = "linux")]
#[gpui_kit::test]
fn keycaps_keep_a_plus_key(cx: &mut TestAppContext) {
    assert_eq!(drawn_caps(cx, "Ctrl++"), ["Ctrl", "+"]);
}
