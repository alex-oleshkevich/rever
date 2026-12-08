use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

mod review;

pub use review::{
    Branch, Commit, FileDiff, FileKind, FileStatus, GitCheck, GitJob, GitOutput, JobId, Load,
    Project, ProjectId, ProjectLoad, Repo, Review, ReviewId, Source, Target, default_target,
    target_choices,
};

const DEFAULT_UI_FONT_SIZE: u16 = 14;
const DEFAULT_CODE_FONT_SIZE: u16 = 13;
const DEFAULT_SIDEBAR_SIZE: u16 = 270;
const DEFAULT_TERMINAL_SIZE: u16 = 240;
const DEFAULT_ASSISTANT_SIZE: u16 = 360;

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
    pub single_key_shortcuts: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: Theme::Dark,
            ui_font_size: DEFAULT_UI_FONT_SIZE,
            code_font_size: DEFAULT_CODE_FONT_SIZE,
            single_key_shortcuts: true,
        }
    }
}

// size in px
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelLayout {
    pub open: bool,
    pub size: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowLayout {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Layout {
    pub sidebar: PanelLayout,
    pub terminal: PanelLayout,
    pub assistant: PanelLayout,
    pub window: Option<WindowLayout>,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            sidebar: PanelLayout {
                open: true,
                size: DEFAULT_SIDEBAR_SIZE,
            },
            terminal: PanelLayout {
                open: false,
                size: DEFAULT_TERMINAL_SIZE,
            },
            assistant: PanelLayout {
                open: false,
                size: DEFAULT_ASSISTANT_SIZE,
            },
            window: None,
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
    Keymap,
    KeymapEntry,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub notice_id: NoticeId,
    pub source: NoticeSource,
    pub text: Arc<str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub context: String,
    pub keystrokes: String,
    pub action: String,
}

#[derive(Clone, Debug, Default)]
pub struct State {
    pub settings: Arc<Settings>,
    pub notices: Arc<[Notice]>,
    pub layout: Layout,
    pub keymap: Arc<[Binding]>,
    next_notice_id: u64,
    pub git: GitCheck,
    pub projects: Arc<[Project]>,
    pub reviews: Arc<BTreeMap<ReviewId, Arc<Review>>>,
    pub active_project_id: Option<ProjectId>,
    next_id: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UiMsg {
    SetSetting(Setting),
    ReloadSettings,
    ReloadKeymap,
    DismissNotice(NoticeId),
    SetLayout(Layout),
    SetWindow(WindowLayout),
    KeymapChecked(Option<String>),
    OpenProject(Source),
    OpenReview(ProjectId, Target),
    CheckGit,
}

#[derive(Debug)]
pub enum Msg {
    Ui(UiMsg),
    Settings(Result<Settings, String>),
    SettingsWriteFailed(String),
    Keymap(Result<Vec<Binding>, String>),
    Git(JobId, Result<GitOutput, String>),
    GitChecked(GitCheck),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    LoadSettings,
    LoadKeymap,
    WriteSetting(Setting),
    SaveLayout(Layout),
    Git(JobId, GitJob),
    Cancel(JobId),
    CheckGit,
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
        Msg::Ui(UiMsg::ReloadKeymap) => vec![Effect::LoadKeymap],
        Msg::Ui(UiMsg::KeymapChecked(text)) => {
            match text {
                Some(text) => show_notice(state, NoticeSource::KeymapEntry, text),
                None => retain_notices(state, |notice| notice.source != NoticeSource::KeymapEntry),
            }
            Vec::new()
        }
        Msg::Ui(UiMsg::DismissNotice(notice_id)) => {
            retain_notices(state, |notice| notice.notice_id != notice_id);
            Vec::new()
        }
        Msg::Ui(UiMsg::SetLayout(layout)) => {
            if layout == state.layout {
                return Vec::new();
            }
            state.layout = layout;
            vec![Effect::SaveLayout(layout)]
        }
        Msg::Ui(UiMsg::SetWindow(window)) => {
            if state.layout.window == Some(window) {
                return Vec::new();
            }
            state.layout.window = Some(window);
            vec![Effect::SaveLayout(state.layout)]
        }
        Msg::Settings(Ok(settings)) => {
            if settings != *state.settings {
                state.settings = Arc::new(settings);
            }
            retain_notices(state, |notice| notice.source != NoticeSource::Settings);
            Vec::new()
        }
        Msg::Settings(Err(text)) => {
            show_notice(state, NoticeSource::Settings, text);
            Vec::new()
        }
        Msg::SettingsWriteFailed(text) => {
            show_notice(state, NoticeSource::Settings, text);
            vec![Effect::LoadSettings]
        }
        Msg::Keymap(Ok(bindings)) => {
            if bindings[..] != state.keymap[..] {
                state.keymap = bindings.into();
            }
            retain_notices(state, |notice| notice.source != NoticeSource::Keymap);
            Vec::new()
        }
        Msg::Keymap(Err(text)) => {
            show_notice(state, NoticeSource::Keymap, text);
            Vec::new()
        }
        Msg::Ui(UiMsg::OpenProject(source)) => review::open_project(state, source),
        Msg::Ui(UiMsg::OpenReview(project_id, target)) => {
            review::open_review(state, project_id, target)
        }
        Msg::Ui(UiMsg::CheckGit) => vec![Effect::CheckGit],
        Msg::Git(job_id, result) => review::git_done(state, job_id, result),
        Msg::GitChecked(check) => {
            state.git = check;
            Vec::new()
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

fn show_notice(state: &mut State, source: NoticeSource, text: String) {
    let notice_id = NoticeId(state.next_notice_id);
    state.next_notice_id += 1;

    let mut notices: Vec<Notice> = state
        .notices
        .iter()
        .filter(|notice| notice.source != source)
        .cloned()
        .collect();
    notices.push(Notice {
        notice_id,
        source,
        text: text.into(),
    });
    state.notices = notices.into();
}
