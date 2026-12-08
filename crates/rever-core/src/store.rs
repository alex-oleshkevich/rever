use std::{
    collections::BTreeMap,
    fs,
    io::{self, ErrorKind, Write},
    path::Path,
};

use rever_model::{Layout, ProjectSettings};
use serde_json::Value;
use tempfile::NamedTempFile;
use tracing::{info, warn};

pub fn replace(target: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = target.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let mut file = NamedTempFile::new_in(parent)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(target).map_err(|error| error.error)?;
    Ok(())
}

pub fn load_layout(path: &Path) -> Layout {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            warn!(error = %error, "layout read failed");
            Layout::default()
        }),
        Err(error) => {
            if error.kind() != ErrorKind::NotFound {
                warn!(error = %error, "layout read failed");
            }
            Layout::default()
        }
    }
}

pub fn save_layout(path: &Path, layout: Layout) {
    let result = serde_json::to_vec(&layout)
        .map_err(io::Error::other)
        .and_then(|bytes| replace(path, &bytes));
    match result {
        Ok(()) => info!(path = ?path, "layout written"),
        Err(error) => warn!(error = %error, "layout write failed"),
    }
}

pub fn load_project_settings(path: &Path) -> ProjectSettings {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) => {
            if error.kind() != ErrorKind::NotFound {
                warn!(error = %error, "project settings read failed");
            }
            return ProjectSettings::new();
        }
    };
    let raw: BTreeMap<String, Vec<Value>> = match serde_json::from_slice(&bytes) {
        Ok(raw) => raw,
        Err(error) => {
            warn!(error = %error, "project settings read failed");
            return ProjectSettings::new();
        }
    };

    let mut project_settings = ProjectSettings::new();
    let mut skipped = 0;
    for (project_key, entries) in raw {
        let mut overrides = Vec::new();
        for entry in entries {
            match serde_json::from_value(entry) {
                Ok(setting) => overrides.push(setting),
                Err(_) => skipped += 1,
            }
        }
        if !overrides.is_empty() {
            project_settings.insert(project_key, overrides);
        }
    }
    if skipped > 0 {
        warn!(skipped, "project settings entries skipped");
    }
    project_settings
}

pub fn save_project_settings(
    path: &Path,
    project_settings: &ProjectSettings,
) -> Result<(), String> {
    serde_json::to_vec(project_settings)
        .map_err(io::Error::other)
        .and_then(|bytes| replace(path, &bytes))
        .inspect(|()| info!(path = ?path, "project settings written"))
        .inspect_err(|error| warn!(error = %error, "project settings write failed"))
        .map_err(|error| format!("Couldn't save project settings: {error}"))
}
