use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::{self, ErrorKind, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

use rever_model::{
    BrowserDraft, Draft, Layout, ProjectSettings, ReviewDraft, SavedMessage, SavedReview, Source,
    Target,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tempfile::NamedTempFile;
use tracing::{info, warn};

use crate::submit::trimmed;

const FNV_OFFSET: u64 = 0xcbf29ce484222325;
const FNV_PRIME: u64 = 0x100000001b3;

// what a submit has on the forge; in a file of its own, the review's is rewritten meanwhile
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Uploads {
    pub ids: Vec<u64>,
    // the text of each as it went up: only an upload that still has it is rever's to delete
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    pub said: HashMap<u64, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sending: Option<Sending>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub publishing: Option<Publishing>,
    // GitHub: rever opened the pending review
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub opened: bool,
}

impl Uploads {
    pub(crate) fn add(&mut self, id: u64, note: String) {
        self.ids.push(id);
        self.said.insert(id, note);
    }

    // what you edited in the browser since is yours now; an older file doesn't tell what went up
    pub(crate) fn let_go<'a>(&mut self, listed: impl Iterator<Item = (u64, &'a str)>) {
        for (id, text) in listed {
            if self
                .said
                .get(&id)
                .is_none_or(|said| trimmed(said) != trimmed(text))
            {
                self.ids.retain(|&other| other != id);
                self.said.remove(&id);
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Sending {
    pub after: u64,
    pub note: String,
    // what was sent, with its place; an older file has none, and then nothing is claimed
    #[serde(default)]
    pub comment: Value,
    // GitLab: the version that it moves an outdated draft to
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moved_to: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Publishing {
    pub drafts: Vec<(u64, ReviewDraft)>,
    pub browser: Vec<BrowserDraft>,
    pub newest: u64,
    pub since: u64,
    pub arrived: u64,
    // GitHub: the node id of the review that is being submitted
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<String>,
}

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

pub fn load_projects(path: &Path) -> Vec<Source> {
    let addresses: Vec<PathBuf> = match fs::read(path) {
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
    };

    addresses
        .iter()
        .filter_map(|address| {
            let source = Source::from_address(address);
            if source.is_none() {
                warn!(address = ?address, "project address refused");
            }
            source
        })
        .collect()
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

pub fn save_reviewed(dir: &Path, repo: &Path, history: &Target, head: &str) -> Result<(), String> {
    let path = review_state_path(dir, repo, history);
    write_field(dir, repo, history, "reviewed", head.into())
        .inspect(|()| info!(path = ?path, "last reviewed version written"))
        .inspect_err(|error| warn!(error = %error, "last reviewed version write failed"))
        .map_err(|error| format!("Couldn't save the last reviewed version: {error}"))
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

pub fn keep_draft(dir: &Path, repo: &Path, history: &Target, kept: Draft) -> Result<(), String> {
    let mut drafts = load_review_state(dir, repo, history).drafts.to_vec();
    drafts.push(kept);
    save_drafts(dir, repo, history, &drafts)
}

// one write: the summary is in the file as the message or as a draft, never both or neither
pub fn save_submit(
    dir: &Path,
    repo: &Path,
    history: &Target,
    drafts: &[Draft],
) -> Result<(), String> {
    let path = review_state_path(dir, repo, history);
    serde_json::to_value(drafts)
        .map_err(io::Error::other)
        .and_then(|value| {
            let message = json!(SavedMessage::default());
            let fields = [("drafts", value), ("message", message)];
            write_fields(dir, repo, history, fields)
        })
        .inspect(|()| info!(path = ?path, drafts = drafts.len(), "drafts written"))
        .inspect_err(|error| warn!(error = %error, "drafts write failed"))
        .map_err(|error| format!("Couldn't save drafts: {error}"))
}

pub fn save_message(
    dir: &Path,
    repo: &Path,
    history: &Target,
    message: &SavedMessage,
) -> Result<(), String> {
    // on a merge request the message is the summary of the review
    let name = if matches!(history, Target::Mr { .. }) {
        "summary"
    } else {
        "commit message"
    };
    let path = review_state_path(dir, repo, history);
    serde_json::to_value(message)
        .map_err(io::Error::other)
        .and_then(|value| write_field(dir, repo, history, "message", value))
        .inspect(|()| info!(path = ?path, "{name} written"))
        .inspect_err(|error| warn!(error = %error, "{name} write failed"))
        .map_err(|error| format!("Couldn't save the {name}: {error}"))
}

pub(crate) fn uploads_path(dir: &Path, repo: &Path, history: &Target) -> PathBuf {
    review_state_path(dir, repo, history).with_extension("uploads")
}

pub(crate) fn load_uploads(path: &Path) -> Uploads {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) => {
            if error.kind() != ErrorKind::NotFound {
                warn!(path = ?path, error = %error, "uploads read failed");
            }
            return Uploads::default();
        }
    };
    serde_json::from_slice(&bytes).unwrap_or_else(|_| {
        // without serde's text, which can quote a comment
        warn!(path = ?path, "uploads read failed");
        Uploads::default()
    })
}

pub(crate) fn save_uploads(path: &Path, uploads: &Uploads) -> Result<(), String> {
    serde_json::to_vec(uploads)
        .map_err(io::Error::other)
        .and_then(|bytes| replace(path, &bytes))
        .inspect_err(|error| warn!(error = %error, "uploads write failed"))
        .map_err(|error| format!("Couldn't save the review's state: {error}"))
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
    write_fields(dir, repo, history, [(field, value)])
}

fn write_fields<const COUNT: usize>(
    dir: &Path,
    repo: &Path,
    history: &Target,
    fields: [(&str, Value); COUNT],
) -> io::Result<()> {
    let path = review_state_path(dir, repo, history);
    let mut map = match read_review_file(&path, repo, history)? {
        Found::State(map) => map,
        Found::Nothing | Found::SetAside(_) => Map::new(),
    };
    map.insert("repo".into(), repo.to_string_lossy().into());
    map.insert("target".into(), target_key(history).into());
    for (field, value) in fields {
        map.insert(field.into(), value);
    }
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
        Target::Mr {
            project, number, ..
        } => format!("mr {project}!{number}"),
        // never a history, so nothing is saved under it
        Target::Pushes { from, to, .. } => format!(
            "pushes {}..{}",
            from.diff_refs.head_sha, to.diff_refs.head_sha
        ),
    }
}

pub(crate) fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(FNV_OFFSET, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(FNV_PRIME)
    })
}
