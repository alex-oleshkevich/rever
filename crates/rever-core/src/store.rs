use std::{
    collections::BTreeMap,
    fs,
    io::{self, ErrorKind, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

use rever_model::{Draft, Layout, ProjectSettings, SavedMessage, SavedReview, Target};
use serde_json::{Map, Value};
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

pub fn load_review_state(dir: &Path, repo: &Path, history: &Target) -> SavedReview {
    let path = review_state_path(dir, repo, history);
    match read_review_file(&path, repo, history) {
        Ok(Found::Nothing) => SavedReview::default(),
        Ok(Found::State(map)) => serde_json::from_value(Value::Object(map)).unwrap_or_default(),
        Ok(Found::SetAside(aside)) => SavedReview {
            problem: Some(format!(
                "Couldn't read this review's saved comments. The file is kept at {}",
                aside.display()
            )),
            ..SavedReview::default()
        },
        Err(error) => SavedReview {
            problem: Some(format!(
                "Couldn't read this review's saved comments: {error}"
            )),
            ..SavedReview::default()
        },
    }
}

pub fn save_review_state(
    dir: &Path,
    repo: &Path,
    history: &Target,
    viewed: &BTreeMap<Arc<str>, Arc<str>>,
) -> Result<(), String> {
    let path = review_state_path(dir, repo, history);
    serde_json::to_value(viewed)
        .map_err(io::Error::other)
        .and_then(|value| write_field(dir, repo, history, "viewed", value))
        .inspect(|()| info!(path = ?path, files = viewed.len(), "review state written"))
        .inspect_err(|error| warn!(error = %error, "review state write failed"))
        .map_err(|error| format!("Couldn't save viewed files: {error}"))
}

pub fn save_drafts(
    dir: &Path,
    repo: &Path,
    history: &Target,
    drafts: &[Draft],
) -> Result<(), String> {
    let path = review_state_path(dir, repo, history);
    serde_json::to_value(drafts)
        .map_err(io::Error::other)
        .and_then(|value| write_field(dir, repo, history, "drafts", value))
        .inspect(|()| info!(path = ?path, drafts = drafts.len(), "drafts written"))
        .inspect_err(|error| warn!(error = %error, "drafts write failed"))
        .map_err(|error| format!("Couldn't save drafts: {error}"))
}

pub fn forget_draft(
    dir: &Path,
    repo: &Path,
    history: &Target,
    posted: &Draft,
) -> Result<(), String> {
    let mut drafts = load_review_state(dir, repo, history).drafts.to_vec();
    let Some(index) = drafts
        .iter()
        .position(|draft| draft.anchor == posted.anchor && draft.body == posted.body)
    else {
        return Ok(());
    };
    drafts.remove(index);
    save_drafts(dir, repo, history, &drafts)
}

pub fn save_message(dir: &Path, repo: &Path, message: &SavedMessage) -> Result<(), String> {
    let history = Target::WorkingTree;
    let path = review_state_path(dir, repo, &history);
    serde_json::to_value(message)
        .map_err(io::Error::other)
        .and_then(|value| write_field(dir, repo, &history, "message", value))
        .inspect(|()| info!(path = ?path, "commit message written"))
        .inspect_err(|error| warn!(error = %error, "commit message write failed"))
        .map_err(|error| format!("Couldn't save the commit message: {error}"))
}

enum Found {
    Nothing,
    State(Map<String, Value>),
    SetAside(PathBuf),
}

fn read_review_file(path: &Path, repo: &Path, history: &Target) -> io::Result<Found> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Found::Nothing),
        Err(_) => return set_aside(path).map(Found::SetAside),
    };
    match parse(&bytes, repo, history) {
        Some(map) => Ok(Found::State(map)),
        None => set_aside(path).map(Found::SetAside),
    }
}

fn parse(bytes: &[u8], repo: &Path, history: &Target) -> Option<Map<String, Value>> {
    let Value::Object(map) = serde_json::from_slice(bytes).ok()? else {
        return None;
    };
    let ours = map.get("repo").and_then(Value::as_str) == Some(repo.to_string_lossy().as_ref())
        && map.get("target").and_then(Value::as_str) == Some(target_key(history).as_str());
    let whole = serde_json::from_value::<SavedReview>(Value::Object(map.clone())).is_ok();
    (ours && whole).then_some(map)
}

fn set_aside(path: &Path) -> io::Result<PathBuf> {
    let mut index = 0;
    loop {
        let aside = path.with_extension(format!("bad{index}"));
        match fs::hard_link(path, &aside) {
            Ok(()) => {
                fs::remove_file(path)?;
                warn!(path = ?aside, "review state set aside");
                return Ok(aside);
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists => index += 1,
            Err(error) => return Err(error),
        }
    }
}

fn write_field(
    dir: &Path,
    repo: &Path,
    history: &Target,
    field: &str,
    value: Value,
) -> io::Result<()> {
    let path = review_state_path(dir, repo, history);
    let mut map = match read_review_file(&path, repo, history)? {
        Found::State(map) => map,
        Found::Nothing | Found::SetAside(_) => Map::new(),
    };
    map.insert("repo".into(), repo.to_string_lossy().into());
    map.insert("target".into(), target_key(history).into());
    map.insert(field.into(), value);
    let bytes = serde_json::to_vec(&map).map_err(io::Error::other)?;
    replace(&path, &bytes)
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
        Target::Mr { project, number } => format!("mr {project}!{number}"),
    }
}

fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(FNV_OFFSET, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(FNV_PRIME)
    })
}
