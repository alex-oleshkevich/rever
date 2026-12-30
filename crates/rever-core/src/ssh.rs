use std::{
    collections::HashMap,
    ffi::{OsStr, OsString},
    fs::{self, File},
    io::{self, Read as _},
    mem,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
#[cfg(unix)]
use std::{fs::Permissions, os::unix::fs::PermissionsExt};

use rever_model::{OFFLINE, Source, display_lines, read_remote};
use tempfile::Builder;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::{Child, Command},
    select,
    sync::{Mutex as AsyncMutex, oneshot},
    task::JoinSet,
    time::{sleep, timeout},
    try_join,
};
use tracing::debug;

use crate::{
    git::{ERROR_LIMIT, Exit, STDERR_LIMIT, failure, read_limited},
    spawn,
    staging::{OUTPUT_TAIL, USER_UNSET},
};

const HOSTS_LIMIT: usize = 50;
const CONFIG_LIMIT: u64 = 1_048_576;
const GATHER: Duration = Duration::from_millis(2);
const MARK_WAIT: Duration = Duration::from_secs(60);
const ASK_WAIT: Duration = Duration::from_secs(5);
const STDERR_WAIT: Duration = Duration::from_secs(1);
const END_WAIT: Duration = Duration::from_secs(1);
const MARK_LENGTH: usize = 32;
const PARALLEL: usize = 8;
const NOISE_LIMIT: usize = 1_048_576;
const ANSWER_LIMIT: u64 = 1_073_741_824;
// a line of the table is a number and a short file name
const TABLE_LINE_LIMIT: usize = 256;
const READ_CHUNK: usize = 65536;
const SOCKET_LIMIT: usize = if cfg!(target_os = "macos") { 86 } else { 90 };
// what `%C` becomes
const SOCKET_NAME_LENGTH: usize = 40;
// the guard of a write found another index, branch or HEAD than the check before it
pub(crate) const MOVED_CODE: i32 = 96;
const FULL_CODE: i32 = 97;
const GONE_CODE: i32 = 98;
const SSH_CODE: i32 = 255;
// nothing else of this computer's environment can reach a server, a token above all
const VARIABLES: [&str; 6] = [
    "LC_ALL",
    "GIT_OPTIONAL_LOCKS",
    "GIT_TERMINAL_PROMPT",
    "GIT_NO_LAZY_FETCH",
    "GIT_ATTR_SOURCE",
    "GIT_ATTR_NOSYSTEM",
];
const UNSET_GIT: &str = r"unset $(env | sed -n 's/^\(GIT_[A-Za-z0-9_]*\)=.*/\1/p')";
// a broken repository must fail, not show the changes of the one around it
const CEILING: &str = r#"[ -e .git ] && export GIT_CEILING_DIRECTORIES="$(dirname "$PWD")""#;
// HEAD, the branch, what is unfinished and the index, not the files: an edit doesn't stop a commit
pub(crate) const TOKEN: &str = r#"g() { git -c core.fsmonitor=false "$@"; }
{ g rev-parse -q --verify HEAD; g symbolic-ref -q HEAD; for r in MERGE_HEAD CHERRY_PICK_HEAD REVERT_HEAD; do g rev-parse -q --verify $r; done; g ls-files -s -z; } | g hash-object --stdin"#;

#[derive(Clone, Debug)]
pub struct SshConfig {
    // how long a call waits for others to go out with it
    pub gather: Duration,
    // until a server's first line of an answer; after it, `ServerAlive` finds a dead link
    pub mark_wait: Duration,
    pub runtime_dir: Option<PathBuf>,
}

impl Default for SshConfig {
    fn default() -> SshConfig {
        SshConfig {
            gather: GATHER,
            mark_wait: MARK_WAIT,
            runtime_dir: None,
        }
    }
}

#[derive(Clone)]
pub(crate) struct Hosts(Arc<Shared>);

struct Shared {
    search_path: Option<OsString>,
    // for rever's own sockets; None: no sharing on Windows, or the path would be too long
    socket_folder: Option<String>,
    gather: Duration,
    mark_wait: Duration,
    hosts: Mutex<HashMap<Arc<str>, Arc<Host>>>,
}

struct Host {
    // `[user@]name[:port]`, as in the address
    name: Arc<str>,
    // `[user@]name`, an IPv6 address without its brackets
    destination: String,
    port: Option<String>,
    link: AsyncMutex<Option<Arc<Link>>>,
    own_socket: AtomicBool,
    git_version: Mutex<Option<GitVersion>>,
    home: Mutex<Option<Arc<str>>>,
}

// the numbers, and the server's own words for a text
type GitVersion = ((u32, u32), Arc<str>);

// what `ssh -G` said about a host, and how to share a connection to it
struct Link {
    options: Vec<OsString>,
    hostname: String,
    port: String,
}

// the calls of one job: they share a fate and a cancel
pub(crate) struct Queue {
    hosts: Hosts,
    host: Arc<Host>,
    waiting: Mutex<Vec<(Call, Reply)>>,
}

type Reply = oneshot::Sender<Result<Answer, String>>;

pub(crate) struct Call {
    folder: String,
    env: Vec<(&'static str, Vec<u8>)>,
    argv: Vec<Vec<u8>>,
    input: Option<Vec<u8>>,
    // the server's own GIT_* stay, but for USER_UNSET: for what needs the user's access or config
    pub(crate) keep: bool,
    // a batch with a write holds only that call
    pub(crate) write: Option<Write>,
}

pub(crate) struct Write {
    // Some: the token of the last check, which must still hold
    pub(crate) guard: Option<String>,
    pub(crate) started: Option<oneshot::Sender<()>>,
}

pub(crate) enum WriteFailure {
    NotRun(String),
    // the script was on its way: nothing says whether git ran
    Unknown(String),
}

// kill_on_drop can't change after the spawn: a write that hasn't started must not start after rever
// quit, one that has keeps its ssh, and with it a forwarded agent
struct Ssh {
    child: Child,
    kill: bool,
}

impl Drop for Ssh {
    fn drop(&mut self) {
        if self.kill {
            self.child.start_kill().ok();
        }
    }
}

pub(crate) struct Answer {
    pub(crate) code: i32,
    pub(crate) stdout: Vec<u8>,
    pub(crate) stderr: Vec<u8>,
}

struct Table {
    codes: Vec<i32>,
    // stdout and stderr of each call
    lengths: Vec<u64>,
    end: usize,
}

enum Broken {
    Silent,
    Noisy,
    Unreadable,
    // ssh ended without the whole answer; `stdout` is what came before or after the start mark
    Ended {
        marked: bool,
        code: Option<i32>,
        stdout: Vec<u8>,
        stderr: Vec<u8>,
    },
}

impl Hosts {
    pub(crate) fn new(search_path: Option<OsString>, state_dir: &Path, config: SshConfig) -> Hosts {
        let folder = config
            .runtime_dir
            .map_or_else(|| state_dir.join("ssh"), |dir| dir.join("rever-ssh"));
        let fits = folder.as_os_str().len() + 1 + SOCKET_NAME_LENGTH <= SOCKET_LIMIT;
        Hosts(Arc::new(Shared {
            search_path,
            socket_folder: (cfg!(unix) && fits)
                .then(|| folder.into_os_string().into_string().ok())
                .flatten(),
            gather: config.gather,
            mark_wait: config.mark_wait,
            hosts: Mutex::default(),
        }))
    }

    pub(crate) fn queue(&self, name: &Arc<str>) -> Arc<Queue> {
        let host = locked(&self.0.hosts)
            .entry(name.clone())
            .or_insert_with(|| Arc::new(Host::new(name.clone())))
            .clone();
        Arc::new(Queue {
            hosts: self.clone(),
            host,
            waiting: Mutex::default(),
        })
    }

    // no new sessions on rever's own connections; each leaves after its last one
    pub(crate) async fn stop(&self) {
        let used: Vec<Arc<Host>> = locked(&self.0.hosts)
            .values()
            .filter(|host| host.own_socket.load(Ordering::Relaxed))
            .cloned()
            .collect();
        if used.is_empty() {
            return;
        }
        let (Ok(ssh), Some(folder)) = (self.ssh(), &self.0.socket_folder) else {
            return;
        };

        let mut stops = JoinSet::new();
        for host in used {
            let mut command = ssh_command(&ssh);
            command.args(["-o", &own_path(folder), "-O", "stop"]);
            host.add_destination(&mut command);
            stops.spawn(ask(command));
        }
        stops.join_all().await;
    }

    fn ssh(&self) -> Result<PathBuf, String> {
        which::which_in_global("ssh", self.0.search_path.as_ref())
            .ok()
            .and_then(|mut found| found.next())
            .ok_or_else(|| "No ssh found on PATH".into())
    }

    async fn send(
        &self,
        host: &Host,
        calls: &[Call],
        start: Option<oneshot::Sender<()>>,
    ) -> Result<Vec<Answer>, WriteFailure> {
        let started = Instant::now();
        let ssh = self.ssh().map_err(WriteFailure::NotRun)?;
        let link = self.link(&ssh, host).await;
        let mark = random_name().map_err(|error| WriteFailure::NotRun(format!("git: {error}")))?;
        let script = script(calls, &mark);
        let write = calls.iter().any(|call| call.write.is_some());

        let mut command = ssh_command(&ssh);
        command.args([
            "-T",
            "-x",
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=10",
            "-o",
            "ServerAliveInterval=15",
            "-o",
            "ServerAliveCountMax=3",
            "-o",
            "RemoteCommand=none",
            "-o",
            "ClearAllForwardings=yes",
            "-o",
            "Compression=yes",
        ]);
        if let Some(port) = &host.port {
            command.args(["-p", port]);
        }
        command
            .args(&link.options)
            .args(["--", &host.destination, "sh", "-s"])
            .stdin(Stdio::piped())
            .kill_on_drop(!write);
        // Debian's ssh sends LC_* on, and a commit's hooks would get it
        if calls.iter().any(|call| call.keep) {
            command.env_remove("LC_ALL");
        }
        let child = command.spawn().map_err(|error| {
            WriteFailure::NotRun(format!("Couldn't run {}: {error}", ssh.display()))
        })?;
        let child = Ssh { child, kill: write };
        let answered = exchange(child, &script, &mark, calls.len(), self.0.mark_wait, start).await;

        debug!(
            host = &*host.name,
            calls = calls.len(),
            bytes = answered.as_ref().map_or(0, |answers| {
                answers
                    .iter()
                    .map(|answer| answer.stdout.len() + answer.stderr.len())
                    .sum::<usize>()
            }),
            failed = answered.is_err(),
            elapsed_ms = started.elapsed().as_millis() as u64,
            "ssh batch"
        );

        match answered {
            Ok(answers) => Ok(answers),
            Err(broken) => {
                // the next call asks again: the user may have opened a connection meanwhile
                *host.link.lock().await = None;
                // ssh refused to connect, or the script ended itself before its calls
                let nothing_ran = match &broken {
                    Broken::Ended {
                        marked: false,
                        code: Some(SSH_CODE),
                        stderr,
                        ..
                    } => never_connected(stderr),
                    Broken::Ended { code, .. } => *code == Some(FULL_CODE),
                    Broken::Silent | Broken::Noisy | Broken::Unreadable => false,
                };
                let text = explain(broken, host, &link, &self.0);
                Err(if nothing_ran {
                    WriteFailure::NotRun(text)
                } else {
                    WriteFailure::Unknown(text)
                })
            }
        }
    }

    async fn link(&self, ssh: &Path, host: &Host) -> Arc<Link> {
        let mut link = host.link.lock().await;
        if let Some(link) = &*link {
            return link.clone();
        }

        let mut resolve = ssh_command(ssh);
        resolve.arg("-G");
        host.add_destination(&mut resolve);
        let config = ask(resolve).await.unwrap_or_default();
        let value = |key: &str| {
            config
                .lines()
                .find_map(|line| line.strip_prefix(key)?.strip_prefix(' '))
        };

        let theirs = value("controlpath").filter(|&path| path != "none");
        let name = host.destination.rsplit('@').next().unwrap_or_default();
        let found = Arc::new(Link {
            options: self.sharing(ssh, host, theirs).await,
            hostname: value("hostname").unwrap_or(name).to_string(),
            port: value("port")
                .or(host.port.as_deref())
                .unwrap_or("22")
                .to_string(),
        });
        *link = Some(found.clone());
        found
    }

    async fn sharing(&self, ssh: &Path, host: &Host, theirs: Option<&str>) -> Vec<OsString> {
        // a `ControlMaster auto` of the user's would make rever the master of their socket
        let alone = options(&["-o", "ControlPath=none"]);
        if cfg!(not(unix)) {
            return alone;
        }

        // never the master of the user's socket: ending it would end their sessions
        if let Some(path) = theirs {
            let path = format!("ControlPath=\"{}\"", path.replace('%', "%%"));
            let mut check = ssh_command(ssh);
            check.args(["-o", &path, "-O", "check"]);
            host.add_destination(&mut check);
            if ask(check).await.is_some() {
                debug!(host = &*host.name, "ssh connection of the user joined");
                return options(&["-o", "ControlMaster=no", "-o", &path]);
            }
        }

        let Some(folder) = &self.0.socket_folder else {
            return alone;
        };
        if let Err(error) = private_folder(Path::new(folder)) {
            debug!(error = %error, "no folder for ssh sockets");
            return alone;
        }
        host.own_socket.store(true, Ordering::Relaxed);
        options(&[
            "-o",
            "ControlMaster=auto",
            "-o",
            "ControlPersist=10m",
            "-o",
            &own_path(folder),
        ])
    }
}

impl Host {
    fn new(name: Arc<str>) -> Host {
        let (user, host) = name.split_at(name.find('@').map_or(0, |at| at + 1));
        let (host, port) = match host.strip_prefix('[').and_then(|rest| rest.split_once(']')) {
            Some((address, rest)) => (address, rest.strip_prefix(':')),
            None => host
                .split_once(':')
                .map_or((host, None), |(host, port)| (host, Some(port))),
        };
        Host {
            destination: format!("{user}{host}"),
            port: port.map(str::to_string),
            link: AsyncMutex::default(),
            own_socket: AtomicBool::new(false),
            git_version: Mutex::default(),
            home: Mutex::default(),
            name,
        }
    }

    fn add_destination(&self, command: &mut Command) {
        if let Some(port) = &self.port {
            command.args(["-p", port]);
        }
        command.args(["--", &self.destination]);
    }
}

impl Queue {
    pub(crate) fn name(&self) -> &str {
        &self.host.name
    }

    // None: the server's git wasn't asked yet
    pub(crate) fn git_version(&self) -> Option<GitVersion> {
        locked(&self.host.git_version).clone()
    }

    pub(crate) fn set_git_version(&self, number: (u32, u32), found: String) {
        *locked(&self.host.git_version) = Some((number, found.into()));
    }

    // `[user@]name` as ssh gets it, and the port of the address
    pub(crate) fn destination(&self) -> (&str, Option<&str>) {
        (&self.host.destination, self.host.port.as_deref())
    }

    // None: the server wasn't asked yet
    pub(crate) fn home(&self) -> Option<Arc<str>> {
        locked(&self.host.home).clone()
    }

    pub(crate) fn set_home(&self, home: &str) {
        *locked(&self.host.home) = Some(home.into());
    }

    // goes out with whatever else waits, as one script
    pub(crate) async fn answer(self: &Arc<Self>, call: Call) -> Result<Answer, String> {
        // a script unsets the server's GIT_* for all of its calls or for none
        if call.keep {
            let answer = self.write(call).await;
            return answer
                .map_err(|(WriteFailure::NotRun(text) | WriteFailure::Unknown(text))| text);
        }
        let (reply, answered) = oneshot::channel();
        let first = {
            let mut waiting = locked(&self.waiting);
            waiting.push((call, reply));
            waiting.len() == 1
        };
        // on its own: the cancel of the first caller must not end what others wait for
        if first {
            tokio::spawn(self.clone().send_waiting());
        }
        answered
            .await
            .unwrap_or_else(|_| Err("git: the call to the server was lost".into()))
    }

    // alone, at once and never twice
    pub(crate) async fn write(self: &Arc<Self>, mut call: Call) -> Result<Answer, WriteFailure> {
        let started = call.write.as_mut().and_then(|write| write.started.take());
        let mut answers = self.hosts.send(&self.host, &[call], started).await?;
        match answers.pop() {
            Some(answer) if answer.code != GONE_CODE => Ok(answer),
            Some(_) => Err(WriteFailure::NotRun("The folder doesn't exist".into())),
            None => Err(WriteFailure::Unknown("git: no answer".into())),
        }
    }

    pub(crate) async fn shell(
        self: &Arc<Self>,
        cwd: &Path,
        script: &str,
        args: &[PathBuf],
        env: &[(&OsStr, &OsStr)],
        input: Option<&[u8]>,
    ) -> Result<Vec<u8>, String> {
        let argv = ["sh", "-c", script, "sh"]
            .into_iter()
            .map(OsStr::new)
            .chain(args.iter().map(|arg| arg.as_os_str()));
        let call = Call::new(cwd, argv, env.iter().copied(), input)?;
        let answer = self.answer(call).await?;
        if answer.code != 0 {
            return Err(failure(&answer.stderr, Exit::Server(answer.code)));
        }
        Ok(answer.stdout)
    }

    async fn send_waiting(self: Arc<Self>) {
        sleep(self.hosts.0.gather).await;
        let (calls, mut replies): (Vec<Call>, Vec<Reply>) =
            mem::take(&mut *locked(&self.waiting)).into_iter().unzip();

        // dropping the send ends its ssh
        let sent = select! {
            biased;
            () = unwanted(&mut replies) => return,
            sent = self.hosts.send(&self.host, &calls, None) => sent,
        };

        match sent {
            Ok(answers) => {
                for (reply, answer) in replies.into_iter().zip(answers) {
                    let answer = if answer.code == GONE_CODE {
                        Err("The folder doesn't exist".to_string())
                    } else {
                        Ok(answer)
                    };
                    reply.send(answer).ok();
                }
            }
            Err(WriteFailure::NotRun(text) | WriteFailure::Unknown(text)) => {
                for reply in replies {
                    reply.send(Err(text.clone())).ok();
                }
            }
        }
    }
}

impl Call {
    pub(crate) fn new<'a>(
        cwd: &Path,
        argv: impl IntoIterator<Item = &'a OsStr>,
        env: impl IntoIterator<Item = (&'a OsStr, &'a OsStr)>,
        input: Option<&[u8]>,
    ) -> Result<Call, String> {
        let Some(Source::Ssh { path, .. }) = Source::from_address(cwd) else {
            return Err("git: not a folder of a server".into());
        };

        let mut variables = Vec::new();
        for (name, value) in env {
            let Some(name) = VARIABLES.into_iter().find(|&known| name == known) else {
                let name = name.to_string_lossy();
                return Err(format!("git: {name} can't be set on a server"));
            };
            variables.push((name, value.as_encoded_bytes().to_vec()));
        }

        let call = Call {
            folder: path.to_string(),
            env: variables,
            argv: argv
                .into_iter()
                .map(|arg| arg.as_encoded_bytes().to_vec())
                .collect(),
            input: input.map(<[u8]>::to_vec),
            keep: false,
            write: None,
        };
        // no shell word can hold one
        let mut words = call.argv.iter().chain(call.env.iter().map(|(_, v)| v));
        if call.folder.contains('\0') || words.any(|word| word.contains(&0)) {
            return Err("git: a NUL byte can't be sent to a server".into());
        }
        Ok(call)
    }
}

async fn unwanted(replies: &mut [Reply]) {
    for reply in replies {
        reply.closed().await;
    }
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn ssh_command(program: &Path) -> Command {
    let mut command = spawn::command(program);
    // a jump host's own ssh gets no BatchMode, and would ask on a terminal or in a window
    command
        .env("LC_ALL", "C")
        .env("SSH_ASKPASS_REQUIRE", "never");
    command
}

// an `ssh` that only looks at this computer; None: it failed
async fn ask(mut command: Command) -> Option<String> {
    let output = timeout(ASK_WAIT, async {
        command.spawn()?.wait_with_output().await
    })
    .await
    .ok()?
    .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

fn options(args: &[&str]) -> Vec<OsString> {
    args.iter().map(OsString::from).collect()
}

// quoted for ssh's own parser, which also expands `%`
fn own_path(folder: &str) -> String {
    format!("ControlPath=\"{}/%C\"", folder.replace('%', "%%"))
}

pub(crate) fn private_folder(folder: &Path) -> io::Result<()> {
    fs::create_dir_all(folder)?;
    #[cfg(unix)]
    fs::set_permissions(folder, Permissions::from_mode(0o700))?;
    Ok(())
}

// nothing is made: only the random part of the name is used
pub(crate) fn random_name() -> io::Result<String> {
    let name = Builder::new()
        .prefix("")
        .rand_bytes(MARK_LENGTH)
        .disable_cleanup(true)
        .make(|_| Ok(()))?;
    let name = name.path().file_name().unwrap_or_default();
    Ok(name.to_string_lossy().into_owned())
}

fn script(calls: &[Call], mark: &str) -> Vec<u8> {
    // all of it in braces: a script that is cut off is a syntax error, and none of it runs
    let mut script = format!(
        r#"{{
printf '\n%s\n' '{mark}' || exit
d=$(mktemp -d) || {{ printf 'full\n'; exit {FULL_CODE}; }}
trap 'rm -rf -- "$d"' EXIT
trap 'exit 1' HUP INT TERM PIPE
"#
    )
    .into_bytes();
    if !calls.iter().any(|call| call.keep) {
        script.extend_from_slice(format!("{UNSET_GIT}\n").as_bytes());
    }

    for (at, call) in calls.iter().enumerate() {
        if let Some(input) = &call.input {
            script.extend_from_slice(b"printf '");
            script.extend(printed(input));
            script.extend_from_slice(format!("' >\"$d/{at}.i\" || exit {FULL_CODE}\n").as_bytes());
        }
    }

    for (at, call) in calls.iter().enumerate() {
        // a write stays in front: a signal to the script waits for git to end
        let open: &[u8] = match call.write {
            Some(_) => b"( cd ",
            None => b"{ ( cd ",
        };
        script.extend_from_slice(open);
        script.extend(folder_word(&call.folder));
        script.extend_from_slice(format!(" 2>/dev/null || exit {GONE_CODE}\n").as_bytes());
        if let Some(guard) = call.write.as_ref().and_then(|write| write.guard.as_ref()) {
            // the token as the check made it, without any GIT_* of the server
            script.extend_from_slice(
                format!("[ \"$({UNSET_GIT}\n{CEILING}\n{TOKEN})\" = ").as_bytes(),
            );
            script.extend(quoted(guard.as_bytes()));
            script.extend_from_slice(format!(" ] || exit {MOVED_CODE}\n").as_bytes());
        }
        if call.keep {
            let names = USER_UNSET.join(" ");
            script.extend_from_slice(format!("unset {names}\n").as_bytes());
        }
        if !call.env.is_empty() {
            script.extend_from_slice(b"export");
            for (name, value) in &call.env {
                script.extend_from_slice(format!(" {name}=").as_bytes());
                script.extend(quoted(value));
            }
            script.push(b'\n');
        }
        script.extend_from_slice(format!("{CEILING}\nexec").as_bytes());
        for arg in &call.argv {
            script.push(b' ');
            script.extend(quoted(arg));
        }
        let input = match call.input {
            Some(_) => format!("\"$d/{at}.i\""),
            None => "/dev/null".into(),
        };
        let end = if call.write.is_some() {
            // one file for both outputs, and a copy of its end to send: a process that a hook
            // left may still print. fd 3 is what a commit says beside git's output
            format!(
                r#" ) <{input} >"$d/{at}.a" 2>&1 3>"$d/{at}.e"; echo $? >"$d/{at}.c"
tail -c {OUTPUT_TAIL} "$d/{at}.a" | head -c {OUTPUT_TAIL} >"$d/{at}.o"
"#
            )
        } else {
            format!(" ) <{input} >\"$d/{at}.o\" 2>\"$d/{at}.e\"; echo $? >\"$d/{at}.c\"; }} &\n")
        };
        script.extend_from_slice(end.as_bytes());
        if at % PARALLEL == PARALLEL - 1 {
            script.extend_from_slice(b"wait\n");
        }
    }

    // one `wc` and one `cat` for all: a process per file would cost more than git does
    let codes: String = (0..calls.len()).map(|at| format!(" {at}.c")).collect();
    let bodies: String = (0..calls.len())
        .map(|at| format!(" {at}.o {at}.e"))
        .collect();
    script.extend_from_slice(
        format!(
            "wait\ncd \"$d\" || exit\ncat{codes}\nwc -c{bodies}\ncat{bodies}\nprintf 'end%s\\n' '{mark}'\n}}\n"
        )
        .as_bytes(),
    );
    script
}

// the only way for text into the script
fn quoted(bytes: &[u8]) -> Vec<u8> {
    let mut quoted = vec![b'\''];
    for &byte in bytes {
        if byte == b'\'' {
            quoted.extend_from_slice(br"'\''");
        } else {
            quoted.push(byte);
        }
    }
    quoted.push(b'\'');
    quoted
}

fn folder_word(path: &str) -> Vec<u8> {
    let Some(rest) = path.strip_prefix('~') else {
        return quoted(path.as_bytes());
    };
    let mut word = br#""$HOME""#.to_vec();
    if let Some(rest) = rest.strip_prefix('/') {
        word.push(b'/');
        word.extend(quoted(rest.as_bytes()));
    }
    word
}

// a `printf` format that writes these bytes, NUL included
fn printed(input: &[u8]) -> Vec<u8> {
    let mut format = Vec::with_capacity(input.len());
    for (at, &byte) in input.iter().enumerate() {
        // a `-` in front would be read as an option of printf
        if byte.is_ascii_alphanumeric() || b"/._".contains(&byte) || (byte == b'-' && at > 0) {
            format.push(byte);
        } else {
            format.extend_from_slice(format!("\\{byte:03o}").as_bytes());
        }
    }
    format
}

async fn exchange(
    mut ssh: Ssh,
    script: &[u8],
    mark: &str,
    calls: usize,
    mark_wait: Duration,
    started: Option<oneshot::Sender<()>>,
) -> Result<Vec<Answer>, Broken> {
    let (Some(mut stdin), Some(stdout), Some(stderr)) = (
        ssh.child.stdin.take(),
        ssh.child.stdout.take(),
        ssh.child.stderr.take(),
    ) else {
        return Err(Broken::Unreadable);
    };
    // the server read the whole script before it printed the mark
    let kill = &mut ssh.kill;
    let on_mark = move || {
        *kill = false;
        if let Some(started) = started {
            started.send(()).ok();
        }
    };

    // read beside the answer, never waited for: an old ssh hands its stderr to the shared connection
    let mut errors = JoinSet::new();
    errors.spawn(read_limited(stderr, STDERR_LIMIT));

    let (_, (marked, received)) = try_join!(
        // the pipe closes with the block, so `sh` sees the end of its script
        async move {
            stdin.write_all(script).await.ok();
            Ok::<(), Broken>(())
        },
        receive(stdout, mark, calls, mark_wait, on_mark),
    )?;
    if marked && let Some(body) = received.strip_suffix(end_mark(mark).as_bytes()) {
        return answers(body, calls).ok_or(Broken::Unreadable);
    }

    let code = ssh.child.wait().await.ok().and_then(|status| status.code());
    let stderr = timeout(STDERR_WAIT, errors.join_next()).await;
    let stderr = stderr
        .ok()
        .flatten()
        .and_then(Result::ok)
        .unwrap_or_default();
    Err(Broken::Ended {
        marked,
        code,
        stdout: received,
        stderr,
    })
}

// (true, what came after the start mark), or (false, all that came)
async fn receive(
    mut stdout: impl AsyncRead + Unpin,
    mark: &str,
    calls: usize,
    mark_wait: Duration,
    on_mark: impl FnOnce(),
) -> Result<(bool, Vec<u8>), Broken> {
    let mut received = Vec::new();
    let start = format!("\n{mark}\n");
    let found = timeout(
        mark_wait,
        find(&mut stdout, start.as_bytes(), &mut received),
    )
    .await
    .map_err(|_| Broken::Silent)??;
    let Some(after) = found else {
        return Ok((false, received));
    };
    on_mark();
    received.drain(..after);

    // all bytes that the lengths announce, up to the end mark
    let mut announced = None;
    loop {
        // the lengths are judged before their bytes are read
        if announced.is_none() {
            match table(&received, calls) {
                Some(Some(table)) if total(&table.lengths) <= ANSWER_LIMIT => {
                    let bodies = total(&table.lengths) as usize;
                    announced = Some(table.end + bodies + end_mark(mark).len());
                }
                Some(_) => return Err(Broken::Unreadable),
                None if received.len() > TABLE_LINE_LIMIT * (3 * calls + 1) => {
                    return Err(Broken::Unreadable);
                }
                None => {}
            }
        }
        if received.len() as u64 > ANSWER_LIMIT + NOISE_LIMIT as u64 {
            return Err(Broken::Unreadable);
        }
        // what a login script left running can hold the connection open for good
        let whole = announced.is_some_and(|all| received.len() >= all);
        let wait = if whole { END_WAIT } else { Duration::MAX };
        if timeout(wait, read(&mut stdout, &mut received))
            .await
            .unwrap_or(0)
            == 0
        {
            return Ok((true, received));
        }
    }
}

fn end_mark(mark: &str) -> String {
    format!("end{mark}\n")
}

// where `mark` ends; None: the stream ended first
async fn find(
    stdout: &mut (impl AsyncRead + Unpin),
    mark: &[u8],
    received: &mut Vec<u8>,
) -> Result<Option<usize>, Broken> {
    loop {
        let from = received.len().saturating_sub(mark.len() - 1);
        if read(stdout, received).await == 0 {
            return Ok(None);
        }
        let at = received[from..]
            .windows(mark.len())
            .position(|window| window == mark)
            .map(|at| from + at);
        match at {
            Some(at) if at <= NOISE_LIMIT => return Ok(Some(at + mark.len())),
            None if received.len() <= NOISE_LIMIT + mark.len() => {}
            _ => return Err(Broken::Noisy),
        }
    }
}

// 0: the stream ended or broke
async fn read(stdout: &mut (impl AsyncRead + Unpin), received: &mut Vec<u8>) -> usize {
    received.reserve(READ_CHUNK);
    stdout.read_buf(received).await.unwrap_or(0)
}

// None: not all of its lines are here yet; Some(None): they aren't a table
fn table(answer: &[u8], calls: usize) -> Option<Option<Table>> {
    // an exit code per call, then `wc -c`: two lengths per call and their total
    let count = 3 * calls + 1;
    let lines: Vec<&[u8]> = answer
        .split_inclusive(|&byte| byte == b'\n')
        .filter(|line| line.ends_with(b"\n"))
        .take(count)
        .collect();
    if lines.len() < count {
        return None;
    }

    let end = lines.iter().map(|line| line.len()).sum();
    let numbers: Option<Vec<u64>> = lines
        .iter()
        .map(|line| {
            let line = str::from_utf8(line).ok()?;
            line.split_whitespace().next()?.parse().ok()
        })
        .collect();
    Some(numbers.and_then(|mut codes| {
        codes.pop();
        let lengths = codes.split_off(calls);
        let codes = codes.into_iter().map(|code| i32::try_from(code).ok());
        Some(Table {
            codes: codes.collect::<Option<_>>()?,
            lengths,
            end,
        })
    }))
}

fn total(lengths: &[u64]) -> u64 {
    lengths.iter().copied().fold(0, u64::saturating_add)
}

// `body` is all between the start mark and the end mark; None: the lengths don't add up to it
fn answers(body: &[u8], calls: usize) -> Option<Vec<Answer>> {
    let table = table(body, calls)??;
    let mut rest = &body[table.end..];
    let mut parts = Vec::with_capacity(table.lengths.len());
    for length in table.lengths {
        let (part, after) = rest.split_at_checked(usize::try_from(length).ok()?)?;
        parts.push(part);
        rest = after;
    }

    let outputs = parts.as_chunks::<2>().0;
    let answers = table.codes.into_iter().zip(outputs);
    rest.is_empty().then(|| {
        answers
            .map(|(code, [stdout, stderr])| Answer {
                code,
                stdout: stdout.to_vec(),
                stderr: stderr[..stderr.len().min(STDERR_LIMIT as usize)].to_vec(),
            })
            .collect()
    })
}

fn explain(broken: Broken, host: &Host, link: &Link, shared: &Shared) -> String {
    let name = &*host.name;
    match broken {
        Broken::Silent => {
            let seconds = shared.mark_wait.as_secs();
            format!("{OFFLINE}{name}: no answer in {seconds} s")
        }
        Broken::Noisy => format!("The login script of {name} prints too much"),
        Broken::Unreadable => format!("{name} sent an answer that rever can't read"),
        Broken::Ended {
            marked: true,
            code,
            stderr,
            ..
        } => {
            if code == Some(FULL_CODE) {
                let said = last_line(&stderr);
                format!("{name} can't make a temporary folder: {said}")
            } else {
                format!("{OFFLINE}{name}: the connection was lost")
            }
        }
        // ssh's own texts count only with its own exit code
        Broken::Ended {
            code: Some(SSH_CODE),
            stderr,
            ..
        } => ssh_failure(&stderr, host, link, shared.socket_folder.as_deref()),
        Broken::Ended { stdout, stderr, .. } => {
            let said = Some(last_line(&stderr))
                .filter(|said| !said.is_empty())
                .unwrap_or_else(|| last_line(&stdout));
            format!("{name} doesn't run commands: {said}")
        }
    }
}

// any other end may have carried the whole script; over a shared connection that broke, ssh says
// nothing at all
fn never_connected(stderr: &[u8]) -> bool {
    let output = String::from_utf8_lossy(stderr);
    [
        "Could not resolve hostname",
        "connect to host",
        "Host key verification failed",
        "Permission denied (",
        "Too many authentication failures",
    ]
    .into_iter()
    .any(|sign| output.contains(sign))
}

fn ssh_failure(stderr: &[u8], host: &Host, link: &Link, socket_folder: Option<&str>) -> String {
    let name = &*host.name;
    let output = String::from_utf8_lossy(stderr);
    let says = |sign: &str| output.contains(sign);
    let destination = &host.destination;
    let to = match &host.port {
        Some(port) => format!("-p {port} {destination}"),
        None => destination.clone(),
    };

    // ssh reports a changed key as a failed verification too
    if says("REMOTE HOST IDENTIFICATION HAS CHANGED") {
        let known = if link.port == "22" {
            link.hostname.clone()
        } else {
            format!("[{}]:{}", link.hostname, link.port)
        };
        let known = shlex::try_quote(&known).unwrap_or_default();
        return format!(
            "The host key of {name} has changed. Find out why before you connect again; if it is right, run ssh-keygen -R {known}"
        );
    }
    if says("Host key verification failed") {
        return format!(
            "The host key of {name} is unknown: connect once with ssh {to} in a terminal"
        );
    }

    if let Some((_, rest)) = output.split_once("Permission denied (") {
        let methods = rest.split(')').next().unwrap_or_default();
        if methods.split(',').any(|method| method == "publickey") {
            return format!("{name} refused your key: load it with ssh-add, then retry");
        }
        // a key was taken, or none counts here: only a session that is open already helps
        let Some(folder) = socket_folder else {
            return format!("{name} asks for a password or a code, which rever can't type");
        };
        let socket = format!("{folder}/%C");
        let socket = shlex::try_quote(&socket).unwrap_or_default();
        return format!(
            "{name} asks for a password or a code. Open a session that rever can use: ssh -fNM -S {socket} {to}"
        );
    }
    if says("Too many authentication failures") {
        return format!(
            "{name} refused too many keys: name the right one with IdentityFile and IdentitiesOnly in your ssh config"
        );
    }

    let network = [
        "Could not resolve hostname",
        "connect to host",
        "onnection closed",
        "closed by remote host",
        "onnection reset",
        "Broken pipe",
        "not responding",
        "timed out",
    ];
    let said = last_line(stderr);
    if said.is_empty() {
        format!("{OFFLINE}{name}: the connection was lost")
    } else if network.into_iter().any(says) {
        format!("{OFFLINE}{name}: {said}")
    } else {
        format!("Couldn't connect to {name}: {said}")
    }
}

// a server's words: one line, without control characters, of a length that can be shown
fn last_line(output: &[u8]) -> String {
    let text = display_lines(&String::from_utf8_lossy(output));
    let line = text.lines().rfind(|line| !line.trim().is_empty());
    line.unwrap_or_default()
        .trim()
        .chars()
        .take(ERROR_LIMIT)
        .collect()
}

// names only: nothing else of the user's config is kept or logged
pub(crate) fn config_hosts(home: &Path) -> Vec<Arc<str>> {
    let mut hosts = Vec::new();
    for (keyword, values) in config_entries(&home.join(".ssh").join("config")) {
        match keyword.as_str() {
            "host" => add_hosts(&mut hosts, &values),
            "include" => {
                let files = values.iter().flat_map(|pattern| included(home, pattern));
                for (keyword, values) in files.flat_map(|file| config_entries(&file)) {
                    if keyword == "host" {
                        add_hosts(&mut hosts, &values);
                    }
                }
            }
            _ => {}
        }
    }
    hosts
}

// keyword in lower case, then its values
fn config_entries(path: &Path) -> Vec<(String, Vec<String>)> {
    // a pipe would block the read
    if !fs::metadata(path).is_ok_and(|metadata| metadata.is_file()) {
        return Vec::new();
    }
    let mut bytes = Vec::new();
    let read =
        File::open(path).and_then(|file| file.take(CONFIG_LIMIT + 1).read_to_end(&mut bytes));
    if read.is_err() || bytes.len() as u64 > CONFIG_LIMIT {
        return Vec::new();
    }

    String::from_utf8_lossy(&bytes)
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            let (keyword, rest) = line.split_once(|c: char| c.is_whitespace() || c == '=')?;
            let rest = rest.trim_start();
            let values = rest
                .strip_prefix('=')
                .unwrap_or(rest)
                .split_whitespace()
                .take_while(|value| !value.starts_with('#'))
                .map(|value| value.trim_matches('"').to_string())
                .collect();
            Some((keyword.to_ascii_lowercase(), values))
        })
        .collect()
}

// what `Include` names, with one `*` in the last part
fn included(home: &Path, pattern: &str) -> Vec<PathBuf> {
    let path = match pattern.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None => home.join(".ssh").join(pattern),
    };
    let name = path.file_name().and_then(OsStr::to_str);
    let Some((prefix, suffix)) = name.and_then(|name| name.split_once('*')) else {
        return vec![path.clone()];
    };
    let Some(Ok(entries)) = path.parent().map(fs::read_dir) else {
        return Vec::new();
    };

    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .filter(|entry| {
            entry.file_name().to_str().is_some_and(|name| {
                // as a shell, `*` leaves hidden files out
                (!name.starts_with('.') || prefix.starts_with('.'))
                    && name
                        .strip_prefix(prefix)
                        .is_some_and(|rest| rest.ends_with(suffix))
            })
        })
        .map(|entry| entry.path())
        .collect();
    files.sort();
    files
}

fn add_hosts(hosts: &mut Vec<Arc<str>>, names: &[String]) {
    for name in names {
        // a name that rever would give to ssh as it is: never a pattern
        let usable = matches!(
            read_remote(&format!("{name}:~")),
            Some(Source::Ssh { host, .. }) if *host == **name
        );
        let listed = hosts.iter().any(|host| **host == **name);
        if usable && !listed && hosts.len() < HOSTS_LIMIT {
            hosts.push(name.as_str().into());
        }
    }
}
