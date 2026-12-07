use gpui_kit::TestAppContext;
use rever::workspace::{ToggleAssistant, ToggleSidebar, ToggleTerminal, ToggleZen, bind_keys};

// GIVEN gpui_kit is initialized
// WHEN bind_keys is called
// THEN it does not panic
// AND each of the four toggle actions has a key binding
#[gpui_kit::test]
fn bind_keys_parses(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        bind_keys(cx);

        let keymap = cx.key_bindings();
        let keymap = keymap.borrow();
        assert!(keymap.bindings_for_action(&ToggleSidebar).count() > 0);
        assert!(keymap.bindings_for_action(&ToggleAssistant).count() > 0);
        assert!(keymap.bindings_for_action(&ToggleTerminal).count() > 0);
        assert!(keymap.bindings_for_action(&ToggleZen).count() > 0);
    });
}
