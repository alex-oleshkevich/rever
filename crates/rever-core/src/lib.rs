mod editor;
mod git;
mod keymap;
mod runtime;
mod settings;
mod spawn;
mod store;

use std::{
    cell::RefCell,
    ffi::OsString,
    fs::{File, OpenOptions, TryLockError, create_dir_all},
    ops::Range,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use crate::{git::Git, runtime::Paths};
use etcetera::{BaseStrategy, HomeDirError, choose_base_strategy};
use rever_model::{Msg, update};
use tokio::{
    runtime::Builder,
    sync::{mpsc, oneshot, watch},
};
use tree_sitter_highlight::{HighlightConfiguration, HighlightEvent, Highlighter};

pub use rever_model::{
    Anchor, Appearance, Binding, Branch, Commit, Control, DiffView, Draft, DraftId, DraftInput,
    FileDiff, FileKind, FileLoad, FileStatus, FileText, GitCheck, JobId, Layout, LineRef, LineSide,
    Listing, Load, Notice, NoticeId, NoticeSource, OpenFile, Page, PanelLayout, Project, ProjectId,
    ProjectLoad, ProjectSettings, REGISTRY, Repo, Review, ReviewId, Scope, Setting, SettingKey,
    SettingSpec, Settings, Source, State, Stored, Target, Theme, UiMsg, WindowLayout,
    active_settings, commit_span, is_shown, is_viewed, settings_pages, settings_rows,
    starts_collapsed, target_choices,
};

const HIGHLIGHT_NAMES: [&str; 10] = [
    "keyword", "function", "type", "string", "comment", "number", "constant", "property",
    "operator", "variable",
];
const WORKER_THREADS: usize = 2;
const LOCK_WAIT: Duration = Duration::from_secs(1);
const LOCK_RETRY: Duration = Duration::from_millis(20);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Keyword,
    String,
    Comment,
    Type,
    Function,
    Number,
    Other,
}

pub struct CoreConfig {
    pub config_dir: PathBuf,
    pub state_dir: PathBuf,
    pub search_path: Option<OsString>,
    pub home_dir: Option<PathBuf>,
    pub visual: Option<OsString>,
    pub editor: Option<OsString>,
}

impl CoreConfig {
    pub fn from_platform() -> Result<CoreConfig, StartError> {
        let strategy = choose_base_strategy()?;
        let state_dir = strategy
            .state_dir()
            .unwrap_or_else(|| strategy.data_dir())
            .join("rever");
        create_dir_all(&state_dir)?;
        Ok(CoreConfig {
            config_dir: strategy.config_dir().join("rever"),
            state_dir,
            search_path: std::env::var_os("PATH"),
            home_dir: Some(strategy.home_dir().to_path_buf()),
            visual: std::env::var_os("VISUAL"),
            editor: std::env::var_os("EDITOR"),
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
        create_dir_all(&config.state_dir)?;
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
            .map(|path| {
                let name = git::short_name(&path, config.home_dir.as_deref()).into();
                (Source::Local { path }, name)
            })
            .collect();
        let _ = update(&mut state, Msg::Projects(remembered));

        let runtime = Builder::new_multi_thread()
            .worker_threads(WORKER_THREADS)
            .enable_io()
            .enable_time()
            .build()?;
        let search_path = config.search_path.clone();
        let git = Git::new(config.search_path, config.home_dir.clone());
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
            search_path,
            visual: config.visual,
            editor: config.editor,
        };
        let thread = thread::Builder::new()
            .name("rever-core".into())
            .spawn(move || {
                let _lock: File = lock;
                runtime.block_on(runtime::run(state, state_tx, ui_rx, stop_rx, paths, git));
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

fn rust_config() -> Option<&'static HighlightConfiguration> {
    static CONFIG: OnceLock<Option<HighlightConfiguration>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let mut config = HighlightConfiguration::new(
                tree_sitter_rust::LANGUAGE.into(),
                "rust",
                tree_sitter_rust::HIGHLIGHTS_QUERY,
                "",
                "",
            )
            .ok()?;
            config.configure(&HIGHLIGHT_NAMES);
            Some(config)
        })
        .as_ref()
}

fn kind(class: usize) -> Kind {
    match HIGHLIGHT_NAMES[class] {
        "keyword" => Kind::Keyword,
        "function" => Kind::Function,
        "type" => Kind::Type,
        "string" => Kind::String,
        "comment" => Kind::Comment,
        "number" => Kind::Number,
        _ => Kind::Other,
    }
}

pub fn highlight(language: &str, text: &str) -> Vec<(Range<usize>, Kind)> {
    thread_local! {
        static HIGHLIGHTER: std::cell::RefCell<Highlighter> = RefCell::new(Highlighter::new());
    }
    let Some(config) = rust_config().filter(|_| language.eq_ignore_ascii_case("rust")) else {
        return Vec::new();
    };
    HIGHLIGHTER.with_borrow_mut(|highlighter| {
        let Ok(events) = highlighter.highlight(config, text.as_bytes(), None, None, |_| None)
        else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut stack = Vec::new();
        for event in events.flatten() {
            match event {
                HighlightEvent::HighlightStart(h) => stack.push(h.0),
                HighlightEvent::HighlightEnd => {
                    stack.pop();
                }
                HighlightEvent::Source { start, end } => {
                    if let Some(&class) = stack.last() {
                        out.push((start..end, kind(class)));
                    }
                }
            }
        }
        out
    })
}
