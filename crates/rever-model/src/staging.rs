use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::draft::{LineRef, LineSide, Stored};
use crate::remote::about_host;
use crate::review::{
    FileDiff, FileKind, FileStatus, JobId, Load, Project, ProjectId, Review, ReviewId, Target,
    reload, repo_path, review_mut, take_id, tree_order,
};
use crate::{Effect, NoticeSource, State, retain_notices, show_notice};

const MAX_OUTPUT_LINES: usize = 40;
const MAX_OUTPUT_CHARS: usize = 4_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub path: Arc<str>,
    pub old_path: Option<Arc<str>>,
    pub status: FileStatus,
    pub mode: u32,
    pub blob: Arc<str>,
    pub blocked: Option<&'static str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PushTo {
    pub remote: Arc<str>,
    pub upstream: Option<Arc<str>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Staging {
    pub head: Arc<str>,
    pub branch: Option<Arc<str>>,
    pub staged: Arc<[Entry]>,
    pub unstaged: Arc<[Entry]>,
    pub conflicts: bool,
    pub unfinished: Option<&'static str>,
    pub push: Option<PushTo>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Part {
    #[default]
    All,
    Staged,
    Unstaged,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Files {
    All,
    One(Arc<str>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HunkAction {
    Stage,
    Unstage,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Stage(Files),
    Unstage(Files),
    Commit(Arc<str>),
    Push,
    Hunk(HunkAction, Arc<str>, LineRef),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeenFile {
    pub entry: Entry,
    pub mode: u32,
    pub blob: Arc<str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitAction {
    Stage(Files, Arc<[SeenFile]>),
    Unstage(Files, Arc<[Entry]>),
    Commit(Arc<str>),
    Push(PushTo),
    Hunk {
        action: HunkAction,
        path: Arc<str>,
        line: LineRef,
        seen: Arc<str>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitWrite {
    pub repo: Arc<Path>,
    pub seen: Arc<Staging>,
    pub action: GitAction,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriteError {
    pub text: Arc<str>,
    pub output: Arc<str>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Work {
    #[default]
    Idle,
    Running {
        job_id: JobId,
        change: Change,
    },
    Done {
        job_id: JobId,
        text: Arc<str>,
    },
    Failed {
        job_id: JobId,
        text: Arc<str>,
        output: Arc<str>,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedMessage {
    pub text: Arc<str>,
    pub parent: Option<Arc<str>>,
}

pub fn read_status(stdout: &[u8]) -> Staging {
    let mut staging = Staging::default();
    let mut staged = Vec::new();
    let mut unstaged = Vec::new();
    let mut records = stdout.split(|byte| *byte == 0);
    while let Some(record) = records.next() {
        if let Some(oid) = record.strip_prefix(b"# branch.oid ") {
            let oid = String::from_utf8_lossy(oid).into_owned();
            staging.head = if oid == "(initial)" {
                "".into()
            } else {
                oid.into()
            };
        } else if let Some(name) = record.strip_prefix(b"# branch.head ") {
            staging.branch = (name != b"(detached)").then(|| lossy(name));
        } else if record.starts_with(b"u ") {
            staging.conflicts = true;
        } else if let Some(path) = record.strip_prefix(b"? ") {
            if !path.ends_with(b"/") {
                unstaged.push(Entry {
                    path: lossy(path),
                    old_path: None,
                    status: FileStatus::Added,
                    mode: 0,
                    blob: "".into(),
                    blocked: name_blocked(path),
                });
            }
        } else if record.starts_with(b"1 ") || record.starts_with(b"2 ") {
            let renamed = record.starts_with(b"2 ");
            let count = if renamed { 10 } else { 9 };
            let fields: Vec<&[u8]> = record.splitn(count, |byte| *byte == b' ').collect();
            let origin = if renamed { records.next() } else { None };
            let (xy, path) = (fields[1], fields[count - 1]);
            let mode =
                u32::from_str_radix(&String::from_utf8_lossy(fields[4]), 8).unwrap_or_default();
            let blob = lossy(fields[7]);
            if xy[0] != b'.' {
                let origin = origin.filter(|_| xy[0] == b'R');
                staged.push(Entry {
                    path: lossy(path),
                    old_path: origin.map(lossy),
                    status: status_of(xy[0]),
                    mode,
                    blob: blob.clone(),
                    blocked: name_blocked(path).or(origin.and_then(name_blocked)),
                });
            }
            if xy[1] != b'.' {
                let origin = origin.filter(|_| xy[1] == b'R');
                unstaged.push(Entry {
                    path: lossy(path),
                    old_path: origin.map(lossy),
                    status: status_of(xy[1]),
                    mode,
                    blob,
                    blocked: name_blocked(path)
                        .or(origin.and_then(name_blocked))
                        .or(fields[2]
                            .starts_with(b"S.")
                            .then_some("Commit inside the submodule first")),
                });
            }
        }
    }
    staged.sort_by_cached_key(|entry: &Entry| tree_order(&entry.path));
    unstaged.sort_by_cached_key(|entry: &Entry| tree_order(&entry.path));
    staging.staged = staged.into();
    staging.unstaged = unstaged.into();
    staging
}

fn lossy(bytes: &[u8]) -> Arc<str> {
    String::from_utf8_lossy(bytes).into()
}

fn name_blocked(path: &[u8]) -> Option<&'static str> {
    std::str::from_utf8(path)
        .is_err()
        .then_some("Its name isn't UTF-8. Use a terminal")
}

fn status_of(letter: u8) -> FileStatus {
    match letter {
        b'A' | b'C' => FileStatus::Added,
        b'R' => FileStatus::Renamed,
        b'T' => FileStatus::TypeChanged,
        b'D' => FileStatus::Deleted,
        _ => FileStatus::Modified,
    }
}

pub fn blocked(
    project: &Project,
    review: &Review,
    hide_whitespace: bool,
    change: &Change,
) -> Option<String> {
    let staging = &review.staging;
    if review.target != Target::WorkingTree {
        return Some("Open the uncommitted changes first".into());
    }
    if matches!(project.work, Work::Running { .. }) || matches!(review.load, Load::Loading { .. }) {
        return Some("Wait for git to finish".into());
    }
    if matches!(review.load, Load::Failed(_)) {
        return Some("Load the uncommitted changes first".into());
    }
    if staging.conflicts {
        return Some("Resolve the conflicts first".into());
    }
    if staging.staged.is_empty()
        && matches!(change, Change::Commit(_) | Change::Unstage(Files::All))
    {
        return Some("Nothing is staged".into());
    }
    match change {
        Change::Stage(_) if hide_whitespace => Some("Show whitespace changes to stage".into()),
        Change::Stage(files) => stage_blocked(review, files),
        Change::Unstage(files) => unstage_blocked(&staging.staged, files),
        Change::Commit(text) => {
            if let Some(what) = staging.unfinished {
                return Some(unfinished_text(what));
            }
            text.trim()
                .is_empty()
                .then(|| "Write a commit message first".into())
        }
        Change::Push => staging
            .push
            .is_none()
            .then(|| "There is nothing rever can push here".into()),
        Change::Hunk(action, path, _) => hunk_blocked(review, hide_whitespace, *action, path),
    }
}

fn hunk_blocked(
    review: &Review,
    hide_whitespace: bool,
    action: HunkAction,
    path: &str,
) -> Option<String> {
    if hide_whitespace {
        let text = match action {
            HunkAction::Stage => "Show whitespace changes to stage",
            HunkAction::Unstage => "Show whitespace changes to unstage a hunk",
        };
        return Some(text.into());
    }
    let Some(file) = review.files.iter().find(|file| &*file.new_path == path) else {
        return Some("This file has no changes".into());
    };
    if file.status != FileStatus::Modified || file.kind != FileKind::Text {
        return Some("Only the whole file can be staged or unstaged".into());
    }

    let staged = review.staging.staged.iter().find(|e| &*e.path == path);
    let unstaged = review.staging.unstaged.iter().find(|e| &*e.path == path);
    let entry = match action {
        HunkAction::Stage => unstaged,
        HunkAction::Unstage => staged,
    };
    if let Some(text) = entry.and_then(|entry| entry.blocked) {
        return Some(text.into());
    }
    if action == HunkAction::Stage && staged.is_some() {
        if unstaged.is_none() {
            return Some(format!("{} is already staged", file_name(path)));
        }
        // the old side on screen is then HEAD, not the index
        if review.part == Part::All {
            return Some(click(path));
        }
    }
    None
}

fn stage_blocked(review: &Review, files: &Files) -> Option<String> {
    let unstaged = &review.staging.unstaged;
    let shown = shown_files(review);
    match files {
        Files::All => {
            if unstaged.is_empty() {
                return Some("Everything is staged".into());
            }
            if let Some(text) = all_blocked(unstaged) {
                return Some(text);
            }
            if review.part == Part::Staged {
                return Some("Show all changes first, to see what you stage".into());
            }
            unstaged
                .iter()
                .find(|entry| entry.blocked.is_none() && on_screen(&shown, entry).is_none())
                .map(|entry| click(&entry.path))
        }
        Files::One(path) => {
            let Some(entry) = unstaged.iter().find(|entry| entry.path == *path) else {
                return if review
                    .staging
                    .staged
                    .iter()
                    .any(|entry| entry.path == *path)
                {
                    Some(format!("{} is already staged", file_name(path)))
                } else {
                    Some("This file has no changes".into())
                };
            };
            if let Some(text) = entry.blocked {
                return Some(text.into());
            }
            on_screen(&shown, entry).is_none().then(|| click(path))
        }
    }
}

fn unstage_blocked(staged: &[Entry], files: &Files) -> Option<String> {
    match files {
        Files::All => all_blocked(staged),
        Files::One(path) => match staged.iter().find(|entry| entry.path == *path) {
            Some(entry) => entry.blocked.map(str::to_string),
            None => Some(format!("{} isn't staged", file_name(path))),
        },
    }
}

fn all_blocked(entries: &[Entry]) -> Option<String> {
    let text = entries.first()?.blocked?;
    entries
        .iter()
        .all(|entry| entry.blocked.is_some())
        .then(|| text.to_string())
}

fn click(path: &str) -> String {
    format!(
        "Click {} under Unstaged first, to see what you stage",
        file_name(path)
    )
}

pub fn file_name(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

pub fn moved_on_text() -> &'static str {
    "The branch or the staged changes are no longer the ones on screen. Look again, then retry"
}

pub fn unfinished_text(what: &str) -> String {
    format!("Finish the {what} in a terminal first")
}

fn shown_files(review: &Review) -> HashMap<(&str, bool), &Arc<FileDiff>> {
    let mut shown = HashMap::new();
    if review.part == Part::Staged {
        return shown;
    }
    for file in review.files.iter() {
        shown
            .entry((&*file.new_path, file.status == FileStatus::Deleted))
            .or_insert(file);
        if file.status == FileStatus::Renamed {
            shown.entry((&*file.old_path, true)).or_insert(file);
        }
    }
    shown
}

fn on_screen<'a>(
    shown: &HashMap<(&str, bool), &'a Arc<FileDiff>>,
    entry: &Entry,
) -> Option<&'a Arc<FileDiff>> {
    shown
        .get(&(&*entry.path, entry.status == FileStatus::Deleted))
        .copied()
}

fn stage_files(review: &Review, files: &Files) -> Arc<[SeenFile]> {
    let shown = shown_files(review);
    review
        .staging
        .unstaged
        .iter()
        .filter(|entry| entry.blocked.is_none())
        .filter(|entry| match files {
            Files::All => true,
            Files::One(path) => entry.path == *path,
        })
        .filter_map(|entry| {
            let file = on_screen(&shown, entry)?;
            Some(SeenFile {
                entry: entry.clone(),
                mode: file.new_mode,
                blob: file.blob.clone(),
            })
        })
        .collect()
}

fn unstage_entries(staged: &[Entry], files: &Files) -> Arc<[Entry]> {
    staged
        .iter()
        .filter(|entry| {
            entry.blocked.is_none()
                && match files {
                    Files::All => true,
                    Files::One(path) => entry.path == *path,
                }
        })
        .cloned()
        .collect()
}

fn git_action(review: &Review, change: &Change) -> Option<GitAction> {
    Some(match change {
        Change::Stage(files) => GitAction::Stage(files.clone(), stage_files(review, files)),
        Change::Unstage(files) => GitAction::Unstage(
            files.clone(),
            unstage_entries(&review.staging.staged, files),
        ),
        Change::Commit(text) => GitAction::Commit(text.clone()),
        Change::Push => GitAction::Push(review.staging.push.clone()?),
        Change::Hunk(action, path, line) => GitAction::Hunk {
            action: *action,
            path: path.clone(),
            line: *line,
            seen: review
                .files
                .iter()
                .find(|file| file.new_path == *path)
                .and_then(|file| index_line(file.patch.as_bytes()))
                .map(|pair| String::from_utf8_lossy(pair).into())
                .unwrap_or_default(),
        },
    })
}

pub(crate) fn write(
    state: &mut State,
    review_id: ReviewId,
    seen: JobId,
    change: Change,
) -> Vec<Effect> {
    let Some(review) = state.reviews.get(&review_id) else {
        return Vec::new();
    };
    let Some(project) = state
        .projects
        .iter()
        .find(|project| project.project_id == review.project_id)
    else {
        return Vec::new();
    };
    if let Some(text) = blocked(project, review, state.hide_whitespace, &change) {
        show_notice(state, NoticeSource::Action, text);
        return Vec::new();
    }
    if seen != review.load_id {
        show_notice(state, NoticeSource::Action, moved_on_text().into());
        return Vec::new();
    }
    let (Some(repo), Some(action)) = (
        repo_path(state, review.project_id),
        git_action(review, &change),
    ) else {
        return Vec::new();
    };
    let project_id = review.project_id;
    let seen_staging = review.staging.clone();
    let head = review.staging.head.clone();

    retain_notices(state, |notice| notice.source != NoticeSource::Action);
    let job_id = JobId(take_id(state));
    set_work(
        state,
        project_id,
        Work::Running {
            job_id,
            change: change.clone(),
        },
    );
    let mut effects = Vec::new();
    if let Change::Commit(text) = &change {
        let message = SavedMessage {
            text: text.clone(),
            parent: Some(head),
        };
        if let Some(review) = review_mut(state, review_id) {
            review.message = message.clone();
        }
        // The core runs effects in order, so this save lands before the commit.
        effects.push(Effect::SaveMessage(
            repo.clone(),
            Target::WorkingTree,
            message,
        ));
    }
    effects.push(Effect::Write(
        job_id,
        GitWrite {
            repo,
            seen: seen_staging,
            action,
        },
    ));
    effects
}

pub(crate) fn written(
    state: &mut State,
    job_id: JobId,
    result: Result<Arc<str>, WriteError>,
) -> Vec<Effect> {
    let Some((project_id, change)) =
        state
            .projects
            .iter()
            .find_map(|project| match &project.work {
                Work::Running {
                    job_id: running,
                    change,
                } if *running == job_id => Some((project.project_id, change.clone())),
                _ => None,
            })
    else {
        return Vec::new();
    };
    let worked = result.is_ok();
    // it may have gone through: the next load tells, by the parent
    let unknown = matches!(&result, Err(error) if about_host(&error.text));
    let work = match result {
        Ok(text) => Work::Done { job_id, text },
        Err(error)
            if matches!(
                change,
                Change::Stage(_) | Change::Unstage(_) | Change::Hunk(..)
            ) =>
        {
            show_notice(state, NoticeSource::Action, error.text.to_string());
            Work::Idle
        }
        Err(error) => Work::Failed {
            job_id,
            text: error.text,
            output: error.output,
        },
    };
    set_work(state, project_id, work);

    let mut effects = Vec::new();
    if let Change::Commit(committed) = &change {
        effects.extend(after_commit(state, project_id, committed, worked, unknown));
    }
    let working_tree = state
        .reviews
        .values()
        .find(|review| review.project_id == project_id && review.target == Target::WorkingTree)
        .map(|review| review.review_id);
    if let Some(review_id) = working_tree {
        // the rest of the file can only be staged against the index
        if worked
            && matches!(change, Change::Hunk(HunkAction::Stage, ..))
            && let Some(review) = review_mut(state, review_id)
            && review.part == Part::All
        {
            review.part = Part::Unstaged;
        }
        effects.extend(reload(state, review_id));
    }
    effects
}

fn after_commit(
    state: &mut State,
    project_id: ProjectId,
    committed: &Arc<str>,
    worked: bool,
    unknown: bool,
) -> Vec<Effect> {
    let Some(review_id) = state
        .reviews
        .values()
        .find(|review| review.project_id == project_id && review.history == Target::WorkingTree)
        .map(|review| review.review_id)
    else {
        return Vec::new();
    };
    let Some(repo) = repo_path(state, project_id) else {
        return Vec::new();
    };
    let Some(review) = review_mut(state, review_id) else {
        return Vec::new();
    };
    if worked {
        review.part = Part::All;
    }
    if review.message.text != *committed {
        return Vec::new();
    }
    if worked {
        review.message = SavedMessage::default();
    } else if !unknown {
        review.message.parent = None;
    }
    vec![Effect::SaveMessage(
        repo,
        Target::WorkingTree,
        review.message.clone(),
    )]
}

pub(crate) fn set_message(state: &mut State, review_id: ReviewId, text: Arc<str>) -> Vec<Effect> {
    let Some(review) = state.reviews.get(&review_id) else {
        return Vec::new();
    };
    let Some(repo) = repo_path(state, review.project_id) else {
        return Vec::new();
    };
    let history = review.history.clone();
    let loaded = review.stored == Stored::Loaded;
    let message = SavedMessage { text, parent: None };
    if let Some(review) = review_mut(state, review_id) {
        review.message = message.clone();
    }
    if loaded {
        vec![Effect::SaveMessage(repo, history, message)]
    } else {
        Vec::new()
    }
}

pub(crate) fn drop_landed(state: &mut State, review_id: ReviewId) -> Vec<Effect> {
    let Some(review) = state.reviews.get(&review_id) else {
        return Vec::new();
    };
    let (Some(parent), Some(first)) = (&review.message.parent, review.commits.first()) else {
        return Vec::new();
    };
    let parent_is_next = match review.commits.get(1) {
        Some(second) => second.sha == *parent,
        None => parent.is_empty(),
    };
    // git makes a subject from the whole first paragraph, and a hook may put a ticket before it
    let paragraph: Vec<&str> = review
        .message
        .text
        .lines()
        .map(str::trim)
        .skip_while(|line| line.is_empty())
        .take_while(|line| !line.is_empty())
        .collect();
    let landed = matches!(review.load, Load::Ready)
        && parent_is_next
        && !paragraph.is_empty()
        && first.subject.ends_with(&paragraph.join(" "));
    if !landed {
        return Vec::new();
    }
    let Some(repo) = repo_path(state, review.project_id) else {
        return Vec::new();
    };
    let project_id = review.project_id;
    if let Some(review) = review_mut(state, review_id) {
        review.message = SavedMessage::default();
    }
    let failed = state
        .projects
        .iter()
        .find_map(|project| match project.work {
            Work::Failed { job_id, .. } if project.project_id == project_id => Some(job_id),
            _ => None,
        });
    if let Some(job_id) = failed {
        let text = "Committed".into();
        set_work(state, project_id, Work::Done { job_id, text });
    }
    vec![Effect::SaveMessage(
        repo,
        Target::WorkingTree,
        SavedMessage::default(),
    )]
}

fn set_work(state: &mut State, project_id: ProjectId, work: Work) {
    let mut projects = state.projects.to_vec();
    if let Some(project) = projects
        .iter_mut()
        .find(|project| project.project_id == project_id)
    {
        project.work = work;
    }
    state.projects = projects.into();
}

pub fn plain_output(output: &[u8]) -> String {
    let text = String::from_utf8_lossy(output);
    let mut plain = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            chars.next();
            chars.find(|c| ('\u{40}'..='\u{7e}').contains(c));
        } else if c == '\n' || c == '\t' || !c.is_control() {
            plain.push(c);
        }
    }
    let lines: Vec<&str> = plain.split_inclusive('\n').collect();
    let last: String = lines[lines.len().saturating_sub(MAX_OUTPUT_LINES)..].concat();
    let skip = last.chars().count().saturating_sub(MAX_OUTPUT_CHARS);
    last.chars().skip(skip).collect()
}

pub fn batch_ssh(
    env_command: Option<&str>,
    config: Option<&str>,
    git_ssh: Option<&str>,
) -> Option<String> {
    let command = match env_command.or(config) {
        Some(command) => command,
        None if git_ssh.is_none() => "ssh",
        None => return None,
    };
    let program = match command.trim_start().strip_prefix('"') {
        Some(quoted) => quoted.split_once('"')?.0,
        None => command.split_whitespace().next()?,
    };
    (Path::new(program).file_stem()? == "ssh").then(|| format!("{command} -o BatchMode=yes"))
}

pub fn index_line(patch: &[u8]) -> Option<&[u8]> {
    patch
        .split(|&byte| byte == b'\n')
        .take_while(|line| !line.starts_with(b"@@ "))
        .find_map(|line| line.strip_prefix(b"index "))?
        .split(|&byte| byte == b' ')
        .next()
}

pub fn pick_hunk(patch: &[u8], line: LineRef, action: HunkAction) -> Option<Vec<u8>> {
    let mut lines = patch.split_inclusive(|&byte| byte == b'\n').peekable();
    let mut picked = Vec::new();
    while let Some(text) = lines.next_if(|text| !text.starts_with(b"@@ ")) {
        let dropped: [&[u8]; 3] = [b"index ", b"old mode ", b"new mode "];
        if !dropped.iter().any(|prefix| text.starts_with(prefix)) {
            picked.extend_from_slice(text);
        }
    }

    let mut first = true;
    while let Some(head) = lines.next() {
        let mut fields = head.split(|&byte| byte == b' ').skip(1);
        let old = hunk_range(fields.next()?)?;
        let new = hunk_range(fields.next()?)?;
        let (start, count) = match line.side {
            LineSide::Old => old,
            LineSide::New => new,
        };
        let found = (start..start + count).contains(&line.line);
        if found && first {
            picked.extend_from_slice(head);
        } else if found {
            // git apply looks at the new start, which counts the hunks left behind
            let at = match action {
                HunkAction::Stage => old.0,
                HunkAction::Unstage => new.0,
            };
            let head = format!("@@ -{at},{} +{at},{} @@\n", old.1, new.1);
            picked.extend_from_slice(head.as_bytes());
        }
        while let Some(text) = lines.next_if(|text| !text.starts_with(b"@@ ")) {
            if found {
                picked.extend_from_slice(text);
            }
        }
        if found {
            return Some(picked);
        }
        first = false;
    }
    None
}

fn hunk_range(field: &[u8]) -> Option<(u32, u32)> {
    let range = str::from_utf8(field.get(1..)?).ok()?;
    let (start, count) = range.split_once(',').unwrap_or((range, "1"));
    Some((start.parse().ok()?, count.parse().ok()?))
}
