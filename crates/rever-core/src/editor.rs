use std::{
    ffi::{OsStr, OsString},
    io,
    path::{Path, PathBuf},
    process::Stdio,
};

use tracing::{info, warn};

use crate::spawn;

pub(crate) async fn open(
    path: PathBuf,
    line: u32,
    visual: Option<OsString>,
    editor: Option<OsString>,
    search_path: Option<OsString>,
    checkouts_dir: PathBuf,
) -> Result<(), String> {
    launch(&path, line, visual, editor, search_path, &checkouts_dir)
        .await
        .inspect_err(|error| warn!(error = %error, "editor open failed"))
}

async fn launch(
    path: &Path,
    line: u32,
    visual: Option<OsString>,
    editor: Option<OsString>,
    search_path: Option<OsString>,
    checkouts_dir: &Path,
) -> Result<(), String> {
    let io_error = |error: io::Error| format!("Couldn't open in editor: {error}");
    if !path.exists() {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        return Err(format!("Couldn't open in editor: {name} isn't on disk"));
    }
    // the MR chooses where a link in its checkout points, maybe to a file of yours
    if path.starts_with(checkouts_dir) && !stays_in(path, checkouts_dir) {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        return Err(format!(
            "Couldn't open in editor: {name} leads out of the checkout"
        ));
    }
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

    let mut command = spawn::command(&program);
    command
        .args(&argv[1..])
        .args(editor_args(&program, path, line))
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
