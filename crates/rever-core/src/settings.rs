use std::{
    fs::{canonicalize, read_to_string},
    io::{self, ErrorKind},
    ops::Range,
    path::Path,
};

use rever_model::{Setting, Settings, Theme};
use toml_edit::{DocumentMut, Value};
use tracing::{info, warn};

use crate::store;

pub fn load(path: &Path) -> Result<Settings, String> {
    read(path).inspect_err(|text| warn!(error = ?text, "settings read failed"))
}

pub fn write(path: &Path, setting: Setting) -> Result<(), String> {
    save(path, setting)
        .inspect(|()| info!(path = ?path, "settings written"))
        .inspect_err(|text| warn!(error = ?text, "settings write failed"))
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
        Setting::Theme(Theme::Dark) => set(&mut document, "theme", "dark".into()),
        Setting::Theme(Theme::Light) => set(&mut document, "theme", "light".into()),
        Setting::UiFontSize(size) => set(&mut document, "ui_font_size", i64::from(size).into()),
        Setting::CodeFontSize(size) => set(&mut document, "code_font_size", i64::from(size).into()),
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
