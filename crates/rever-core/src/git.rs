use std::{
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    fmt,
    fs::read_link,
    future::Future,
    iter,
    path::{Path, PathBuf},
    process::{ExitStatus, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;

use rever_model::{
    Branch, Commit, DiffRefs, FileDiff, FileKind, FileStatus, FileText, GitCheck, GitJob,
    GitOutput, GitWrite, Part, Rebase, Remote, Repo, Since, Source, Staging, Target, WriteError,
    display_lines, read_status, starts_collapsed, tree_order,
};
use tokio::{
    io::{self, AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::Command,
    sync::{Semaphore, oneshot},
    task::{JoinSet, spawn_blocking},
    time::timeout,
};
use tracing::{debug, info, warn};

use crate::{
    checkout::Checkouts,
    moves::moves,
    mr::is_sha,
    spawn,
    ssh::{Call, Hosts, Queue, SshConfig},
};

const CHECK_TIMEOUT_SECS: u64 = 5;
// longer than ssh may take to start, which has a text of its own
const TEST_TIMEOUT_SECS: u64 = 90;
const CONTEXT_LINES: u32 = 3;
pub(crate) const FULL_CONTEXT_LINES: u32 = 1_000_000_000;
const UNTRACKED_PARALLEL: usize = 8;
const UNTRACKED_LIMIT: usize = 500;
const SERVER_GIT: (u32, u32) = (2, 30);
// `check-attr --source`
const ATTR_SOURCE_GIT: (u32, u32) = (2, 40);
// `merge-tree` takes the merge drivers, and `worktree add` the filters, from `GIT_ATTR_SOURCE`
const ATTR_ENV_GIT: (u32, u32) = (2, 41);
pub(crate) const STATUS_ARGS: [&str; 6] = [
    "status",
    "--porcelain=v2",
    "-z",
    "--untracked-files=all",
    "--branch",
    "--find-renames=50%",
];
const HISTORY_LIMIT: usize = 1000;
const SUBJECT_LIMIT: usize = 500;
pub(crate) const ERROR_LIMIT: usize = 500;
pub(crate) const STDERR_LIMIT: u64 = 65536;
const SYMLINK_MODE: u32 = 0o120000;
const SUBMODULE_MODE: u32 = 0o160000;
const PREVIEW_LIMIT: u64 = 1_048_576;
const BINARY_PROBE: usize = 8000;
const LFS_POINTER: &str = "version https://git-lfs.github.com/spec/v1";
const DIFF_OPTIONS: &[&str] = &[
    "--raw",
    "-p",
    "-z",
    "-M50%",
    "--no-color",
    "--no-ext-diff",
    "--no-textconv",
    "--no-relative",
    "--submodule=short",
    "--src-prefix=a/",
    "--dst-prefix=b/",
    "--full-index",
    "--no-abbrev",
];
const BASE_CANDIDATES: [&str; 4] = [
    "refs/remotes/origin/main",
    "refs/remotes/origin/master",
    "refs/heads/main",
    "refs/heads/master",
];

#[derive(Clone)]
pub(crate) struct Git {
    search_path: Option<OsString>,
    home_dir: Option<PathBuf>,
    program: Arc<Mutex<Option<PathBuf>>>,
    pub(crate) checkouts: Checkouts,
    pub(crate) hosts: Hosts,
}

impl Git {
    pub(crate) fn new(
        search_path: Option<OsString>,
        home_dir: Option<PathBuf>,
        state_dir: &Path,
        ssh: SshConfig,
    ) -> Git {
        Git {
            checkouts: Checkouts::new(state_dir),
            hosts: Hosts::new(search_path.clone(), state_dir, ssh),
            search_path,
            home_dir,
            program: Arc::default(),
        }
    }

    pub(crate) async fn check(&self) -> GitCheck {
        self.set_program(None);
        let found = which::which_in_global("git", self.search_path.as_ref())
            .ok()
            .and_then(|mut hits| hits.next());
        let Some(path) = found else {
            warn!("git missing");
            return GitCheck::Missing;
        };

        let mut command = git_command(&path);
        command.arg("--version");
        let output = match timeout(Duration::from_secs(CHECK_TIMEOUT_SECS), async {
            command.spawn()?.wait_with_output().await
        })
        .await
        {
            Ok(Ok(output)) if output.status.success() => output,
            Ok(Ok(output)) => {
                warn!(path = ?path, status = output.status.code(), "git missing");
                return GitCheck::Missing;
            }
            Ok(Err(error)) => {
                warn!(path = ?path, error = %error, "git missing");
                return GitCheck::Missing;
            }
            Err(_) => {
                warn!(path = ?path, "git missing: --version timed out");
                return GitCheck::Missing;
            }
        };

        let stdout = String::from_utf8_lossy(&output.stdout);
        let check = GitCheck::from_version(&path, &stdout);
        let version = stdout.trim().trim_start_matches("git version ");
        match &check {
            GitCheck::Ready => {
                info!(path = ?path, version, "git found");
                self.set_program(Some(path));
            }
            GitCheck::TooOld { .. } => warn!(path = ?path, version, "git too old"),
            GitCheck::Missing => warn!("git missing"),
        }
        check
    }

    fn set_program(&self, program: Option<PathBuf>) {
        if let Ok(mut current) = self.program.lock() {
            *current = program;
        }
    }

    pub(crate) fn job(
        &self,
        job: GitJob,
    ) -> impl Future<Output = Result<GitOutput, String>> + Send + 'static {
        let folder: &Path = match &job {
            GitJob::OpenRepo { path } | GitJob::TestRepo { path } => path,
            GitJob::LoadReview { repo, .. }
            | GitJob::ListFiles { repo, .. }
            | GitJob::ReadFile { repo, .. }
            | GitJob::MoveDrafts { repo, .. }
            | GitJob::FindNew { repo, .. }
            | GitJob::CheckOut { repo, .. } => repo,
        };
        let cli = self.cli(folder);
        let home_dir = self.home_dir.clone();
        let checkouts = self.checkouts.clone();
        async move {
            let cli = cli.ok_or_else(|| "git not found".to_string())?;
            match job {
                GitJob::OpenRepo { path } => {
                    let opened = cli.open_repo(&path, home_dir.as_deref()).await?;
                    if let GitOutput::Repo(repo) = &opened {
                        let repo = repo.path.clone();
                        // on its own: the project doesn't wait for it
                        tokio::spawn(async move { checkouts.sweep(&cli, &repo).await });
                    }
                    Ok(opened)
                }
                GitJob::TestRepo { path } => {
                    let test = cli.open_repo(&path, home_dir.as_deref());
                    timeout(Duration::from_secs(TEST_TIMEOUT_SECS), test)
                        .await
                        .unwrap_or_else(|_| {
                            Err(format!("git didn't answer in {TEST_TIMEOUT_SECS} s"))
                        })
                }
                GitJob::LoadReview {
                    repo,
                    target,
                    hide_whitespace,
                    collapse_generated,
                    expanded,
                    part,
                } => {
                    let options = LoadOptions {
                        hide_whitespace,
                        collapse_generated,
                        expanded: &expanded,
                        part,
                    };
                    cli.load_review(&repo, &target, &options).await
                }
                GitJob::ListFiles { repo, target } => cli.list_files(&repo, &target).await,
                GitJob::ReadFile { repo, target, path } => {
                    cli.read_file(&repo, &target, &path).await
                }
                GitJob::MoveDrafts { repo, to, drafts } => {
                    let moves = moves(&cli, &repo, &to, drafts).await;
                    Ok(GitOutput::Moved { to, moves })
                }
                GitJob::FindNew { repo, reviewed, to } => {
                    let since = cli.find_new(&repo, &reviewed, &to).await?;
                    Ok(GitOutput::New {
                        reviewed,
                        to,
                        since,
                    })
                }
                GitJob::CheckOut { repo, number, sha } => {
                    checkouts.check_out(&cli, &repo, number, &sha).await
                }
            }
        }
    }

    pub(crate) fn write(
        &self,
        dir: PathBuf,
        write: GitWrite,
        started: oneshot::Sender<()>,
    ) -> impl Future<Output = Result<Arc<str>, WriteError>> + Send + 'static {
        let cli = self.cli(&write.repo);
        async move {
            let cli = cli.ok_or_else(|| WriteError {
                text: "git not found".into(),
                output: "".into(),
            })?;
            cli.write(&dir, write, started).await
        }
    }

    fn program(&self) -> Option<PathBuf> {
        self.program.lock().ok().and_then(|program| program.clone())
    }

    // None: no git here for a folder here, or an address that no host can be read from
    pub(crate) fn cli(&self, repo: &Path) -> Option<Cli> {
        match Source::from_address(repo)? {
            Source::Local { .. } => self.program().map(|program| Cli {
                program,
                host: None,
                keep: false,
            }),
            // the server runs its own git
            Source::Ssh { host, .. } => Some(Cli {
                program: "git".into(),
                host: Some(self.hosts.queue(&host)),
                keep: false,
            }),
        }
    }
}

fn git_command(program: &Path) -> Command {
    let mut command = spawn::command(program);
    for (name, _) in std::env::vars_os() {
        if name.as_encoded_bytes().starts_with(b"GIT_") {
            command.env_remove(name);
        }
    }
    command
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("LC_ALL", "C");
    command
}

pub(crate) fn short_name(path: &Path, home_dir: Option<&Path>) -> String {
    let name: PathBuf = home_dir
        .and_then(|home| {
            path.strip_prefix(home.components().collect::<PathBuf>())
                .ok()
        })
        .map_or_else(
            || path.to_path_buf(),
            |rest| Path::new("~").join(rest).components().collect(),
        );
    name.display().to_string()
}

// a broken repository must fail, not show the changes of the one around it
pub(crate) fn set_ceiling(command: &mut Command, cwd: &Path) {
    if cwd.join(".git").exists()
        && let Some(parent) = cwd.parent()
    {
        command.env("GIT_CEILING_DIRECTORIES", parent);
    }
}

// for a server: a removal is of this computer's variables, the script unsets the server's own
pub(crate) fn set_variables(command: &Command) -> Vec<(&OsStr, &OsStr)> {
    command
        .as_std()
        .get_envs()
        .filter_map(|(name, value)| Some((name, value?)))
        .collect()
}

pub(crate) fn argv(parts: &[&str]) -> Vec<OsString> {
    parts.iter().map(OsString::from).collect()
}

fn diff_args(context_lines: u32, hide_whitespace: bool, tail: &[&str]) -> Vec<OsString> {
    let mut args = argv(&["diff"]);
    args.extend(DIFF_OPTIONS.iter().map(OsString::from));
    args.push(format!("-U{context_lines}").into());
    if hide_whitespace {
        args.push("-w".into());
    }
    args.extend(tail.iter().map(OsString::from));
    args
}

// attributes can name a filter or a merge driver, programs to run: none are read
pub(crate) fn no_attributes(command: &mut Command) {
    command
        .args(["-c", "core.attributesFile=/dev/null"])
        .env("GIT_ATTR_SOURCE", empty_tree())
        .env("GIT_ATTR_NOSYSTEM", "1");
}

fn empty_tree() -> &'static str {
    "4b825dc642cb6eb9a060e54bf8d69288fbee4904"
}

// how a git run ended: here, or in a script on a server
#[derive(Clone, Copy)]
pub(crate) enum Exit {
    Local(ExitStatus),
    Server(i32),
}

impl Exit {
    pub(crate) fn code(self) -> Option<i32> {
        match self {
            Exit::Local(status) => status.code(),
            Exit::Server(code) => Some(code),
        }
    }

    pub(crate) fn success(self) -> bool {
        self.code() == Some(0)
    }
}

impl fmt::Display for Exit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Exit::Local(status) => status.fmt(f),
            Exit::Server(code) => write!(f, "exit status: {code}"),
        }
    }
}

pub(crate) fn failure(stderr: &[u8], status: impl fmt::Display) -> String {
    let stderr = String::from_utf8_lossy(stderr);
    let line = stderr
        .lines()
        .find(|line| line.starts_with("fatal: ") || line.starts_with("error: "))
        .or_else(|| stderr.lines().rfind(|line| !line.trim().is_empty()));
    match line {
        Some(line) => format!(
            "git: {}",
            line.chars()
                .filter(|c| !c.is_control())
                .take(ERROR_LIMIT)
                .collect::<String>()
        ),
        None => format!("git: git exited with {status}"),
    }
}

#[cfg(unix)]
pub(crate) fn bytes_path(bytes: &[u8]) -> PathBuf {
    PathBuf::from(OsStr::from_bytes(bytes))
}

#[cfg(not(unix))]
pub(crate) fn bytes_path(bytes: &[u8]) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(bytes).into_owned())
}

pub(crate) async fn read_limited(mut reader: impl AsyncRead + Unpin, limit: u64) -> Vec<u8> {
    let mut kept = Vec::new();
    (&mut reader).take(limit).read_to_end(&mut kept).await.ok();
    io::copy(&mut reader, &mut io::sink()).await.ok();
    kept
}

// None: not a link
async fn link_target(repo: &Path, path: &Path) -> Option<PathBuf> {
    let full = repo.join(path);
    spawn_blocking(move || read_link(full)).await.ok()?.ok()
}

fn symlink_diff(path: &Path, target: &Path) -> FileDiff {
    let name = path.to_string_lossy();
    let shown = target.to_string_lossy();
    FileDiff {
        old_path: name.as_ref().into(),
        new_path: name.as_ref().into(),
        status: FileStatus::Added,
        old_mode: 0,
        new_mode: SYMLINK_MODE,
        kind: FileKind::Symlink,
        added: 1,
        removed: 0,
        patch: format!(
            "diff --git a/{name} b/{name}\nnew file mode 120000\n--- /dev/null\n+++ b/{name}\n@@ -0,0 +1 @@\n+{shown}\n\\ No newline at end of file\n"
        )
        .into(),
        generated: false,
        full_context: true,
        blob: Arc::default(),
    }
}

fn distrusted(host: &str, stderr: &[u8]) -> Option<String> {
    let stderr = String::from_utf8_lossy(stderr);
    let (_, rest) = stderr.split_once("detected dubious ownership in repository at '")?;
    // the path can hold a quote itself
    let (path, _) = rest.lines().next()?.rsplit_once('\'')?;
    // `*` would trust every folder there
    if !path.starts_with('/') {
        return None;
    }
    let path: String = display_lines(path).chars().take(ERROR_LIMIT).collect();
    let path = shlex::try_quote(&path).ok()?;
    Some(format!(
        "{host} doesn't trust this folder, which belongs to another user. If you do, run there: git config --global --add safe.directory {path}"
    ))
}

#[derive(Clone)]
pub(crate) struct Cli {
    pub(crate) program: PathBuf,
    // Some: git runs on a server
    pub(crate) host: Option<Arc<Queue>>,
    // the server's own GIT_* stay
    pub(crate) keep: bool,
}

struct LoadOptions<'a> {
    hide_whitespace: bool,
    collapse_generated: bool,
    expanded: &'a [Arc<str>],
    part: Part,
}

pub(crate) struct Status {
    oid: Option<String>,
    head: Option<String>,
    dirty: bool,
    untracked: Vec<PathBuf>,
    pub(crate) staging: Staging,
}

impl Cli {
    pub(crate) async fn run(
        &self,
        cwd: &Path,
        args: Vec<OsString>,
        ok_codes: &[i32],
    ) -> Result<Vec<u8>, String> {
        self.run_with_input(cwd, args, ok_codes, None).await
    }

    async fn run_with_input(
        &self,
        cwd: &Path,
        args: Vec<OsString>,
        ok_codes: &[i32],
        input: Option<&[u8]>,
    ) -> Result<Vec<u8>, String> {
        self.run_command(self.command(cwd), cwd, args, ok_codes, input)
            .await
    }

    // an older git on a server ignores `GIT_ATTR_SOURCE`: the MR would choose a program to run
    pub(crate) fn require_attr_env(&self, action: &str) -> Result<(), String> {
        let Some(host) = &self.host else {
            return Ok(());
        };
        let (number, found) = host.git_version().unwrap_or_default();
        if number >= ATTR_ENV_GIT {
            return Ok(());
        }
        let (name, (major, minor)) = (host.name(), ATTR_ENV_GIT);
        Err(format!(
            "{name} has git {found}; {action} needs {major}.{minor} or newer"
        ))
    }

    pub(crate) fn command(&self, cwd: &Path) -> Command {
        let mut command = git_command(&self.program);
        command
            .current_dir(cwd)
            .args(["-c", "core.fsmonitor=false"]);
        // on a server the script looks for `.git`
        if self.host.is_none() {
            set_ceiling(&mut command, cwd);
        }
        command
    }

    pub(crate) async fn run_command(
        &self,
        command: Command,
        cwd: &Path,
        args: Vec<OsString>,
        ok_codes: &[i32],
        input: Option<&[u8]>,
    ) -> Result<Vec<u8>, String> {
        let (status, stdout, stderr) = self.output(command, cwd, args, input).await?;
        let code = status.code();
        if code == Some(0) || code.is_some_and(|code| ok_codes.contains(&code)) {
            Ok(stdout)
        } else {
            Err(failure(&stderr, status))
        }
    }

    pub(crate) async fn output(
        &self,
        mut command: Command,
        cwd: &Path,
        args: Vec<OsString>,
        input: Option<&[u8]>,
    ) -> Result<(Exit, Vec<u8>, Vec<u8>), String> {
        let started = Instant::now();
        command.args(&args);
        if let Some(host) = &self.host {
            let argv = iter::once(OsStr::new("git")).chain(command.as_std().get_args());
            let mut call = Call::new(cwd, argv, set_variables(&command), input)?;
            call.keep = self.keep;
            let answer = host.answer(call).await?;
            return Ok((Exit::Server(answer.code), answer.stdout, answer.stderr));
        }
        if input.is_some() {
            command.stdin(Stdio::piped());
        }
        let mut child = command.spawn().map_err(|error| {
            if !cwd.is_dir() {
                "The folder doesn't exist".to_string()
            } else {
                format!("Couldn't run {}: {error}", self.program.display())
            }
        })?;
        let (Some(mut stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
            return Err("git: no output pipes".into());
        };
        let stdin = child.stdin.take();
        let (_, stdout, stderr, status) = tokio::join!(
            async {
                if let (Some(mut stdin), Some(input)) = (stdin, input) {
                    stdin.write_all(input).await.ok();
                }
            },
            async {
                let mut kept = Vec::new();
                stdout.read_to_end(&mut kept).await.ok();
                kept
            },
            read_limited(stderr, STDERR_LIMIT),
            child.wait()
        );
        let status = status.map_err(|error| format!("git: {error}"))?;

        debug!(
            args = ?args,
            cwd = ?cwd,
            status = status.code(),
            elapsed_ms = started.elapsed().as_millis() as u64,
            "git"
        );
        Ok((Exit::Local(status), stdout, stderr))
    }

    async fn open_repo(&self, path: &Path, home_dir: Option<&Path>) -> Result<GitOutput, String> {
        let (toplevel, name, (status, refs, remotes)) = match &self.host {
            // one trip: status, refs and remotes are the same from any folder of a checkout
            Some(host) => {
                let (found, looked) = tokio::join!(self.find_on_server(host, path), async {
                    tokio::join!(self.status(path), self.refs(path), self.remotes(path))
                });
                let (toplevel, name) = found?;
                (toplevel, name, looked)
            }
            None => {
                let toplevel = self
                    .run(path, argv(&["rev-parse", "--show-toplevel"]), &[])
                    .await?;
                let toplevel = toplevel.strip_suffix(b"\n").unwrap_or(&toplevel);
                let toplevel: PathBuf = bytes_path(toplevel).components().collect();
                let looked = tokio::join!(
                    self.status(&toplevel),
                    self.refs(&toplevel),
                    self.remotes(&toplevel)
                );
                let name = short_name(&toplevel, home_dir);
                (toplevel, name, looked)
            }
        };
        let status = status?;
        let (branches, base) = refs?;
        let remotes = remotes.unwrap_or_default();

        Ok(GitOutput::Repo(Arc::new(Repo {
            name: name.into(),
            path: toplevel.into(),
            head: status.head.map(|name| format!("refs/heads/{name}").into()),
            dirty: status.dirty,
            base,
            remotes: remotes.into(),
            branches: branches.into(),
        })))
    }

    // the address of the checkout and its name, from the server's git and home folder
    async fn find_on_server(
        &self,
        queue: &Arc<Queue>,
        path: &Path,
    ) -> Result<(PathBuf, String), String> {
        let (version, home, toplevel) = tokio::join!(
            self.output(self.command(path), path, argv(&["--version"]), None),
            queue.shell(path, r#"printf %s "$HOME""#, &[], &[], None),
            self.output(
                self.command(path),
                path,
                argv(&["rev-parse", "--show-toplevel"]),
                None
            ),
        );
        let host = queue.name();

        let (status, version, stderr) = version?;
        if status.code() == Some(127) {
            return Err(format!("{host} has no git on its PATH"));
        }
        if !status.success() {
            return Err(failure(&stderr, status));
        }
        let version = String::from_utf8_lossy(&version);
        let found = version
            .trim()
            .strip_prefix("git version ")
            .and_then(|rest| rest.split_whitespace().next())
            .unwrap_or_default();
        let shown: String = display_lines(found).chars().take(ERROR_LIMIT).collect();
        let mut parts = found.split('.').map_while(|part| part.parse::<u32>().ok());
        let number = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
        if number < SERVER_GIT {
            let (major, minor) = SERVER_GIT;
            return Err(format!(
                "{host} has git {shown}; rever needs {major}.{minor} or newer"
            ));
        }
        queue.set_git_version(number, shown);

        let (status, toplevel, stderr) = toplevel?;
        if !status.success() {
            return Err(distrusted(host, &stderr).unwrap_or_else(|| failure(&stderr, status)));
        }
        let toplevel = toplevel.strip_suffix(b"\n").unwrap_or(&toplevel);
        let toplevel = str::from_utf8(toplevel)
            .ok()
            .filter(|path| path.starts_with('/'))
            .ok_or_else(|| format!("rever can't use the path of this folder on {host}"))?;

        let home = home?;
        if let Ok(home) = str::from_utf8(&home) {
            queue.set_home(home);
        }
        let home = String::from_utf8_lossy(&home);
        // as text: on Windows a path of a server isn't absolute
        let short = match toplevel.strip_prefix(home.trim_end_matches('/')) {
            Some(rest) if home.starts_with('/') && (rest.is_empty() || rest.starts_with('/')) => {
                format!("~{rest}")
            }
            _ => toplevel.to_string(),
        };
        let short = display_lines(&short).replace('\n', " ");
        let address = Source::Ssh {
            host: host.into(),
            path: toplevel.into(),
        }
        .address();
        Ok((address, format!("{host}:{short}")))
    }

    pub(crate) async fn status(&self, cwd: &Path) -> Result<Status, String> {
        let stdout = self.run(cwd, argv(&STATUS_ARGS), &[]).await?;

        let mut status = Status {
            oid: None,
            head: None,
            dirty: false,
            untracked: Vec::new(),
            staging: read_status(&stdout),
        };
        let mut records = stdout.split(|&byte| byte == 0).filter(|r| !r.is_empty());
        while let Some(record) = records.next() {
            if let Some(header) = record.strip_prefix(b"# ") {
                if let Some(oid) = header.strip_prefix(b"branch.oid ") {
                    if oid != b"(initial)" {
                        status.oid = Some(String::from_utf8_lossy(oid).into_owned());
                    }
                } else if let Some(head) = header.strip_prefix(b"branch.head ")
                    && head != b"(detached)"
                {
                    status.head = Some(String::from_utf8_lossy(head).into_owned());
                }
                continue;
            }

            status.dirty = true;
            if record.starts_with(b"2 ") {
                records.next();
            } else if let Some(path) = record.strip_prefix(b"? ")
                && !path.ends_with(b"/")
            {
                status.untracked.push(bytes_path(path));
            }
        }
        Ok(status)
    }

    async fn refs(&self, cwd: &Path) -> Result<(Vec<Branch>, Option<Arc<str>>), String> {
        let stdout = self
            .run(
                cwd,
                argv(&[
                    "for-each-ref",
                    "--sort=-committerdate",
                    "--format=%(refname)%00%(refname:short)%00%(refname:lstrip=3)%00%(symref)",
                    "refs/heads",
                    "refs/remotes",
                ]),
                &[],
            )
            .await?;

        let text = String::from_utf8_lossy(&stdout);
        let mut local = Vec::new();
        let mut remote = Vec::new();
        let mut origin_head = None;
        for line in text.lines() {
            let mut fields = line.split('\0');
            let (Some(refname), Some(short), Some(stripped), Some(symref)) =
                (fields.next(), fields.next(), fields.next(), fields.next())
            else {
                continue;
            };
            if refname == "refs/remotes/origin/HEAD" && !symref.is_empty() {
                origin_head = Some(symref.to_string());
            }
            if !symref.is_empty() {
                continue;
            }
            let branch = Branch {
                refname: refname.into(),
                name: short.into(),
            };
            if refname.starts_with("refs/heads/") {
                local.push(branch);
            } else {
                remote.push((stripped.to_string(), branch));
            }
        }

        let base = origin_head
            .or_else(|| {
                BASE_CANDIDATES
                    .into_iter()
                    .find(|candidate| {
                        local
                            .iter()
                            .chain(remote.iter().map(|(_, branch)| branch))
                            .any(|branch| &*branch.refname == *candidate)
                    })
                    .map(str::to_string)
            })
            .map(Arc::from);

        let shown: Vec<_> = remote
            .into_iter()
            .filter(|(stripped, _)| {
                !local
                    .iter()
                    .any(|branch| branch.refname.strip_prefix("refs/heads/") == Some(stripped))
            })
            .map(|(_, branch)| branch)
            .collect();
        local.extend(shown);
        Ok((local, base))
    }

    pub(crate) async fn remotes(&self, cwd: &Path) -> Result<Vec<Remote>, String> {
        let stdout = self.run(cwd, argv(&["remote", "-v"]), &[]).await?;
        let text = String::from_utf8_lossy(&stdout);
        Ok(text
            .lines()
            .filter_map(|line| {
                let (name, rest) = line.split_once('\t')?;
                let (url, _) = rest.split_once(" (fetch)")?;
                Some(Remote {
                    name: name.into(),
                    url: without_user(url).into(),
                })
            })
            .collect())
    }

    async fn load_review(
        &self,
        repo: &Path,
        target: &Target,
        options: &LoadOptions<'_>,
    ) -> Result<GitOutput, String> {
        let mut staging = None;
        let (mut files, commits) = match target {
            Target::WorkingTree => {
                let (files, commits, found) = self.working_tree(repo, options).await?;
                staging = Some(Arc::new(found));
                (files, Some(commits))
            }
            Target::Branch { base, head } => {
                let symmetric = format!("{base}...{head}");
                let range = format!("{base}..{head}");
                let (files, commits) = tokio::join!(
                    self.tracked_diff(repo, &[], vec![&symmetric], Some(head), options),
                    self.log(repo, &range),
                );
                (files?, Some(commits?))
            }
            Target::Commit { sha } => (self.commit_diff(repo, sha, sha, options).await?, None),
            Target::Range { from, to } => (self.commit_diff(repo, from, to, options).await?, None),
            Target::Mr { .. } => return Err("git: a merge request has no commits here".into()),
            Target::Pushes { from, to, rebase } => {
                return self
                    .compare(repo, &from.diff_refs, &to.diff_refs, *rebase, options)
                    .await;
            }
        };

        files.sort_by_cached_key(|file| tree_order(&file.new_path));

        Ok(GitOutput::Review {
            files: files.into_iter().map(Arc::new).collect(),
            commits: commits.map(Into::into),
            staging,
        })
    }

    async fn compare(
        &self,
        repo: &Path,
        from: &DiffRefs,
        to: &DiffRefs,
        rebase: Rebase,
        options: &LoadOptions<'_>,
    ) -> Result<GitOutput, String> {
        let replayed = rebase == Rebase::Hidden && from.base_sha != to.base_sha;
        let tree = if replayed {
            self.replay(repo, from, &to.base_sha).await?
        } else {
            None
        };
        let conflicts = replayed && tree.is_none();
        let old = tree.as_deref().unwrap_or(&from.head_sha);
        let revisions = vec![old, &*to.head_sha];
        let mut files = self
            .tracked_diff(repo, &[], revisions, Some(&to.head_sha), options)
            .await?;
        files.sort_by_cached_key(|file| tree_order(&file.new_path));
        Ok(GitOutput::Compared {
            files: files.into_iter().map(Arc::new).collect(),
            conflicts,
        })
    }

    // the tree of the older push on the newer base; None: they conflict
    async fn replay(
        &self,
        repo: &Path,
        from: &DiffRefs,
        onto: &str,
    ) -> Result<Option<String>, String> {
        self.require_attr_env("comparing these pushes")?;
        let mut command = self.command(repo);
        no_attributes(&mut command);
        let merge_base = format!("--merge-base={}", from.base_sha);
        let args = argv(&[
            "-c",
            // empty is git's own merge; "text" could be a driver of that name
            "merge.default=",
            "merge-tree",
            "--write-tree",
            "--no-messages",
            &merge_base,
            "--end-of-options",
            onto,
            &from.head_sha,
        ]);
        let (status, stdout, stderr) = self.output(command, repo, args, None).await?;
        match status.code() {
            Some(0) => String::from_utf8_lossy(&stdout)
                .lines()
                .next()
                .filter(|tree| is_sha(tree))
                .map(|tree| Some(tree.to_owned()))
                .ok_or_else(|| failure(&stderr, status)),
            Some(1) => Ok(None),
            _ => Err(failure(&stderr, status)),
        }
    }

    async fn working_tree(
        &self,
        repo: &Path,
        options: &LoadOptions<'_>,
    ) -> Result<(Vec<FileDiff>, Vec<Commit>, Staging), String> {
        let status = self.status(repo).await?;
        let mut staging = status.staging;
        // a conflicted index has no two halves to compare
        let part = if staging.conflicts {
            Part::All
        } else {
            options.part
        };
        let mut paths = status.untracked;
        if part == Part::Staged {
            paths.clear();
        }
        if paths.len() > UNTRACKED_LIMIT {
            return Err(format!(
                "More than {UNTRACKED_LIMIT} untracked files. Add them to .gitignore or stage them, then retry."
            ));
        }

        let oid = status.oid;
        let base = oid.as_deref().unwrap_or(empty_tree());
        let (flags, revisions): (&[&str], Vec<&str>) = match part {
            Part::All => (&[], vec![base]),
            Part::Staged => (&["--cached"], Vec::new()),
            Part::Unstaged => (&[], Vec::new()),
        };
        let (tracked, untracked, commits, unfinished, push) = tokio::join!(
            self.tracked_diff(repo, flags, revisions, None, options),
            self.untracked_diffs(repo, paths, options.hide_whitespace),
            async {
                match &oid {
                    Some(oid) => self.log(repo, oid).await,
                    None => Ok(Vec::new()),
                }
            },
            self.unfinished(repo),
            self.push_to(repo, &staging),
        );

        let mut files = tracked?;
        files.extend(untracked?);
        staging.unfinished = unfinished?;
        staging.push = push;
        Ok((files, commits?, staging))
    }

    async fn commit_diff(
        &self,
        repo: &Path,
        oldest: &str,
        newest: &str,
        options: &LoadOptions<'_>,
    ) -> Result<Vec<FileDiff>, String> {
        let parent = self
            .run(
                repo,
                argv(&[
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    "--end-of-options",
                    &format!("{oldest}^"),
                ]),
                &[1],
            )
            .await?;
        let parent = String::from_utf8_lossy(&parent);
        let parent = match parent.trim() {
            "" => empty_tree(),
            parent => parent,
        };
        self.tracked_diff(repo, &[], vec![parent, newest], Some(newest), options)
            .await
    }

    async fn tracked_diff(
        &self,
        repo: &Path,
        flags: &[&str],
        revisions: Vec<&str>,
        source: Option<&str>,
        options: &LoadOptions<'_>,
    ) -> Result<Vec<FileDiff>, String> {
        let tail: Vec<&str> = flags
            .iter()
            .copied()
            .chain(["--end-of-options"])
            .chain(revisions)
            .chain(["--"])
            .collect();
        let hide_whitespace = options.hide_whitespace;
        let (short, full) = tokio::try_join!(
            self.run(repo, diff_args(CONTEXT_LINES, hide_whitespace, &tail), &[]),
            self.run(
                repo,
                diff_args(FULL_CONTEXT_LINES, hide_whitespace, &tail),
                &[]
            ),
        )?;

        let mut files = parse_diff(&short)?;
        let mut full: HashMap<Arc<str>, FileDiff> = parse_diff(&full)?
            .into_iter()
            .map(|file| (file.new_path.clone(), file))
            .collect();
        let generated = self.generated_paths(repo, source, &files).await?;

        for file in &mut files {
            file.generated = generated.contains(&*file.new_path);
            let wants_full = !starts_collapsed(file, options.collapse_generated)
                || options.expanded.contains(&file.new_path)
                || matches!(file.status, FileStatus::Added | FileStatus::Deleted)
                || file.kind != FileKind::Text;
            let whole = if wants_full {
                full.remove(&file.new_path)
            } else {
                None
            };
            // patch and blob must come from one read: the file can change between the two
            match whole {
                Some(whole) => {
                    *file = FileDiff {
                        generated: file.generated,
                        ..whole
                    }
                }
                None => file.full_context = false,
            }
        }
        Ok(files)
    }

    async fn generated_paths(
        &self,
        repo: &Path,
        source: Option<&str>,
        files: &[FileDiff],
    ) -> Result<HashSet<String>, String> {
        if files.is_empty() {
            return Ok(HashSet::new());
        }

        let mut args = argv(&["check-attr", "-z", "--stdin"]);
        // an older git on a server reads the attributes of the working tree
        let reads_source = self.host.as_ref().is_none_or(|host| {
            host.git_version()
                .is_some_and(|(number, _)| number >= ATTR_SOURCE_GIT)
        });
        if let Some(source) = source
            && reads_source
        {
            args.push(format!("--source={source}").into());
        }
        args.extend(argv(&["linguist-generated", "gitlab-generated"]));

        let mut input = Vec::new();
        for file in files {
            input.extend_from_slice(file.new_path.as_bytes());
            input.push(0);
        }
        let stdout = self.run_with_input(repo, args, &[], Some(&input)).await?;

        let text = String::from_utf8_lossy(&stdout);
        let fields: Vec<&str> = text.split('\0').collect();
        Ok(fields
            .as_chunks::<3>()
            .0
            .iter()
            .filter(|triple| matches!(triple[2], "set" | "true"))
            .map(|triple| triple[0].to_string())
            .collect())
    }

    async fn untracked_diffs(
        &self,
        repo: &Path,
        paths: Vec<PathBuf>,
        hide_whitespace: bool,
    ) -> Result<Vec<FileDiff>, String> {
        // a server's script has its own limit, and a permit held here would split the batch
        let parallel = match self.host {
            Some(_) => paths.len(),
            None => UNTRACKED_PARALLEL,
        };
        let permits = Arc::new(Semaphore::new(parallel));
        let mut tasks = JoinSet::new();
        for (at, path) in paths.iter().cloned().enumerate() {
            let permits = permits.clone();
            let cli = self.clone();
            let repo = repo.to_path_buf();
            tasks.spawn(async move {
                let _permit = permits.acquire().await;
                if cli.host.is_none()
                    && let Some(target) = link_target(&repo, &path).await
                {
                    return (at, cli.link_diff(&repo, &path, &target).await);
                }
                (at, cli.new_file_diff(&repo, path, hide_whitespace).await)
            });
        }

        // asked while the tasks above queue, so that it goes out with them
        let mut links = match &self.host {
            Some(host) if !paths.is_empty() => self.server_links(host, repo, &paths).await?,
            _ => Vec::new(),
        };

        let mut files = Vec::new();
        while let Some(done) = tasks.join_next().await {
            let (at, diffed) = done.map_err(|error| format!("git: {error}"))?;
            // a link wins over its diff: git 2.39 shows none for a link to a folder
            match links.get_mut(at).and_then(Option::take) {
                Some(target) => {
                    let cli = self.clone();
                    let repo = repo.to_path_buf();
                    let path = paths[at].clone();
                    tasks.spawn(async move { (at, cli.link_diff(&repo, &path, &target).await) });
                }
                None => files.extend(diffed?),
            }
        }
        Ok(files)
    }

    async fn new_file_diff(
        &self,
        repo: &Path,
        path: PathBuf,
        hide_whitespace: bool,
    ) -> Result<Vec<FileDiff>, String> {
        let mut args = diff_args(
            CONTEXT_LINES,
            hide_whitespace,
            &["--no-index", "--", "/dev/null"],
        );
        args.push(path.into_os_string());
        let stdout = self.run(repo, args, &[1]).await?;
        parse_diff(&stdout)
    }

    async fn link_diff(
        &self,
        repo: &Path,
        path: &Path,
        target: &Path,
    ) -> Result<Vec<FileDiff>, String> {
        let mut file = symlink_diff(path, target);
        let blob = self
            .run_with_input(
                repo,
                argv(&["hash-object", "--stdin"]),
                &[],
                Some(target.as_os_str().as_encoded_bytes()),
            )
            .await?;
        file.blob = String::from_utf8_lossy(&blob).trim_end().into();
        Ok(vec![file])
    }

    // per path the target of a link, else None
    async fn server_links(
        &self,
        host: &Arc<Queue>,
        repo: &Path,
        paths: &[PathBuf],
    ) -> Result<Vec<Option<PathBuf>>, String> {
        // a NUL after each, as a target can hold a newline
        let script = r#"for p; do if [ -L "$p" ]; then printf '1%s\000' "$(readlink -- "$p")"; else printf '0\000'; fi; done"#;
        let stdout = host.shell(repo, script, paths, &[], None).await?;
        let links: Vec<Option<PathBuf>> = stdout
            .strip_suffix(b"\0")
            .unwrap_or_default()
            .split(|&byte| byte == 0)
            .map(|link| link.strip_prefix(b"1").map(bytes_path))
            .collect();
        if links.len() != paths.len() {
            return Err("git: unexpected output".into());
        }
        Ok(links)
    }

    async fn list_files(&self, repo: &Path, target: &Target) -> Result<GitOutput, String> {
        let args = match target {
            Target::WorkingTree => argv(&[
                "ls-files",
                "-z",
                "--cached",
                "--others",
                "--exclude-standard",
            ]),
            _ => argv(&[
                "ls-tree",
                "-r",
                "-z",
                "--name-only",
                "--full-tree",
                tree_rev(target)?,
            ]),
        };
        let stdout = self.run(repo, args, &[]).await?;

        let mut paths: Vec<Arc<str>> = stdout
            .split(|&byte| byte == 0)
            .filter(|entry| !entry.is_empty() && !entry.ends_with(b"/"))
            .map(|entry| String::from_utf8_lossy(entry).into())
            .collect();
        paths.sort_by_cached_key(|path| tree_order(path));
        // a conflicted file is listed once per stage, and git 2.30 has no `--deduplicate`
        paths.dedup();
        Ok(GitOutput::Paths(paths.into()))
    }

    async fn read_file(
        &self,
        repo: &Path,
        target: &Target,
        path: &str,
    ) -> Result<GitOutput, String> {
        let object = format!("{}:{path}", tree_rev(target)?);

        let size = self
            .run(repo, argv(&["cat-file", "-s", &object]), &[])
            .await?;
        let size: u64 = String::from_utf8_lossy(&size)
            .trim()
            .parse()
            .map_err(|_| unexpected())?;
        if size > PREVIEW_LIMIT {
            return Ok(GitOutput::File(FileText::TooLarge));
        }

        let content = self
            .run(repo, argv(&["cat-file", "blob", &object]), &[])
            .await?;
        if content.iter().take(BINARY_PROBE).any(|&byte| byte == 0) {
            return Ok(GitOutput::File(FileText::Binary));
        }
        Ok(GitOutput::File(FileText::Text(
            String::from_utf8_lossy(&content).into(),
        )))
    }

    async fn find_new(&self, repo: &Path, reviewed: &str, to: &DiffRefs) -> Result<Since, String> {
        // it comes from the review's file and goes to git as a revision
        if !is_sha(reviewed) {
            return Err("git: not a commit id".into());
        }
        let ancestor = argv(&["merge-base", "--is-ancestor", reviewed, &to.head_sha]);
        let (status, ..) = self
            .output(self.command(repo), repo, ancestor, None)
            .await?;

        let max_count = format!("--max-count={HISTORY_LIMIT}");
        let not_base = format!("^{}", to.base_sha);
        let mut args = argv(&[
            "rev-list",
            &max_count,
            "--end-of-options",
            &to.head_sha,
            &not_base,
        ]);
        // any other code: the commit is gone, and rev-list would fail on it
        if matches!(status.code(), Some(0 | 1)) {
            args.push(format!("^{reviewed}").into());
        }
        let listed = self.run(repo, args, &[]).await?;

        Ok(Since {
            new: Arc::new(
                String::from_utf8_lossy(&listed)
                    .lines()
                    .map(Arc::from)
                    .collect(),
            ),
            rewritten: status.code() != Some(0),
        })
    }

    async fn log(&self, repo: &Path, revisions: &str) -> Result<Vec<Commit>, String> {
        let max_count = format!("--max-count={HISTORY_LIMIT}");
        let stdout = self
            .run(
                repo,
                argv(&[
                    "log",
                    "-z",
                    "--no-show-signature",
                    "--no-color",
                    "--format=%H%x00%s",
                    &max_count,
                    "--end-of-options",
                    revisions,
                    "--",
                ]),
                &[],
            )
            .await?;

        let text = String::from_utf8_lossy(&stdout);
        let fields: Vec<&str> = text.split('\0').collect();
        Ok(fields
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| Commit {
                sha: pair[0].into(),
                subject: pair[1]
                    .chars()
                    .take(SUBJECT_LIMIT)
                    .collect::<String>()
                    .into(),
            })
            .collect())
    }
}

struct Raw<'a> {
    status: char,
    old_path: &'a str,
    new_path: &'a str,
    old_mode: u32,
    new_mode: u32,
    old_blob: &'a str,
}

fn unexpected() -> String {
    "git: unexpected diff output".into()
}

fn tree_rev(target: &Target) -> Result<&str, String> {
    match target {
        Target::WorkingTree => Ok("HEAD"),
        Target::Branch { head, .. } => Ok(head),
        Target::Commit { sha } => Ok(sha),
        Target::Range { to, .. } => Ok(to),
        Target::Pushes { to, .. } => Ok(&to.diff_refs.head_sha),
        Target::Mr { .. } => Err("git: a merge request has no commits here".into()),
    }
}

fn without_user(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_owned();
    };
    if !matches!(scheme, "http" | "https") {
        // an ssh user is no secret, and the ssh fetch needs it
        return url.to_owned();
    }
    let end = rest.find('/').unwrap_or(rest.len());
    let (authority, path) = rest.split_at(end);
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    format!("{scheme}://{host}{path}")
}

fn blob(segment: &str) -> Option<&str> {
    let header = segment.split("\n@@").next().unwrap_or(segment);
    header
        .lines()
        .find_map(|line| line.strip_prefix("index "))
        .and_then(|line| line.split_once(".."))
        .and_then(|(_, rest)| rest.split(' ').next())
}

fn parse_diff(stdout: &[u8]) -> Result<Vec<FileDiff>, String> {
    let text = String::from_utf8_lossy(stdout);
    let mut rest: &str = &text;
    let mut raws = Vec::new();
    while rest.starts_with(':') {
        let (meta, after) = rest[1..].split_once('\0').ok_or_else(unexpected)?;
        let (path, after) = after.split_once('\0').ok_or_else(unexpected)?;
        let mut fields = meta.split(' ');
        let old_mode = fields
            .next()
            .and_then(|mode| u32::from_str_radix(mode, 8).ok());
        let new_mode = fields
            .next()
            .and_then(|mode| u32::from_str_radix(mode, 8).ok());
        let old_blob = fields.next();
        let status = fields.nth(1).and_then(|status| status.chars().next());
        let (Some(old_mode), Some(new_mode), Some(old_blob), Some(status)) =
            (old_mode, new_mode, old_blob, status)
        else {
            return Err(unexpected());
        };

        let (new_path, after) = if matches!(status, 'R' | 'C') {
            after.split_once('\0').ok_or_else(unexpected)?
        } else {
            (path, after)
        };
        raws.push(Raw {
            status,
            old_path: path,
            new_path,
            old_mode,
            new_mode,
            old_blob,
        });
        rest = after;
    }

    let patch = rest.strip_prefix('\0').unwrap_or(rest);
    let mut starts: Vec<usize> = patch
        .match_indices("diff --git ")
        .map(|(index, _)| index)
        .filter(|&index| index == 0 || patch.as_bytes()[index - 1] == b'\n')
        .collect();
    starts.push(patch.len());
    let mut segments = starts.windows(2).map(|pair| &patch[pair[0]..pair[1]]);

    let mut files = Vec::with_capacity(raws.len());
    for raw in raws {
        let first = segments.next().ok_or_else(unexpected)?;
        let (mut kind, mut added, mut removed) = analyze(first);
        let mut text = first.to_string();
        let mut last = first;
        if raw.status == 'T' {
            let second = segments.next().ok_or_else(unexpected)?;
            last = second;
            let (_, second_added, second_removed) = analyze(second);
            added += second_added;
            removed += second_removed;
            text.push_str(second);
        }

        if [raw.old_mode, raw.new_mode].contains(&SYMLINK_MODE) {
            kind = FileKind::Symlink;
        } else if [raw.old_mode, raw.new_mode].contains(&SUBMODULE_MODE) {
            kind = FileKind::Submodule;
        }

        files.push(FileDiff {
            old_path: raw.old_path.into(),
            new_path: raw.new_path.into(),
            status: match raw.status {
                'A' => FileStatus::Added,
                'D' => FileStatus::Deleted,
                'R' => FileStatus::Renamed,
                'T' => FileStatus::TypeChanged,
                _ => FileStatus::Modified,
            },
            old_mode: raw.old_mode,
            new_mode: raw.new_mode,
            kind,
            added,
            removed,
            patch: text.into(),
            generated: false,
            full_context: true,
            // a mode change or a pure rename has no `index` line
            blob: blob(last).unwrap_or(raw.old_blob).into(),
        });
    }

    if segments.next().is_some() {
        return Err(unexpected());
    }
    Ok(files)
}

fn analyze(segment: &str) -> (FileKind, u32, u32) {
    let (header, body) = match segment.find("\n@@") {
        Some(index) => segment.split_at(index + 1),
        None => (segment, ""),
    };

    let kind = if header.lines().any(|line| line.starts_with("Binary files ")) {
        FileKind::Binary
    } else if body
        .lines()
        .nth(1)
        .is_some_and(|line| line.get(1..) == Some(LFS_POINTER))
    {
        FileKind::Lfs
    } else {
        FileKind::Text
    };

    let mut added = 0;
    let mut removed = 0;
    for line in body.lines() {
        match line.as_bytes().first() {
            Some(b'+') => added += 1,
            Some(b'-') => removed += 1,
            _ => {}
        }
    }
    (kind, added, removed)
}
