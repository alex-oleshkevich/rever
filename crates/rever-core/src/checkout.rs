use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::Arc,
};

use rever_model::GitOutput;
use tokio::{
    fs,
    process::Command,
    sync::{Mutex, oneshot},
};
use tracing::{debug, info, warn};

use crate::{
    git::{Cli, argv, bytes_path, failure, no_attributes},
    staging::exec,
    store::fnv1a,
};

// a hook that a config defines ignores hooksPath, so each event is switched off too
pub(crate) const HOOKS_OFF: [&str; 8] = [
    "-c",
    "core.hooksPath=/dev/null",
    "-c",
    "hook.reference-transaction.enabled=false",
    "-c",
    "hook.post-checkout.enabled=false",
    "-c",
    "hook.post-index-change.enabled=false",
];
// the commit that rever put into the checkout
const MARK: &str = "refs/worktree/rever";

pub(crate) fn checkouts_dir(state_dir: &Path) -> PathBuf {
    state_dir.join("worktrees")
}

impl Cli {
    // git that runs nothing the repository or its files name; a HEAD it moves leaves no reflog
    pub(crate) fn quiet(&self, cwd: &Path) -> Command {
        let mut command = self.command(cwd);
        command
            .args(HOOKS_OFF)
            .args(["-c", "core.logAllRefUpdates=false"]);
        no_attributes(&mut command);
        command
    }
}

#[derive(Clone)]
pub(crate) struct Checkouts {
    state_dir: Arc<Path>,
    turn: Arc<Mutex<()>>,
}

impl Checkouts {
    pub(crate) fn new(state_dir: &Path) -> Checkouts {
        Checkouts {
            state_dir: state_dir.into(),
            turn: Arc::default(),
        }
    }

    pub(crate) async fn check_out(
        &self,
        cli: &Cli,
        repo: &Path,
        number: u64,
        sha: &str,
    ) -> Result<GitOutput, String> {
        let _turn = self.turn.lock().await;
        let folder = self.folder(repo, number);
        if folder.join(".git").exists() {
            if let Some(mark) = read_mark(cli, &folder).await? {
                let moved = self.move_to(cli, &folder, &mark, sha).await?;
                return Ok(GitOutput::CheckedOut {
                    folder: folder.into(),
                    stays_at: (!moved).then(|| mark.into()),
                });
            }
            self.discard_unmarked(cli, repo, &folder).await;
        }

        // twice forced: an entry whose folder was deleted would refuse, a foreign folder still does
        let mut args = argv(&["worktree", "add", "-f", "-f", "--quiet", "--detach"]);
        args.extend([folder.clone().into(), sha.into()]);
        self.detached(cli.quiet(repo), args, None).await?;
        set_mark(cli, &folder, sha).await?;

        Ok(GitOutput::CheckedOut {
            folder: folder.into(),
            stays_at: None,
        })
    }

    // the folder, if it stays; `started` is dropped or sent once a removal runs
    pub(crate) async fn leave(
        &self,
        cli: &Cli,
        repo: &Path,
        number: u64,
        started: oneshot::Sender<()>,
    ) -> Option<PathBuf> {
        let _turn = self.turn.lock().await;
        let folder = self.folder(repo, number);
        if !folder.join(".git").exists() {
            return None;
        }
        let gone = match read_mark(cli, &folder).await {
            Ok(Some(mark)) => self.discard(cli, repo, &folder, &mark, Some(started)).await,
            Ok(None) => true,
            Err(error) => {
                warn!(folder = ?folder, error = ?error, "checkout mark unreadable");
                false
            }
        };
        (!gone).then(|| {
            info!(folder = ?folder, "checkout kept");
            folder
        })
    }

    // what a crash left behind
    pub(crate) async fn sweep(&self, cli: &Cli, repo: &Path) {
        let dir = checkouts_dir(&self.state_dir);
        let Ok(resolved) = dir.canonicalize() else {
            return;
        };
        let inside = |path: &Path| path.starts_with(&dir) || path.starts_with(&resolved);
        // a kept checkout opened as a project
        if inside(repo) || repo.canonicalize().is_ok_and(|repo| inside(&repo)) {
            return;
        }

        let _turn = self.turn.lock().await;
        let args = argv(&["worktree", "list", "--porcelain", "-z"]);
        let listed = match cli
            .run_command(cli.quiet(repo), repo, args, &[], None)
            .await
        {
            Ok(listed) => listed,
            Err(error) => {
                warn!(repo = ?repo, error = ?error, "checkouts not listed");
                return;
            }
        };
        let folders: Vec<PathBuf> = listed
            .split(|&byte| byte == 0)
            .filter_map(|record| record.strip_prefix(b"worktree "))
            .map(bytes_path)
            .filter(|folder| inside(folder))
            .collect();

        for folder in folders {
            match read_mark(cli, &folder).await {
                Ok(Some(mark)) => {
                    if !self.discard(cli, repo, &folder, &mark, None).await {
                        info!(folder = ?folder, "checkout kept");
                    }
                }
                Ok(None) => {
                    self.discard_unmarked(cli, repo, &folder).await;
                }
                Err(error) => {
                    warn!(folder = ?folder, error = ?error, "checkout mark unreadable");
                }
            }
        }
    }

    fn folder(&self, repo: &Path, number: u64) -> PathBuf {
        let mut name = repo.file_name().unwrap_or_default().to_os_string();
        name.push(format!(
            "-{:016x}",
            fnv1a(repo.as_os_str().as_encoded_bytes())
        ));
        checkouts_dir(&self.state_dir)
            .join(name)
            .join(number.to_string())
    }

    // false: it stays at its mark
    async fn move_to(
        &self,
        cli: &Cli,
        folder: &Path,
        mark: &str,
        sha: &str,
    ) -> Result<bool, String> {
        if mark == sha {
            return Ok(true);
        }
        if head(cli, folder).await.is_ok_and(|head| head == sha) {
            // moved, but rever quit before the mark was
            if untouched(cli, folder, sha).await {
                set_mark(cli, folder, sha).await?;
            }
            return Ok(true);
        }
        if !untouched(cli, folder, mark).await {
            return Ok(false);
        }
        let args = argv(&[
            "checkout",
            "--quiet",
            "--detach",
            "--no-recurse-submodules",
            "--no-overwrite-ignore",
            sha,
        ]);
        if let Err(error) = self.detached(cli.quiet(folder), args, None).await {
            warn!(folder = ?folder, error = ?error, "checkout not moved");
            return Ok(false);
        }
        set_mark(cli, folder, sha).await?;
        Ok(true)
    }

    // false: it stays. Never forced: git refuses what `status` doesn't see
    async fn discard(
        &self,
        cli: &Cli,
        repo: &Path,
        folder: &Path,
        mark: &str,
        started: Option<oneshot::Sender<()>>,
    ) -> bool {
        if !untouched(cli, folder, mark).await {
            return false;
        }
        let mut args = argv(&["worktree", "remove"]);
        args.push(folder.into());
        self.detached(cli.quiet(repo), args, started)
            .await
            .inspect_err(|error| warn!(folder = ?folder, error = ?error, "checkout not removed"))
            .is_ok()
    }

    // an add that was cut off, or a worktree that you made in here
    async fn discard_unmarked(&self, cli: &Cli, repo: &Path, folder: &Path) {
        if !adding(cli, folder).await {
            if let Ok(head) = head(cli, folder).await {
                self.discard(cli, repo, folder, &head, None).await;
            }
            return;
        }
        let mut args = argv(&["worktree", "remove", "-f", "-f"]);
        args.push(folder.into());
        if let Err(error) = self.detached(cli.quiet(repo), args, None).await {
            warn!(folder = ?folder, error = ?error, "unfinished checkout not removed");
        }
    }

    // a killed `worktree add` leaves its child writing, so this git outlives rever instead
    async fn detached(
        &self,
        mut command: Command,
        args: Vec<OsString>,
        started: Option<oneshot::Sender<()>>,
    ) -> Result<(), String> {
        command.args(&args);
        let (status, output) = exec(command, &self.state_dir, &[], started)
            .await
            .map_err(|error| format!("git: {error}"))?;
        debug!(args = ?args, status = status.code(), "git");
        if status.success() {
            Ok(())
        } else {
            Err(failure(&output, status))
        }
    }
}

// a broken mark gives exit 0 and only a warning: never "no mark"
async fn read_mark(cli: &Cli, folder: &Path) -> Result<Option<String>, String> {
    let args = argv(&["for-each-ref", "--format=%(objectname)", MARK]);
    let (status, stdout, stderr) = cli.output(cli.quiet(folder), folder, args, None).await?;
    let mark = String::from_utf8_lossy(&stdout).trim().to_owned();
    if !status.success() || (mark.is_empty() && !stderr.is_empty()) {
        return Err(failure(&stderr, status));
    }
    Ok(Some(mark).filter(|mark| !mark.is_empty()))
}

async fn set_mark(cli: &Cli, folder: &Path, sha: &str) -> Result<(), String> {
    let args = argv(&["update-ref", MARK, sha]);
    cli.run_command(cli.quiet(folder), folder, args, &[], None)
        .await?;
    Ok(())
}

// git's own lock on a worktree that it is still filling
async fn adding(cli: &Cli, folder: &Path) -> bool {
    let args = argv(&[
        "rev-parse",
        "--path-format=absolute",
        "--git-path",
        "locked",
    ]);
    let Ok(lock) = cli
        .run_command(cli.quiet(folder), folder, args, &[], None)
        .await
    else {
        return false;
    };
    let lock = bytes_path(lock.trim_ascii_end());
    fs::read(lock)
        .await
        .is_ok_and(|reason| reason.trim_ascii_end() == b"initializing")
}

async fn head(cli: &Cli, folder: &Path) -> Result<String, String> {
    let args = argv(&["rev-parse", "--verify", "HEAD"]);
    let head = cli
        .run_command(cli.quiet(folder), folder, args, &[], None)
        .await?;
    Ok(String::from_utf8_lossy(&head).trim().to_owned())
}

// any error counts as touched
async fn untouched(cli: &Cli, folder: &Path, mark: &str) -> bool {
    if head(cli, folder).await.ok().as_deref() != Some(mark) {
        return false;
    }
    // rever's git writes no reflog: one means that you committed, switched or rebased
    let args = argv(&["reflog", "exists", "HEAD"]);
    let reflog = cli.output(cli.quiet(folder), folder, args, None).await;
    if !reflog.is_ok_and(|(status, ..)| status.code() == Some(1)) {
        return false;
    }
    let args = argv(&[
        "status",
        "--porcelain",
        "-z",
        "--untracked-files=normal",
        "--ignore-submodules=none",
    ]);
    cli.run_command(cli.quiet(folder), folder, args, &[], None)
        .await
        .is_ok_and(|changes| changes.is_empty())
}
