use std::{
    collections::HashMap,
    env,
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write as _},
    iter,
    path::{Path, PathBuf},
    process::ExitStatus,
    sync::Arc,
    time::Instant,
};
#[cfg(unix)]
use std::{fs::Permissions, os::unix::fs::PermissionsExt};

use rever_model::{
    Entry, FileStatus, Files, GitAction, GitWrite, HunkAction, LineRef, OFFLINE, PushTo, SeenFile,
    Staging, WriteError, batch_ssh, file_name, index_line, is_remote, moved_on_text, pick_hunk,
    plain_output, read_status, unfinished_text,
};
use tempfile::{Builder, tempfile_in};
use tokio::{process::Command, sync::oneshot};
use tracing::info;

use crate::{
    git::{Cli, Exit, STATUS_ARGS, argv, bytes_path, failure, set_ceiling, set_variables},
    mr::is_sha,
    spawn,
    ssh::{Answer, Call, MOVED_CODE, Queue, TOKEN, Write, WriteFailure},
};

pub(crate) const OUTPUT_TAIL: u64 = 65536;
// git's own variables that would send a write elsewhere; the user's others are theirs
pub(crate) const USER_UNSET: [&str; 16] = [
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_CONFIG",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_OBJECT_DIRECTORY",
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_GRAFT_FILE",
    "GIT_INDEX_FILE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_REPLACE_REF_BASE",
    "GIT_PREFIX",
    "GIT_SHALLOW_FILE",
    "GIT_COMMON_DIR",
    "GIT_NAMESPACE",
];
// on a server: the files staged into a copy of the index, and what the copy then holds
const STAGE_COPY: &str = r#"g() { git -c core.fsmonitor=false "$@"; }
index=$(g rev-parse --git-path index) || exit
d=$(mktemp -d) || exit
trap 'rm -rf -- "$d"' EXIT
trap 'exit 1' HUP INT TERM PIPE
if [ -e "$index" ]; then cp -p -- "$index" "$d/index" || exit; fi
export GIT_INDEX_FILE="$d/index"
g update-index --add --remove --replace -z --stdin || exit
g ls-files -s -z"#;
// the new tree on fd 3, in the script of the commit
const COMMIT_THEN_TREE: &str = r#""$@" && { git rev-parse 'HEAD^{tree}' >&3; :; }"#;
const EXECUTABLE_BITS: u32 = 0o111;
#[cfg(unix)]
const PRIVATE_DIR_MODE: u32 = 0o700;

enum Stop {
    Refused(String),
    Git { reason: String, output: String },
}

impl From<String> for Stop {
    fn from(reason: String) -> Self {
        Stop::Git {
            output: reason.clone(),
            reason,
        }
    }
}

impl From<io::Error> for Stop {
    fn from(error: io::Error) -> Self {
        format!("git: {error}").into()
    }
}

struct Job<'a> {
    dir: &'a Path,
    repo: Arc<Path>,
    seen: Arc<Staging>,
    started: Option<oneshot::Sender<()>>,
    code: Option<i32>,
    // of the last check on a server
    token: String,
    // the user's own commit or push
    users_own: bool,
}

impl Cli {
    pub(crate) async fn write(
        &self,
        dir: &Path,
        write: GitWrite,
        started: oneshot::Sender<()>,
    ) -> Result<Arc<str>, WriteError> {
        let began = Instant::now();
        let GitWrite { repo, seen, action } = write;
        let mut job = Job {
            dir,
            repo,
            seen,
            started: Some(started),
            code: None,
            token: String::new(),
            users_own: matches!(action, GitAction::Commit(_) | GitAction::Push(_)),
        };

        let result = match &action {
            GitAction::Stage(asked, files) => self.stage(&mut job, asked, files).await,
            GitAction::Unstage(asked, entries) => self.unstage(&mut job, asked, entries).await,
            GitAction::Commit(message) => self.commit(&mut job, message).await,
            GitAction::Push(to) => self.push(&mut job, to).await,
            GitAction::Hunk {
                action,
                path,
                line,
                seen,
            } => self.hunk(&mut job, *action, path, *line, seen).await,
        };

        let (kind, entries): (&str, Vec<&Entry>) = match &action {
            GitAction::Stage(_, files) => ("stage", files.iter().map(|file| &file.entry).collect()),
            GitAction::Unstage(_, entries) => ("unstage", entries.iter().collect()),
            GitAction::Commit(_) => ("commit", job.seen.staged.iter().collect()),
            GitAction::Push(_) => ("push", Vec::new()),
            GitAction::Hunk { action, path, .. } => {
                let kind = match action {
                    HunkAction::Stage => "stage hunk",
                    HunkAction::Unstage => "unstage hunk",
                };
                // a path in both lists carries the same index blob in each
                let mut listed = job.seen.staged.iter().chain(job.seen.unstaged.iter());
                let entry = listed.find(|entry| entry.path == *path);
                (kind, entry.into_iter().collect())
            }
        };
        // the old index blob is how a version that was only staged is found again
        let paths = (!matches!(action, GitAction::Commit(_) | GitAction::Push(_))).then(|| {
            let blobs = entries.iter().map(|entry| (&entry.path, &entry.blob));
            tracing::field::debug(blobs.collect::<Vec<_>>())
        });
        info!(
            action = kind,
            files = entries.len(),
            elapsed_ms = began.elapsed().as_millis() as u64,
            code = job.code,
            paths,
            "git write"
        );

        result.map(Into::into).map_err(|stop| {
            let (reason, output) = match stop {
                Stop::Refused(text) => {
                    return WriteError {
                        text: text.into(),
                        output: "".into(),
                    };
                }
                Stop::Git { reason, output } => (reason, output),
            };
            let lock = lock_left(&output);
            // a hook or a server can quote git's lock error too; git's own comes first, with 128
            let own_lock = job.code.is_none()
                || job.code == Some(128) && output.starts_with("fatal: Unable to create '");
            let text = match &action {
                GitAction::Stage(..)
                | GitAction::Hunk {
                    action: HunkAction::Stage,
                    ..
                } => lock
                    .clone()
                    .unwrap_or_else(|| format!("Couldn't stage: {reason}")),
                GitAction::Unstage(..)
                | GitAction::Hunk {
                    action: HunkAction::Unstage,
                    ..
                } => lock
                    .clone()
                    .unwrap_or_else(|| format!("Couldn't unstage: {reason}")),
                GitAction::Commit(_) => "Commit failed".into(),
                GitAction::Push(to) => push_failure(
                    &output,
                    &to.remote,
                    job.seen.branch.as_deref().unwrap_or_default(),
                    self.host.as_ref().map(|host| host.name()),
                ),
            };
            WriteError {
                text: text.into(),
                output: lock.filter(|_| own_lock).unwrap_or(output).into(),
            }
        })
    }

    async fn check(&self, job: &mut Job<'_>) -> Result<Staging, Stop> {
        let now = match &self.host {
            None => self.status(&job.repo).await?.staging,
            Some(host) => self.token_and_status(host, job).await?,
        };
        let seen = &job.seen;
        if now.branch != seen.branch || now.head != seen.head || now.staged != seen.staged {
            return Err(moved_on());
        }
        Ok(now)
    }

    // the token first: what changes before the status shows there, what changes after it in the
    // guard of the write
    async fn token_and_status(
        &self,
        host: &Arc<Queue>,
        job: &mut Job<'_>,
    ) -> Result<Staging, Stop> {
        let script = format!("{TOKEN}\ng \"$@\"");
        let args: Vec<PathBuf> = STATUS_ARGS.iter().map(PathBuf::from).collect();
        let command = self.command(&job.repo);
        let env = set_variables(&command);
        let said = host.shell(&job.repo, &script, &args, &env, None).await?;

        let mut parts = said.splitn(2, |&byte| byte == b'\n');
        let token = parts.next().and_then(|token| str::from_utf8(token).ok());
        let Some((token, status)) = token.filter(|token| is_sha(token)).zip(parts.next()) else {
            return Err(format!("git: {} sent no token of the index", host.name()).into());
        };
        job.token = token.into();
        Ok(read_status(status))
    }

    async fn stage(
        &self,
        job: &mut Job<'_>,
        asked: &Files,
        files: &[SeenFile],
    ) -> Result<String, Stop> {
        let now = self.check(job).await?;
        let repo = job.repo.clone();
        let repo = &*repo;

        let mut removals = Vec::new();
        let mut kept = Vec::new();
        let mut paths = Vec::new();
        for file in files {
            let entry = &file.entry;
            let removed = match entry.status {
                FileStatus::Deleted => Some(&entry.path),
                FileStatus::Renamed => entry.old_path.as_ref(),
                _ => None,
            };
            if let Some(removed) = removed {
                if !now.unstaged.contains(entry) {
                    return Err(changed(&entry.path));
                }
                let zeros = "0".repeat(entry.blob.len());
                removals.extend_from_slice(format!("0 {zeros}\t{removed}\0").as_bytes());
            }
            if entry.status != FileStatus::Deleted {
                kept.push(file);
                paths.extend_from_slice(entry.path.as_bytes());
                paths.push(0);
            }
        }

        let listed = match &self.host {
            None => self.list_in_copy(job, repo, &paths).await?,
            Some(host) => {
                let command = self.command(repo);
                let env = set_variables(&command);
                host.shell(repo, STAGE_COPY, &[], &env, Some(&paths))
                    .await?
            }
        };
        let listed: HashMap<&[u8], (&str, &str)> = listed
            .split(|&byte| byte == 0)
            .filter_map(|record| {
                let tab = record.iter().position(|&byte| byte == b'\t')?;
                let mut fields = str::from_utf8(&record[..tab]).ok()?.split(' ');
                Some((&record[tab + 1..], (fields.next()?, fields.next()?)))
            })
            .collect();

        let mut lines = removals;
        for file in kept {
            let path = &file.entry.path;
            let Some(&(mode, blob)) = listed.get(path.as_bytes()) else {
                return Err(changed(path));
            };
            // with core.fileMode=false an untracked file is shown executable and staged as not
            let ignored = if file.entry.blob.is_empty() {
                EXECUTABLE_BITS
            } else {
                0
            };
            let same_mode = u32::from_str_radix(mode, 8)
                .is_ok_and(|mode| mode | ignored == file.mode | ignored);
            if !same_mode || blob != &*file.blob {
                return Err(changed(path));
            }
            lines.extend_from_slice(format!("{mode} {blob}\t{path}\0").as_bytes());
        }

        // hashing runs clean filters, which take a while and can stage files themselves
        self.check(job).await?;
        let mut command = self.command(repo);
        command.args(["update-index", "-z", "--index-info"]);
        let started = job.started.take();
        job.finish(self, command, &lines, started).await?;

        // --index-info leaves no file times, so every later diff would run the clean filters again
        let refresh = ["update-index", "-q", "--refresh"];
        if self.host.is_some() {
            self.run(repo, argv(&refresh), &[]).await.ok();
        } else {
            let mut command = self.command(repo);
            command.args(refresh);
            exec(command, job.dir, &[], None).await.ok();
        }

        Ok(match asked {
            Files::All => "Staged all files".into(),
            Files::One(path) => format!("Staged {}", file_name(path)),
        })
    }

    // the files staged into a private copy of the index, and what the copy then holds
    async fn list_in_copy(
        &self,
        job: &mut Job<'_>,
        repo: &Path,
        paths: &[u8],
    ) -> Result<Vec<u8>, Stop> {
        let index = self
            .line(repo, &["rev-parse", "--git-path", "index"])
            .await?;
        let index = repo.join(bytes_path(&index));
        let private = Builder::new();
        #[cfg(unix)]
        let private = {
            let mut private = private;
            private.permissions(Permissions::from_mode(PRIVATE_DIR_MODE));
            private
        };
        let folder = private.tempdir_in(job.dir)?;
        let copy = folder.path().join("index");
        if index.exists() {
            fs::copy(&index, &copy)?;
            // git trusts a file's stat only when it is older than the index, so keep the index's time
            File::options()
                .write(true)
                .open(&copy)?
                .set_modified(fs::metadata(&index)?.modified()?)?;
        }

        let mut command = self.command(repo);
        command.env("GIT_INDEX_FILE", &copy).args([
            "update-index",
            "--add",
            "--remove",
            "--replace",
            "-z",
            "--stdin",
        ]);
        job.finish(self, command, paths, None).await?;

        let mut command = self.command(repo);
        command.env("GIT_INDEX_FILE", &copy);
        let listed = self
            .run_command(command, repo, argv(&["ls-files", "-s", "-z"]), &[], None)
            .await?;
        Ok(listed)
    }

    async fn unstage(
        &self,
        job: &mut Job<'_>,
        asked: &Files,
        entries: &[Entry],
    ) -> Result<String, Stop> {
        self.check(job).await?;

        let mut paths = Vec::new();
        for path in entries
            .iter()
            .flat_map(|entry| [Some(&entry.path), entry.old_path.as_ref()])
            .flatten()
        {
            paths.extend_from_slice(path.as_bytes());
            paths.push(0);
        }
        // an empty list means "everything" to git reset
        if paths.is_empty() {
            return Err(Stop::Refused("Nothing is staged".into()));
        }

        let mut command = self.command(&job.repo);
        command.args([
            "--literal-pathspecs",
            "reset",
            "-q",
            "--pathspec-from-file=-",
            "--pathspec-file-nul",
        ]);
        let started = job.started.take();
        job.finish(self, command, &paths, started).await?;

        Ok(match asked {
            Files::All => "Unstaged all files".into(),
            Files::One(path) => format!("Unstaged {}", file_name(path)),
        })
    }

    async fn hunk(
        &self,
        job: &mut Job<'_>,
        action: HunkAction,
        path: &str,
        line: LineRef,
        seen: &str,
    ) -> Result<String, Stop> {
        let repo = job.repo.clone();
        let repo = &*repo;

        let mut args = argv(&["--literal-pathspecs", "diff"]);
        if action == HunkAction::Unstage {
            args.push("--cached".into());
        }
        args.extend(argv(&[
            "-p",
            "-U3",
            "--inter-hunk-context=0",
            "--full-index",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--no-relative",
            "--submodule=short",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--end-of-options",
            "--",
            path,
        ]));
        let patch = self.run(repo, args, &[]).await?;
        if index_line(&patch) != Some(seen.as_bytes()) {
            return Err(match action {
                HunkAction::Stage => changed(path),
                HunkAction::Unstage => moved_on(),
            });
        }
        let Some(patch) = pick_hunk(&patch, line, action) else {
            return Err(Stop::Refused("No hunk here".into()));
        };

        // the diff runs clean filters, which take a while and can stage files themselves
        self.check(job).await?;
        let mut command = self.command(repo);
        command.args(["apply", "--cached", "--whitespace=nowarn"]);
        if action == HunkAction::Unstage {
            command.arg("-R");
        }
        command.arg("-");
        let started = job.started.take();
        job.finish(self, command, &patch, started).await?;

        let did = match action {
            HunkAction::Stage => "Staged",
            HunkAction::Unstage => "Unstaged",
        };
        Ok(format!("{did} a hunk of {}", file_name(path)))
    }

    async fn commit(&self, job: &mut Job<'_>, message: &str) -> Result<String, Stop> {
        let repo = job.repo.clone();
        let repo = &*repo;
        // before the check: what gets staged between the two shows in one of the comparisons
        let mut command = self.command(repo);
        command.kill_on_drop(false);
        let tree = self.run_command(command, repo, argv(&["write-tree"]), &[], None);
        let (tree, unfinished) = if self.host.is_some() {
            // one trip: what `unfinished` could miss, the guard of the write holds
            let (tree, checked, unfinished) =
                tokio::join!(tree, self.check(job), self.unfinished(repo));
            let tree = tree?;
            checked?;
            (tree, unfinished?)
        } else {
            let tree = tree.await?;
            self.check(job).await?;
            (tree, self.unfinished(repo).await?)
        };
        if let Some(what) = unfinished {
            return Err(Stop::Refused(unfinished_text(what)));
        }

        // on a server the new tree is read in the same script: an agent's next commit must not
        // look like a difference
        let program = if self.host.is_some() {
            Path::new("sh")
        } else {
            &self.program
        };
        let mut command = user_command(program, repo);
        if self.host.is_some() {
            command.args(["-c", COMMIT_THEN_TREE, "sh", "git"]);
        }
        command.args(["commit", "-q", "-F", "-"]);
        let started = job.started.take();
        let said = job
            .finish(self, command, message.as_bytes(), started)
            .await?;

        let committed = match &self.host {
            None => self
                .run(repo, argv(&["rev-parse", "HEAD^{tree}"]), &[])
                .await
                .ok(),
            Some(_) => Some(said).filter(|said| !said.is_empty()),
        };
        if committed.is_some_and(|committed| committed != tree) {
            return Ok("The commit differs from what was staged".into());
        }
        Ok(match self.status(repo).await.map(|status| status.staging) {
            Ok(Staging {
                branch: Some(branch),
                ..
            }) => format!("Committed to {branch}"),
            Ok(_) => "Committed without a branch".into(),
            Err(_) => "Committed".into(),
        })
    }

    async fn push(&self, job: &mut Job<'_>, to: &PushTo) -> Result<String, Stop> {
        let Some(branch) = self.check(job).await?.branch else {
            return Err(moved_on());
        };
        let mut command = self.remote_command(&job.repo).await?;
        command.args(["push", "--porcelain"]);
        if to.upstream.is_none() {
            command.arg("-u");
        }
        let refspec = format!("refs/heads/{branch}:refs/heads/{branch}");
        command.args(["--", &to.remote, &refspec]);
        let started = job.started.take();
        job.finish(self, command, &[], started).await?;

        Ok(format!("Pushed to {}/{branch}", to.remote))
    }

    pub(crate) async fn remote_command(&self, repo: &Path) -> Result<Command, String> {
        // a server's ssh is its user's own: nothing of this computer's is read for it
        if self.host.is_some() {
            let mut command = user_command(&self.program, repo);
            command.env("LC_ALL", "C");
            return Ok(command);
        }
        let command = user_command(&self.program, repo);
        let args = argv(&["config", "--get", "core.sshCommand"]);
        let config = self.run_command(command, repo, args, &[1], None).await?;
        let config = String::from_utf8_lossy(&config);
        let config = Some(config.trim_end()).filter(|config| !config.is_empty());

        let mut command = user_command(&self.program, repo);
        command.env("LC_ALL", "C");
        let env_command = env::var("GIT_SSH_COMMAND").ok();
        let git_ssh = env::var("GIT_SSH").ok();
        if let Some(ssh) = batch_ssh(env_command.as_deref(), config, git_ssh.as_deref()) {
            command.env("GIT_SSH_COMMAND", ssh);
        }
        Ok(command)
    }

    pub(crate) async fn push_to(&self, repo: &Path, staging: &Staging) -> Option<PushTo> {
        let branch = staging.branch.as_deref()?;
        let local = format!("refs/heads/{branch}");
        let format = "--format=%(push:remotename)%00%(upstream:remotename)%00%(upstream)";
        let (config, remotes) = tokio::join!(
            self.run(repo, argv(&["for-each-ref", format, &local]), &[]),
            self.run(repo, argv(&["remote"]), &[]),
        );
        let config = config.ok()?;
        let config = String::from_utf8_lossy(&config);
        let mut fields = config.trim_end_matches('\n').split('\0');
        let (push, tracked, upstream) = (fields.next()?, fields.next()?, fields.next()?);

        let remotes = remotes.ok()?;
        let remotes = String::from_utf8_lossy(&remotes);
        let remotes: Vec<&str> = remotes.lines().collect();
        let find = |name: &str| remotes.iter().copied().find(|remote| *remote == name);
        let configured = [push, tracked]
            .into_iter()
            .find(|name| !name.is_empty() && *name != ".");
        let remote = match configured {
            // a configured remote that isn't there is never swapped for another one
            Some(configured) => find(configured)?,
            None => find("origin").or(match remotes[..] {
                [only] => Some(only),
                _ => None,
            })?,
        };

        let tracking = format!("refs/remotes/{remote}/{branch}");
        let count = self
            .run(
                repo,
                argv(&["rev-list", "--count", &local, "--not", &tracking, "--"]),
                &[],
            )
            .await;
        if count.is_ok_and(|count| count.trim_ascii() == b"0") {
            return None;
        }
        Some(PushTo {
            remote: remote.into(),
            upstream: (!upstream.is_empty()).then(|| upstream.into()),
        })
    }

    pub(crate) async fn unfinished(&self, repo: &Path) -> Result<Option<&'static str>, String> {
        let states = [
            ("MERGE_HEAD", "merge"),
            ("CHERRY_PICK_HEAD", "cherry-pick"),
            ("REVERT_HEAD", "revert"),
            ("rebase-merge", "rebase"),
            ("rebase-apply", "rebase"),
        ];
        let mut args = argv(&["rev-parse"]);
        for (file, _) in states {
            args.extend(argv(&["--git-path", file]));
        }
        let stdout = self.run(repo, args, &[]).await?;
        let listed: Vec<(PathBuf, &'static str)> = stdout
            .split(|&byte| byte == b'\n')
            .zip(states)
            .map(|(path, (_, what))| (bytes_path(path), what))
            .collect();

        let Some(host) = &self.host else {
            let found = listed.iter().find(|(path, _)| repo.join(path).exists());
            return Ok(found.map(|&(_, what)| what));
        };
        let paths: Vec<PathBuf> = listed.iter().map(|(path, _)| path.clone()).collect();
        let script = r#"for p; do if [ -e "$p" ]; then printf 1; else printf 0; fi; done"#;
        let exist = host.shell(repo, script, &paths, &[], None).await?;
        let found = listed.iter().zip(exist).find(|&(_, exists)| exists == b'1');
        Ok(found.map(|(&(_, what), _)| what))
    }

    async fn line(&self, repo: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
        let mut stdout = self.run(repo, argv(args), &[]).await?;
        stdout.pop_if(|byte| *byte == b'\n');
        Ok(stdout)
    }
}

impl Job<'_> {
    // Ok: what a write on a server said beside git's output; empty here
    async fn finish(
        &mut self,
        cli: &Cli,
        command: Command,
        input: &[u8],
        started: Option<oneshot::Sender<()>>,
    ) -> Result<Vec<u8>, Stop> {
        let writes = started.is_some();
        let (status, output, said) = match &cli.host {
            None => {
                let (status, output) = exec(command, self.dir, input, started).await?;
                (Exit::Local(status), output, Vec::new())
            }
            Some(host) => {
                let answer = self.send(host, command, input, started).await?;
                (Exit::Server(answer.code), answer.stdout, answer.stderr)
            }
        };
        if writes {
            self.code = status.code();
        }
        if status.success() {
            return Ok(said);
        }
        Err(Stop::Git {
            reason: failure(&output, status),
            output: plain_output(&output),
        })
    }

    // one script that runs git only if the token is still that of the last check
    async fn send(
        &self,
        host: &Arc<Queue>,
        command: Command,
        input: &[u8],
        started: Option<oneshot::Sender<()>>,
    ) -> Result<Answer, Stop> {
        let program = command.as_std().get_program();
        let argv = iter::once(program).chain(command.as_std().get_args());
        let env = set_variables(&command);
        let mut call = Call::new(&self.repo, argv, env, Some(input))?;
        call.keep = self.users_own;
        call.write = Some(Write {
            guard: Some(self.token.clone()),
            started,
        });

        match host.write(call).await {
            Ok(answer) if answer.code == MOVED_CODE => Err(moved_on()),
            Ok(answer) => Ok(answer),
            Err(WriteFailure::NotRun(text)) => Err(Stop::Refused(text)),
            Err(WriteFailure::Unknown(_)) => Err(Stop::Refused(format!(
                "{OFFLINE}{}: the connection was lost. Look whether it went through before you try again",
                host.name()
            ))),
        }
    }
}

// the hooks of commit and push inherit this environment, and would inherit any `-c` option too
fn user_command(program: &Path, repo: &Path) -> Command {
    let mut command = spawn::command(program);
    command.current_dir(repo).env("GIT_TERMINAL_PROMPT", "0");
    for name in USER_UNSET {
        command.env_remove(name);
    }
    // on a server the script looks for `.git`
    if !is_remote(repo) {
        set_ceiling(&mut command, repo);
    }
    command
}

// output goes to a file: a pipe kills a hook that outlives rever, and hangs on a process it leaves
pub(crate) async fn exec(
    mut command: Command,
    dir: &Path,
    input: &[u8],
    started: Option<oneshot::Sender<()>>,
) -> io::Result<(ExitStatus, Vec<u8>)> {
    let mut stdin = tempfile_in(dir)?;
    stdin.write_all(input)?;
    stdin.rewind()?;
    let mut output = tempfile_in(dir)?;
    command
        .stdin(stdin)
        .stdout(output.try_clone()?)
        .stderr(output.try_clone()?)
        .kill_on_drop(false);
    let mut child = command.spawn()?;
    if let Some(started) = started {
        started.send(()).ok();
    }
    let status = child.wait().await?;

    let end = output.seek(SeekFrom::End(0))?;
    output.seek(SeekFrom::Start(end.saturating_sub(OUTPUT_TAIL)))?;
    let mut tail = Vec::new();
    output.take(OUTPUT_TAIL).read_to_end(&mut tail)?;
    Ok((status, tail))
}

fn moved_on() -> Stop {
    Stop::Refused(moved_on_text().into())
}

fn changed(path: &str) -> Stop {
    Stop::Refused(format!(
        "{} changed since you read it, so nothing was staged",
        file_name(path)
    ))
}

fn lock_left(output: &str) -> Option<String> {
    let (_, rest) = output.split_once("Unable to create '")?;
    let (path, _) = rest.split_once("': File exists")?;
    Some(format!(
        "Another git command is running here, or a crashed one left {path} behind"
    ))
}

pub(crate) fn host_key_failure(output: &str, then: &str) -> Option<String> {
    // ssh reports a changed key as a failed verification too
    if output.contains("REMOTE HOST IDENTIFICATION HAS CHANGED") {
        Some("This server's ssh key has changed. Find out why before you connect again".into())
    } else if output.contains("Host key verification failed") {
        Some(format!(
            "This server's ssh key isn't trusted yet. Connect once with ssh in a terminal, then {then}"
        ))
    } else {
        None
    }
}

// host: the server whose terminal it is
fn push_failure(output: &str, remote: &str, branch: &str, host: Option<&str>) -> String {
    let on = host.map(|host| format!(" on {host}")).unwrap_or_default();
    let refused = output
        .lines()
        .find_map(|line| line.strip_prefix("!\t")?.split('\t').nth(1));
    if let Some(summary) = refused {
        let reason = summary
            .split_once(" (")
            .and_then(|(_, rest)| rest.strip_suffix(')'))
            .unwrap_or(summary);
        return if summary.starts_with("[rejected]")
            && matches!(reason, "fetch first" | "non-fast-forward")
        {
            format!(
                "{remote}/{branch} has commits that yours doesn't. Pull them, or force push from a terminal if you rewrote yours"
            )
        } else {
            format!("{remote} refused {branch}: {reason}")
        };
    }
    let says = |sign: &str| output.contains(sign);
    if let Some(text) = host_key_failure(output, "push") {
        text.replace("a terminal", &format!("a terminal{on}"))
    } else if says("Permission denied (")
        || says("could not read Username")
        || says("could not read Password")
        || says("Authentication failed")
    {
        format!(
            "rever can't ask for a password. Push once from a terminal{on}, or set up ssh-agent or a credential helper"
        )
    } else {
        "Push failed".into()
    }
}
