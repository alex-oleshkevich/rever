use std::sync::Arc;

use rever_model::{
    Control, DiffView, Effect, Msg, NoticeSource, Page, ProjectSettings, REGISTRY, ReviewId, Scope,
    Setting, SettingKey, Settings, State, Theme, UiMsg, settings_pages, settings_rows, update,
};

const DEFAULT_UI_FONT_SIZE: u16 = 14;
const DEFAULT_CODE_FONT_SIZE: u16 = 13;
const DEFAULT_CONTEXT_LINES: u16 = 3;
const FONT_SIZE_MIN: u16 = 8;
const FONT_SIZE_MAX: u16 = 32;
const CONTEXT_LINES_MIN: u16 = 0;
const CONTEXT_LINES_MAX: u16 = 99;
const SAMPLE_VALUE: u16 = 5;
const OVERRIDE_CONTEXT_LINES: u16 = 5;

fn split_for_repo() -> Msg {
    Msg::Ui(UiMsg::SetProjectSetting(
        "/repo".into(),
        Setting::DiffView(DiffView::Split),
    ))
}

fn labels(scope: Scope, page: Page) -> Vec<&'static str> {
    settings_rows(scope, page)
        .iter()
        .map(|row| row.label)
        .collect()
}

// GIVEN Settings::default()
// THEN the status bar is shown
// AND the diff view is unified
// AND whitespace changes are not hidden
// AND the context lines are 3
// AND generated files are collapsed
// AND the E1 values are unchanged: dark theme, UI font size 14, code font size 13
// Superseded 2026-12-23 (E27, Changed): the theme is system, not dark
#[test]
fn default_new_settings() {
    let settings = Settings::default();

    assert!(settings.status_bar);
    assert_eq!(settings.diff_view, DiffView::Unified);
    assert!(!settings.hide_whitespace);
    assert_eq!(settings.context_lines, DEFAULT_CONTEXT_LINES);
    assert!(settings.collapse_generated);
    assert_eq!(settings.theme, Theme::System);
    assert_eq!(settings.ui_font_size, DEFAULT_UI_FONT_SIZE);
    assert_eq!(settings.code_font_size, DEFAULT_CODE_FONT_SIZE);
}

// AC 1
// GIVEN Settings::default()
// THEN the theme is system
// AND the UI font is "", the system font
// AND the code font is "", the system font
#[test]
fn default_theme_and_fonts_follow_the_system() {
    let settings = Settings::default();

    assert_eq!(settings.theme, Theme::System);
    assert_eq!(settings.ui_font, "");
    assert_eq!(settings.code_font, "");
}

// GIVEN the settings registry, row by row
// THEN each row has its key, page, label and project flag
// AND the theme row is a dropdown of dark and light
// AND each font size row is a number from 8 to 32, and makes its setting from a number
// AND the context lines row is a number from 0 to 99
// AND each toggle row makes its setting from a bool
// AND the diff view row is a dropdown of unified and split
// Superseded 2026-12-23 (E27, Changed): the theme row is a dropdown of system, dark and light; the two font rows are user only and make their setting from a string
#[test]
fn registry_rows() {
    let rows: Vec<_> = REGISTRY
        .iter()
        .map(|row| (row.key, row.page, row.label, row.project))
        .collect();

    assert_eq!(
        rows,
        vec![
            (SettingKey::Theme, Page::Appearance, "Theme", false),
            (SettingKey::UiFont, Page::Appearance, "UI font", false),
            (
                SettingKey::UiFontSize,
                Page::Appearance,
                "UI font size",
                false
            ),
            (SettingKey::CodeFont, Page::Appearance, "Code font", false),
            (
                SettingKey::CodeFontSize,
                Page::Appearance,
                "Code font size",
                false
            ),
            (SettingKey::StatusBar, Page::Appearance, "Status bar", false),
            (SettingKey::DiffView, Page::Diff, "Diff view", true),
            (
                SettingKey::HideWhitespace,
                Page::Diff,
                "Hide whitespace changes",
                true
            ),
            (SettingKey::ContextLines, Page::Diff, "Context lines", true),
            (
                SettingKey::CollapseGenerated,
                Page::Diff,
                "Collapse generated files",
                true
            ),
            (
                SettingKey::SingleKeyShortcuts,
                Page::Diff,
                "Single-key shortcuts",
                false
            ),
        ]
    );

    for row in REGISTRY.iter() {
        match (row.key, row.control) {
            (SettingKey::Theme, Control::Choice(choices)) => assert_eq!(
                *choices,
                [
                    ("System", Setting::Theme(Theme::System)),
                    ("Dark", Setting::Theme(Theme::Dark)),
                    ("Light", Setting::Theme(Theme::Light)),
                ]
            ),
            (SettingKey::UiFont | SettingKey::CodeFont, Control::Font(make)) => {
                assert_eq!(make("Inter".to_string()).key(), row.key);
            }
            (SettingKey::DiffView, Control::Choice(choices)) => assert_eq!(
                *choices,
                [
                    ("Unified", Setting::DiffView(DiffView::Unified)),
                    ("Split", Setting::DiffView(DiffView::Split)),
                ]
            ),
            (
                SettingKey::UiFontSize | SettingKey::CodeFontSize,
                Control::Number { min, max, make },
            ) => {
                assert_eq!((min, max), (FONT_SIZE_MIN, FONT_SIZE_MAX));
                assert_eq!(make(SAMPLE_VALUE).key(), row.key);
            }
            (SettingKey::ContextLines, Control::Number { min, max, make }) => {
                assert_eq!((min, max), (CONTEXT_LINES_MIN, CONTEXT_LINES_MAX));
                assert_eq!(make(SAMPLE_VALUE).key(), row.key);
            }
            (
                SettingKey::StatusBar
                | SettingKey::HideWhitespace
                | SettingKey::CollapseGenerated
                | SettingKey::SingleKeyShortcuts,
                Control::Toggle(set),
            ) => assert_eq!(set(true).key(), row.key),
            _ => panic!("{:?} has an unexpected control", row.key),
        }
    }
}

// AC 17
// GIVEN the settings registry, row by row
// THEN each row's description is its text
// Superseded 2026-12-23 (E27, Changed): the theme and single-key descriptions changed, and the two font rows are added
#[test]
fn registry_descriptions() {
    let descriptions: Vec<_> = REGISTRY
        .iter()
        .map(|row| (row.key, row.description))
        .collect();

    assert_eq!(
        descriptions,
        vec![
            (
                SettingKey::Theme,
                "Follows the system appearance, or stays dark or light."
            ),
            (
                SettingKey::UiFont,
                "Font for menus, tabs and panels. System uses the system font."
            ),
            (
                SettingKey::UiFontSize,
                "Text size for menus, tabs and panels."
            ),
            (
                SettingKey::CodeFont,
                "Font for the diff and the file view. System uses the system monospace font."
            ),
            (
                SettingKey::CodeFontSize,
                "Text size for code in the diff and the file view."
            ),
            (
                SettingKey::StatusBar,
                "Shows the bar at the bottom of the window."
            ),
            (
                SettingKey::DiffView,
                "Shows changes in one column or side by side."
            ),
            (
                SettingKey::HideWhitespace,
                "Leaves out changes that only touch whitespace."
            ),
            (
                SettingKey::ContextLines,
                "Unchanged lines shown around each change."
            ),
            (
                SettingKey::CollapseGenerated,
                "Files marked generated in .gitattributes start collapsed."
            ),
            (
                SettingKey::SingleKeyShortcuts,
                "Single keys such as V, U and ? run commands."
            ),
        ]
    );
}

// GIVEN Settings::default()
// THEN every registry row's key reads back as that row's key
#[test]
fn get_returns_the_row_key() {
    let settings = Settings::default();

    for row in REGISTRY.iter() {
        assert_eq!(settings.get(row.key).key(), row.key);
    }
}

// GIVEN the registry
// THEN the user scope has the Appearance and Diff pages
// AND the project scope has only the Diff page
#[test]
fn pages_per_scope() {
    assert_eq!(
        settings_pages(Scope::User),
        vec![Page::Appearance, Page::Diff]
    );
    assert_eq!(settings_pages(Scope::Project), vec![Page::Diff]);
}

// GIVEN the registry
// WHEN the user scope lists its rows
// THEN Appearance has theme, UI font size, code font size and status bar
// AND Diff has diff view, hide whitespace, context lines, collapse generated and single-key shortcuts
// Superseded 2026-12-23 (E27, Changed): Appearance has theme, UI font, UI font size, code font, code font size and status bar
#[test]
fn user_rows() {
    assert_eq!(
        labels(Scope::User, Page::Appearance),
        [
            "Theme",
            "UI font",
            "UI font size",
            "Code font",
            "Code font size",
            "Status bar"
        ]
    );
    assert_eq!(
        labels(Scope::User, Page::Diff),
        [
            "Diff view",
            "Hide whitespace changes",
            "Context lines",
            "Collapse generated files",
            "Single-key shortcuts",
        ]
    );
}

// GIVEN the registry
// WHEN the project scope lists its rows
// THEN Diff has diff view, hide whitespace, context lines and collapse generated
// AND Appearance is empty
#[test]
fn project_rows() {
    assert_eq!(
        labels(Scope::Project, Page::Diff),
        [
            "Diff view",
            "Hide whitespace changes",
            "Context lines",
            "Collapse generated files",
        ]
    );
    assert!(labels(Scope::Project, Page::Appearance).is_empty());
}

// GIVEN a fresh state
// WHEN the user sets diff view to split for "/repo"
// THEN the project settings for "/repo" are diff view split
// AND the user settings are the same pointer
// AND one save effect for the project settings is returned
#[test]
fn project_setting_saves() {
    let mut state = State::default();
    let settings = Arc::clone(&state.settings);

    let effects = update(&mut state, split_for_repo());

    assert_eq!(
        state.project_settings["/repo"],
        vec![Setting::DiffView(DiffView::Split)]
    );
    assert!(Arc::ptr_eq(&settings, &state.settings));
    assert_eq!(
        effects,
        vec![Effect::SaveProjectSettings(state.project_settings.clone())]
    );
}

// GIVEN a state where diff view is split for "/repo"
// WHEN the user sets diff view to split for "/repo" again
// THEN no effect is returned
#[test]
fn same_project_setting_saves_nothing() {
    let mut state = State::default();
    update(&mut state, split_for_repo());

    let effects = update(&mut state, split_for_repo());

    assert!(effects.is_empty());
}

// GIVEN a state where diff view is split for "/repo"
// WHEN the user sets diff view to unified for "/repo"
// THEN the project settings for "/repo" hold only diff view unified
// AND one save effect for the project settings is returned
#[test]
fn project_setting_replaces_its_key() {
    let mut state = State::default();
    update(&mut state, split_for_repo());

    let effects = update(
        &mut state,
        Msg::Ui(UiMsg::SetProjectSetting(
            "/repo".into(),
            Setting::DiffView(DiffView::Unified),
        )),
    );

    assert_eq!(
        state.project_settings["/repo"],
        vec![Setting::DiffView(DiffView::Unified)]
    );
    assert_eq!(state.project_settings.len(), 1);
    assert_eq!(
        effects,
        vec![Effect::SaveProjectSettings(state.project_settings.clone())]
    );
}

// GIVEN a state where diff view is split for "/repo"
// WHEN the user resets diff view for "/repo"
// THEN no project settings are left
// AND one save effect for an empty map is returned
#[test]
fn reset_last_override_drops_the_project() {
    let mut state = State::default();
    update(&mut state, split_for_repo());

    let effects = update(
        &mut state,
        Msg::Ui(UiMsg::ResetProjectSetting(
            "/repo".into(),
            SettingKey::DiffView,
        )),
    );

    assert!(state.project_settings.is_empty());
    assert_eq!(
        effects,
        vec![Effect::SaveProjectSettings(
            Arc::new(ProjectSettings::new())
        )]
    );
}

// GIVEN a fresh state
// WHEN the user resets context lines for "/repo"
// THEN no effect is returned
#[test]
fn reset_without_override_does_nothing() {
    let mut state = State::default();

    let effects = update(
        &mut state,
        Msg::Ui(UiMsg::ResetProjectSetting(
            "/repo".into(),
            SettingKey::ContextLines,
        )),
    );

    assert!(effects.is_empty());
}

// GIVEN a state with context lines 5 overridden for "/repo"
// THEN the effective settings for "/repo" have context lines 5
// AND the effective settings for "/other" have context lines 3
// AND the effective settings for "/repo" keep the dark theme
// Superseded 2026-12-23 (E27, Changed): the effective settings for "/repo" keep the system theme
#[test]
fn effective_settings_apply_overrides() {
    let mut state = State::default();
    update(
        &mut state,
        Msg::Ui(UiMsg::SetProjectSetting(
            "/repo".into(),
            Setting::ContextLines(OVERRIDE_CONTEXT_LINES),
        )),
    );

    assert_eq!(
        state.effective_settings("/repo").context_lines,
        OVERRIDE_CONTEXT_LINES
    );
    assert_eq!(
        state.effective_settings("/other").context_lines,
        DEFAULT_CONTEXT_LINES
    );
    assert_eq!(state.effective_settings("/repo").theme, Theme::System);
}

// GIVEN a fresh state
// WHEN an action fails with "Couldn't open settings.toml: x"
// AND the settings load succeeds with the defaults
// THEN one action notice shows "Couldn't open settings.toml: x"
#[test]
fn action_notice_survives_a_reload() {
    let mut state = State::default();

    update(
        &mut state,
        Msg::ActionFailed("Couldn't open settings.toml: x".into()),
    );
    update(&mut state, Msg::Settings(Ok(Settings::default())));

    assert_eq!(state.notices.len(), 1);
    assert_eq!(state.notices[0].source, NoticeSource::Action);
    assert_eq!(&*state.notices[0].text, "Couldn't open settings.toml: x");
}

// E10, AC 61
// GIVEN the notice "Couldn't open in editor: a failed" and a settings notice
// WHEN the user opens a file in the editor again
// THEN only the settings notice is left
// WHEN that fails too
// THEN the new notice is shown
#[test]
fn opening_in_the_editor_again_clears_the_last_failure() {
    let mut state = State::default();
    let failed = |name: &str| format!("Couldn't open in editor: {name} failed");
    update(&mut state, Msg::Settings(Err("settings.toml: x".into())));
    update(&mut state, Msg::ActionFailed(failed("a")));
    assert_eq!(state.notices.len(), 2);

    update(
        &mut state,
        Msg::Ui(UiMsg::OpenInEditor(ReviewId(9), "a.txt".into(), 1)),
    );

    assert_eq!(state.notices.len(), 1);
    assert_eq!(state.notices[0].source, NoticeSource::Settings);

    update(&mut state, Msg::ActionFailed(failed("b")));

    assert_eq!(&*state.notices[1].text, failed("b"));
}

// GIVEN a fresh state
// WHEN the user asks to edit settings.toml
// THEN one open-settings-file effect is returned
// AND the settings, notices and project settings are the same pointers
#[test]
fn edit_settings_file_opens_it() {
    let mut state = State::default();
    let settings = Arc::clone(&state.settings);
    let notices = Arc::clone(&state.notices);
    let project_settings = Arc::clone(&state.project_settings);

    let effects = update(&mut state, Msg::Ui(UiMsg::EditSettingsFile));

    assert_eq!(effects, vec![Effect::OpenSettingsFile]);
    assert!(Arc::ptr_eq(&settings, &state.settings));
    assert!(Arc::ptr_eq(&notices, &state.notices));
    assert!(Arc::ptr_eq(&project_settings, &state.project_settings));
}
