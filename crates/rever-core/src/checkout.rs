use std::{
    ffi::{OsStr, OsString},
    io, iter,
    path::{Component::ParentDir, Path, PathBuf},
    sync::Arc,
};

use rever_model::{GitOutput, Source};
use tokio::{
    fs,
    process::Command,
    sync::{Mutex, MutexGuard, oneshot},
};
use tracing::{debug, info, warn};

use crate::{
    git::{Cli, Exit, argv, bytes_path, failure, no_attributes, set_variables},
    ssh::{Call, Queue, Write, WriteFailure, random_name},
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
// below a server's HOME, then this computer's id
const SERVER_CHECKOUTS: &str = ".local/state/rever/worktrees";
const EXISTS: &str = r#"[ -e "$1/.git" ] && printf y; :"#;
// a repository in a private folder has its checkout in one too
const PRIVATE: &str = r#"umask 077; mkdir -p "$1" && chmod 700 "$1""#;
// where it leads; nothing: it isn't there
const RESOLVE: &str = r#"[ -d "$1" ] || exit 0; cd "$1" && pwd -P"#;
// git's own lock on a worktree that it is still filling
const LOCKED: &str = r#"d=$(git rev-parse --absolute-git-dir) || exit
[ "$(cat "$d/locked" 2>/dev/null)" = initializing ] && printf y
:"#;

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
    // apart: a server that doesn't answer never holds up a checkout here
    server_turn: Arc<Mutex<()>>,
}

impl Checkouts {
    pub(crate) fn new(state_dir: &Path) -> Checkouts {
        Checkouts {
            state_dir: state_dir.into(),
            turn: Arc::default(),
            server_turn: Arc::default(),
        }
    }

    async fn turn(&self, cli: &Cli) -> MutexGuard<'_, ()> {
        match cli.host {
            Some(_) => self.server_turn.lock().await,
            None => self.turn.lock().await,
        }
    }

    pub(crate) async fn check_out(
        &self,
        cli: &Cli,
        repo: &Path,
        number: u64,
        sha: &str,
    ) -> Result<GitOutput, String> {
        cli.require_attr_env("an MR's checkout")?;
        let _turn = self.turn(cli).await;
        let (folder, there) = self.find(cli, repo, number).await?;
        if there {
            if let Some(mark) = read_mark(cli, &folder).await? {
                let moved = self.move_to(cli, &folder, &mark, sha).await?;
                return Ok(GitOutput::CheckedOut {
                    folder: folder.into(),
                    stays_at: (!moved).then(|| mark.into()),
                });
            }
            self.discard_unmarked(cli, repo, &folder).await;
        }

        if let Some(host) = &cli.host {
            let dir = self.server_dir(host).await?;
            host.shell(repo, PRIVATE, &[dir.into()], &[], None).await?;
        }
        // twice forced: an entry whose folder was deleted would refuse, a foreign folder still does
        let mut args = argv(&["worktree", "add", "-f", "-f", "--quiet", "--detach"]);
        args.extend([server_path(&folder).into(), sha.into()]);
        self.detached(cli, repo, args, None).await?;
        set_mark(cli, &folder, sha).await?;

        Ok(GitOutput::CheckedOut {
            folder: folder.into(),
            stays_at: None,
        })
    }

    // the folder where its git runs, if it stays; `started` is dropped or sent once a removal runs
    pub(crate) async fn leave(
        &self,
        cli: &Cli,
        repo: &Path,
        number: u64,
        started: oneshot::Sender<()>,
    ) -> Option<PathBuf> {
        if self.none_made(cli) {
            return None;
        }
        let _turn = self.turn(cli).await;
        let (folder, there) = self
            .find(cli, repo, number)
            .await
            .inspect_err(|error| warn!(error = ?error, "checkout not looked for"))
            .ok()?;
        if !there {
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
            server_path(&folder)
        })
    }

    // what a crash left behind
    pub(crate) async fn sweep(&self, cli: &Cli, repo: &Path) {
        if self.none_made(cli) {
            return;
        }
        let Some((dir, resolved)) = self.roots(cli, repo).await else {
            return;
        };
        // the server says the paths, and they are removed
        let inside = |path: &Path| {
            let below = |root: &PathBuf| path != root && path.starts_with(root);
            (below(&dir) || below(&resolved)) && !path.components().any(|part| part == ParentDir)
        };
        // a kept checkout opened as a project
        if inside(&server_path(repo)) || repo.canonicalize().is_ok_and(|repo| inside(&repo)) {
            return;
        }

        let _turn = self.turn(cli).await;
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
            .filter_map(|folder| match &cli.host {
                Some(host) => Some(address(host.name(), folder.to_str()?)),
                None => Some(folder),
            })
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

    // the folder of an MR's checkout, of a server's by its address, and whether git has one there
    async fn find(&self, cli: &Cli, repo: &Path, number: u64) -> Result<(PathBuf, bool), String> {
        let mut name = repo.file_name().unwrap_or_default().to_os_string();
        name.push(format!(
            "-{:016x}",
            fnv1a(repo.as_os_str().as_encoded_bytes())
        ));
        let Some(host) = &cli.host else {
            let folder = checkouts_dir(&self.state_dir)
                .join(name)
                .join(number.to_string());
            let there = folder.join(".git").exists();
            return Ok((folder, there));
        };

        // as text: on Windows `join` would put a `\` into a path of the server
        let (dir, name) = (self.server_dir(host).await?, name.to_string_lossy());
        let folder = format!("{dir}/{name}/{number}");
        let found = host
            .shell(repo, EXISTS, &[folder.clone().into()], &[], None)
            .await?;
        Ok((address(host.name(), &folder), found == b"y"))
    }

    // this computer's folder of checkouts there: with no HOME or id there is none, never a shorter
    // path that a removal could reach
    async fn server_dir(&self, host: &Queue) -> Result<String, String> {
        let home = host.home().filter(|home| home.starts_with('/'));
        let home = home.ok_or_else(|| {
            let name = host.name();
            format!("rever can't use the path of your home folder on {name}")
        })?;
        let id = self.id().await?;
        let home = home.trim_end_matches('/');
        Ok(format!("{home}/{SERVER_CHECKOUTS}/{id}"))
    }

    // where checkouts lie for git, as written and as it resolves; None: there are none
    async fn roots(&self, cli: &Cli, repo: &Path) -> Option<(PathBuf, PathBuf)> {
        let Some(host) = &cli.host else {
            let dir = checkouts_dir(&self.state_dir);
            let resolved = dir.canonicalize().ok()?;
            return Some((dir, resolved));
        };

        let found = async {
            let dir = self.server_dir(host).await?;
            let resolved = host
                .shell(repo, RESOLVE, &[dir.clone().into()], &[], None)
                .await?;
            Ok::<_, String>((dir, resolved))
        };
        let (dir, resolved) = found
            .await
            .inspect_err(|error| warn!(error = ?error, "checkouts not looked for"))
            .ok()?;
        let resolved = str::from_utf8(&resolved).ok()?.strip_suffix('\n')?;
        resolved
            .starts_with('/')
            .then(|| (dir.into(), resolved.into()))
    }

    // without an id rever never made a checkout on any server
    fn none_made(&self, cli: &Cli) -> bool {
        cli.host.is_some() && !self.state_dir.join("id").exists()
    }

    // names this computer's folders on a server, so that no other rever sweeps them. Under `server_turn`,
    // and `rever.lock` keeps another process away
    async fn id(&self) -> Result<String, String> {
        let path = self.state_dir.join("id");
        let failed = |error: io::Error| format!("{}: {error}", path.display());
        if !path.exists() {
            let random = random_name().map_err(failed)?;
            let id = format!("{:016x}", fnv1a(random.as_bytes()));
            fs::write(&path, id).await.map_err(failed)?;
        }
        let id = fs::read_to_string(&path).await.map_err(failed)?;
        if id.len() != 16 || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(format!("{} holds no id: delete it", path.display()));
        }
        Ok(id)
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
        if let Err(error) = self.detached(cli, folder, args, None).await {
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
        args.push(server_path(folder).into());
        self.detached(cli, repo, args, started)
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
        args.push(server_path(folder).into());
        if let Err(error) = self.detached(cli, repo, args, None).await {
            warn!(folder = ?folder, error = ?error, "unfinished checkout not removed");
        }
    }

    // a killed `worktree add` leaves its child writing, so this git outlives rever instead
    async fn detached(
        &self,
        cli: &Cli,
        cwd: &Path,
        args: Vec<OsString>,
        started: Option<oneshot::Sender<()>>,
    ) -> Result<(), String> {
        let mut command = cli.quiet(cwd);
        command.args(&args);
        let (status, output) = match &cli.host {
            // as a write: alone, and from the start mark on its ssh is left to end by itself
            Some(host) => {
                let argv = iter::once(OsStr::new("git")).chain(command.as_std().get_args());
                let mut call = Call::new(cwd, argv, set_variables(&command), None)?;
                call.write = Some(Write {
                    guard: None,
                    started,
                });
                let answer = host
                    .write(call)
                    .await
                    .map_err(|(WriteFailure::NotRun(text) | WriteFailure::Unknown(text))| text)?;
                (Exit::Server(answer.code), answer.stdout)
            }
            None => {
                let (status, output) = exec(command, &self.state_dir, &[], started)
                    .await
                    .map_err(|error| format!("git: {error}"))?;
                (Exit::Local(status), output)
            }
        };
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

// the path of a folder where its git runs
fn server_path(folder: &Path) -> PathBuf {
    match Source::from_address(folder) {
        Some(Source::Ssh { path, .. }) => PathBuf::from(&*path),
        Some(Source::Local { .. }) | None => folder.into(),
    }
}

fn address(host: &str, path: &str) -> PathBuf {
    let source = Source::Ssh {
        host: host.into(),
        path: path.into(),
    };
    source.address()
}

// git's own lock on a worktree that it is still filling
async fn adding(cli: &Cli, folder: &Path) -> bool {
    if let Some(host) = &cli.host {
        let found = host.shell(folder, LOCKED, &[], &[], None).await;
        return found.is_ok_and(|found| found == b"y");
    }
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
