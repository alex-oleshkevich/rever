use std::ffi::{OsStr, OsString};
use std::ops::RangeInclusive;
use std::path::{PathBuf, is_separator};
use std::sync::Arc;

use gpui_kit::{
    AnyView, App, AppContext as _, Empty, ParentElement as _, SharedString, Styled as _, Window,
    base::TestTextExt as _, component::tooltip::Tooltip, div, px,
};
use rever_core::{Project, Review, Source, State, Target};
use rever_ui::PickerItem;

const SHORT_SHA: usize = 7;
const TOOLTIP_MAX_WIDTH: f32 = 480.;
const BIDI_EMBEDDINGS: RangeInclusive<char> = '\u{202A}'..='\u{202E}';
const BIDI_ISOLATES: RangeInclusive<char> = '\u{2066}'..='\u{2069}';
const USAGE_ERROR: u8 = 2;

pub fn display_text(text: &str) -> SharedString {
    text.chars()
        .filter(|c| !c.is_control() && !BIDI_EMBEDDINGS.contains(c) && !BIDI_ISOLATES.contains(c))
        .collect::<String>()
        .into()
}

pub fn display_lines(text: &str) -> String {
    text.chars()
        .filter(|c| *c == '\n' || *c == '\t' || !c.is_control())
        .filter(|c| !BIDI_EMBEDDINGS.contains(c) && !BIDI_ISOLATES.contains(c))
        .collect()
}

pub fn text_tooltip(text: SharedString) -> impl Fn(&mut Window, &mut App) -> AnyView {
    move |window, cx| {
        // gpui shows a tooltip under an open menu; the menu has the focus by then
        if window
            .context_stack()
            .iter()
            .any(|context| context.contains("PopupMenu"))
        {
            return cx.new(|_| Empty).into();
        }
        let text = text.clone();
        Tooltip::element(move |_, _| {
            div()
                .max_w(px(TOOLTIP_MAX_WIDTH))
                .child(text.clone())
                .test_text(text.clone())
        })
        .build(window, cx)
    }
}

fn short(sha: &str) -> String {
    sha.chars().take(SHORT_SHA).collect()
}

fn item(label: &'static str) -> PickerItem {
    PickerItem {
        label: label.into(),
        detail: None,
        current: false,
    }
}

pub fn open_item(query: &str) -> PickerItem {
    PickerItem {
        label: display_text(&format!("Open {}", query.trim())),
        detail: None,
        current: false,
    }
}

// a branch or MR stays the title while History narrows it; any other review shows its target
pub fn title_target(review: &Review) -> &Target {
    match review.history {
        Target::Branch { .. } | Target::Mr { .. } => &review.history,
        _ => &review.target,
    }
}

pub fn target_label(target: &Target) -> String {
    match target {
        Target::WorkingTree => "Uncommitted changes".into(),
        Target::Branch { head, .. } => display_text(
            head.strip_prefix("refs/heads/")
                .or_else(|| head.strip_prefix("refs/remotes/"))
                .unwrap_or(head),
        )
        .to_string(),
        Target::Commit { sha } => short(sha),
        Target::Range { from, to } => format!("{}..{}", short(from), short(to)),
        Target::Mr { number, .. } => format!("!{number}"),
    }
}

pub fn active_project(state: &State) -> Option<&Project> {
    let project_id = state.active_project_id?;

    state
        .projects
        .iter()
        .find(|project| project.project_id == project_id)
}

pub fn active_review(state: &State) -> Option<&Arc<Review>> {
    let project_id = state.active_project_id?;

    state
        .reviews
        .values()
        .find(|review| review.project_id == project_id)
}

pub fn split_name(name: &str) -> (&str, &str) {
    match name.rsplit_once(is_separator) {
        Some((folder, last)) if !folder.is_empty() => (last, folder),
        _ => (name, ""),
    }
}

pub fn project_sections(state: &State) -> Vec<Vec<PickerItem>> {
    let projects = state
        .projects
        .iter()
        .map(|project| {
            let name = display_text(&project.name);
            let (label, folder) = split_name(&name);
            PickerItem {
                label: label.to_string().into(),
                detail: (!folder.is_empty()).then(|| folder.to_string().into()),
                current: Some(project.project_id) == state.active_project_id,
            }
        })
        .collect();

    vec![
        projects,
        vec![item("Open folder…"), item("Add ssh remote…")],
    ]
}

pub fn target_items(choices: &[Target], current: &Target) -> Vec<PickerItem> {
    choices
        .iter()
        .map(|target| PickerItem {
            label: target_label(target).into(),
            detail: None,
            current: target == current,
        })
        .collect()
}

pub fn option_answer(argument: Option<&OsStr>) -> Option<(u8, String)> {
    let usage = "Usage: rever [folder]";
    let argument = argument?.to_string_lossy();
    if !argument.starts_with('-') {
        return None;
    }

    Some(match argument.as_ref() {
        "--help" | "-h" => (0, usage.to_string()),
        "--version" | "-V" => (0, format!("rever {}", env!("CARGO_PKG_VERSION"))),
        option => (
            USAGE_ERROR,
            format!("rever: unknown option {option}\n{usage}"),
        ),
    })
}

pub fn folder_argument(arg: Option<OsString>) -> Option<PathBuf> {
    arg.and_then(|arg| std::path::absolute(arg).ok())
}

pub fn start_source(arg: Option<OsString>, state: &State) -> Option<Source> {
    folder_argument(arg)
        .map(|path| Source::Local { path })
        .or_else(|| state.projects.first().map(|project| project.source.clone()))
}
