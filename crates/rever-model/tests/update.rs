use std::sync::Arc;

use rever_model::{
    Effect, Msg, Notice, NoticeId, NoticeSource, Setting, Settings, State, Theme, UiMsg, update,
};

// GIVEN Settings::default()
// THEN the theme is dark
// AND the UI font size is 14
// AND the code font size is 13
#[test]
fn default_settings_are_dark_14_13() {
    assert_eq!(
        Settings::default(),
        Settings {
            theme: Theme::Dark,
            ui_font_size: 14,
            code_font_size: 13,
        }
    );
}

// GIVEN a fresh state
// WHEN the user sets the UI font size to 16
// THEN the UI font size is 16
// AND the theme is still dark
// AND one write effect for that setting is returned
#[test]
fn set_setting_changes_and_writes() {
    let mut state = State::default();

    let effects = update(
        &mut state,
        Msg::Ui(UiMsg::SetSetting(Setting::UiFontSize(16))),
    );

    assert_eq!(state.settings.ui_font_size, 16);
    assert_eq!(state.settings.theme, Theme::Dark);
    assert_eq!(effects, vec![Effect::WriteSetting(Setting::UiFontSize(16))]);
}

// GIVEN a fresh state
// WHEN the user sets the theme to dark
// THEN no effect is returned
// AND the settings Arc is the same pointer
#[test]
fn set_same_value_does_nothing() {
    let mut state = State::default();
    let before = Arc::clone(&state.settings);

    let effects = update(
        &mut state,
        Msg::Ui(UiMsg::SetSetting(Setting::Theme(Theme::Dark))),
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
