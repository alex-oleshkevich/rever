use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

mod account;
mod draft;
mod forge;
mod post;
mod pushes;
mod refresh;
mod remote;
mod review;
mod staging;
mod submit;
mod thread;

pub use account::{
    Account, AccountCall, AccountCheck, AccountError, AccountInput, AccountReply, Checked, Forge,
    LACKS_PERMISSION, NO_ACCOUNT, NO_TOKEN, REJECTED_TOKEN, Secret, TokenFrom, about_account,
};
pub use draft::{
    Anchor, Draft, DraftId, DraftInput, Hunk, LineRef, LineSide, SavedReview, Stored, counterpart,
    move_anchor,
};
pub use forge::{
    DiffRefs, ForgeCall, ForgeProject, ForgeReply, Mr, MrGroups, MrList, is_project_of,
    project_path, reads_as_mr, remote_name,
};
pub use post::{
    ForgeWrite, Outcome, Post, PostCall, PostReply, PostState, arrivals, comparable, highest,
    name_of, outgoing,
};
pub use pushes::{
    Past, Push, Pushes, Rebase, Since, compare, first_new_push, has_hidden_new, new_target,
};
use refresh::Next;
pub use refresh::Refresh;
pub use remote::{OFFLINE, RemoteCheck, about_host};
pub use review::{
    Branch, Commit, FileDiff, FileKind, FileLoad, FileStatus, FileText, GitCheck, GitJob,
    GitOutput, JobId, Listing, Load, OpenFile, Opening, Project, ProjectId, ProjectLoad, Remote,
    Repo, Review, ReviewId, Source, Target, active_settings, commit_span, default_target,
    is_remote, is_shown, is_viewed, leave_mr, read_remote, starts_collapsed, target_choices,
    tree_order,
};
pub use staging::{
    Change, Entry, Files, GitAction, GitWrite, HunkAction, Part, PushTo, SavedMessage, SeenFile,
    Staging, Work, WriteError, batch_ssh, blocked, file_name, index_line, moved_on_text, pick_hunk,
    plain_output, read_status, unfinished_text,
};
pub use submit::{BrowserDraft, ReviewDraft, Submission, SubmitInput, Verdict};
pub use thread::{
    MrInfo, MrState, Note, Spot, Thread, ThreadList, ThreadSource, Threads, display_lines, link_url,
};

const DEFAULT_UI_FONT_SIZE: u16 = 14;
const DEFAULT_CODE_FONT_SIZE: u16 = 13;
const DEFAULT_SIDEBAR_SIZE: u16 = 264;
const DEFAULT_TERMINAL_SIZE: u16 = 210;
const DEFAULT_ASSISTANT_SIZE: u16 = 360;
const DEFAULT_CONTEXT_LINES: u16 = 3;
const MIN_FONT_SIZE: u16 = 8;
const MAX_FONT_SIZE: u16 = 32;
const MIN_CONTEXT_LINES: u16 = 0;
const MAX_CONTEXT_LINES: u16 = 99;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Dark,
    Light,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    Dark,
    Light,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DiffView {
    #[default]
    Unified,
    Split,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: Theme,
    pub ui_font: String,
    pub ui_font_size: u16,
    pub code_font: String,
    pub code_font_size: u16,
    pub single_key_shortcuts: bool,
    pub status_bar: bool,
    pub diff_view: DiffView,
    pub hide_whitespace: bool,
    pub context_lines: u16,
    pub collapse_generated: bool,
    pub accounts: Vec<Account>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: Theme::System,
            ui_font: String::new(),
            ui_font_size: DEFAULT_UI_FONT_SIZE,
            code_font: String::new(),
            code_font_size: DEFAULT_CODE_FONT_SIZE,
            single_key_shortcuts: true,
            status_bar: true,
            diff_view: DiffView::Unified,
            hide_whitespace: false,
            context_lines: DEFAULT_CONTEXT_LINES,
            collapse_generated: true,
            accounts: Vec::new(),
        }
    }
}

impl Settings {
    pub fn get(&self, key: SettingKey) -> Setting {
        match key {
            SettingKey::Theme => Setting::Theme(self.theme),
            SettingKey::UiFont => Setting::UiFont(self.ui_font.clone()),
            SettingKey::UiFontSize => Setting::UiFontSize(self.ui_font_size),
            SettingKey::CodeFont => Setting::CodeFont(self.code_font.clone()),
            SettingKey::CodeFontSize => Setting::CodeFontSize(self.code_font_size),
            SettingKey::StatusBar => Setting::StatusBar(self.status_bar),
            SettingKey::DiffView => Setting::DiffView(self.diff_view),
            SettingKey::HideWhitespace => Setting::HideWhitespace(self.hide_whitespace),
            SettingKey::ContextLines => Setting::ContextLines(self.context_lines),
            SettingKey::CollapseGenerated => Setting::CollapseGenerated(self.collapse_generated),
            SettingKey::SingleKeyShortcuts => {
                Setting::SingleKeyShortcuts(self.single_key_shortcuts)
            }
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
    pub appearance: Option<Appearance>,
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
            appearance: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Setting {
    Theme(Theme),
    UiFont(String),
    UiFontSize(u16),
    CodeFont(String),
    CodeFontSize(u16),
    SingleKeyShortcuts(bool),
    StatusBar(bool),
    DiffView(DiffView),
    HideWhitespace(bool),
    ContextLines(u16),
    CollapseGenerated(bool),
}

impl Setting {
    pub fn key(&self) -> SettingKey {
        match self {
            Setting::Theme(_) => SettingKey::Theme,
            Setting::UiFont(_) => SettingKey::UiFont,
            Setting::UiFontSize(_) => SettingKey::UiFontSize,
            Setting::CodeFont(_) => SettingKey::CodeFont,
            Setting::CodeFontSize(_) => SettingKey::CodeFontSize,
            Setting::SingleKeyShortcuts(_) => SettingKey::SingleKeyShortcuts,
            Setting::StatusBar(_) => SettingKey::StatusBar,
            Setting::DiffView(_) => SettingKey::DiffView,
            Setting::HideWhitespace(_) => SettingKey::HideWhitespace,
            Setting::ContextLines(_) => SettingKey::ContextLines,
            Setting::CollapseGenerated(_) => SettingKey::CollapseGenerated,
        }
    }

    pub fn number(&self) -> Option<u16> {
        match self {
            Setting::UiFontSize(size)
            | Setting::CodeFontSize(size)
            | Setting::ContextLines(size) => Some(*size),
            _ => None,
        }
    }

    pub fn flag(&self) -> Option<bool> {
        match self {
            Setting::SingleKeyShortcuts(on)
            | Setting::StatusBar(on)
            | Setting::HideWhitespace(on)
            | Setting::CollapseGenerated(on) => Some(*on),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SettingKey {
    Theme,
    UiFont,
    UiFontSize,
    CodeFont,
    CodeFontSize,
    StatusBar,
    DiffView,
    HideWhitespace,
    ContextLines,
    CollapseGenerated,
    SingleKeyShortcuts,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Appearance,
    Diff,
    Accounts,
    Remotes,
}

impl Page {
    pub fn title(self) -> &'static str {
        match self {
            Page::Appearance => "Appearance",
            Page::Diff => "Diff",
            Page::Accounts => "Accounts",
            Page::Remotes => "Remotes",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    User,
    Project,
}

#[derive(Clone, Copy, Debug)]
pub enum Control {
    Choice(&'static [(&'static str, Setting)]),
    Number {
        min: u16,
        max: u16,
        make: fn(u16) -> Setting,
    },
    Toggle(fn(bool) -> Setting),
    Font(fn(String) -> Setting),
}

#[derive(Clone, Copy, Debug)]
pub struct SettingSpec {
    pub key: SettingKey,
    pub page: Page,
    pub label: &'static str,
    pub description: &'static str,
    pub project: bool,
    pub control: Control,
}

pub const REGISTRY: [SettingSpec; 11] = [
    SettingSpec {
        key: SettingKey::Theme,
        page: Page::Appearance,
        label: "Theme",
        description: "Follows the system appearance, or stays dark or light.",
        project: false,
        control: Control::Choice(&[
            ("System", Setting::Theme(Theme::System)),
            ("Dark", Setting::Theme(Theme::Dark)),
            ("Light", Setting::Theme(Theme::Light)),
        ]),
    },
    SettingSpec {
        key: SettingKey::UiFont,
        page: Page::Appearance,
        label: "UI font",
        description: "Font for menus, tabs and panels. System uses the system font.",
        project: false,
        control: Control::Font(Setting::UiFont),
    },
    SettingSpec {
        key: SettingKey::UiFontSize,
        page: Page::Appearance,
        label: "UI font size",
        description: "Text size for menus, tabs and panels.",
        project: false,
        control: Control::Number {
            min: MIN_FONT_SIZE,
            max: MAX_FONT_SIZE,
            make: Setting::UiFontSize,
        },
    },
    SettingSpec {
        key: SettingKey::CodeFont,
        page: Page::Appearance,
        label: "Code font",
        description: "Font for the diff and the file view. System uses the system monospace font.",
        project: false,
        control: Control::Font(Setting::CodeFont),
    },
    SettingSpec {
        key: SettingKey::CodeFontSize,
        page: Page::Appearance,
        label: "Code font size",
        description: "Text size for code in the diff and the file view.",
        project: false,
        control: Control::Number {
            min: MIN_FONT_SIZE,
            max: MAX_FONT_SIZE,
            make: Setting::CodeFontSize,
        },
    },
    SettingSpec {
        key: SettingKey::StatusBar,
        page: Page::Appearance,
        label: "Status bar",
        description: "Shows the bar at the bottom of the window.",
        project: false,
        control: Control::Toggle(Setting::StatusBar),
    },
    SettingSpec {
        key: SettingKey::DiffView,
        page: Page::Diff,
        label: "Diff view",
        description: "Shows changes in one column or side by side.",
        project: true,
        control: Control::Choice(&[
            ("Unified", Setting::DiffView(DiffView::Unified)),
            ("Split", Setting::DiffView(DiffView::Split)),
        ]),
    },
    SettingSpec {
        key: SettingKey::HideWhitespace,
        page: Page::Diff,
        label: "Hide whitespace changes",
        description: "Leaves out changes that only touch whitespace.",
        project: true,
        control: Control::Toggle(Setting::HideWhitespace),
    },
    SettingSpec {
        key: SettingKey::ContextLines,
        page: Page::Diff,
        label: "Context lines",
        description: "Unchanged lines shown around each change.",
        project: true,
        control: Control::Number {
            min: MIN_CONTEXT_LINES,
            max: MAX_CONTEXT_LINES,
            make: Setting::ContextLines,
        },
    },
    SettingSpec {
        key: SettingKey::CollapseGenerated,
        page: Page::Diff,
        label: "Collapse generated files",
        description: "Files marked generated in .gitattributes start collapsed.",
        project: true,
        control: Control::Toggle(Setting::CollapseGenerated),
    },
    SettingSpec {
        key: SettingKey::SingleKeyShortcuts,
        page: Page::Diff,
        label: "Single-key shortcuts",
        description: "Single keys such as V, U and ? run commands.",
        project: false,
        control: Control::Toggle(Setting::SingleKeyShortcuts),
    },
];

pub type ProjectSettings = BTreeMap<String, Vec<Setting>>;

pub fn settings_pages(scope: Scope) -> Vec<Page> {
    [Page::Appearance, Page::Diff, Page::Accounts, Page::Remotes]
        .into_iter()
        .filter(|&page| match page {
            Page::Accounts | Page::Remotes => scope == Scope::User,
            _ => !settings_rows(scope, page).is_empty(),
        })
        .collect()
}

pub fn settings_rows(scope: Scope, page: Page) -> Vec<&'static SettingSpec> {
    REGISTRY
        .iter()
        .filter(|spec| spec.page == page && (scope == Scope::User || spec.project))
        .collect()
}

pub fn settings_search(scope: Scope, query: &str) -> Vec<&'static SettingSpec> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Vec::new();
    }
    REGISTRY
        .iter()
        .filter(|spec| scope == Scope::User || spec.project)
        .filter(|spec| {
            spec.label.to_lowercase().contains(&query)
                || spec.description.to_lowercase().contains(&query)
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NoticeId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeSource {
    Settings,
    Keymap,
    KeymapEntry,
    Action,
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
    pub project_settings: Arc<ProjectSettings>,
    pub hide_whitespace: bool,
    pub hide_viewed: bool,
    pub account_check: AccountCheck,
    pub remote_check: RemoteCheck,
    // the names in the user's ssh config, offered as suggestions
    pub ssh_hosts: Arc<[Arc<str>]>,
    pub mr_lists: Arc<BTreeMap<ProjectId, MrList>>,
    pub posts: Arc<BTreeMap<JobId, Post>>,
    pub submission: Submission,
    pub refresh: Refresh,
    // the history whose shown version is behind
    pub newer: Option<Target>,
    // the file that waits for its checkout
    pub opening: Option<Opening>,
    next: Option<Next>,
    // the refs the thread list on screen was read against
    listed_refs: Option<DiffRefs>,
    next_id: u64,
}

impl State {
    pub fn effective_settings(&self, project_key: &str) -> Settings {
        let mut settings = (*self.settings).clone();
        if let Some(overrides) = self.project_settings.get(project_key) {
            for setting in overrides {
                let key = setting.key();
                if REGISTRY.iter().any(|spec| spec.key == key && spec.project) {
                    apply(&mut settings, setting.clone());
                }
            }
        }
        settings
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UiMsg {
    SetSetting(Setting),
    ReloadSettings,
    ReloadKeymap,
    DismissNotice(NoticeId),
    SetLayout(Layout),
    SetWindow(WindowLayout),
    SetAppearance(Appearance),
    KeymapChecked(Option<String>),
    OpenProject(Source),
    OpenReview(ProjectId, Target),
    OpenMr(ProjectId, String),
    ListMrs(ProjectId),
    LoadThreads(ReviewId),
    Look(ReviewId),
    Refresh(ReviewId),
    PostNow(ReviewId, DraftInput),
    Resolve(ReviewId, Arc<str>, bool),
    DeleteNote(ReviewId, Arc<str>, u64),
    DismissPost(JobId),
    CheckSubmit(ReviewId),
    Submit(ReviewId, SubmitInput),
    CheckGit,
    SetProjectSetting(String, Setting),
    ResetProjectSetting(String, SettingKey),
    EditSettingsFile,
    HideWhitespace(bool),
    ExpandFile(ReviewId, Arc<str>),
    MarkViewed(ReviewId, Arc<str>, bool),
    HideViewed(bool),
    CheckCommit(ReviewId, Arc<str>, bool),
    ListFiles(ReviewId),
    OpenFile(ReviewId, Arc<str>),
    CloseFile(ReviewId),
    OpenInEditor(ReviewId, Arc<str>, u32),
    SaveDraft(ReviewId, DraftInput),
    DeleteDraft(ReviewId, DraftId),
    // undo of a deleted draft
    RestoreDraft(ReviewId, Draft),
    Export(PathBuf, Arc<str>),
    Write(ReviewId, JobId, Change),
    ShowPart(ReviewId, Part),
    SetMessage(ReviewId, Arc<str>),
    ConnectAccount(AccountInput),
    TestAccount(String),
    RemoveAccount(String),
    TestRemote(Source),
    AddRemote(Source),
    RemoveRemote(ProjectId),
    ListSshHosts,
}

#[derive(Debug)]
pub enum Msg {
    Ui(UiMsg),
    Settings(Result<Settings, String>),
    SettingsWriteFailed(String),
    Keymap(Result<Vec<Binding>, String>),
    Git(JobId, Result<GitOutput, String>),
    Forge(JobId, Result<ForgeReply, String>),
    Posted(JobId, PostReply),
    GitChecked(GitCheck),
    ActionFailed(String),
    Projects(Vec<(Source, Arc<str>)>),
    ReviewState(ReviewId, SavedReview),
    Written(JobId, Result<Arc<str>, WriteError>),
    Account(Result<AccountReply, AccountError>),
    SshHosts(Vec<Arc<str>>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    LoadSettings,
    LoadKeymap,
    WriteSetting(Setting),
    SaveLayout(Layout),
    Git(JobId, GitJob),
    Forge(JobId, ForgeCall),
    // saves the drafts first, and sends nothing if that fails
    Post(JobId, PostCall, Arc<[Draft]>),
    Cancel(JobId),
    CheckGit,
    SaveProjectSettings(Arc<ProjectSettings>),
    OpenSettingsFile,
    LoadReviewState(ReviewId, Arc<Path>, Target),
    SaveReviewState(Arc<Path>, Target, Arc<BTreeMap<Arc<str>, Arc<str>>>),
    SaveDrafts(Arc<Path>, Target, Arc<[Draft]>),
    SaveReviewed(Arc<Path>, Target, Arc<str>),
    ForgetDraft(Arc<Path>, Target, Draft),
    KeepDraft(Arc<Path>, Target, Draft),
    WriteExport(PathBuf, Arc<str>),
    // the repository's address or folder, and the path in it
    OpenInEditor(Arc<Path>, Arc<str>, u32),
    SaveProjects(Vec<String>),
    Write(JobId, GitWrite),
    SaveMessage(Arc<Path>, Target, SavedMessage),
    Account(AccountCall),
    SaveAccount(Account),
    RemoveAccount(String),
    // removes the checkout of an MR, unless somebody worked in it
    LeaveMr(Arc<Path>, Forge, u64),
    ListSshHosts,
}

fn is_loading(state: &State, job_id: JobId) -> bool {
    let mut reviews = state.reviews.values();
    reviews.any(|review| review.load == Load::Loading { job_id })
}

pub fn update(state: &mut State, msg: Msg) -> Vec<Effect> {
    // Settings change in several arms; one edge check here covers them all.
    let before = active_settings(state).hide_whitespace;
    let mut effects = step(state, msg);
    let after = active_settings(state).hide_whitespace;
    if before != after {
        effects.extend(review::hide_whitespace(state, after));
    }
    effects
}

fn step(state: &mut State, msg: Msg) -> Vec<Effect> {
    match msg {
        Msg::Ui(UiMsg::SetSetting(setting)) => {
            let mut settings = (*state.settings).clone();
            apply(&mut settings, setting.clone());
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
        Msg::Ui(UiMsg::SetAppearance(appearance)) => {
            if state.layout.appearance == Some(appearance) {
                return Vec::new();
            }
            state.layout.appearance = Some(appearance);
            vec![Effect::SaveLayout(state.layout)]
        }
        Msg::Settings(Ok(loaded)) => {
            let mut settings = loaded.clone();
            for spec in &REGISTRY {
                apply(&mut settings, loaded.get(spec.key));
            }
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
        Msg::Ui(UiMsg::OpenMr(project_id, text)) => forge::open_mr(state, project_id, &text),
        Msg::Ui(UiMsg::ListMrs(project_id)) => forge::list_mrs(state, project_id),
        Msg::Ui(UiMsg::LoadThreads(review_id)) => thread::load_threads(state, review_id),
        Msg::Ui(UiMsg::HideWhitespace(on)) => review::hide_whitespace(state, on),
        Msg::Ui(UiMsg::ExpandFile(review_id, path)) => review::expand_file(state, review_id, path),
        Msg::Ui(UiMsg::CheckGit) => vec![Effect::CheckGit],
        Msg::Git(job_id, result) => review::git_done(state, job_id, result),
        Msg::Ui(UiMsg::Look(review_id)) => refresh::look(state, review_id),
        Msg::Ui(UiMsg::Refresh(review_id)) => refresh::refresh(state, review_id),
        Msg::Forge(job_id, result) if state.submission.load == Some(Load::Loading { job_id }) => {
            submit::checked(state, result)
        }
        Msg::Forge(job_id, result) => match state.refresh {
            // a reload that fetches first runs as a refresh too
            Refresh::Looking(job) | Refresh::Running(job)
                if job == job_id && !is_loading(state, job_id) =>
            {
                refresh::refreshed(state, result)
            }
            _ => thread::forge_answered(state, job_id, result),
        },
        Msg::Posted(job_id, reply) => post::posted(state, job_id, reply),
        Msg::Ui(UiMsg::PostNow(review_id, input)) => post::post_now(state, review_id, input),
        Msg::Ui(UiMsg::Resolve(review_id, thread_id, on)) => {
            post::resolve(state, review_id, thread_id, on)
        }
        Msg::Ui(UiMsg::DeleteNote(review_id, thread_id, note_id)) => {
            post::delete_note(state, review_id, thread_id, note_id)
        }
        Msg::Ui(UiMsg::DismissPost(job_id)) => {
            Arc::make_mut(&mut state.posts).remove(&job_id);
            draft::move_drafts(state)
        }
        Msg::Ui(UiMsg::CheckSubmit(review_id)) => submit::check(state, review_id),
        Msg::Ui(UiMsg::Submit(review_id, input)) => submit::submit(state, review_id, input),
        Msg::ReviewState(review_id, saved) => review::review_state_loaded(state, review_id, saved),
        Msg::Ui(UiMsg::MarkViewed(review_id, path, on)) => {
            review::mark_viewed(state, review_id, path, on)
        }
        Msg::Ui(UiMsg::HideViewed(on)) => {
            state.hide_viewed = on;
            Vec::new()
        }
        Msg::Ui(UiMsg::CheckCommit(review_id, sha, on)) => {
            review::check_commit(state, review_id, sha, on)
        }
        Msg::Ui(UiMsg::ListFiles(review_id)) => review::list_files(state, review_id),
        Msg::Ui(UiMsg::OpenFile(review_id, path)) => review::open_file(state, review_id, path),
        Msg::Ui(UiMsg::CloseFile(review_id)) => review::close_file(state, review_id),
        Msg::GitChecked(check) => review::git_checked(state, check),
        Msg::Projects(remembered) => review::remember_projects(state, remembered),
        Msg::Ui(UiMsg::SetProjectSetting(project_key, setting)) => {
            let mut project_settings = (*state.project_settings).clone();
            let overrides = project_settings.entry(project_key).or_default();
            if overrides.contains(&setting) {
                return Vec::new();
            }
            overrides.retain(|existing| existing.key() != setting.key());
            overrides.push(setting);
            state.project_settings = Arc::new(project_settings);
            vec![Effect::SaveProjectSettings(state.project_settings.clone())]
        }
        Msg::Ui(UiMsg::ResetProjectSetting(project_key, key)) => {
            let mut project_settings = (*state.project_settings).clone();
            let Some(overrides) = project_settings.get_mut(&project_key) else {
                return Vec::new();
            };
            if !overrides.iter().any(|setting| setting.key() == key) {
                return Vec::new();
            }
            overrides.retain(|setting| setting.key() != key);
            if overrides.is_empty() {
                project_settings.remove(&project_key);
            }
            state.project_settings = Arc::new(project_settings);
            vec![Effect::SaveProjectSettings(state.project_settings.clone())]
        }
        Msg::Ui(UiMsg::EditSettingsFile) => vec![Effect::OpenSettingsFile],
        Msg::Ui(UiMsg::OpenInEditor(review_id, path, line)) => {
            retain_notices(state, |notice| notice.source != NoticeSource::Action);
            review::open_in_editor(state, review_id, path, line)
        }
        Msg::Ui(UiMsg::SaveDraft(review_id, input)) => draft::save_draft(state, review_id, input),
        Msg::Ui(UiMsg::DeleteDraft(review_id, draft_id)) => {
            draft::delete_draft(state, review_id, draft_id)
        }
        Msg::Ui(UiMsg::RestoreDraft(review_id, draft)) => {
            draft::restore_draft(state, review_id, draft)
        }
        Msg::Ui(UiMsg::Export(path, text)) => vec![Effect::WriteExport(path, text)],
        Msg::Ui(UiMsg::Write(review_id, seen, change)) => {
            staging::write(state, review_id, seen, change)
        }
        Msg::Ui(UiMsg::ShowPart(review_id, part)) => review::show_part(state, review_id, part),
        Msg::Ui(UiMsg::SetMessage(review_id, text)) => staging::set_message(state, review_id, text),
        Msg::Ui(UiMsg::ConnectAccount(input)) => account::connect(state, input),
        Msg::Ui(UiMsg::TestAccount(url)) => account::test(state, &url),
        Msg::Ui(UiMsg::RemoveAccount(url)) => account::remove(state, url),
        Msg::Ui(UiMsg::TestRemote(source)) => remote::check(state, source, false),
        Msg::Ui(UiMsg::AddRemote(source)) => remote::check(state, source, true),
        Msg::Ui(UiMsg::RemoveRemote(project_id)) => remote::remove(state, project_id),
        Msg::Ui(UiMsg::ListSshHosts) => vec![Effect::ListSshHosts],
        Msg::SshHosts(hosts) => {
            state.ssh_hosts = hosts.into();
            Vec::new()
        }
        Msg::Written(job_id, result) => staging::written(state, job_id, result),
        Msg::Account(result) => account::done(state, result),
        Msg::ActionFailed(text) => {
            show_notice(state, NoticeSource::Action, text);
            Vec::new()
        }
    }
}

fn apply(settings: &mut Settings, setting: Setting) {
    match setting {
        Setting::Theme(theme) => settings.theme = theme,
        Setting::UiFont(font) => settings.ui_font = font,
        Setting::UiFontSize(size) => {
            settings.ui_font_size = size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE)
        }
        Setting::CodeFont(font) => settings.code_font = font,
        Setting::CodeFontSize(size) => {
            settings.code_font_size = size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE)
        }
        Setting::SingleKeyShortcuts(on) => settings.single_key_shortcuts = on,
        Setting::StatusBar(on) => settings.status_bar = on,
        Setting::DiffView(diff_view) => settings.diff_view = diff_view,
        Setting::HideWhitespace(on) => settings.hide_whitespace = on,
        Setting::ContextLines(lines) => {
            settings.context_lines = lines.clamp(MIN_CONTEXT_LINES, MAX_CONTEXT_LINES)
        }
        Setting::CollapseGenerated(on) => settings.collapse_generated = on,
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
