use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::draft::{Anchor, Draft, DraftId, SavedReview, Stored, drafts_moved, move_drafts};
use crate::forge::{self, DiffRefs};
use crate::post::settle;
use crate::pushes::{Past, Push, Rebase, Since, fetch_call, find_new, new_found};
use crate::refresh::{Refresh, show_next, stop};
use crate::remote::{self, RemoteCheck, about_host};
use crate::staging::{Part, SavedMessage, Staging, Work, drop_landed};
use crate::submit::Submission;
use crate::thread::{MrInfo, Threads, load_threads};
use crate::{Effect, Forge, NoticeSource, Settings, State, show_notice};

const MIN_GIT: (u32, u32) = (2, 41);
const HUGE_CHANGED_LINES: u32 = 5_000;
const MAX_PROJECTS: usize = 50;
const SHORT_SHA: usize = 7;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProjectId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ReviewId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct JobId(pub u64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    Local { path: PathBuf },
    // `path` as typed at first (`~/work/api`), absolute once the repository was opened
    Ssh { host: Arc<str>, path: Arc<str> },
}

impl Source {
    // what `Repo.path`, `projects.json` and the settings hold
    pub fn address(&self) -> PathBuf {
        match self {
            Source::Local { path } => path.clone(),
            Source::Ssh { host, path } => {
                // as git writes it: `ssh://host/~/work/api`
                let slash = if path.starts_with('~') { "/" } else { "" };
                format!("ssh://{host}{slash}{path}").into()
            }
        }
    }

    // None: not a folder and not a host that ssh can be given
    pub fn from_address(address: &Path) -> Option<Source> {
        if !is_remote(address) {
            return Some(Source::Local {
                path: address.to_path_buf(),
            });
        }
        read_url(address.to_str()?.strip_prefix("ssh://")?)
    }
}

pub fn is_remote(address: &Path) -> bool {
    address
        .as_os_str()
        .as_encoded_bytes()
        .starts_with(b"ssh://")
}

// `devbox:~/work/api`, `me@devbox:/srv/api`, `ssh://me@devbox:2222/srv/api`; None: neither
pub fn read_remote(text: &str) -> Option<Source> {
    if let Some(url) = text.strip_prefix("ssh://") {
        return read_url(url);
    }

    let colon = text.find(':')?;
    let end = if text[..colon].contains('[') {
        text.find(']')? + 1
    } else {
        colon
    };
    let (host, path) = (&text[..end], text[end..].strip_prefix(':')?);
    let drive = cfg!(windows) && host.len() == 1;
    // `//` after the colon is a web address, such as `https://host/x`
    if drive || path.starts_with("//") {
        return None;
    }
    remote(host, path)
}

// what follows `ssh://`
fn read_url(url: &str) -> Option<Source> {
    let (host, path) = url.split_at(url.find('/')?);
    let path = if path.starts_with("/~") {
        &path[1..]
    } else {
        path
    };
    remote(host, path)
}

fn remote(host: &str, path: &str) -> Option<Source> {
    let from_home = path == "~" || path.starts_with("~/");
    (is_host(host) && (path.starts_with('/') || from_home)).then(|| Source::Ssh {
        host: host.into(),
        path: path.into(),
    })
}

// `[user@]name[:port]`: ssh gets it, and the user's `ProxyCommand` can hand it to a shell
fn is_host(host: &str) -> bool {
    let is_word = |word: &str, marks: &str| {
        !word.is_empty()
            && !word.starts_with('-')
            && word
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || marks.contains(c))
    };

    let (user, host) = match host.split_once('@') {
        Some((user, host)) => (Some(user), host),
        None => (None, host),
    };
    if user.is_some_and(|user| !is_word(user, "._-+")) {
        return false;
    }

    let (name_is_good, port) = match host.strip_prefix('[') {
        Some(rest) => {
            let Some((name, rest)) = rest.split_once(']') else {
                return false;
            };
            let address = !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_ascii_hexdigit() || c == ':' || c == '.');
            match rest.strip_prefix(':') {
                Some(port) => (address, Some(port)),
                None => (address && rest.is_empty(), None),
            }
        }
        None => match host.split_once(':') {
            Some((name, port)) => (is_word(name, "._-"), Some(port)),
            None => (is_word(host, "._-"), None),
        },
    };
    name_is_good && port.is_none_or(|port| port.parse::<u16>().is_ok())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    WorkingTree,
    Branch {
        base: Arc<str>,
        head: Arc<str>,
    },
    Commit {
        sha: Arc<str>,
    },
    // from is the oldest included commit: the diff is from^..to
    Range {
        from: Arc<str>,
        to: Arc<str>,
    },
    // project is the web address, such as gitlab.com/acme/api
    Mr {
        forge: Forge,
        project: Arc<str>,
        number: u64,
    },
    // two pushes of an MR, `from` the older one
    Pushes {
        from: Push,
        to: Push,
        rebase: Rebase,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Branch {
    pub refname: Arc<str>,
    pub name: Arc<str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    pub sha: Arc<str>,
    pub subject: Arc<str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Remote {
    pub name: Arc<str>,
    pub url: Arc<str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repo {
    pub path: Arc<Path>,
    pub name: Arc<str>,
    pub head: Option<Arc<str>>,
    pub dirty: bool,
    pub base: Option<Arc<str>>,
    pub remotes: Arc<[Remote]>,
    pub branches: Arc<[Branch]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileStatus {
    Added,
    Deleted,
    Modified,
    Renamed,
    TypeChanged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    Text,
    Binary,
    Symlink,
    Submodule,
    Lfs,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileDiff {
    pub old_path: Arc<str>,
    pub new_path: Arc<str>,
    pub status: FileStatus,
    pub old_mode: u32,
    pub new_mode: u32,
    pub kind: FileKind,
    pub added: u32,
    pub removed: u32,
    pub patch: Arc<str>,
    pub generated: bool,
    pub full_context: bool,
    pub blob: Arc<str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectLoad {
    NotOpened,
    Loading { job_id: JobId },
    Ready(Arc<Repo>),
    Failed(Arc<str>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Project {
    pub project_id: ProjectId,
    pub source: Source,
    pub name: Arc<str>,
    pub load: ProjectLoad,
    // once, now or in an earlier run: a server can be back later, a typing mistake can't
    pub opened: bool,
    pub work: Work,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Load {
    Loading { job_id: JobId },
    Ready,
    Failed(Arc<str>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Review {
    pub review_id: ReviewId,
    pub project_id: ProjectId,
    pub target: Target,
    pub load: Load,
    // has been ready once: a server that is out of reach then doesn't take the diff away
    pub loaded: bool,
    // why the shown diff may be old; None: it is what the server had at the last load
    pub offline: Option<Arc<str>>,
    pub files: Arc<[Arc<FileDiff>]>,
    pub commits: Arc<[Commit]>,
    pub expanded: Arc<[Arc<str>]>,
    pub history: Target,
    pub viewed: Arc<BTreeMap<Arc<str>, Arc<str>>>,
    pub drafts: Arc<[Draft]>,
    pub stored: Stored,
    pub listing: Listing,
    pub open_file: Option<OpenFile>,
    pub staging: Arc<Staging>,
    pub part: Part,
    // the part and the whitespace setting that `files` were read with
    pub shown: (Part, bool),
    pub diff_refs: Option<DiffRefs>,
    pub mr: Option<Arc<MrInfo>>,
    pub threads: Threads,
    pub load_id: JobId,
    pub message: SavedMessage,
    pub past: Past,
}

impl Review {
    // with commits unchecked the line numbers belong to another diff
    pub fn shown_version(&self) -> Option<DiffRefs> {
        self.diff_refs
            .clone()
            .filter(|_| self.target == self.history)
    }

    // the old diff stays, and so does what it is; answers with its whitespace setting
    pub(crate) fn went_offline(&mut self, text: String) -> bool {
        self.load = Load::Ready;
        self.offline = Some(text.into());
        let (part, hide_whitespace) = self.shown;
        self.part = part;
        hide_whitespace
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Listing {
    #[default]
    Idle,
    Loading {
        job_id: JobId,
    },
    Ready(Arc<[Arc<str>]>),
    Failed(Arc<str>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileText {
    Text(Arc<str>),
    Binary,
    TooLarge,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileLoad {
    Loading { job_id: JobId },
    Ready(FileText),
    Failed(Arc<str>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenFile {
    pub path: Arc<str>,
    pub load: FileLoad,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum GitCheck {
    #[default]
    Ready,
    Missing,
    TooOld {
        version: Arc<str>,
        path: Arc<Path>,
    },
}

impl GitCheck {
    pub fn from_version(path: &Path, output: &str) -> GitCheck {
        let Some(version) = output
            .strip_prefix("git version ")
            .and_then(|rest| rest.split_whitespace().next())
        else {
            return GitCheck::Missing;
        };

        let mut parts = version.split('.').map(str::parse::<u32>);
        let (Some(Ok(major)), Some(Ok(minor))) = (parts.next(), parts.next()) else {
            return GitCheck::Missing;
        };

        if (major, minor) >= MIN_GIT {
            GitCheck::Ready
        } else {
            GitCheck::TooOld {
                version: version.into(),
                path: path.into(),
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitJob {
    OpenRepo {
        path: PathBuf,
    },
    // as OpenRepo, without the sweep: its MR's checkout may be in use
    TestRepo {
        path: PathBuf,
    },
    LoadReview {
        repo: Arc<Path>,
        target: Target,
        hide_whitespace: bool,
        collapse_generated: bool,
        expanded: Arc<[Arc<str>]>,
        part: Part,
    },
    ListFiles {
        repo: Arc<Path>,
        target: Target,
    },
    ReadFile {
        repo: Arc<Path>,
        target: Target,
        path: Arc<str>,
    },
    MoveDrafts {
        repo: Arc<Path>,
        to: DiffRefs,
        drafts: Vec<Draft>,
    },
    FindNew {
        repo: Arc<Path>,
        reviewed: Arc<str>,
        to: DiffRefs,
    },
    CheckOut {
        repo: Arc<Path>,
        number: u64,
        sha: Arc<str>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Opening {
    pub job_id: JobId,
    pub forge: Forge,
    pub number: u64,
    pub path: Arc<str>,
    pub line: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitOutput {
    Repo(Arc<Repo>),
    Review {
        files: Arc<[Arc<FileDiff>]>,
        commits: Option<Arc<[Commit]>>,
        staging: Option<Arc<Staging>>,
    },
    Paths(Arc<[Arc<str>]>),
    File(FileText),
    Moved {
        to: DiffRefs,
        moves: Vec<(Draft, Option<Anchor>)>,
    },
    New {
        reviewed: Arc<str>,
        to: DiffRefs,
        since: Since,
    },
    Compared {
        files: Arc<[Arc<FileDiff>]>,
        conflicts: bool,
    },
    CheckedOut {
        folder: Arc<Path>,
        stays_at: Option<Arc<str>>,
    },
}

pub fn tree_order(path: &str) -> Vec<(bool, String, String)> {
    let mut parts = path.split('/').peekable();
    std::iter::from_fn(|| {
        let part = parts.next()?;
        Some((
            parts.peek().is_none(),
            part.to_lowercase(),
            part.to_string(),
        ))
    })
    .collect()
}

pub fn default_target(repo: &Repo) -> Target {
    match (&repo.base, &repo.head) {
        (Some(base), Some(head)) if !repo.dirty && head != base => Target::Branch {
            base: base.clone(),
            head: head.clone(),
        },
        _ => Target::WorkingTree,
    }
}

pub fn target_choices(repo: &Repo) -> Vec<Target> {
    let mut choices = vec![Target::WorkingTree];
    if let Some(base) = &repo.base {
        choices.extend(
            repo.branches
                .iter()
                .filter(|branch| branch.refname != *base)
                .map(|branch| Target::Branch {
                    base: base.clone(),
                    head: branch.refname.clone(),
                }),
        );
    }
    choices
}

pub fn is_viewed(review: &Review, file: &FileDiff) -> bool {
    review.viewed.get(&file.new_path) == Some(&file.blob)
}

pub fn is_shown(review: &Review, file: &FileDiff, hide_viewed: bool) -> bool {
    !hide_viewed || !is_viewed(review, file)
}

pub fn commit_span(review: &Review) -> Option<(usize, usize)> {
    let position = |sha: &Arc<str>| review.commits.iter().position(|commit| commit.sha == *sha);
    match &review.target {
        Target::WorkingTree | Target::Pushes { .. } => None,
        Target::Branch { .. } | Target::Mr { .. } => {
            Some((0, review.commits.len().checked_sub(1)?))
        }
        Target::Commit { sha } => position(sha).map(|index| (index, index)),
        Target::Range { from, to } => {
            let newest = position(to)?;
            let oldest = position(from)?;
            Some((newest.min(oldest), newest.max(oldest)))
        }
    }
}

pub fn starts_collapsed(file: &FileDiff, collapse_generated: bool) -> bool {
    (file.generated && collapse_generated)
        || is_lockfile(&file.new_path)
        || file.added + file.removed > HUGE_CHANGED_LINES
}

fn is_lockfile(path: &str) -> bool {
    matches!(
        path.rsplit('/').next(),
        Some(
            "Cargo.lock"
                | "package-lock.json"
                | "npm-shrinkwrap.json"
                | "yarn.lock"
                | "pnpm-lock.yaml"
                | "bun.lock"
                | "deno.lock"
                | "Gemfile.lock"
                | "poetry.lock"
                | "Pipfile.lock"
                | "uv.lock"
                | "pdm.lock"
                | "composer.lock"
                | "go.sum"
                | "flake.lock"
                | "mix.lock"
                | "Package.resolved"
                | "pubspec.lock"
                | "packages.lock.json"
                | "gradle.lockfile"
                | "Podfile.lock"
                | "Cartfile.resolved"
        )
    )
}

pub fn active_settings(state: &State) -> Settings {
    match active_repo(state) {
        Some(repo) => state.effective_settings(&repo.path.to_string_lossy()),
        None => (*state.settings).clone(),
    }
}

fn active_repo(state: &State) -> Option<&Arc<Repo>> {
    let project = state
        .projects
        .iter()
        .find(|project| Some(project.project_id) == state.active_project_id)?;
    match &project.load {
        ProjectLoad::Ready(repo) => Some(repo),
        ProjectLoad::NotOpened | ProjectLoad::Loading { .. } | ProjectLoad::Failed(_) => None,
    }
}

pub(crate) fn remember_projects(
    state: &mut State,
    remembered: Vec<(Source, Arc<str>)>,
) -> Vec<Effect> {
    let mut projects = state.projects.to_vec();
    for (source, name) in remembered {
        projects.push(Project {
            project_id: ProjectId(take_id(state)),
            source,
            name,
            load: ProjectLoad::NotOpened,
            opened: true,
            work: Work::Idle,
        });
    }
    state.projects = projects.into();
    Vec::new()
}

pub(crate) fn open_project(state: &mut State, source: Source) -> Vec<Effect> {
    if state.remote_check == RemoteCheck::Added(source.clone()) {
        state.remote_check = RemoteCheck::Tested(source.clone());
    }
    let path = source.address();
    let mut projects = state.projects.to_vec();
    let mut project = match projects.iter().position(|project| project.source == source) {
        Some(index) => projects.remove(index),
        None => Project {
            project_id: ProjectId(take_id(state)),
            name: match &source {
                Source::Local { path } => path.display().to_string().into(),
                Source::Ssh { host, path } => format!("{host}:{path}").into(),
            },
            source,
            load: ProjectLoad::NotOpened,
            opened: false,
            work: Work::Idle,
        },
    };
    let project_id = project.project_id;
    let job_id = JobId(take_id(state));
    let mut effects: Vec<Effect> = leave_mr(state).into_iter().collect();
    effects.extend(close_review(state));

    project.load = ProjectLoad::Loading { job_id };
    projects.insert(0, project);
    state.projects = projects.into();
    state.active_project_id = Some(project_id);

    effects.push(Effect::Git(job_id, GitJob::OpenRepo { path }));
    effects
}

pub(crate) fn git_checked(state: &mut State, check: GitCheck) -> Vec<Effect> {
    let became_ready = state.git != GitCheck::Ready && check == GitCheck::Ready;
    state.git = check;

    let failed = state.projects.iter().find(|project| {
        Some(project.project_id) == state.active_project_id
            && matches!(project.load, ProjectLoad::Failed(_))
    });
    match failed {
        Some(project) if became_ready => {
            let source = project.source.clone();
            open_project(state, source)
        }
        _ => Vec::new(),
    }
}

pub(crate) fn open_review(state: &mut State, project_id: ProjectId, target: Target) -> Vec<Effect> {
    let Some(project) = state
        .projects
        .iter()
        .find(|project| project.project_id == project_id)
    else {
        return Vec::new();
    };
    let ProjectLoad::Ready(repo) = &project.load else {
        return Vec::new();
    };
    let repo = repo.clone();
    let collapse_generated = active_settings(state).collapse_generated;

    let carried = state
        .reviews
        .values()
        .next()
        .filter(|old| old.project_id == project_id)
        .filter(|old| {
            matches!(
                target,
                Target::Commit { .. } | Target::Range { .. } | Target::Pushes { .. }
            ) || target == old.history
        })
        .map(|old| {
            (
                old.history.clone(),
                old.commits.clone(),
                old.viewed.clone(),
                old.drafts.clone(),
                old.stored,
                old.message.clone(),
                // only opening the whole MR again asks the forge for its version
                (old.target != target || target != old.history)
                    .then(|| old.diff_refs.clone())
                    .flatten(),
                old.mr.clone(),
                Threads {
                    load: Load::Ready,
                    found: old.threads.found.clone(),
                },
                old.threads.load != Load::Ready,
                old.past.clone(),
            )
        });
    let (
        history,
        commits,
        viewed,
        drafts,
        stored,
        message,
        diff_refs,
        mr,
        threads,
        reload_threads,
        past,
    ) = carried.unwrap_or_else(|| {
        (
            target.clone(),
            Arc::default(),
            Arc::default(),
            Arc::default(),
            Stored::Loading,
            SavedMessage::default(),
            None,
            None,
            Threads::default(),
            false,
            Past::default(),
        )
    });

    let call = match &target {
        Target::Mr {
            project, number, ..
        } if diff_refs.is_none() => {
            let accounts = &state.settings.accounts;
            let Some(call) = forge::open_call(&repo, accounts, project, *number) else {
                let text = forge::no_account(forge::host_of(project), false);
                show_notice(state, NoticeSource::Action, text);
                return Vec::new();
            };
            Some(call)
        }
        _ => None,
    };

    let leaves = state
        .reviews
        .values()
        .any(|old| old.project_id != project_id || old.history != history);
    let mut effects: Vec<Effect> = leaves
        .then(|| leave_mr(state))
        .flatten()
        .into_iter()
        .collect();
    effects.extend(close_review(state));
    let review_id = ReviewId(take_id(state));
    let job_id = JobId(take_id(state));
    let review = Review {
        review_id,
        project_id,
        target,
        load: Load::Loading { job_id },
        loaded: false,
        offline: None,
        files: Arc::default(),
        commits,
        expanded: Arc::default(),
        history: history.clone(),
        viewed,
        drafts,
        stored,
        listing: Listing::Idle,
        open_file: None,
        staging: Arc::default(),
        part: Part::All,
        shown: (Part::All, false),
        diff_refs,
        mr,
        threads,
        load_id: job_id,
        message,
        past,
    };
    let job = load_job(
        &review,
        repo.path.clone(),
        state.hide_whitespace,
        collapse_generated,
    );
    let call = call.or_else(|| {
        let accounts = &state.settings.accounts;
        fetch_call(&repo, accounts, &review.history, &review.target)
    });
    Arc::make_mut(&mut state.reviews).insert(review_id, Arc::new(review));
    state.active_project_id = Some(project_id);

    effects.extend(match call {
        Some(call) => Some(Effect::Forge(job_id, call)),
        None => job.map(|job| Effect::Git(job_id, job)),
    });
    if stored == Stored::Loading {
        effects.push(Effect::LoadReviewState(
            review_id,
            repo.path.clone(),
            history,
        ));
    }
    if reload_threads {
        effects.extend(load_threads(state, review_id));
    }
    effects
}

pub(crate) fn git_done(
    state: &mut State,
    job_id: JobId,
    result: Result<GitOutput, String>,
) -> Vec<Effect> {
    if let Some(opening) = state.opening.take_if(|opening| opening.job_id == job_id) {
        return checked_out(state, &opening, result);
    }
    if matches!(state.remote_check, RemoteCheck::Testing { job_id: testing, .. } if testing == job_id)
    {
        return remote::checked(state, result);
    }

    // no job id is kept: the answer names the version it was made for
    let result = match result {
        Ok(GitOutput::Moved { to, moves }) => return drafts_moved(state, &to, moves),
        Ok(GitOutput::New {
            reviewed,
            to,
            since,
        }) => {
            new_found(state, &reviewed, &to, since);
            return Vec::new();
        }
        other => other,
    };

    if let Some(index) = state
        .projects
        .iter()
        .position(|project| project.load == ProjectLoad::Loading { job_id })
    {
        return project_done(state, index, result);
    }

    if let Some(review) = Arc::make_mut(&mut state.reviews)
        .values_mut()
        .find(|review| review.load == Load::Loading { job_id })
    {
        let review = Arc::make_mut(review);
        let review_id = review.review_id;
        let mut changed = false;
        let mut unreached = false;
        review.offline = None;
        match result {
            Ok(GitOutput::Review {
                files,
                commits,
                staging,
            }) => {
                review.load = Load::Ready;
                if review.files != files {
                    review.files = files;
                    changed = true;
                }
                if let Some(commits) = commits
                    && review.commits != commits
                {
                    review.commits = commits;
                    changed = true;
                }
                if let Some(staging) = staging
                    && review.staging != staging
                {
                    review.staging = staging;
                    changed = true;
                }
                if changed {
                    review.load_id = job_id;
                }
                if review.staging.conflicts {
                    review.part = Part::All;
                }
                review.shown = (review.part, state.hide_whitespace);
            }
            Ok(GitOutput::Compared { files, conflicts }) => {
                review.load = Load::Ready;
                review.shown = (review.part, state.hide_whitespace);
                if review.files != files {
                    review.files = files;
                    review.load_id = job_id;
                    changed = true;
                }
                // kept in the target, so a reload doesn't try the replay again
                if conflicts && let Target::Pushes { rebase, .. } = &mut review.target {
                    *rebase = Rebase::Conflicts;
                }
            }
            Ok(
                GitOutput::Repo(_)
                | GitOutput::Paths(_)
                | GitOutput::File(_)
                | GitOutput::Moved { .. }
                | GitOutput::New { .. }
                | GitOutput::CheckedOut { .. },
            ) => {
                review.load = Load::Failed("git: unexpected output".into());
            }
            Err(text) if review.loaded && about_host(&text) => {
                state.hide_whitespace = review.went_offline(text);
                unreached = true;
            }
            Err(text) => review.load = Load::Failed(text.into()),
        }
        review.loaded |= review.load == Load::Ready;
        let failed = unreached || matches!(review.load, Load::Failed(_));
        let next = state.next.take().filter(|_| !failed);
        if state.refresh == Refresh::Running(job_id) {
            state.refresh = if failed || changed || next.is_some() {
                Refresh::Idle
            } else {
                Refresh::Done(job_id)
            };
        }
        let mut effects = next
            .map(|next| show_next(state, review_id, next))
            .unwrap_or_default();
        effects.extend(drop_landed(state, review_id));
        return effects;
    }

    if let Some(review) = Arc::make_mut(&mut state.reviews)
        .values_mut()
        .find(|review| review.listing == Listing::Loading { job_id })
    {
        Arc::make_mut(review).listing = match result {
            Ok(GitOutput::Paths(paths)) => Listing::Ready(paths),
            Ok(
                GitOutput::Repo(_)
                | GitOutput::Review { .. }
                | GitOutput::File(_)
                | GitOutput::Moved { .. }
                | GitOutput::New { .. }
                | GitOutput::Compared { .. }
                | GitOutput::CheckedOut { .. },
            ) => Listing::Failed("git: unexpected output".into()),
            Err(text) => Listing::Failed(text.into()),
        };
        return Vec::new();
    }

    if let Some(review) = Arc::make_mut(&mut state.reviews)
        .values_mut()
        .find(|review| {
            review
                .open_file
                .as_ref()
                .is_some_and(|open| open.load == FileLoad::Loading { job_id })
        })
        && let Some(open) = Arc::make_mut(review).open_file.as_mut()
    {
        open.load = match result {
            Ok(GitOutput::File(text)) => FileLoad::Ready(text),
            Ok(
                GitOutput::Repo(_)
                | GitOutput::Review { .. }
                | GitOutput::Paths(_)
                | GitOutput::Moved { .. }
                | GitOutput::New { .. }
                | GitOutput::Compared { .. }
                | GitOutput::CheckedOut { .. },
            ) => FileLoad::Failed("git: unexpected output".into()),
            Err(text) => FileLoad::Failed(text.into()),
        };
    }
    Vec::new()
}

fn project_done(state: &mut State, index: usize, result: Result<GitOutput, String>) -> Vec<Effect> {
    let project_id = state.projects[index].project_id;
    let repo = match result {
        Ok(GitOutput::Repo(repo)) => Ok(repo),
        Ok(
            GitOutput::Review { .. }
            | GitOutput::Paths(_)
            | GitOutput::File(_)
            | GitOutput::Moved { .. }
            | GitOutput::New { .. }
            | GitOutput::Compared { .. }
            | GitOutput::CheckedOut { .. },
        ) => Err("git: unexpected output".into()),
        Err(text) => Err(text),
    };

    let mut projects = state.projects.to_vec();
    let repo = match repo {
        Ok(repo) => repo,
        Err(text) => {
            projects[index].load = ProjectLoad::Failed(text.into());
            state.projects = projects.into();
            return Vec::new();
        }
    };

    let source = Source::from_address(&repo.path).unwrap_or_else(|| projects[index].source.clone());
    projects[index].source = source.clone();
    projects[index].name = repo.name.clone();
    projects[index].load = ProjectLoad::Ready(repo.clone());
    projects[index].opened = true;

    // one entry per repository: the active one stays, else the finished one
    if let Some(other) = projects
        .iter()
        .position(|project| project.source == source && project.project_id != project_id)
    {
        let other_active = state.active_project_id == Some(projects[other].project_id);
        let (kept, gone) = if other_active {
            (other, index)
        } else {
            (index, other)
        };
        // a running write has to end on an entry that is still there
        if matches!(projects[gone].work, Work::Running { .. }) {
            projects[kept].work = projects[gone].work.clone();
        }
        projects.remove(gone);
    }
    state.projects = projects.into();

    let mut effects = vec![save_projects(state)];
    if state.active_project_id == Some(project_id) {
        effects.extend(open_review(state, project_id, default_target(&repo)));
    }
    effects
}

fn checked_out(
    state: &mut State,
    opening: &Opening,
    result: Result<GitOutput, String>,
) -> Vec<Effect> {
    let name = opening.forge.mr_name(opening.number);
    let error = match result {
        Ok(GitOutput::CheckedOut { folder, stays_at }) => {
            if let Some(sha) = stays_at {
                let sha: String = sha.chars().take(SHORT_SHA).collect();
                let text = format!("The checkout of {name} has your changes, so it stays at {sha}");
                show_notice(state, NoticeSource::Action, text);
            }
            return vec![Effect::OpenInEditor(
                folder,
                opening.path.clone(),
                opening.line,
            )];
        }
        Ok(
            GitOutput::Repo(_)
            | GitOutput::Review { .. }
            | GitOutput::Paths(_)
            | GitOutput::File(_)
            | GitOutput::Moved { .. }
            | GitOutput::New { .. }
            | GitOutput::Compared { .. },
        ) => "git: unexpected output".into(),
        Err(error) => error,
    };
    let text = format!("Couldn't check out {name}: {error}");
    show_notice(state, NoticeSource::Action, text);
    Vec::new()
}

pub(crate) fn save_projects(state: &State) -> Effect {
    let paths = state
        .projects
        .iter()
        // a folder that doesn't open is gone
        .filter(|project| {
            (project.opened && matches!(project.source, Source::Ssh { .. }))
                || !matches!(project.load, ProjectLoad::Failed(_))
        })
        .filter_map(|project| project.source.address().to_str().map(str::to_string))
        .take(MAX_PROJECTS)
        .collect();
    Effect::SaveProjects(paths)
}

fn close_review(state: &mut State) -> Vec<Effect> {
    let mut effects = stop(state);
    for review in state.reviews.values() {
        if let Load::Loading { job_id } = review.load {
            effects.push(Effect::Cancel(job_id));
        }
        if let Load::Loading { job_id } = review.threads.load {
            effects.push(Effect::Cancel(job_id));
        }
        if let Listing::Loading { job_id } = review.listing {
            effects.push(Effect::Cancel(job_id));
        }
        if let Some(OpenFile {
            load: FileLoad::Loading { job_id },
            ..
        }) = &review.open_file
        {
            effects.push(Effect::Cancel(*job_id));
        }
    }
    if let Some(Load::Loading { job_id }) = state.submission.load {
        effects.push(Effect::Cancel(job_id));
    }
    state.submission = Submission::default();
    state.reviews = Arc::default();
    effects
}

pub(crate) fn hide_whitespace(state: &mut State, on: bool) -> Vec<Effect> {
    if state.hide_whitespace == on {
        return Vec::new();
    }
    state.hide_whitespace = on;

    let Some(review_id) = state
        .reviews
        .values()
        .find(|review| Some(review.project_id) == state.active_project_id)
        .map(|review| review.review_id)
    else {
        return Vec::new();
    };
    reload(state, review_id)
}

pub(crate) fn expand_file(state: &mut State, review_id: ReviewId, path: Arc<str>) -> Vec<Effect> {
    let Some(review) = review_mut(state, review_id) else {
        return Vec::new();
    };
    if review.expanded.contains(&path) {
        return Vec::new();
    }
    review.expanded = review.expanded.iter().cloned().chain([path]).collect();
    reload(state, review_id)
}

pub(crate) fn mark_viewed(
    state: &mut State,
    review_id: ReviewId,
    path: Arc<str>,
    on: bool,
) -> Vec<Effect> {
    let Some(review) = state.reviews.get(&review_id) else {
        return Vec::new();
    };
    let Some(repo) = repo_path(state, review.project_id) else {
        return Vec::new();
    };
    let Some(file) = review.files.iter().find(|file| file.new_path == path) else {
        return Vec::new();
    };

    let mut viewed = (*review.viewed).clone();
    let changed = if on {
        viewed.get(&path) != Some(&file.blob)
    } else {
        viewed.contains_key(&path)
    };
    if !changed {
        return Vec::new();
    }
    if on {
        viewed.insert(path, file.blob.clone());
    } else {
        viewed.remove(&path);
    }

    let history = review.history.clone();
    let loaded = review.stored == Stored::Loaded;
    let viewed = Arc::new(viewed);
    if let Some(review) = review_mut(state, review_id) {
        review.viewed = viewed.clone();
    }
    if loaded {
        vec![Effect::SaveReviewState(repo, history, viewed)]
    } else {
        Vec::new()
    }
}

pub(crate) fn review_state_loaded(
    state: &mut State,
    review_id: ReviewId,
    saved: SavedReview,
) -> Vec<Effect> {
    let Some(review) = state.reviews.get(&review_id) else {
        return Vec::new();
    };
    let Some(repo) = repo_path(state, review.project_id) else {
        return Vec::new();
    };

    let history = review.history.clone();
    let had_marks = !review.viewed.is_empty();
    let made_meanwhile = review.drafts.to_vec();
    let had_message = !review.message.text.is_empty();
    let message = if had_message {
        review.message.clone()
    } else {
        saved.message
    };
    let mut viewed = (*saved.viewed).clone();
    viewed.extend(
        review
            .viewed
            .iter()
            .map(|(path, blob)| (path.clone(), blob.clone())),
    );
    let loaded: Vec<Draft> = saved
        .drafts
        .iter()
        .map(|draft| Draft {
            draft_id: DraftId(take_id(state)),
            ..draft.clone()
        })
        .collect();

    let had_drafts = !made_meanwhile.is_empty();
    let drafts: Arc<[Draft]> = loaded.into_iter().chain(made_meanwhile).collect();
    let viewed = Arc::new(viewed);
    if let Some(review) = review_mut(state, review_id) {
        review.viewed = viewed.clone();
        review.drafts = drafts.clone();
        review.stored = Stored::Loaded;
        review.message = message.clone();
        // a submit can end before the file is read
        review.past.reviewed = review.past.reviewed.take().or(saved.reviewed);
    }
    let dropped = drop_landed(state, review_id);
    if let Some(problem) = saved.problem {
        show_notice(state, NoticeSource::Action, problem);
    }

    let mut effects = Vec::new();
    if had_marks {
        effects.push(Effect::SaveReviewState(
            repo.clone(),
            history.clone(),
            viewed,
        ));
    }
    if had_message {
        effects.push(Effect::SaveMessage(repo.clone(), history.clone(), message));
    }
    effects.extend(dropped);
    if had_drafts {
        effects.push(Effect::SaveDrafts(repo, history, drafts));
    }
    effects.extend(settle(state, review_id));
    effects.extend(move_drafts(state));
    effects.extend(find_new(state));
    effects
}

pub(crate) fn check_commit(
    state: &mut State,
    review_id: ReviewId,
    sha: Arc<str>,
    on: bool,
) -> Vec<Effect> {
    let Some(review) = state.reviews.get(&review_id) else {
        return Vec::new();
    };
    let Some(index) = review.commits.iter().position(|commit| commit.sha == sha) else {
        return Vec::new();
    };

    let (lo, hi) = commit_span(review).unwrap_or((index, index));
    // uncommitted changes have nothing checked as their normal state; a branch keeps its last commit
    let target = if !on && (lo, hi) == (index, index) && review.history == Target::WorkingTree {
        Target::WorkingTree
    } else {
        let span = if on {
            (lo.min(index), hi.max(index))
        } else if lo == hi || index < lo || index > hi {
            return Vec::new();
        } else if index == lo {
            (lo + 1, hi)
        } else if index == hi {
            (lo, hi - 1)
        } else {
            (lo, index - 1)
        };
        span_target(review, span)
    };
    if target == review.target {
        return Vec::new();
    }
    let project_id = review.project_id;
    open_review(state, project_id, target)
}

pub(crate) fn span_target(review: &Review, (lo, hi): (usize, usize)) -> Target {
    if (lo, hi) == (0, review.commits.len() - 1)
        && matches!(review.history, Target::Branch { .. } | Target::Mr { .. })
    {
        return review.history.clone();
    }
    if lo == hi {
        return Target::Commit {
            sha: review.commits[lo].sha.clone(),
        };
    }
    Target::Range {
        from: review.commits[hi].sha.clone(),
        to: review.commits[lo].sha.clone(),
    }
}

pub(crate) fn list_files(state: &mut State, review_id: ReviewId) -> Vec<Effect> {
    let Some(review) = state.reviews.get(&review_id) else {
        return Vec::new();
    };
    if matches!(review.listing, Listing::Loading { .. } | Listing::Ready(_)) {
        return Vec::new();
    }
    let Some(repo) = repo_path(state, review.project_id) else {
        return Vec::new();
    };
    let Some(target) = git_target(review) else {
        return Vec::new();
    };

    let job_id = JobId(take_id(state));
    if let Some(review) = review_mut(state, review_id) {
        review.listing = Listing::Loading { job_id };
    }
    vec![Effect::Git(job_id, GitJob::ListFiles { repo, target })]
}

pub(crate) fn open_file(state: &mut State, review_id: ReviewId, path: Arc<str>) -> Vec<Effect> {
    let Some(review) = state.reviews.get(&review_id) else {
        return Vec::new();
    };
    let Some(repo) = repo_path(state, review.project_id) else {
        return Vec::new();
    };
    let Some(target) = git_target(review) else {
        return Vec::new();
    };

    let mut effects = Vec::new();
    if let Some(OpenFile {
        load: FileLoad::Loading { job_id },
        ..
    }) = &review.open_file
    {
        effects.push(Effect::Cancel(*job_id));
    }

    let job_id = JobId(take_id(state));
    if let Some(review) = review_mut(state, review_id) {
        review.open_file = Some(OpenFile {
            path: path.clone(),
            load: FileLoad::Loading { job_id },
        });
    }
    effects.push(Effect::Git(job_id, GitJob::ReadFile { repo, target, path }));
    effects
}

pub(crate) fn close_file(state: &mut State, review_id: ReviewId) -> Vec<Effect> {
    let Some(review) = review_mut(state, review_id) else {
        return Vec::new();
    };
    let Some(open) = review.open_file.take() else {
        return Vec::new();
    };
    match open.load {
        FileLoad::Loading { job_id } => vec![Effect::Cancel(job_id)],
        FileLoad::Ready(_) | FileLoad::Failed(_) => Vec::new(),
    }
}

pub fn leave_mr(state: &mut State) -> Option<Effect> {
    state.opening = None;
    let review = state.reviews.values().next()?;
    let Target::Mr { forge, number, .. } = review.history else {
        return None;
    };
    let repo = repo_path(state, review.project_id)?;
    Some(Effect::LeaveMr(repo, forge, number))
}

pub(crate) fn open_in_editor(
    state: &mut State,
    review_id: ReviewId,
    path: Arc<str>,
    line: u32,
) -> Vec<Effect> {
    let Some(review) = state.reviews.get(&review_id) else {
        return Vec::new();
    };
    let Some(repo) = repo_path(state, review.project_id) else {
        return Vec::new();
    };
    let Target::Mr { forge, number, .. } = review.history else {
        return vec![Effect::OpenInEditor(repo, path, line)];
    };
    let Some(diff_refs) = &review.diff_refs else {
        return Vec::new();
    };
    if let Some(opening) = &mut state.opening {
        opening.path = path;
        opening.line = line;
        return Vec::new();
    }
    let sha = diff_refs.head_sha.clone();
    let job_id = JobId(take_id(state));
    state.opening = Some(Opening {
        job_id,
        forge,
        number,
        path,
        line,
    });
    vec![Effect::Git(job_id, GitJob::CheckOut { repo, number, sha })]
}

pub(crate) fn repo_path(state: &State, project_id: ProjectId) -> Option<Arc<Path>> {
    ready_repo(state, project_id).map(|repo| repo.path.clone())
}

pub(crate) fn ready_repo(state: &State, project_id: ProjectId) -> Option<&Arc<Repo>> {
    let project = state
        .projects
        .iter()
        .find(|project| project.project_id == project_id)?;
    match &project.load {
        ProjectLoad::Ready(repo) => Some(repo),
        ProjectLoad::NotOpened | ProjectLoad::Loading { .. } | ProjectLoad::Failed(_) => None,
    }
}

pub(crate) fn show_part(state: &mut State, review_id: ReviewId, part: Part) -> Vec<Effect> {
    let Some(review) = review_mut(state, review_id) else {
        return Vec::new();
    };
    if review.part == part {
        return Vec::new();
    }
    review.part = part;
    reload(state, review_id)
}

pub(crate) fn reload(state: &mut State, review_id: ReviewId) -> Vec<Effect> {
    let Some(repo) = active_repo(state).cloned() else {
        return Vec::new();
    };
    let collapse_generated = active_settings(state).collapse_generated;
    let hide_whitespace = state.hide_whitespace;
    let Some(mut job) = state.reviews.get(&review_id).and_then(|review| {
        load_job(
            review,
            repo.path.clone(),
            hide_whitespace,
            collapse_generated,
        )
    }) else {
        return Vec::new();
    };
    // a refresh waits for this version, so every load until then is of it
    if let Some(next) = &state.next
        && let GitJob::LoadReview { target, .. } = &mut job
    {
        *target = version_target(&next.diff_refs);
    }
    // the commits of an old push may be gone again by now
    let fetch = match &state.next {
        Some(_) => None,
        None => state.reviews.get(&review_id).and_then(|review| {
            let accounts = &state.settings.accounts;
            fetch_call(&repo, accounts, &review.history, &review.target)
        }),
    };
    let job_id = JobId(take_id(state));
    let Some(review) = review_mut(state, review_id) else {
        return Vec::new();
    };

    let before = std::mem::replace(&mut review.load, Load::Loading { job_id });

    let mut effects = Vec::new();
    if let Load::Loading { job_id: running } = before {
        effects.push(Effect::Cancel(running));
        if state.refresh == Refresh::Running(running) {
            state.refresh = Refresh::Running(job_id);
        }
    }
    effects.push(match fetch {
        Some(call) => Effect::Forge(job_id, call),
        None => Effect::Git(job_id, job),
    });
    effects
}

// None until an MR's commits are fetched: git has nothing to read before that
pub(crate) fn git_target(review: &Review) -> Option<Target> {
    match &review.target {
        Target::Mr { .. } => review.diff_refs.as_ref().map(version_target),
        Target::WorkingTree
        | Target::Branch { .. }
        | Target::Commit { .. }
        | Target::Range { .. }
        | Target::Pushes { .. } => Some(review.target.clone()),
    }
}

fn version_target(diff_refs: &DiffRefs) -> Target {
    Target::Branch {
        base: diff_refs.base_sha.clone(),
        head: diff_refs.head_sha.clone(),
    }
}

pub(crate) fn load_job(
    review: &Review,
    repo: Arc<Path>,
    hide_whitespace: bool,
    collapse_generated: bool,
) -> Option<GitJob> {
    Some(GitJob::LoadReview {
        repo,
        target: git_target(review)?,
        hide_whitespace,
        collapse_generated,
        expanded: review.expanded.clone(),
        part: review.part,
    })
}

pub(crate) fn review_mut(state: &mut State, review_id: ReviewId) -> Option<&mut Review> {
    Arc::make_mut(&mut state.reviews)
        .get_mut(&review_id)
        .map(Arc::make_mut)
}

pub(crate) fn take_id(state: &mut State) -> u64 {
    let id = state.next_id;
    state.next_id += 1;
    id
}
