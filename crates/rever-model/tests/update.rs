use std::sync::Arc;

use rever_model::{
    Appearance, Binding, Effect, Layout, Msg, Notice, NoticeId, NoticeSource, PanelLayout, Setting,
    Settings, State, Theme, UiMsg, WindowLayout, update,
};

// GIVEN Settings::default()
// THEN the theme is dark
// AND the UI font size is 14
// AND the code font size is 13
// Superseded 2026-12-23 (E27, Changed): the theme is system
#[test]
fn default_settings_are_system_14_13() {
    assert_eq!(
        Settings::default(),
        Settings {
            theme: Theme::System,
            ui_font_size: 14,
            code_font_size: 13,
            single_key_shortcuts: true,
            ..Settings::default()
        }
    );
}

// GIVEN a fresh state
// WHEN the user sets the UI font size to 16
// THEN the UI font size is 16
// AND the theme is still dark
// AND one write effect for that setting is returned
// Superseded 2026-12-23 (E27, Changed): the theme is still system
#[test]
fn set_setting_changes_and_writes() {
    let mut state = State::default();

    let effects = update(
        &mut state,
        Msg::Ui(UiMsg::SetSetting(Setting::UiFontSize(16))),
    );

    assert_eq!(state.settings.ui_font_size, 16);
    assert_eq!(state.settings.theme, Theme::System);
    assert_eq!(effects, vec![Effect::WriteSetting(Setting::UiFontSize(16))]);
}

// GIVEN a fresh state
// WHEN the user sets the theme to dark
// THEN no effect is returned
// AND the settings Arc is the same pointer
// Superseded 2026-12-23 (E27, Changed): WHEN the user sets the theme to system
#[test]
fn set_same_value_does_nothing() {
    let mut state = State::default();
    let before = Arc::clone(&state.settings);

    let effects = update(
        &mut state,
        Msg::Ui(UiMsg::SetSetting(Setting::Theme(Theme::System))),
    );

    assert!(effects.is_empty());
    assert!(Arc::ptr_eq(&before, &state.settings));
}

// GIVEN a fresh state
// WHEN the user asks to reload settings
// THEN one load effect is returned
// AND the settings Arc is the same pointer
#[test]
fn reload_asks_for_a_load() {
    let mut state = State::default();
    let before = Arc::clone(&state.settings);

    let effects = update(&mut state, Msg::Ui(UiMsg::ReloadSettings));

    assert_eq!(effects, vec![Effect::LoadSettings]);
    assert!(Arc::ptr_eq(&before, &state.settings));
}

// GIVEN a fresh state
// WHEN the loaded settings equal the current ones
// THEN the settings Arc is the same pointer
// AND no effect is returned
#[test]
fn loaded_equal_settings_keep_the_arc() {
    let mut state = State::default();
    let before = Arc::clone(&state.settings);

    let effects = update(&mut state, Msg::Settings(Ok(Settings::default())));

    assert!(Arc::ptr_eq(&before, &state.settings));
    assert!(effects.is_empty());
}

// GIVEN a state that shows a settings error
// WHEN the loaded settings change the UI font size to 16
// THEN the settings hold the loaded values
// AND no settings notice is left
// AND no effect is returned
#[test]
fn loaded_settings_replace_and_clear_the_notice() {
    let mut state = State::default();
    update(&mut state, Msg::Settings(Err("bad settings".into())));
    let loaded = Settings {
        ui_font_size: 16,
        ..Settings::default()
    };

    let effects = update(&mut state, Msg::Settings(Ok(loaded.clone())));

    assert_eq!(*state.settings, loaded);
    assert!(state.notices.is_empty());
    assert!(effects.is_empty());
}

// GIVEN a fresh state
// WHEN loading settings fails with "first"
// AND loading settings fails with "second"
// THEN the settings Arc is the same pointer as before
// AND exactly one settings notice shows "second"
// AND its id is greater than the first one's
#[test]
fn load_error_keeps_settings_and_shows_one_notice() {
    let mut state = State::default();
    let before = Arc::clone(&state.settings);
    update(&mut state, Msg::Settings(Err("first".into())));
    let first = state.notices[0].notice_id;

    let effects = update(&mut state, Msg::Settings(Err("second".into())));

    assert!(Arc::ptr_eq(&before, &state.settings));
    assert!(effects.is_empty());
    assert_eq!(state.notices.len(), 1);
    assert_eq!(state.notices[0].source, NoticeSource::Settings);
    assert_eq!(&*state.notices[0].text, "second");
    assert!(state.notices[0].notice_id > first);
}

// GIVEN a fresh state
// WHEN writing a setting fails with "could not write"
// THEN one settings notice shows "could not write"
// AND one load effect is returned
#[test]
fn write_failure_shows_a_notice_and_reloads() {
    let mut state = State::default();

    let effects = update(
        &mut state,
        Msg::SettingsWriteFailed("could not write".into()),
    );

    assert_eq!(state.notices.len(), 1);
    assert_eq!(&*state.notices[0].text, "could not write");
    assert_eq!(effects, vec![Effect::LoadSettings]);
}

// GIVEN a state with two notices, ids 1 and 2
// WHEN the user dismisses notice 1
// THEN only notice 2 is left
// AND no effect is returned
// AND dismissing an unknown id leaves the notices unchanged
#[test]
fn dismiss_removes_only_that_notice() {
    let mut state = State::default();
    state.notices = vec![
        Notice {
            notice_id: NoticeId(1),
            source: NoticeSource::Settings,
            text: "first".into(),
        },
        Notice {
            notice_id: NoticeId(2),
            source: NoticeSource::Settings,
            text: "second".into(),
        },
    ]
    .into();

    let effects = update(&mut state, Msg::Ui(UiMsg::DismissNotice(NoticeId(1))));

    assert!(effects.is_empty());
    assert_eq!(state.notices.len(), 1);
    assert_eq!(state.notices[0].notice_id, NoticeId(2));

    update(&mut state, Msg::Ui(UiMsg::DismissNotice(NoticeId(99))));

    assert_eq!(state.notices.len(), 1);
    assert_eq!(state.notices[0].notice_id, NoticeId(2));
}

// GIVEN a fresh state
// WHEN the user sets the theme to light
// THEN the theme is light
// AND the font sizes are unchanged
// AND one write effect for the theme is returned
// WHEN the user sets the code font size to 15
// THEN the code font size is 15
// AND the theme is still light
// AND the UI font size is still 14
// AND one write effect for the code font size is returned
#[test]
fn set_theme_and_code_font_size_change_and_write() {
    let mut state = State::default();

    let effects = update(
        &mut state,
        Msg::Ui(UiMsg::SetSetting(Setting::Theme(Theme::Light))),
    );

    assert_eq!(
        *state.settings,
        Settings {
            theme: Theme::Light,
            ui_font_size: 14,
            code_font_size: 13,
            single_key_shortcuts: true,
            ..Settings::default()
        }
    );
    assert_eq!(
        effects,
        vec![Effect::WriteSetting(Setting::Theme(Theme::Light))]
    );

    let effects = update(
        &mut state,
        Msg::Ui(UiMsg::SetSetting(Setting::CodeFontSize(15))),
    );

    assert_eq!(
        *state.settings,
        Settings {
            theme: Theme::Light,
            ui_font_size: 14,
            code_font_size: 15,
            single_key_shortcuts: true,
            ..Settings::default()
        }
    );
    assert_eq!(
        effects,
        vec![Effect::WriteSetting(Setting::CodeFontSize(15))]
    );
}

// GIVEN a state that shows a settings error
// WHEN the loaded settings equal the current ones
// THEN no settings notice is left
// AND the settings Arc is the same pointer
// AND no effect is returned
#[test]
fn loaded_equal_settings_clear_the_notice() {
    let mut state = State::default();
    update(&mut state, Msg::Settings(Err("bad settings".into())));
    let before = Arc::clone(&state.settings);

    let effects = update(&mut state, Msg::Settings(Ok(Settings::default())));

    assert!(state.notices.is_empty());
    assert!(Arc::ptr_eq(&before, &state.settings));
    assert!(effects.is_empty());
}

// GIVEN a fresh state
// THEN the sidebar is open at 270 px
// AND the terminal is closed at 240 px
// AND the assistant is closed at 360 px
// Superseded 2026-12-23 (E27, Changed): the sidebar is open at 264 px and the terminal is closed at 210 px, with no appearance stored
#[test]
fn default_layout() {
    let state = State::default();

    assert_eq!(
        state.layout,
        Layout {
            sidebar: PanelLayout {
                open: true,
                size: 264,
            },
            terminal: PanelLayout {
                open: false,
                size: 210,
            },
            assistant: PanelLayout {
                open: false,
                size: 360,
            },
            window: None,
            appearance: None,
        }
    );
}

// AC 2
// GIVEN a fresh state
// WHEN the user sets the UI font to "Inter"
// AND sets it to "Inter" again
// THEN the UI font is "Inter"
// AND one write effect for that setting is returned
// AND the second set returns no effect
#[test]
fn set_ui_font_writes_once() {
    let mut state = State::default();
    let setting = Setting::UiFont("Inter".to_string());

    let effects = update(&mut state, Msg::Ui(UiMsg::SetSetting(setting.clone())));
    assert_eq!(state.settings.ui_font, "Inter");
    assert_eq!(effects, vec![Effect::WriteSetting(setting.clone())]);

    let effects = update(&mut state, Msg::Ui(UiMsg::SetSetting(setting)));
    assert!(effects.is_empty());
}

// AC 5
// GIVEN a fresh state
// WHEN the system appearance is reported as dark
// AND it is reported as dark again
// THEN the stored appearance is dark
// AND one save effect for the layout is returned
// AND the second report returns no effect
#[test]
fn set_appearance_saves_once() {
    let mut state = State::default();

    let effects = update(&mut state, Msg::Ui(UiMsg::SetAppearance(Appearance::Dark)));
    assert_eq!(state.layout.appearance, Some(Appearance::Dark));
    assert_eq!(effects, vec![Effect::SaveLayout(state.layout)]);

    let effects = update(&mut state, Msg::Ui(UiMsg::SetAppearance(Appearance::Dark)));
    assert!(effects.is_empty());
}

// GIVEN a fresh state
// WHEN the user sets a layout with the sidebar closed and 300 px wide
// THEN the layout is stored
// AND one save effect for that layout is returned
#[test]
fn set_layout_saves() {
    let mut state = State::default();
    let layout = Layout {
        sidebar: PanelLayout {
            open: false,
            size: 300,
        },
        ..Layout::default()
    };

    let effects = update(&mut state, Msg::Ui(UiMsg::SetLayout(layout)));

    assert_eq!(state.layout, layout);
    assert_eq!(effects, vec![Effect::SaveLayout(layout)]);
}

// GIVEN a fresh state
// WHEN the user sets the layout it already has
// THEN no effect is returned
// AND the layout is unchanged
#[test]
fn same_layout_saves_nothing() {
    let mut state = State::default();
    let layout = state.layout;

    let effects = update(&mut state, Msg::Ui(UiMsg::SetLayout(layout)));

    assert!(effects.is_empty());
    assert_eq!(state.layout, layout);
}

// GIVEN a fresh state
// WHEN the user saves the window at x 10, y 20, 1400 by 900, maximized
// THEN the window is stored in the layout
// AND one save effect for the layout is returned
#[test]
fn set_window_saves() {
    let mut state = State::default();
    let window = WindowLayout {
        x: 10,
        y: 20,
        width: 1400,
        height: 900,
        maximized: true,
    };

    let effects = update(&mut state, Msg::Ui(UiMsg::SetWindow(window)));

    assert_eq!(state.layout.window, Some(window));
    assert_eq!(effects, vec![Effect::SaveLayout(state.layout)]);
}

// GIVEN a state that has saved the window
// WHEN the same window is saved again
// THEN no effect is returned
#[test]
fn same_window_saves_nothing() {
    let mut state = State::default();
    let window = WindowLayout {
        x: 10,
        y: 20,
        width: 1400,
        height: 900,
        maximized: true,
    };
    update(&mut state, Msg::Ui(UiMsg::SetWindow(window)));

    let effects = update(&mut state, Msg::Ui(UiMsg::SetWindow(window)));

    assert!(effects.is_empty());
}

// GIVEN the default layout
// THEN the window is not set
#[test]
fn default_layout_has_no_window() {
    assert_eq!(Layout::default().window, None);
}

// GIVEN Settings::default()
// THEN single key shortcuts are on
#[test]
fn default_single_key_shortcuts_on() {
    assert!(Settings::default().single_key_shortcuts);
}

// GIVEN a fresh state
// THEN the keymap is empty
#[test]
fn default_keymap_is_empty() {
    assert!(State::default().keymap.is_empty());
}

// GIVEN a fresh state
// WHEN the user asks to reload the keymap
// THEN one keymap load effect is returned
#[test]
fn reload_keymap_asks_for_a_load() {
    let mut state = State::default();

    let effects = update(&mut state, Msg::Ui(UiMsg::ReloadKeymap));

    assert_eq!(effects, vec![Effect::LoadKeymap]);
}

// GIVEN a fresh state
// WHEN the loaded keymap is ctrl-alt-b in Workspace for rever::ToggleSidebar
// THEN the keymap is that one binding
// AND no effect is returned
#[test]
fn loaded_keymap_replaces() {
    let mut state = State::default();
    let loaded = vec![binding("Workspace", "ctrl-alt-b", "rever::ToggleSidebar")];

    let effects = update(&mut state, Msg::Keymap(Ok(loaded)));

    assert_eq!(
        *state.keymap,
        [binding("Workspace", "ctrl-alt-b", "rever::ToggleSidebar")]
    );
    assert!(effects.is_empty());
}

// GIVEN a state whose keymap is ctrl-alt-b in Workspace for rever::ToggleSidebar
// WHEN the same keymap is loaded again
// THEN the keymap Arc is the same pointer as before
#[test]
fn loaded_equal_keymap_keeps_the_arc() {
    let mut state = State::default();
    let loaded = vec![binding("Workspace", "ctrl-alt-b", "rever::ToggleSidebar")];
    update(&mut state, Msg::Keymap(Ok(loaded.clone())));
    let before = Arc::clone(&state.keymap);

    update(&mut state, Msg::Keymap(Ok(loaded)));

    assert!(Arc::ptr_eq(&before, &state.keymap));
}

// GIVEN a fresh state
// WHEN loading the keymap fails with "first"
// AND loading the keymap fails with "second"
// THEN the keymap Arc is the same pointer as before
// AND exactly one keymap notice shows "second"
// AND no effect is returned
#[test]
fn keymap_load_error_keeps_keymap_and_shows_one_notice() {
    let mut state = State::default();
    let before = Arc::clone(&state.keymap);
    update(&mut state, Msg::Keymap(Err("first".into())));

    let effects = update(&mut state, Msg::Keymap(Err("second".into())));

    assert!(Arc::ptr_eq(&before, &state.keymap));
    assert_eq!(state.notices.len(), 1);
    assert_eq!(state.notices[0].source, NoticeSource::Keymap);
    assert_eq!(&*state.notices[0].text, "second");
    assert!(effects.is_empty());
}

// GIVEN a state that shows a keymap error
// WHEN the loaded keymap is empty, which equals the current keymap
// THEN no notice is left
#[test]
fn loaded_keymap_clears_the_file_notice() {
    let mut state = State::default();
    update(&mut state, Msg::Keymap(Err("bad".into())));

    update(&mut state, Msg::Keymap(Ok(Vec::new())));

    assert!(state.notices.is_empty());
}

// GIVEN a fresh state
// WHEN the entry check reports unknown action "rever::Nope"
// THEN one notice from the keymap entry shows that text
// AND no effect is returned
// WHEN the entry check reports no error
// THEN no notice is left
// AND no effect is returned
#[test]
fn keymap_check_shows_and_clears_its_notice() {
    let mut state = State::default();

    let effects = update(
        &mut state,
        Msg::Ui(UiMsg::KeymapChecked(Some(
            "keymap.toml: unknown action \"rever::Nope\"".into(),
        ))),
    );

    assert_eq!(state.notices.len(), 1);
    assert_eq!(state.notices[0].source, NoticeSource::KeymapEntry);
    assert_eq!(
        &*state.notices[0].text,
        "keymap.toml: unknown action \"rever::Nope\""
    );
    assert!(effects.is_empty());

    let effects = update(&mut state, Msg::Ui(UiMsg::KeymapChecked(None)));

    assert!(state.notices.is_empty());
    assert!(effects.is_empty());
}

// GIVEN a fresh state
// WHEN settings fail with "settings"
// AND the keymap file fails with "file"
// AND the entry check fails with "entry"
// THEN the notices read "settings", "file", "entry"
// WHEN the entry check reports no error
// THEN the notices read "settings", "file"
// WHEN the keymap file loads with no bindings
// THEN the notices read "settings"
#[test]
fn keymap_notices_clear_independently() {
    let mut state = State::default();
    update(&mut state, Msg::Settings(Err("settings".into())));
    update(&mut state, Msg::Keymap(Err("file".into())));
    update(
        &mut state,
        Msg::Ui(UiMsg::KeymapChecked(Some("entry".into()))),
    );
    let texts: Vec<&str> = state.notices.iter().map(|n| &*n.text).collect();
    assert_eq!(texts, ["settings", "file", "entry"]);

    update(&mut state, Msg::Ui(UiMsg::KeymapChecked(None)));
    let texts: Vec<&str> = state.notices.iter().map(|n| &*n.text).collect();
    assert_eq!(texts, ["settings", "file"]);

    update(&mut state, Msg::Keymap(Ok(Vec::new())));
    let texts: Vec<&str> = state.notices.iter().map(|n| &*n.text).collect();
    assert_eq!(texts, ["settings"]);
}

// GIVEN a state with a pending keymap entry notice "entry"
// WHEN the keymap loads with its current bindings
// THEN the entry notice "entry" is still there
// WHEN the keymap load fails with "x"
// THEN the entry notice "entry" is still there
#[test]
fn keymap_load_keeps_the_entry_notice() {
    let mut state = State::default();
    update(
        &mut state,
        Msg::Ui(UiMsg::KeymapChecked(Some("entry".into()))),
    );

    let current = state.keymap.to_vec();
    update(&mut state, Msg::Keymap(Ok(current)));

    assert_eq!(state.notices.len(), 1);
    assert_eq!(state.notices[0].source, NoticeSource::KeymapEntry);
    assert_eq!(&*state.notices[0].text, "entry");

    update(&mut state, Msg::Keymap(Err("x".into())));

    assert_eq!(state.notices.len(), 2);
    assert!(
        state
            .notices
            .iter()
            .any(|n| n.source == NoticeSource::KeymapEntry && &*n.text == "entry")
    );
}

fn binding(context: &str, keystrokes: &str, action: &str) -> Binding {
    Binding {
        context: context.into(),
        keystrokes: keystrokes.into(),
        action: action.into(),
    }
}
