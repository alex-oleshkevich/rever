use std::{
    collections::BTreeMap,
    fs,
    io::{self, ErrorKind, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

use rever_model::{Layout, ProjectSettings, Target};
use serde_json::{Value, json};
use tempfile::NamedTempFile;
use tracing::{info, warn};

const FNV_OFFSET: u64 = 0xcbf29ce484222325;
const FNV_PRIME: u64 = 0x100000001b3;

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

pub fn load_projects(path: &Path) -> Vec<PathBuf> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            warn!(error = %error, "projects read failed");
            Vec::new()
        }),
        Err(error) => {
            if error.kind() != ErrorKind::NotFound {
                warn!(error = %error, "projects read failed");
            }
            Vec::new()
        }
    }
}

pub fn save_projects(path: &Path, projects: &[String]) {
    let result = serde_json::to_vec(projects)
        .map_err(io::Error::other)
        .and_then(|bytes| replace(path, &bytes));
    match result {
        Ok(()) => info!(path = ?path, "projects written"),
        Err(error) => warn!(error = %error, "projects write failed"),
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

pub fn load_review_state(
    dir: &Path,
    repo: &Path,
    history: &Target,
) -> BTreeMap<Arc<str>, Arc<str>> {
    let path = review_state_path(dir, repo, history);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) => {
            if error.kind() != ErrorKind::NotFound {
                warn!(error = %error, "review state read failed");
            }
            return BTreeMap::new();
        }
    };
    let value: Value = match serde_json::from_slice(&bytes) {
        Ok(value) => value,
        Err(error) => {
            warn!(error = %error, "review state read failed");
            return BTreeMap::new();
        }
    };

    let matches = value["repo"].as_str() == Some(repo.to_string_lossy().as_ref())
        && value["target"].as_str() == Some(target_key(history).as_str());
    if !matches {
        warn!(path = ?path, "review state key mismatch");
        return BTreeMap::new();
    }

    value["viewed"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(file, blob)| Some((file.as_str().into(), blob.as_str()?.into())))
        .collect()
}

pub fn save_review_state(
    dir: &Path,
    repo: &Path,
    history: &Target,
    viewed: &BTreeMap<Arc<str>, Arc<str>>,
) -> Result<(), String> {
    let path = review_state_path(dir, repo, history);
    let marks: BTreeMap<&str, &str> = viewed
        .iter()
        .map(|(file, blob)| (file.as_ref(), blob.as_ref()))
        .collect();
    let state = json!({
        "repo": repo.to_string_lossy(),
        "target": target_key(history),
        "viewed": marks,
    });
    serde_json::to_vec(&state)
        .map_err(io::Error::other)
        .and_then(|bytes| replace(&path, &bytes))
        .inspect(|()| info!(path = ?path, files = viewed.len(), "review state written"))
        .inspect_err(|error| warn!(error = %error, "review state write failed"))
        .map_err(|error| format!("Couldn't save viewed files: {error}"))
}

fn review_state_path(dir: &Path, repo: &Path, history: &Target) -> PathBuf {
    let mut bytes = repo.as_os_str().as_encoded_bytes().to_vec();
    bytes.push(0);
    bytes.extend(target_key(history).as_bytes());
    dir.join(format!("{:016x}.json", fnv1a(&bytes)))
}

fn target_key(target: &Target) -> String {
    match target {
        Target::WorkingTree => "worktree".into(),
        Target::Branch { base, head } => format!("branch {base}...{head}"),
        Target::Commit { sha } => format!("commit {sha}"),
        Target::Range { from, to } => format!("range {from}..{to}"),
    }
}

fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(FNV_OFFSET, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(FNV_PRIME)
    })
}
