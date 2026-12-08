use gpui_kit::{Action, App, KeybindingKeystroke, SharedString};

pub fn key_text(action: &dyn Action, cx: &App) -> Option<SharedString> {
    let keymap = cx.key_bindings();
    let keymap = keymap.borrow();
    let binding = keymap.bindings_for_action(action).next_back()?;
    let keystrokes = binding.keystrokes();
    let single_keystroke = keystrokes.len() == 1;
    let text = keystrokes
        .iter()
        .map(|keystroke| keystroke_text(keystroke, single_keystroke))
        .collect::<Vec<_>>()
        .join(" ");

    Some(text.into())
}

fn keystroke_text(keystroke: &KeybindingKeystroke, single_keystroke: bool) -> String {
    let modifiers = keystroke.modifiers();
    let platform = if cfg!(target_os = "macos") {
        "Cmd"
    } else if cfg!(target_os = "windows") {
        "Win"
    } else {
        "Super"
    };

    let mut parts = Vec::new();
    if modifiers.control {
        parts.push("Ctrl".to_string());
    }
    if modifiers.platform {
        parts.push(platform.to_string());
    }
    if modifiers.alt {
        parts.push("Alt".to_string());
    }
    if modifiers.shift {
        parts.push("Shift".to_string());
    }
    let key = keystroke.key();
    if single_keystroke && parts.is_empty() && key.chars().count() == 1 {
        return key.to_string();
    }
    parts.push(key_label(key));

    parts.join("-")
}

fn key_label(key: &str) -> String {
    if key == "escape" {
        return "Esc".to_string();
    }

    let mut chars = key.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}
