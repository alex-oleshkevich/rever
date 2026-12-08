use gpui_kit::{KeyBinding, TestAppContext};
use rever_ui::key_text;

gpui_kit::actions!(test_keys, [One, Two, Three, Four, Five, Six, Seven]);

// GIVEN gpui_kit is initialized
// AND, with no context, "ctrl-shift-p" is bound to One, "ctrl-k z" to Two, "?" to Three,
// "ctrl-`" to Four and "alt-enter" to Five
// WHEN key_text is asked for each action
// THEN One is "Ctrl-Shift-P", Two is "Ctrl-K Z", Three is "?", Four is "Ctrl-`"
// AND Five is "Alt-Enter"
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

        assert_eq!(key_text(&One, cx), Some("Ctrl-Shift-P".into()));
        assert_eq!(key_text(&Two, cx), Some("Ctrl-K Z".into()));
        assert_eq!(key_text(&Three, cx), Some("?".into()));
        assert_eq!(key_text(&Four, cx), Some("Ctrl-`".into()));
        assert_eq!(key_text(&Five, cx), Some("Alt-Enter".into()));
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
#[gpui_kit::test]
fn key_text_shows_the_last_binding(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.bind_keys([KeyBinding::new("ctrl-a", Seven, None)]);
        cx.bind_keys([KeyBinding::new("ctrl-alt-a", Seven, None)]);

        assert_eq!(key_text(&Seven, cx), Some("Ctrl-Alt-A".into()));
    });
}
