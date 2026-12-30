mod checkout;
mod editor;
mod forge;
mod git;
mod github;
mod github_submit;
mod highlight;
mod keymap;
mod markdown;
mod moves;
mod mr;
mod post;
mod runtime;
mod settings;
mod spawn;
mod ssh;
mod staging;
mod store;
mod submit;
mod threads;
mod tokens;

use std::{
    ffi::OsString,
    fs::{File, OpenOptions, TryLockError},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use crate::{git::Git, runtime::Paths, ssh::private_folder, tokens::Tokens};
use etcetera::{BaseStrategy, HomeDirError, choose_base_strategy};
use rever_model::{Msg, update};
use tokio::{
    runtime::Builder,
    sync::{mpsc, oneshot, watch},
};

pub use highlight::{Highlights, Kind, Spans};
pub use rever_model::{
    Account, AccountCheck, AccountError, AccountInput, Anchor, Appearance, Binding, Branch,
    BrowserDraft, Change, Checked, Commit, Control, DiffRefs, DiffView, Draft, DraftId, DraftInput,
    Entry, FileDiff, FileKind, FileLoad, FileStatus, FileText, Files, Forge, ForgeWrite, GitAction,
    GitCheck, GitWrite, HunkAction, JobId, Layout, LineRef, LineSide, Listing, Load, Mr, MrGroups,
    MrInfo, MrList, MrState, Note, Notice, NoticeId, NoticeSource, OpenFile, Opening, Outcome,
    Page, PanelLayout, Part, Past, Post, PostCall, PostReply, PostState, Project, ProjectId,
    ProjectLoad, ProjectSettings, Push, PushTo, Pushes, REGISTRY, Rebase, Refresh, Remote,
    RemoteCheck, Repo, Review, ReviewDraft, ReviewId, SavedMessage, Scope, Secret, SeenFile,
    Setting, SettingKey, SettingSpec, Settings, Since, Source, Spot, Staging, State, Stored,
    Submission, SubmitInput, Target, Theme, Thread, ThreadList, ThreadSource, Threads, TokenFrom,
    UiMsg, Verdict, WindowLayout, Work, WriteError, about_account, about_host, active_settings,
    batch_ssh, blocked, commit_span, compare, display_lines, first_new_push, has_hidden_new,
    is_remote, is_shown, is_viewed, link_url, new_target, outgoing, plain_output, read_remote,
    read_status, reads_as_mr, settings_pages, settings_rows, settings_search, starts_collapsed,
    target_choices,
};
pub use ssh::SshConfig;
pub use tokens::OpenKeyring;

const WORKER_THREADS: usize = 2;
const LOCK_WAIT: Duration = Duration::from_secs(1);
const LOCK_RETRY: Duration = Duration::from_millis(20);
const SHUTDOWN_WAIT: Duration = Duration::from_secs(1);

pub struct CoreConfig {
    pub config_dir: PathBuf,
    pub state_dir: PathBuf,
    pub search_path: Option<OsString>,
    pub home_dir: Option<PathBuf>,
    pub visual: Option<OsString>,
    pub editor: Option<OsString>,
    pub keyring: Option<OpenKeyring>,
    pub ssh: SshConfig,
}

impl CoreConfig {
    pub fn from_platform() -> Result<CoreConfig, StartError> {
        let strategy = choose_base_strategy()?;
        let state_dir = strategy
            .state_dir()
            .unwrap_or_else(|| strategy.data_dir())
            .join("rever");
        private_folder(&state_dir)?;
        Ok(CoreConfig {
            config_dir: strategy.config_dir().join("rever"),
            state_dir,
            search_path: std::env::var_os("PATH"),
            home_dir: Some(strategy.home_dir().to_path_buf()),
            visual: std::env::var_os("VISUAL"),
            editor: std::env::var_os("EDITOR"),
            keyring: tokens::platform_keyring(),
            ssh: SshConfig {
                runtime_dir: std::env::var_os("XDG_RUNTIME_DIR")
                    .map(PathBuf::from)
                    .filter(|dir| dir.is_absolute()),
                ..SshConfig::default()
            },
        })
    }
}

#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error("another rever is already running (lock held on {})", .0.display())]
    AlreadyRunning(PathBuf),
    #[error("no home directory")]
    NoHome,
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl From<HomeDirError> for StartError {
    fn from(_: HomeDirError) -> Self {
        StartError::NoHome
    }
}

pub struct Core {
    ui: mpsc::UnboundedSender<UiMsg>,
    state: watch::Receiver<Arc<State>>,
    stop: Mutex<Option<oneshot::Sender<()>>>,
    thread: Mutex<Option<JoinHandle<()>>>,
    home_dir: Option<PathBuf>,
}

impl Core {
    pub fn start(config: CoreConfig) -> Result<Core, StartError> {
        // checkouts of private repositories, drafts and the log
        private_folder(&config.state_dir)?;
        let lock_path = config.state_dir.join("rever.lock");
        let lock = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)?;
        let deadline = Instant::now() + LOCK_WAIT;
        loop {
            match lock.try_lock() {
                Ok(()) => break,
                Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                    thread::sleep(LOCK_RETRY);
                }
                Err(TryLockError::WouldBlock) => return Err(StartError::AlreadyRunning(lock_path)),
                Err(TryLockError::Error(error)) => return Err(StartError::Io(error)),
            }
        }

        let settings_path = config.config_dir.join("settings.toml");
        let layout_path = config.state_dir.join("layout.json");
        let project_settings_path = config.state_dir.join("project-settings.json");
        let keymap_path = config.config_dir.join("keymap.toml");
        let projects_path = config.state_dir.join("projects.json");
        let mut state = State::default();
        let _ = update(&mut state, Msg::Settings(settings::load(&settings_path)));
        let _ = update(&mut state, Msg::Keymap(keymap::load(&keymap_path)));
        state.layout = store::load_layout(&layout_path);
        state.project_settings = Arc::new(store::load_project_settings(&project_settings_path));
        let remembered = store::load_projects(&projects_path)
            .into_iter()
            .map(|source| {
                let name = match &source {
                    Source::Local { path } => {
                        git::short_name(path, config.home_dir.as_deref()).into()
                    }
                    Source::Ssh { host, path } => format!("{host}:{path}").into(),
                };
                (source, name)
            })
            .collect();
        let _ = update(&mut state, Msg::Projects(remembered));

        let runtime = Builder::new_multi_thread()
            .worker_threads(WORKER_THREADS)
            .enable_io()
            .enable_time()
            .build()?;
        let search_path = config.search_path.clone();
        let git = Git::new(
            config.search_path,
            config.home_dir.clone(),
            &config.state_dir,
            config.ssh,
        );
        state.git = thread::scope(|scope| scope.spawn(|| runtime.block_on(git.check())).join())
            .unwrap_or(GitCheck::Missing);

        let (state_tx, state_rx) = watch::channel(Arc::new(state.clone()));
        let (ui_tx, ui_rx) = mpsc::unbounded_channel();
        let (stop_tx, stop_rx) = oneshot::channel();
        let paths = Paths {
            settings_path,
            layout_path,
            keymap_path,
            project_settings_path,
            projects_path,
            reviews_dir: config.state_dir.join("reviews"),
            tokens: Tokens::new(
                config.state_dir.join("tokens.json"),
                config.keyring,
                search_path.clone(),
            ),
            state_dir: config.state_dir,
            home_dir: config.home_dir.clone(),
            search_path,
            visual: config.visual,
            editor: config.editor,
        };
        let thread = thread::Builder::new()
            .name("rever-core".into())
            .spawn(move || {
                let _lock: File = lock;
                runtime.block_on(runtime::run(state, state_tx, ui_rx, stop_rx, paths, git));
                // dropping the runtime would wait forever for a keyring prompt nobody answers
                runtime.shutdown_timeout(SHUTDOWN_WAIT);
            })?;
        Ok(Core {
            ui: ui_tx,
            state: state_rx,
            stop: Mutex::new(Some(stop_tx)),
            thread: Mutex::new(Some(thread)),
            home_dir: config.home_dir,
        })
    }

    pub fn send(&self, msg: UiMsg) {
        self.ui.send(msg).ok();
    }

    pub fn state(&self) -> watch::Receiver<Arc<State>> {
        self.state.clone()
    }

    pub fn home_dir(&self) -> Option<&Path> {
        self.home_dir.as_deref()
    }

    pub fn shutdown(&self) {
        if let Ok(mut stop) = self.stop.lock()
            && let Some(stop) = stop.take()
        {
            stop.send(()).ok();
        }
        if let Ok(mut thread) = self.thread.lock()
            && let Some(thread) = thread.take()
        {
            thread.join().ok();
        }
    }
}
