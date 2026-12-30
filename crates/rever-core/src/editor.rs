use std::{
    ffi::{OsStr, OsString},
    io,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
};

use tracing::{info, warn};

use crate::{spawn, ssh::Queue};

// run in the folder of the address, which can start with `~`: the absolute path is the server's to
// say. The MR chooses where a link in its checkout points, maybe to a file of yours
const ON_SERVER: &str = r#"[ -e "$1" ] || { printf gone; exit; }
w=${HOME%/}/.local/state/rever/worktrees
w=$(cd "$w" 2>/dev/null && pwd -P) || w=/dev/null
case $(pwd -P)/$1 in "$w"/*)
  f=$(readlink -f -- "$1") || { printf out; exit; }
  case $f in "$w"/*) ;; *) printf out; exit ;; esac
esac
printf %s "$PWD/$1""#;

pub(crate) struct File {
    // apart, so that the address of a server is never joined
    pub(crate) repo: Arc<Path>,
    pub(crate) path: Arc<str>,
    // Some: both are there
    pub(crate) server: Option<Arc<Queue>>,
    pub(crate) checkouts_dir: PathBuf,
}

pub(crate) async fn open(
    file: File,
    line: u32,
    visual: Option<OsString>,
    editor: Option<OsString>,
    search_path: Option<OsString>,
) -> Result<(), String> {
    launch(&file, line, visual, editor, search_path)
        .await
        .inspect_err(|error| warn!(error = %error, "editor open failed"))
}

async fn launch(
    file: &File,
    line: u32,
    visual: Option<OsString>,
    editor: Option<OsString>,
    search_path: Option<OsString>,
) -> Result<(), String> {
    let io_error = |error: io::Error| format!("Couldn't open in editor: {error}");
    let path = match &file.server {
        None => here(file.repo.join(&*file.path), &file.checkouts_dir)?,
        Some(server) => there(server, &file.repo, &file.path).await?,
    };
    let (program, argv) = candidates(visual.as_deref(), editor.as_deref())
        .into_iter()
        .find_map(|argv| {
            if is_terminal(&argv) {
                return None;
            }
            let program = which::which_in_global(&argv[0], search_path.as_deref())
                .ok()?
                .next()?;
            Some((program, argv))
        })
        .ok_or("Couldn't open in editor: set $VISUAL or install Zed")?;
    let file_args = match &file.server {
        None => editor_args(&program, &path, line),
        Some(server) => server_args(&program, server, &path, line)?,
    };

    let mut command = spawn::command(&program);
    command
        .args(&argv[1..])
        .args(file_args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(false);
    // closing the terminal that started rever signals its whole process group
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command.spawn().map_err(io_error)?;
    info!(program = ?program, path = ?path, line, "editor started");

    let status = child.wait().await.map_err(io_error)?;
    if !status.success() {
        let name = program.file_name().unwrap_or_default().to_string_lossy();
        return Err(format!("Couldn't open in editor: {name} failed ({status})"));
    }
    Ok(())
}

fn here(path: PathBuf, checkouts_dir: &Path) -> Result<PathBuf, String> {
    if !path.exists() {
        return Err(not_on_disk(&path));
    }
    // the MR chooses where a link in its checkout points, maybe to a file of yours
    if path.starts_with(checkouts_dir) && !stays_in(&path, checkouts_dir) {
        return Err(leads_out(&path));
    }
    Ok(path)
}

async fn there(server: &Arc<Queue>, repo: &Path, file: &str) -> Result<PathBuf, String> {
    let found = server
        .shell(repo, ON_SERVER, &[file.into()], &[], None)
        .await?;
    match found.as_slice() {
        b"gone" => Err(not_on_disk(Path::new(file))),
        b"out" => Err(leads_out(Path::new(file))),
        found => str::from_utf8(found)
            .ok()
            .filter(|path| path.starts_with('/'))
            .map(PathBuf::from)
            .ok_or_else(|| {
                let name = server.name();
                format!("Couldn't open in editor: rever can't use the path of this file on {name}")
            }),
    }
}

fn not_on_disk(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    format!("Couldn't open in editor: {name} isn't on disk")
}

fn leads_out(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    format!("Couldn't open in editor: {name} leads out of the checkout")
}

// each is one argument, and none starts with a dash that the server chose
fn server_args(
    program: &Path,
    server: &Queue,
    path: &Path,
    line: u32,
) -> Result<Vec<OsString>, String> {
    let host = server.name();
    let path = path.to_string_lossy();
    match stem(program).as_str() {
        "zed" | "zeditor" => {
            let path = url_path(&path);
            Ok(vec![format!("ssh://{host}{path}:{line}").into()])
        }
        "code" | "code-insiders" | "codium" | "cursor" => {
            let (destination, port) = server.destination();
            if port.is_some() {
                return Err(format!(
                    "VS Code can't open {host}: name it in your ssh config without a port"
                ));
            }
            Ok(vec![
                "--remote".into(),
                format!("ssh-remote+{destination}").into(),
                "--goto".into(),
                format!("{path}:{line}").into(),
            ])
        }
        _ => {
            let name = program.file_name().unwrap_or_default().to_string_lossy();
            Err(format!(
                "Couldn't open in editor: {name} can't open files on {host}. Set $VISUAL to Zed or VS Code"
            ))
        }
    }
}

// byte by byte: what a URL gives a meaning, and what it can't hold
fn url_path(path: &str) -> String {
    path.bytes()
        .map(|byte| {
            if byte.is_ascii_graphic() && !b"%?#:".contains(&byte) {
                char::from(byte).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
}

fn stays_in(path: &Path, dir: &Path) -> bool {
    match (path.canonicalize(), dir.canonicalize()) {
        (Ok(path), Ok(dir)) => path.starts_with(dir),
        _ => false,
    }
}

fn candidates(visual: Option<&OsStr>, editor: Option<&OsStr>) -> Vec<Vec<String>> {
    [
        words(visual),
        Some(vec!["zed".into()]),
        Some(vec!["zeditor".into()]),
        words(editor),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn words(value: Option<&OsStr>) -> Option<Vec<String>> {
    shlex::split(value?.to_str()?).filter(|argv| !argv.is_empty())
}

fn is_terminal(argv: &[String]) -> bool {
    match stem(Path::new(&argv[0])).as_str() {
        "vi" | "vim" | "nvim" | "hx" | "helix" | "nano" | "micro" | "kak" => true,
        "emacs" | "emacsclient" => argv[1..]
            .iter()
            .any(|arg| matches!(arg.as_str(), "-nw" | "-t" | "--tty")),
        _ => false,
    }
}

fn editor_args(program: &Path, path: &Path, line: u32) -> Vec<OsString> {
    let mut goto = path.as_os_str().to_owned();
    goto.push(format!(":{line}"));
    match stem(program).as_str() {
        "zed" | "zeditor" | "subl" => vec![goto],
        "code" | "code-insiders" | "codium" | "cursor" => vec!["--goto".into(), goto],
        _ => vec![format!("+{line}").into(), path.as_os_str().to_owned()],
    }
}

fn stem(program: &Path) -> String {
    program
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase()
}
