use std::{
    ffi::OsString,
    fs::{OpenOptions, canonicalize, create_dir_all, read_to_string},
    io::{self, ErrorKind},
    ops::Range,
    path::{Path, PathBuf},
};

use rever_model::{Account, DiffView, Forge, Setting, Settings, Theme};
use tokio::task::spawn_blocking;
use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, Value};
use tracing::{info, warn};

use crate::{
    forge::{account_url, address},
    spawn, store,
};

pub fn load(path: &Path) -> Result<Settings, String> {
    read(path).inspect_err(|text| warn!(error = ?text, "settings read failed"))
}

pub fn write(path: &Path, setting: Setting) -> Result<(), String> {
    logged(path, save(path, setting))
}

pub fn save_account(path: &Path, account: &Account) -> Result<(), String> {
    let saved = edit(path, |document| {
        let accounts = accounts(document)?;
        let index = accounts
            .iter()
            .position(|entry| {
                entry
                    .get("url")
                    .and_then(Item::as_str)
                    .and_then(|text| address(text).ok())
                    .is_some_and(|url| account_url(&url) == account.url)
            })
            .unwrap_or(accounts.len());
        if index == accounts.len() {
            accounts.push(Table::new());
        }

        if let Some(entry) = accounts.get_mut(index) {
            set(entry, "url", account.url.as_str().into());
            match account.forge {
                Forge::GitHub => set(entry, "forge", "github".into()),
                // GitLab is the default: its files stay as they were
                Forge::GitLab => {
                    entry.remove("forge");
                }
            }
            match &account.ca {
                Some(ca) => set(entry, "ca", ca.to_string_lossy().into_owned().into()),
                None => {
                    entry.remove("ca");
                }
            }
        }
        Ok(())
    });
    logged(path, saved)
}

pub fn remove_account(path: &Path, url: &str) -> Result<(), String> {
    let removed = edit(path, |document| {
        accounts(document)?.retain(|entry| entry.get("url").and_then(Item::as_str) != Some(url));
        Ok(())
    });
    logged(path, removed)
}

fn logged(path: &Path, saved: Result<(), String>) -> Result<(), String> {
    saved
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
    edit(path, |document| {
        let table = document.as_table_mut();
        match setting {
            Setting::Theme(Theme::System) => set(table, "theme", "system".into()),
            Setting::Theme(Theme::Dark) => set(table, "theme", "dark".into()),
            Setting::Theme(Theme::Light) => set(table, "theme", "light".into()),
            Setting::UiFont(font) => set(table, "ui_font", font.into()),
            Setting::UiFontSize(size) => set(table, "ui_font_size", i64::from(size).into()),
            Setting::CodeFont(font) => set(table, "code_font", font.into()),
            Setting::CodeFontSize(size) => set(table, "code_font_size", i64::from(size).into()),
            Setting::SingleKeyShortcuts(on) => set(table, "single_key_shortcuts", on.into()),
            Setting::StatusBar(on) => set(table, "status_bar", on.into()),
            Setting::DiffView(DiffView::Unified) => set(table, "diff_view", "unified".into()),
            Setting::DiffView(DiffView::Split) => set(table, "diff_view", "split".into()),
            Setting::HideWhitespace(on) => set(table, "hide_whitespace", on.into()),
            Setting::ContextLines(lines) => set(table, "context_lines", i64::from(lines).into()),
            Setting::CollapseGenerated(on) => set(table, "collapse_generated", on.into()),
        }
        Ok(())
    })
}

fn edit(
    path: &Path,
    change: impl FnOnce(&mut DocumentMut) -> Result<(), String>,
) -> Result<(), String> {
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

    change(&mut document)?;

    store::replace(&target, document.to_string().as_bytes()).map_err(io_error)
}

fn accounts(document: &mut DocumentMut) -> Result<&mut ArrayOfTables, String> {
    document
        .entry("accounts")
        .or_insert_with(|| Item::ArrayOfTables(ArrayOfTables::new()))
        .as_array_of_tables_mut()
        .ok_or_else(|| {
            "Couldn't save settings.toml: accounts must be written as [[accounts]]".into()
        })
}

fn set(table: &mut Table, key: &str, mut value: Value) {
    if let Some(old) = table.get(key).and_then(|item| item.as_value()) {
        *value.decor_mut() = old.decor().clone();
    }
    table[key] = value.into();
}

pub(crate) fn line_of(text: &str, span: Option<Range<usize>>) -> usize {
    1 + span.map_or(0, |span| {
        text.bytes()
            .take(span.start)
            .filter(|&byte| byte == b'\n')
            .count()
    })
}
