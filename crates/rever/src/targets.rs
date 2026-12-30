use std::ffi::{OsStr, OsString};
use std::path::{PathBuf, is_separator};
use std::sync::Arc;

use gpui_kit::{
    AnyView, App, AppContext as _, Empty, ParentElement as _, SharedString, Styled as _, Window,
    base::TestTextExt as _, component::tooltip::Tooltip, div, px,
};
use rever_core::{Load, Mr, MrList, Project, Review, Source, State, Target, read_remote};
use rever_ui::{PickerItem, PickerSection};

pub use rever_core::display_lines;

const SHORT_SHA: usize = 7;
const TOOLTIP_MAX_WIDTH: f32 = 480.;
const USAGE_ERROR: u8 = 2;

pub fn display_text(text: &str) -> SharedString {
    display_lines(text)
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .into()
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
        Target::Mr { forge, number, .. } => forge.mr_name(*number),
        Target::Pushes { from, to, .. } => format!("push {} to push {}", from.number, to.number),
    }
}

pub fn review_label(review: &Review) -> String {
    match (&review.mr, title_target(review)) {
        (Some(mr), Target::Mr { forge, number, .. }) if !mr.title.is_empty() => {
            display_text(&format!("{} {}", forge.mr_name(*number), mr.title)).to_string()
        }
        _ => target_label(title_target(review)),
    }
}

pub fn active_project(state: &State) -> Option<&Project> {
    let project_id = state.active_project_id?;

    state
        .projects
        .iter()
        .find(|project| project.project_id == project_id)
}

// its repository is on a server: no git is needed here
pub fn on_server(state: &State) -> bool {
    active_project(state).is_some_and(|project| matches!(project.source, Source::Ssh { .. }))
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

// review requested, mine, open; a group without MRs has no heading
pub fn mr_sections(list: Option<&MrList>, current: &Target) -> [PickerSection; 3] {
    let Some((list, groups)) = list.and_then(|list| Some((list, list.groups.as_deref()?))) else {
        return Default::default();
    };
    let section = |heading: &'static str, mrs: &[Mr], authored: bool| {
        let items = mrs
            .iter()
            .map(|mr| PickerItem {
                label: display_text(&format!("{} {}", list.forge.mr_name(mr.number), mr.title)),
                detail: authored.then(|| display_text(&mr.author)),
                current: *current
                    == Target::Mr {
                        forge: list.forge,
                        project: list.project.clone(),
                        number: mr.number,
                    },
            })
            .collect();

        PickerSection {
            heading: (!mrs.is_empty()).then(|| heading.into()),
            items,
        }
    };

    [
        section("Review requested", &groups.review_requested, true),
        section("Mine", &groups.mine, false),
        section("Open", &groups.open, true),
    ]
}

pub fn mr_note(list: Option<&MrList>) -> Option<SharedString> {
    let list = list?;
    let noun = list.forge.mr_noun();
    let text = match (&list.load, &list.groups) {
        (Load::Failed(error), _) => error.to_string(),
        (_, None) => format!("Loading {noun}s…"),
        (_, Some(groups))
            if groups.review_requested.is_empty()
                && groups.mine.is_empty()
                && groups.open.is_empty() =>
        {
            format!("No open {noun}s")
        }
        (_, Some(groups)) if groups.more => "Only the latest 100 are listed".into(),
        _ => return None,
    };

    Some(display_text(&text))
}

// `group` is the index in `mr_sections`
pub fn listed_mr(list: &MrList, group: usize, row: usize) -> Option<u64> {
    let groups = list.groups.as_deref()?;
    let mrs = [&groups.review_requested, &groups.mine, &groups.open];

    Some(mrs.get(group)?.get(row)?.number)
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
    arg.as_deref()
        .and_then(OsStr::to_str)
        .and_then(read_remote)
        .or_else(|| folder_argument(arg).map(|path| Source::Local { path }))
        .or_else(|| state.projects.first().map(|project| project.source.clone()))
}
