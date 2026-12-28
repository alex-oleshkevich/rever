use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    fs::read_link,
    future::Future,
    path::{Path, PathBuf},
    process::{ExitStatus, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[cfg(unix)]
use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

use rever_model::{
    Branch, Commit, DiffRefs, FileDiff, FileKind, FileStatus, FileText, GitCheck, GitJob,
    GitOutput, GitWrite, Part, Rebase, Remote, Repo, Since, Staging, Target, WriteError,
    read_status, starts_collapsed, tree_order,
};
use tokio::{
    io::{self, AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::Command,
    sync::{Semaphore, oneshot},
    task::{JoinSet, spawn_blocking},
    time::timeout,
};
use tracing::{debug, info, warn};

use crate::{checkout::Checkouts, moves::moves, mr::is_sha, spawn};

const CHECK_TIMEOUT_SECS: u64 = 5;
const CONTEXT_LINES: u32 = 3;
const FULL_CONTEXT_LINES: u32 = 1_000_000_000;
const UNTRACKED_PARALLEL: usize = 8;
const UNTRACKED_LIMIT: usize = 500;
const HISTORY_LIMIT: usize = 1000;
const SUBJECT_LIMIT: usize = 500;
const ERROR_LIMIT: usize = 500;
const STDERR_LIMIT: u64 = 65536;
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
}

impl Git {
    pub(crate) fn new(
        search_path: Option<OsString>,
        home_dir: Option<PathBuf>,
        state_dir: &Path,
    ) -> Git {
        Git {
            checkouts: Checkouts::new(state_dir),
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
        let program = self.program();
        let home_dir = self.home_dir.clone();
        let checkouts = self.checkouts.clone();
        async move {
            let program = program.ok_or_else(|| "git not found".to_string())?;
            let cli = Cli { program };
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
        let program = self.program();
        async move {
            let program = program.ok_or_else(|| WriteError {
                text: "git not found".into(),
                output: "".into(),
            })?;
            Cli { program }.write(&dir, write, started).await
        }
    }

    fn program(&self) -> Option<PathBuf> {
        self.program.lock().ok().and_then(|program| program.clone())
    }

    pub(crate) fn cli(&self) -> Option<Cli> {
        self.program().map(|program| Cli { program })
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

pub(crate) fn failure(stderr: &[u8], status: ExitStatus) -> String {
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

async fn read_limited(mut reader: impl AsyncRead + Unpin, limit: u64) -> Vec<u8> {
    let mut kept = Vec::new();
    (&mut reader).take(limit).read_to_end(&mut kept).await.ok();
    io::copy(&mut reader, &mut io::sink()).await.ok();
    kept
}

async fn symlink_diff(repo: &Path, path: &Path) -> Option<(FileDiff, PathBuf)> {
    let full = repo.join(path);
    let target = spawn_blocking(move || read_link(full)).await.ok()?.ok()?;
    let name = path.to_string_lossy();
    let shown = target.to_string_lossy();
    let file = FileDiff {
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
    };
    Some((file, target))
}

pub(crate) struct Cli {
    pub(crate) program: PathBuf,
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

    pub(crate) fn command(&self, cwd: &Path) -> Command {
        let mut command = git_command(&self.program);
        command
            .current_dir(cwd)
            .args(["-c", "core.fsmonitor=false"]);
        set_ceiling(&mut command, cwd);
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
    ) -> Result<(ExitStatus, Vec<u8>, Vec<u8>), String> {
        let started = Instant::now();
        command.args(&args);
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
        Ok((status, stdout, stderr))
    }

    async fn open_repo(&self, path: &Path, home_dir: Option<&Path>) -> Result<GitOutput, String> {
        let toplevel = self
            .run(path, argv(&["rev-parse", "--show-toplevel"]), &[])
            .await?;
        let toplevel = toplevel.strip_suffix(b"\n").unwrap_or(&toplevel);
        let toplevel: PathBuf = bytes_path(toplevel).components().collect();

        let (status, refs, remotes) = tokio::join!(
            self.status(&toplevel),
            self.refs(&toplevel),
            self.remotes(&toplevel)
        );
        let status = status?;
        let (branches, base) = refs?;
        let remotes = remotes.unwrap_or_default();

        Ok(GitOutput::Repo(Arc::new(Repo {
            name: short_name(&toplevel, home_dir).into(),
            path: toplevel.into(),
            head: status.head.map(|name| format!("refs/heads/{name}").into()),
            dirty: status.dirty,
            base,
            remotes: remotes.into(),
            branches: branches.into(),
        })))
    }

    pub(crate) async fn status(&self, cwd: &Path) -> Result<Status, String> {
        let stdout = self
            .run(
                cwd,
                argv(&[
                    "status",
                    "--porcelain=v2",
                    "-z",
                    "--untracked-files=all",
                    "--branch",
                    "--find-renames=50%",
                ]),
                &[],
            )
            .await?;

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

    async fn remotes(&self, cwd: &Path) -> Result<Vec<Remote>, String> {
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
        if let Some(source) = source {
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
        let permits = Arc::new(Semaphore::new(UNTRACKED_PARALLEL));
        let mut tasks = JoinSet::new();
        for path in paths {
            let permits = permits.clone();
            let cli = Cli {
                program: self.program.clone(),
            };
            let repo = repo.to_path_buf();
            tasks.spawn(async move {
                let _permit = permits.acquire().await;
                if let Some((mut file, target)) = symlink_diff(&repo, &path).await {
                    let blob = cli
                        .run_with_input(
                            &repo,
                            argv(&["hash-object", "--stdin"]),
                            &[],
                            Some(target.as_os_str().as_encoded_bytes()),
                        )
                        .await?;
                    file.blob = String::from_utf8_lossy(&blob).trim_end().into();
                    return Ok(vec![file]);
                }
                let mut args = diff_args(
                    CONTEXT_LINES,
                    hide_whitespace,
                    &["--no-index", "--", "/dev/null"],
                );
                args.push(path.into_os_string());
                let stdout = cli.run(&repo, args, &[1]).await?;
                parse_diff(&stdout)
            });
        }

        let mut files = Vec::new();
        while let Some(done) = tasks.join_next().await {
            files.extend(done.map_err(|error| format!("git: {error}"))??);
        }
        Ok(files)
    }

    async fn list_files(&self, repo: &Path, target: &Target) -> Result<GitOutput, String> {
        let args = match target {
            Target::WorkingTree => argv(&[
                "ls-files",
                "-z",
                "--cached",
                "--others",
                "--exclude-standard",
                "--deduplicate",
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
