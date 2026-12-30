use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::account::NO_ACCOUNT;
use crate::draft::{Draft, move_drafts};
use crate::pushes::{Pushes, find_new};
use crate::refresh::Refresh;
use crate::remote::about_host;
use crate::review::{
    JobId, Load, ProjectId, Remote, Repo, Target, active_settings, load_job, open_review,
    ready_repo, repo_path, review_mut, take_id,
};
use crate::submit::{BrowserDraft, Verdict};
use crate::thread::{MrInfo, ThreadList, load_threads};
use crate::{Account, Effect, Forge, NoticeSource, State, retain_notices, show_notice};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffRefs {
    pub base_sha: Arc<str>,
    pub start_sha: Arc<str>,
    pub head_sha: Arc<str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgeProject {
    pub account: Account,
    pub project: Arc<str>,
    // the ssh remote's own URL: the fetch goes there, an http(s) one is built from the account
    pub ssh: Option<Arc<str>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mr {
    pub number: u64,
    pub title: Arc<str>,
    pub author: Arc<str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MrGroups {
    pub review_requested: Vec<Mr>,
    pub mine: Vec<Mr>,
    pub open: Vec<Mr>,
    pub more: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MrList {
    pub forge: Forge,
    pub project: Arc<str>,
    pub load: Load,
    pub groups: Option<Arc<MrGroups>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForgeCall {
    OpenMr {
        repo: Arc<Path>,
        from: ForgeProject,
        number: u64,
    },
    ListMrs {
        from: ForgeProject,
    },
    Threads {
        from: ForgeProject,
        number: u64,
        diff_refs: DiffRefs,
    },
    Refresh {
        repo: Arc<Path>,
        from: ForgeProject,
        number: u64,
        shown: DiffRefs,
        fetch: bool,
    },
    FetchPushes {
        repo: Arc<Path>,
        from: ForgeProject,
        number: u64,
        heads: [Arc<str>; 2],
    },
    DraftNotes {
        repo: Arc<Path>,
        history: Target,
        from: ForgeProject,
        number: u64,
        drafts: Arc<[Draft]>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForgeReply {
    Opened(DiffRefs, MrInfo, Pushes),
    Mrs(MrGroups),
    Threads(ThreadList),
    // no list: another version than the one shown, and no fetch was asked
    Refreshed(DiffRefs, MrInfo, Option<ThreadList>, Option<Pushes>),
    // the commits of both pushes are in the repository
    Fetched,
    DraftNotes {
        browser: Arc<[BrowserDraft]>,
        lost: Arc<[BrowserDraft]>,
        verdicts: Arc<[Verdict]>,
        // drafts that the last submit did post
        posted: Arc<[Draft]>,
    },
}

enum RemoteUrl<'a> {
    Web(&'a str),
    Ssh { host: &'a str, path: &'a str },
}

impl ForgeProject {
    pub(crate) fn web_address(&self) -> String {
        format!("{}/{}", address(&self.account), self.project)
    }
}

pub fn reads_as_mr(text: &str) -> bool {
    read_mr(text).is_some()
}

fn read_mr(text: &str) -> Option<(Option<&str>, u64)> {
    let text = text.trim();
    let (project, digits) = match text.strip_prefix(['!', '#']) {
        Some(digits) => (None, digits),
        None => {
            let (scheme, rest) = text.split_once("://")?;
            if !matches!(scheme, "http" | "https") {
                return None;
            }
            // a repository can be named `pull`, so the last `/pull/` counts
            let (project, tail) = rest
                .split_once("/-/merge_requests/")
                .or_else(|| rest.split_once("/merge_requests/"))
                .or_else(|| rest.rsplit_once("/pull/"))?;
            (Some(project), tail.split(['/', '?', '#']).next()?)
        }
    };
    let number = digits.parse::<u64>().ok().filter(|&number| number > 0)?;
    Some((project, number))
}

fn address(account: &Account) -> &str {
    let url = account.url.trim();
    url.split_once("://")
        .map_or(url, |(_, rest)| rest)
        .trim_end_matches('/')
}

fn below<'a>(text: &'a str, address: &str) -> Option<&'a str> {
    if !text.get(..address.len())?.eq_ignore_ascii_case(address) {
        return None;
    }
    text[address.len()..].strip_prefix('/')
}

pub(crate) fn host_of(address: &str) -> &str {
    address.split('/').next().unwrap_or_default()
}

fn after_user(authority: &str) -> &str {
    authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host)
}

fn without_port(host: &str) -> &str {
    match host.rsplit_once(':') {
        Some((name, port)) if port.bytes().all(|byte| byte.is_ascii_digit()) => name,
        _ => host,
    }
}

fn remote_url(url: &str) -> Option<RemoteUrl<'_>> {
    let (host, path) = match url.split_once("://") {
        Some(("http" | "https", rest)) => return Some(RemoteUrl::Web(rest)),
        Some(("ssh", rest)) => {
            let (authority, path) = rest.split_once('/')?;
            (without_port(after_user(authority)), path)
        }
        Some(_) => return None,
        None => {
            let (authority, path) = url.split_once(':')?;
            let host = after_user(authority);
            // one letter before the colon is a Windows drive
            if authority.contains('/') || host.len() < 2 {
                return None;
            }
            (host, path)
        }
    };
    let path = path.strip_prefix('/').unwrap_or(path);
    Some(RemoteUrl::Ssh { host, path })
}

// the project goes into an API path and a fetch URL, so nothing else gets through
pub fn project_path(path: &str) -> Option<&str> {
    let path = path.strip_suffix('/').unwrap_or(path);
    let path = path.strip_suffix(".git").unwrap_or(path);
    let is_name = |part: &str| {
        !matches!(part, "" | "." | "..")
            && part
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
    };
    (path.contains('/') && path.split('/').all(is_name)).then_some(path)
}

// GitHub has no groups below an owner
pub fn is_project_of(forge: Forge, path: &str) -> bool {
    forge != Forge::GitHub || path.matches('/').count() == 1
}

fn forge_project(remote: &Remote, account: &Account) -> Option<ForgeProject> {
    let address = address(account);
    let (path, ssh) = match remote_url(&remote.url)? {
        RemoteUrl::Web(rest) => (below(rest, address)?, None),
        RemoteUrl::Ssh { host, path } => {
            if !host.eq_ignore_ascii_case(without_port(host_of(address))) {
                return None;
            }
            (path, Some(remote.url.clone()))
        }
    };
    let project = project_path(path).filter(|path| is_project_of(account.forge, path))?;
    Some(ForgeProject {
        account: account.clone(),
        project: project.into(),
        ssh,
    })
}

fn ordered_remotes(remotes: &[Remote]) -> Vec<&Remote> {
    let first = ["upstream", "origin"];
    let mut remotes: Vec<&Remote> = remotes.iter().collect();
    remotes.sort_by_key(|remote| {
        first
            .iter()
            .position(|&name| name == &*remote.name)
            .unwrap_or(first.len())
    });
    remotes
}

// the remote that leads to the project now, for a fetch that names no address
pub fn remote_name(remotes: &[Remote], from: &ForgeProject) -> Option<Arc<str>> {
    ordered_remotes(remotes)
        .into_iter()
        .find(|remote| {
            forge_project(remote, &from.account)
                .is_some_and(|found| found.project.eq_ignore_ascii_case(&from.project))
        })
        .map(|remote| remote.name.clone())
}

fn forge_projects(repo: &Repo, accounts: &[Account]) -> Vec<ForgeProject> {
    ordered_remotes(&repo.remotes)
        .into_iter()
        .filter_map(|remote| {
            accounts
                .iter()
                .find_map(|account| forge_project(remote, account))
        })
        .collect()
}

pub(crate) fn no_account(host: &str, ssh: bool) -> String {
    let text = format!("{NO_ACCOUNT}{host}. Add it in Settings, Accounts");
    if ssh {
        format!(
            "{text}. For an ssh alias, add an https remote with the server's real name, then reopen the project"
        )
    } else {
        text
    }
}

fn no_match(repo: &Repo) -> String {
    let hosted = ordered_remotes(&repo.remotes)
        .into_iter()
        .find_map(|remote| remote_url(&remote.url));
    match hosted {
        Some(RemoteUrl::Web(rest)) => no_account(host_of(rest), false),
        Some(RemoteUrl::Ssh { host, .. }) => no_account(host, true),
        None => {
            "This repository has no remote to find merge requests in. Add one, then reopen the project"
                .into()
        }
    }
}

fn mr_project(
    repo: &Repo,
    accounts: &[Account],
    typed: Option<&str>,
) -> Result<ForgeProject, String> {
    let mut found = forge_projects(repo, accounts).into_iter();
    match typed {
        None => found.next().ok_or_else(|| no_match(repo)),
        Some(typed) => found
            .find(|from| from.web_address().eq_ignore_ascii_case(typed))
            .ok_or_else(|| {
                if accounts
                    .iter()
                    .any(|account| below(typed, address(account)).is_some())
                {
                    format!("This repository has no remote with the address {typed}")
                } else {
                    no_account(host_of(typed), false)
                }
            }),
    }
}

pub(crate) fn account_project(
    repo: &Repo,
    accounts: &[Account],
    project: &str,
) -> Option<ForgeProject> {
    forge_projects(repo, accounts)
        .into_iter()
        .find(|from| from.web_address().eq_ignore_ascii_case(project))
}

pub(crate) fn open_call(
    repo: &Repo,
    accounts: &[Account],
    project: &str,
    number: u64,
) -> Option<ForgeCall> {
    Some(ForgeCall::OpenMr {
        repo: repo.path.clone(),
        from: account_project(repo, accounts, project)?,
        number,
    })
}

pub(crate) fn open_mr(state: &mut State, project_id: ProjectId, text: &str) -> Vec<Effect> {
    retain_notices(state, |notice| notice.source != NoticeSource::Action);
    let Some((typed, number)) = read_mr(text) else {
        return Vec::new();
    };
    let Some(repo) = ready_repo(state, project_id) else {
        return Vec::new();
    };

    match mr_project(repo, &state.settings.accounts, typed) {
        Ok(from) => {
            let target = Target::Mr {
                forge: from.account.forge,
                project: from.web_address().into(),
                number,
            };
            // typed means ask again, so no refs are carried over from a narrowed review
            for review in Arc::make_mut(&mut state.reviews).values_mut() {
                Arc::make_mut(review).diff_refs = None;
            }
            open_review(state, project_id, target)
        }
        Err(text) => {
            show_notice(state, NoticeSource::Action, text);
            Vec::new()
        }
    }
}

pub(crate) fn list_mrs(state: &mut State, project_id: ProjectId) -> Vec<Effect> {
    let Some(repo) = ready_repo(state, project_id) else {
        return Vec::new();
    };
    let Some(from) = forge_projects(repo, &state.settings.accounts)
        .into_iter()
        .next()
    else {
        Arc::make_mut(&mut state.mr_lists).remove(&project_id);
        return Vec::new();
    };

    let project = from.web_address();
    let mut groups = None;
    if let Some(list) = state.mr_lists.get(&project_id)
        && *list.project == *project
    {
        if matches!(list.load, Load::Loading { .. }) {
            return Vec::new();
        }
        groups = list.groups.clone();
    }

    let job_id = JobId(take_id(state));
    let list = MrList {
        forge: from.account.forge,
        project: project.into(),
        load: Load::Loading { job_id },
        groups,
    };
    Arc::make_mut(&mut state.mr_lists).insert(project_id, list);
    vec![Effect::Forge(job_id, ForgeCall::ListMrs { from })]
}

pub(crate) fn forge_done(
    state: &mut State,
    job_id: JobId,
    result: Result<ForgeReply, String>,
) -> Vec<Effect> {
    if let Some(list) = Arc::make_mut(&mut state.mr_lists)
        .values_mut()
        .find(|list| list.load == Load::Loading { job_id })
    {
        match result {
            Ok(ForgeReply::Mrs(groups)) => {
                list.load = Load::Ready;
                list.groups = Some(Arc::new(groups));
            }
            Ok(
                ForgeReply::Opened(..)
                | ForgeReply::Threads(_)
                | ForgeReply::Refreshed(..)
                | ForgeReply::Fetched
                | ForgeReply::DraftNotes { .. },
            ) => {}
            Err(text) => {
                list.load = Load::Failed(text.into());
            }
        }
        return Vec::new();
    }

    if let Some(review) = Arc::make_mut(&mut state.reviews)
        .values_mut()
        .find(|review| review.threads.load == Load::Loading { job_id })
    {
        let threads = &mut Arc::make_mut(review).threads;
        match result {
            Ok(ForgeReply::Threads(found)) => {
                threads.load = Load::Ready;
                threads.found = Some(found);
            }
            Ok(
                ForgeReply::Opened(..)
                | ForgeReply::Mrs(_)
                | ForgeReply::Refreshed(..)
                | ForgeReply::Fetched
                | ForgeReply::DraftNotes { .. },
            ) => {}
            Err(text) => threads.load = Load::Failed(text.into()),
        }
        return Vec::new();
    }

    let Some(review) = state
        .reviews
        .values()
        .find(|review| review.load == Load::Loading { job_id })
    else {
        return Vec::new();
    };
    let review_id = review.review_id;
    let Some(repo) = repo_path(state, review.project_id) else {
        return Vec::new();
    };
    let hide_whitespace = state.hide_whitespace;
    let collapse_generated = active_settings(state).collapse_generated;
    let Some(review) = review_mut(state, review_id) else {
        return Vec::new();
    };

    match result {
        Ok(ForgeReply::Opened(diff_refs, mr, pushes)) => {
            review.diff_refs = Some(diff_refs);
            review.mr = Some(Arc::new(mr));
            review.past.pushes = pushes;
            let mut effects = match load_job(review, repo, hide_whitespace, collapse_generated) {
                Some(job) => vec![Effect::Git(job_id, job)],
                None => Vec::new(),
            };
            effects.extend(load_threads(state, review_id));
            effects.extend(move_drafts(state));
            effects.extend(find_new(state));
            state.newer = None;
            effects
        }
        Ok(ForgeReply::Fetched) => load_job(review, repo, hide_whitespace, collapse_generated)
            .map(|job| Effect::Git(job_id, job))
            .into_iter()
            .collect(),
        Ok(
            ForgeReply::Mrs(_)
            | ForgeReply::Threads(_)
            | ForgeReply::Refreshed(..)
            | ForgeReply::DraftNotes { .. },
        ) => Vec::new(),
        Err(text) => {
            if review.loaded && about_host(&text) {
                state.hide_whitespace = review.went_offline(text);
            } else {
                review.load = Load::Failed(text.into());
                review.offline = None;
            }
            if state.refresh == Refresh::Running(job_id) {
                state.refresh = Refresh::Idle;
                state.next = None;
            }
            Vec::new()
        }
    }
}
