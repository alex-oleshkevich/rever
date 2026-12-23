use std::{
    ffi::OsString,
    fs::{OpenOptions, canonicalize, create_dir_all, read_to_string},
    io::{self, ErrorKind},
    ops::Range,
    path::{Path, PathBuf},
};

use rever_model::{DiffView, Setting, Settings, Theme};
use tokio::task::spawn_blocking;
use toml_edit::{DocumentMut, Value};
use tracing::{info, warn};

use crate::{spawn, store};

pub fn load(path: &Path) -> Result<Settings, String> {
    read(path).inspect_err(|text| warn!(error = ?text, "settings read failed"))
}

pub fn write(path: &Path, setting: Setting) -> Result<(), String> {
    save(path, setting)
        .inspect(|()| info!(path = ?path, "settings written"))
        .inspect_err(|text| warn!(error = ?text, "settings write failed"))
}

pub async fn open_file(path: PathBuf, search_path: Option<OsString>) -> Result<(), String> {
    open(&path, search_path)
        .await
        .inspect(|()| info!(path = ?path, "settings file opened"))
        .inspect_err(|error| warn!(error = %error, "settings file open failed"))
}

async fn open(path: &Path, search_path: Option<OsString>) -> Result<(), String> {
    let io_error = |error: io::Error| format!("Couldn't open settings.toml: {error}");
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(windows) {
        "explorer"
    } else {
        "xdg-open"
    };

    let create = path.to_path_buf();
    spawn_blocking(move || create_file(&create).map_err(io_error))
        .await
        .map_err(|error| format!("Couldn't open settings.toml: {error}"))??;

    let program = which::which_in_global(opener, search_path)
        .ok()
        .and_then(|mut hits| hits.next())
        .ok_or_else(|| format!("Couldn't open settings.toml: {opener} not found"))?;
    let output = spawn::command(&program)
        .arg(path)
        .spawn()
        .map_err(io_error)?
        .wait_with_output()
        .await
        .map_err(io_error)?;
    // explorer exits 1 even when it opens the file, so only a spawn failure counts there
    if !cfg!(windows) && !output.status.success() {
        return Err(format!("Couldn't open settings.toml: {}", output.status));
    }
    Ok(())
}

fn create_file(path: &Path) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        create_dir_all(parent)?;
    }
    OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(path)?;
    Ok(())
}

fn read(path: &Path) -> Result<Settings, String> {
    let text = match read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Settings::default()),
        Err(error) => return Err(format!("settings.toml: {error}")),
    };
    toml_edit::de::from_str(&text).map_err(|error| {
        let line = line_of(&text, error.span());
        format!("settings.toml line {line}: {}", error.message())
    })
}

fn save(path: &Path, setting: Setting) -> Result<(), String> {
    let io_error = |error: io::Error| format!("Couldn't save settings.toml: {error}");

    let target = canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let text = match read_to_string(&target) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => String::new(),
        Err(error) => return Err(io_error(error)),
    };
    let mut document: DocumentMut = text.parse().map_err(|error: toml_edit::TomlError| {
        let line = line_of(&text, error.span());
        format!(
            "Couldn't save settings.toml: line {line}: {}",
            error.message()
        )
    })?;

    match setting {
        Setting::Theme(Theme::System) => set(&mut document, "theme", "system".into()),
        Setting::Theme(Theme::Dark) => set(&mut document, "theme", "dark".into()),
        Setting::Theme(Theme::Light) => set(&mut document, "theme", "light".into()),
        Setting::UiFont(font) => set(&mut document, "ui_font", font.into()),
        Setting::UiFontSize(size) => set(&mut document, "ui_font_size", i64::from(size).into()),
        Setting::CodeFont(font) => set(&mut document, "code_font", font.into()),
        Setting::CodeFontSize(size) => set(&mut document, "code_font_size", i64::from(size).into()),
        Setting::SingleKeyShortcuts(on) => set(&mut document, "single_key_shortcuts", on.into()),
        Setting::StatusBar(on) => set(&mut document, "status_bar", on.into()),
        Setting::DiffView(DiffView::Unified) => set(&mut document, "diff_view", "unified".into()),
        Setting::DiffView(DiffView::Split) => set(&mut document, "diff_view", "split".into()),
        Setting::HideWhitespace(on) => set(&mut document, "hide_whitespace", on.into()),
        Setting::ContextLines(lines) => {
            set(&mut document, "context_lines", i64::from(lines).into())
        }
        Setting::CollapseGenerated(on) => set(&mut document, "collapse_generated", on.into()),
    }

    store::replace(&target, document.to_string().as_bytes()).map_err(io_error)
}

fn set(document: &mut DocumentMut, key: &str, mut value: Value) {
    if let Some(old) = document.get(key).and_then(|item| item.as_value()) {
        *value.decor_mut() = old.decor().clone();
    }
    document[key] = value.into();
}

pub(crate) fn line_of(text: &str, span: Option<Range<usize>>) -> usize {
    1 + span.map_or(0, |span| {
        text.bytes()
            .take(span.start)
            .filter(|&byte| byte == b'\n')
            .count()
    })
}
