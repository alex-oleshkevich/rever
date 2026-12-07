use std::sync::Arc;

use serde::Deserialize;

const DEFAULT_UI_FONT_SIZE: u16 = 14;
const DEFAULT_CODE_FONT_SIZE: u16 = 13;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    Dark,
    Light,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: Theme,
    pub ui_font_size: u16,
    pub code_font_size: u16,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: Theme::Dark,
            ui_font_size: DEFAULT_UI_FONT_SIZE,
            code_font_size: DEFAULT_CODE_FONT_SIZE,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Setting {
    Theme(Theme),
    UiFontSize(u16),
    CodeFontSize(u16),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NoticeId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeSource {
    Settings,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub notice_id: NoticeId,
    pub source: NoticeSource,
    pub text: Arc<str>,
}

#[derive(Clone, Debug, Default)]
pub struct State {
    pub settings: Arc<Settings>,
    pub notices: Arc<[Notice]>,
    next_notice_id: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UiMsg {
    SetSetting(Setting),
    ReloadSettings,
    DismissNotice(NoticeId),
}

#[derive(Debug)]
pub enum Msg {
    Ui(UiMsg),
    Settings(Result<Settings, String>),
    SettingsWriteFailed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    LoadSettings,
    WriteSetting(Setting),
}

pub fn update(state: &mut State, msg: Msg) -> Vec<Effect> {
    match msg {
        Msg::Ui(UiMsg::SetSetting(setting)) => {
            let mut settings = (*state.settings).clone();
            apply(&mut settings, setting);
            if settings == *state.settings {
                return Vec::new();
            }
            state.settings = Arc::new(settings);
            vec![Effect::WriteSetting(setting)]
        }
        Msg::Ui(UiMsg::ReloadSettings) => vec![Effect::LoadSettings],
        Msg::Ui(UiMsg::DismissNotice(notice_id)) => {
            retain_notices(state, |notice| notice.notice_id != notice_id);
            Vec::new()
        }
        Msg::Settings(Ok(settings)) => {
            if settings != *state.settings {
                state.settings = Arc::new(settings);
            }
            retain_notices(state, |notice| notice.source != NoticeSource::Settings);
            Vec::new()
        }
        Msg::Settings(Err(text)) => {
            show_settings_error(state, text);
            Vec::new()
        }
        Msg::SettingsWriteFailed(text) => {
            show_settings_error(state, text);
            vec![Effect::LoadSettings]
        }
    }
}

fn apply(settings: &mut Settings, setting: Setting) {
    match setting {
        Setting::Theme(theme) => settings.theme = theme,
        Setting::UiFontSize(size) => settings.ui_font_size = size,
        Setting::CodeFontSize(size) => settings.code_font_size = size,
    }
}

fn retain_notices(state: &mut State, keep: impl Fn(&Notice) -> bool) {
    state.notices = state
        .notices
        .iter()
        .filter(|notice| keep(notice))
        .cloned()
        .collect();
}

fn show_settings_error(state: &mut State, text: String) {
    let notice_id = NoticeId(state.next_notice_id);
    state.next_notice_id += 1;

    let mut notices: Vec<Notice> = state
        .notices
        .iter()
        .filter(|notice| notice.source != NoticeSource::Settings)
        .cloned()
        .collect();
    notices.push(Notice {
        notice_id,
        source: NoticeSource::Settings,
        text: text.into(),
    });
    state.notices = notices.into();
}
