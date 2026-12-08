use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::{Effect, Settings, State};

const MIN_GIT: (u32, u32) = (2, 40);
const HUGE_CHANGED_LINES: u32 = 5_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProjectId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ReviewId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct JobId(pub u64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    Local { path: PathBuf },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    WorkingTree,
    Branch { base: Arc<str>, head: Arc<str> },
    Commit { sha: Arc<str> },
    // from is the oldest included commit: the diff is from^..to
    Range { from: Arc<str>, to: Arc<str> },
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
pub struct Repo {
    pub path: Arc<Path>,
    pub name: Arc<str>,
    pub head: Option<Arc<str>>,
    pub dirty: bool,
    pub base: Option<Arc<str>>,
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
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectLoad {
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
    pub files: Arc<[Arc<FileDiff>]>,
    pub commits: Arc<[Commit]>,
    pub expanded: Arc<[Arc<str>]>,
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
    LoadReview {
        repo: Arc<Path>,
        target: Target,
        hide_whitespace: bool,
        collapse_generated: bool,
        expanded: Arc<[Arc<str>]>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitOutput {
    Repo(Arc<Repo>),
    Review {
        files: Arc<[Arc<FileDiff>]>,
        commits: Option<Arc<[Commit]>>,
    },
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

pub fn target_choices(repo: &Repo, current: &Target) -> Vec<Target> {
    let mut choices = Vec::new();
    if repo.dirty || *current == Target::WorkingTree {
        choices.push(Target::WorkingTree);
    }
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
        ProjectLoad::Loading { .. } | ProjectLoad::Failed(_) => None,
    }
}

pub(crate) fn open_project(state: &mut State, source: Source) -> Vec<Effect> {
    let known = state
        .projects
        .iter()
        .position(|project| project.source == source);
    let project_id = match known {
        Some(index) => state.projects[index].project_id,
        None => ProjectId(take_id(state)),
    };
    let job_id = JobId(take_id(state));

    let Source::Local { path } = &source;
    let mut effects = close_review(state);

    let mut projects = state.projects.to_vec();
    let load = ProjectLoad::Loading { job_id };
    match known {
        Some(index) => projects[index].load = load,
        None => projects.push(Project {
            project_id,
            source: source.clone(),
            name: path.display().to_string().into(),
            load,
        }),
    }
    state.projects = projects.into();
    state.active_project_id = Some(project_id);

    effects.push(Effect::Git(job_id, GitJob::OpenRepo { path: path.clone() }));
    effects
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

    let commits = match (&target, state.reviews.values().next()) {
        (Target::Commit { .. } | Target::Range { .. }, Some(old))
            if old.project_id == project_id =>
        {
            old.commits.clone()
        }
        _ => Arc::default(),
    };

    let mut effects = close_review(state);
    let review_id = ReviewId(take_id(state));
    let job_id = JobId(take_id(state));
    let review = Review {
        review_id,
        project_id,
        target: target.clone(),
        load: Load::Loading { job_id },
        files: Arc::default(),
        commits,
        expanded: Arc::default(),
    };
    Arc::make_mut(&mut state.reviews).insert(review_id, Arc::new(review));
    state.active_project_id = Some(project_id);

    effects.push(Effect::Git(
        job_id,
        GitJob::LoadReview {
            repo: repo.path.clone(),
            target,
            hide_whitespace: state.hide_whitespace,
            collapse_generated,
            expanded: Arc::default(),
        },
    ));
    effects
}

pub(crate) fn git_done(
    state: &mut State,
    job_id: JobId,
    result: Result<GitOutput, String>,
) -> Vec<Effect> {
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
        match result {
            Ok(GitOutput::Review { files, commits }) => {
                review.load = Load::Ready;
                review.files = files;
                if let Some(commits) = commits {
                    review.commits = commits;
                }
            }
            Ok(GitOutput::Repo(_)) => review.load = Load::Failed("git: unexpected output".into()),
            Err(text) => review.load = Load::Failed(text.into()),
        }
    }
    Vec::new()
}

fn project_done(state: &mut State, index: usize, result: Result<GitOutput, String>) -> Vec<Effect> {
    let project_id = state.projects[index].project_id;
    let repo = match result {
        Ok(GitOutput::Repo(repo)) => Ok(repo),
        Ok(GitOutput::Review { .. }) => Err("git: unexpected output".into()),
        Err(text) => Err(text),
    };

    let mut projects = state.projects.to_vec();
    match &repo {
        Ok(repo) => {
            projects[index].name = repo.name.clone();
            projects[index].load = ProjectLoad::Ready(repo.clone());
        }
        Err(text) => projects[index].load = ProjectLoad::Failed(text.as_str().into()),
    }
    state.projects = projects.into();

    match repo {
        Ok(repo) if state.active_project_id == Some(project_id) => {
            open_review(state, project_id, default_target(&repo))
        }
        _ => Vec::new(),
    }
}

fn close_review(state: &mut State) -> Vec<Effect> {
    let effects = state
        .reviews
        .values()
        .filter_map(|review| match review.load {
            Load::Loading { job_id } => Some(Effect::Cancel(job_id)),
            Load::Ready | Load::Failed(_) => None,
        })
        .collect();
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

fn reload(state: &mut State, review_id: ReviewId) -> Vec<Effect> {
    let Some(repo_path) = active_repo(state).map(|repo| repo.path.clone()) else {
        return Vec::new();
    };
    let collapse_generated = active_settings(state).collapse_generated;
    let hide_whitespace = state.hide_whitespace;
    let job_id = JobId(take_id(state));
    let Some(review) = review_mut(state, review_id) else {
        return Vec::new();
    };

    let mut effects = Vec::new();
    if let Load::Loading { job_id: running } = review.load {
        effects.push(Effect::Cancel(running));
    }
    review.load = Load::Loading { job_id };
    effects.push(Effect::Git(
        job_id,
        GitJob::LoadReview {
            repo: repo_path,
            target: review.target.clone(),
            hide_whitespace,
            collapse_generated,
            expanded: review.expanded.clone(),
        },
    ));
    effects
}

fn review_mut(state: &mut State, review_id: ReviewId) -> Option<&mut Review> {
    Arc::make_mut(&mut state.reviews)
        .get_mut(&review_id)
        .map(Arc::make_mut)
}

fn take_id(state: &mut State) -> u64 {
    let id = state.next_id;
    state.next_id += 1;
    id
}
