use std::{
    collections::HashMap,
    ffi::OsString,
    fs,
    future::Future,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use rever_model::{
    Effect, ForgeCall, ForgeWrite, GitJob, GitOutput, JobId, Msg, Outcome, PostReply, State,
    Target, UiMsg, leave_mr, update,
};
use tokio::{
    select,
    sync::{Mutex, mpsc, oneshot, watch},
    task::{AbortHandle, spawn_blocking},
    time::timeout,
};
use tracing::{debug, info, warn};

use crate::{
    checkout::checkouts_dir, editor, forge, git::Git, keymap, mr, post, settings, ssh, store,
    tokens::Tokens,
};

const RESULTS_CAPACITY: usize = 64;
const WRITE_START_SECS: u64 = 3;

pub(crate) struct Paths {
    pub(crate) settings_path: PathBuf,
    pub(crate) layout_path: PathBuf,
    pub(crate) keymap_path: PathBuf,
    pub(crate) project_settings_path: PathBuf,
    pub(crate) projects_path: PathBuf,
    pub(crate) reviews_dir: PathBuf,
    pub(crate) state_dir: PathBuf,
    pub(crate) home_dir: Option<PathBuf>,
    pub(crate) tokens: Tokens,
    pub(crate) search_path: Option<OsString>,
    pub(crate) visual: Option<OsString>,
    pub(crate) editor: Option<OsString>,
}

pub async fn run(
    mut state: State,
    state_tx: watch::Sender<Arc<State>>,
    mut ui: mpsc::UnboundedReceiver<UiMsg>,
    mut stop: oneshot::Receiver<()>,
    paths: Paths,
    git: Git,
) {
    let (results_tx, mut results) = mpsc::channel(RESULTS_CAPACITY);
    let (effects_tx, effects_rx) = mpsc::unbounded_channel();
    let effects_task = tokio::spawn(effects_task(paths, git, effects_rx, results_tx));

    loop {
        let msg = select! {
            biased;
            Some(msg) = ui.recv() => Msg::Ui(msg),
            _ = &mut stop => break,
            Some(msg) = results.recv() => msg,
        };
        let effects = update(&mut state, msg);
        state_tx.send_replace(Arc::new(state.clone()));
        for effect in effects {
            effects_tx.send(effect).ok();
        }
    }

    if let Some(effect) = leave_mr(&mut state) {
        effects_tx.send(effect).ok();
    }
    drop(effects_tx);
    drop(results);
    effects_task.await.ok();
}

async fn effects_task(
    paths: Paths,
    git: Git,
    mut effects: mpsc::UnboundedReceiver<Effect>,
    results: mpsc::Sender<Msg>,
) {
    let mut jobs: HashMap<JobId, AbortHandle> = HashMap::new();
    let mut writes = Vec::new();
    let posting = Arc::new(Mutex::new(()));
    while let Some(effect) = effects.recv().await {
        let msg = match effect {
            Effect::Git(job_id, job) => {
                jobs.retain(|_, handle| !handle.is_finished());
                let target = match &job {
                    GitJob::LoadReview { target, .. } => Some(target.clone()),
                    GitJob::OpenRepo { .. }
                    | GitJob::TestRepo { .. }
                    | GitJob::ListFiles { .. }
                    | GitJob::ReadFile { .. }
                    | GitJob::MoveDrafts { .. }
                    | GitJob::FindNew { .. }
                    | GitJob::CheckOut { .. } => None,
                };
                let work = git_task(job_id, target, git.job(job), results.clone());
                let handle = tokio::spawn(work);
                jobs.insert(job_id, handle.abort_handle());
                None
            }
            Effect::Forge(job_id, call) => {
                jobs.retain(|_, handle| !handle.is_finished());
                // it writes the file of a submit, so no comment or submit may run meanwhile
                let turn = matches!(call, ForgeCall::DraftNotes { .. }).then(|| posting.clone());
                let reviews_dir = paths.reviews_dir.clone();
                let work = mr::run(call, git.clone(), paths.tokens.clone(), reviews_dir);
                let results = results.clone();
                let handle = tokio::spawn(async move {
                    let _turn = match &turn {
                        Some(turn) => Some(turn.lock().await),
                        None => None,
                    };
                    results.send(Msg::Forge(job_id, work.await)).await.ok();
                });
                jobs.insert(job_id, handle.abort_handle());
                None
            }
            // never in `jobs`: neither a cancel nor quitting stops a write
            Effect::Write(job_id, write) => {
                let (started, start) = oneshot::channel();
                let work = git.write(paths.state_dir.clone(), write, started);
                let results = results.clone();
                tokio::spawn(async move {
                    let result = work.await;
                    results.send(Msg::Written(job_id, result)).await.ok();
                });
                writes.push(start);
                None
            }
            // like a write: neither a cancel nor quitting stops it
            Effect::Post(job_id, call, drafts) => {
                let dir = paths.reviews_dir.clone();
                let repo = call.repo.clone();
                let history = call.history.clone();
                let uploads = store::uploads_path(&dir, &repo, &history);
                let submit = matches!(call.write, ForgeWrite::Submit { .. });
                let kept = drafts.clone();
                let saved = spawn_blocking(move || {
                    if submit {
                        store::save_submit(&dir, &repo, &history, &drafts)
                    } else {
                        store::save_drafts(&dir, &repo, &history, &drafts)
                    }
                })
                .await
                .unwrap_or_else(|error| Err(error.to_string()));
                if let Err(text) = saved {
                    let reply = PostReply {
                        outcome: Outcome::Refused(text),
                        threads: None,
                    };
                    results.send(Msg::Posted(job_id, reply)).await.ok();
                    continue;
                }

                let (answered, answer) = oneshot::channel();
                let git = git.clone();
                let tokens = paths.tokens.clone();
                let results = results.clone();
                let posting = posting.clone();
                tokio::spawn(async move {
                    // one at a time, its read included: an older list must never arrive last
                    let _turn = posting.lock().await;
                    let reply = post::run(call, &kept, git, tokens, uploads, answered).await;
                    results.send(Msg::Posted(job_id, reply)).await.ok();
                });
                writes.push(answer);
                None
            }
            Effect::SaveMessage(repo, target, message) => {
                let dir = paths.reviews_dir.clone();
                blocking(move || {
                    store::save_message(&dir, &repo, &target, &message)
                        .err()
                        .map(Msg::ActionFailed)
                })
                .await
            }
            Effect::Cancel(job_id) => {
                if let Some(handle) = jobs.remove(&job_id)
                    && !handle.is_finished()
                {
                    handle.abort();
                    debug!(job_id = job_id.0, "git job cancelled");
                }
                None
            }
            Effect::CheckGit => {
                let git = git.clone();
                let results = results.clone();
                tokio::spawn(async move {
                    results.send(Msg::GitChecked(git.check().await)).await.ok();
                });
                None
            }
            Effect::LoadSettings => {
                let path = paths.settings_path.clone();
                blocking(move || Some(Msg::Settings(settings::load(&path)))).await
            }
            Effect::LoadKeymap => {
                let path = paths.keymap_path.clone();
                blocking(move || Some(Msg::Keymap(keymap::load(&path)))).await
            }
            Effect::WriteSetting(setting) => {
                let path = paths.settings_path.clone();
                blocking(move || {
                    settings::write(&path, setting)
                        .err()
                        .map(Msg::SettingsWriteFailed)
                })
                .await
            }
            Effect::Account(call) => {
                let tokens = paths.tokens.clone();
                let results = results.clone();
                tokio::spawn(async move {
                    let result = forge::run(call, tokens).await;
                    results.send(Msg::Account(result)).await.ok();
                });
                None
            }
            Effect::SaveAccount(account) => {
                let path = paths.settings_path.clone();
                blocking(move || {
                    let saved = settings::save_account(&path, &account);
                    Some(reloaded(&path, saved))
                })
                .await
            }
            Effect::RemoveAccount(url) => {
                let path = paths.settings_path.clone();
                blocking(move || {
                    let removed = settings::remove_account(&path, &url);
                    Some(reloaded(&path, removed))
                })
                .await
            }
            Effect::SaveLayout(layout) => {
                let path = paths.layout_path.clone();
                blocking(move || {
                    store::save_layout(&path, layout);
                    None
                })
                .await
            }
            Effect::SaveProjects(projects) => {
                let path = paths.projects_path.clone();
                blocking(move || {
                    store::save_projects(&path, &projects);
                    None
                })
                .await
            }
            Effect::SaveProjectSettings(project_settings) => {
                let path = paths.project_settings_path.clone();
                blocking(move || {
                    store::save_project_settings(&path, &project_settings)
                        .err()
                        .map(Msg::ActionFailed)
                })
                .await
            }
            Effect::LoadReviewState(review_id, repo, target) => {
                let dir = paths.reviews_dir.clone();
                blocking(move || {
                    let saved = store::load_review_state(&dir, &repo, &target);
                    Some(Msg::ReviewState(review_id, saved))
                })
                .await
            }
            Effect::SaveReviewState(repo, target, viewed) => {
                let dir = paths.reviews_dir.clone();
                blocking(move || {
                    store::save_review_state(&dir, &repo, &target, &viewed)
                        .err()
                        .map(Msg::ActionFailed)
                })
                .await
            }
            Effect::SaveDrafts(repo, target, drafts) => {
                let dir = paths.reviews_dir.clone();
                blocking(move || {
                    store::save_drafts(&dir, &repo, &target, &drafts)
                        .err()
                        .map(Msg::ActionFailed)
                })
                .await
            }
            Effect::SaveReviewed(repo, target, head) => {
                let dir = paths.reviews_dir.clone();
                blocking(move || {
                    store::save_reviewed(&dir, &repo, &target, &head)
                        .err()
                        .map(Msg::ActionFailed)
                })
                .await
            }
            Effect::ForgetDraft(repo, target, draft) => {
                let dir = paths.reviews_dir.clone();
                blocking(move || {
                    store::forget_draft(&dir, &repo, &target, &draft)
                        .err()
                        .map(Msg::ActionFailed)
                })
                .await
            }
            Effect::KeepDraft(repo, target, draft) => {
                let dir = paths.reviews_dir.clone();
                blocking(move || {
                    store::keep_draft(&dir, &repo, &target, draft)
                        .err()
                        .map(Msg::ActionFailed)
                })
                .await
            }
            Effect::WriteExport(path, text) => {
                blocking(move || {
                    fs::write(&path, text.as_bytes())
                        .inspect(|()| info!(path = ?path, bytes = text.len(), "review exported"))
                        .err()
                        .map(|error| {
                            let name = path.file_name().unwrap_or(path.as_os_str());
                            Msg::ActionFailed(format!(
                                "Couldn't save {}: {error}",
                                name.to_string_lossy()
                            ))
                        })
                })
                .await
            }
            Effect::ListSshHosts => {
                let home_dir = paths.home_dir.clone();
                blocking(move || {
                    let hosts = home_dir.as_deref().map(ssh::config_hosts);
                    Some(Msg::SshHosts(hosts.unwrap_or_default()))
                })
                .await
            }
            Effect::OpenSettingsFile => {
                let path = paths.settings_path.clone();
                let search_path = paths.search_path.clone();
                let results = results.clone();
                tokio::spawn(async move {
                    if let Err(text) = settings::open_file(path, search_path).await {
                        results.send(Msg::ActionFailed(text)).await.ok();
                    }
                });
                None
            }
            Effect::OpenInEditor(repo, path, line) => {
                let file = editor::File {
                    server: git.cli(&repo).and_then(|cli| cli.host),
                    repo,
                    path,
                    checkouts_dir: checkouts_dir(&paths.state_dir),
                };
                let visual = paths.visual.clone();
                let editor = paths.editor.clone();
                let search_path = paths.search_path.clone();
                let results = results.clone();
                tokio::spawn(async move {
                    let opened = editor::open(file, line, visual, editor, search_path).await;
                    if let Err(text) = opened {
                        results.send(Msg::ActionFailed(text)).await.ok();
                    }
                });
                None
            }
            // never in `jobs`, and quitting waits until a removal runs
            Effect::LeaveMr(repo, forge, number) => {
                let (started, start) = oneshot::channel();
                let git = git.clone();
                let results = results.clone();
                tokio::spawn(async move {
                    let Some(cli) = git.cli(&repo) else {
                        return;
                    };
                    let kept = git.checkouts.leave(&cli, &repo, number, started).await;
                    if let Some(folder) = kept {
                        let text = format!(
                            "Kept the checkout of {} with your changes: {}",
                            forge.mr_name(number),
                            folder.display()
                        );
                        results.send(Msg::ActionFailed(text)).await.ok();
                    }
                });
                writes.push(start);
                None
            }
        };
        if let Some(msg) = msg {
            results.send(msg).await.ok();
        }
    }

    for handle in jobs.values() {
        handle.abort();
    }

    // a git write sends once git runs; a post drops its sender once GitLab has answered
    timeout(Duration::from_secs(WRITE_START_SECS), async {
        for start in writes {
            start.await.ok();
        }
    })
    .await
    .ok();
    git.hosts.stop().await;
}

// not SettingsWriteFailed: the reload it asks for removes its own notice
fn reloaded(path: &Path, saved: Result<(), String>) -> Msg {
    match saved {
        Ok(()) => Msg::Settings(settings::load(path)),
        Err(text) => Msg::ActionFailed(text),
    }
}

async fn blocking(work: impl FnOnce() -> Option<Msg> + Send + 'static) -> Option<Msg> {
    spawn_blocking(work).await.ok().flatten()
}

async fn git_task(
    job_id: JobId,
    target: Option<Target>,
    work: impl Future<Output = Result<GitOutput, String>>,
    results: mpsc::Sender<Msg>,
) {
    let started = Instant::now();
    let result = work.await;
    let elapsed_ms = started.elapsed().as_millis() as u64;
    match &result {
        Ok(GitOutput::Repo(repo)) => info!(
            job_id = job_id.0,
            path = ?repo.path,
            branches = repo.branches.len(),
            elapsed_ms,
            "repo opened"
        ),
        Ok(GitOutput::Review { files, commits, .. }) => info!(
            job_id = job_id.0,
            target = ?target,
            files = files.len(),
            commits = commits.as_ref().map_or(0, |commits| commits.len()),
            elapsed_ms,
            "review loaded"
        ),
        Ok(GitOutput::Compared { files, conflicts }) => info!(
            job_id = job_id.0,
            target = ?target,
            files = files.len(),
            conflicts,
            elapsed_ms,
            "pushes compared"
        ),
        Ok(GitOutput::Paths(paths)) => info!(
            job_id = job_id.0,
            paths = paths.len(),
            elapsed_ms,
            "files listed"
        ),
        Ok(GitOutput::File(_)) => info!(job_id = job_id.0, elapsed_ms, "file read"),
        Ok(GitOutput::CheckedOut { folder, stays_at }) => info!(
            job_id = job_id.0,
            folder = ?folder,
            stays_at = ?stays_at,
            elapsed_ms,
            "checked out"
        ),
        Ok(GitOutput::Moved { moves, .. }) => info!(
            job_id = job_id.0,
            drafts = moves.len(),
            outdated = moves.iter().filter(|(_, anchor)| anchor.is_none()).count(),
            elapsed_ms,
            "drafts moved"
        ),
        Ok(GitOutput::New { since, .. }) => info!(
            job_id = job_id.0,
            new = since.new.len(),
            rewritten = since.rewritten,
            elapsed_ms,
            "new commits found"
        ),
        Err(error) => warn!(job_id = job_id.0, error = ?error, "git job failed"),
    }
    results.send(Msg::Git(job_id, result)).await.ok();
}
