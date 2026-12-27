use gpui_kit::component::command::{Command, CommandGroup, CommandItem, CommandState};
use gpui_kit::component::diff::DiffMode;
use std::sync::Arc;

use gpui_kit::base::TestTextExt as _;
use gpui_kit::{
    Action, App, Entity, InteractiveElement as _, SharedString, StatefulInteractiveElement as _,
    Window,
};
use rever_core::{Anchor, DraftId, Spot};
use rever_ui::{command_row, file_row, key_text, palette, palette_footer, shortcut_row};

use crate::drafts::{PlacedDraft, PlacedThread, location};
use crate::review_pane::{
    AddComment, CancelComment, Comment, CommentNow, NextChange, NextFile, NextLine, NextThread,
    OpenInEditor, PreviousChange, PreviousFile, PreviousLine, PreviousThread, StageHunk,
    StageHunkAndPrevious, SuggestChange,
};
use crate::settings::OpenSettings;
use crate::targets::{display_text, text_tooltip};
use crate::thread_view::first_line;
use crate::workspace::{
    Commit, ExportReview, FocusSidebar, GoToFile, GoToThread, MarkViewedAndNext,
    OpenCommandPalette, OpenFolder, RefreshReview, ShowKeyboardShortcuts, StageFile, SubmitReview,
    SwitchProject, SwitchReview, ToggleAssistant, ToggleDiffMode, ToggleFileTree, ToggleSidebar,
    ToggleTerminal, ToggleTheme, ToggleViewedHidden, ToggleWhitespace, ToggleZen, WriteCommit,
};

type KeyPair = (&'static str, Box<dyn Action>, Box<dyn Action>);

pub enum Overlay {
    Commands(Entity<CommandState>),
    Shortcuts(Entity<CommandState>),
    Files(Entity<CommandState>),
    Threads(Entity<CommandState>),
}

impl Overlay {
    pub fn state(&self) -> &Entity<CommandState> {
        match self {
            Self::Commands(state)
            | Self::Shortcuts(state)
            | Self::Files(state)
            | Self::Threads(state) => state,
        }
    }
}

pub fn short_location(anchor: &Anchor) -> SharedString {
    let location = location(anchor);
    display_text(location.rsplit('/').next().unwrap_or_default())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThreadGoal {
    Thread(Arc<str>),
    Draft(DraftId),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadRow {
    pub label: SharedString,
    pub location: SharedString,
    pub goal: ThreadGoal,
}

pub fn thread_rows(threads: &[PlacedThread], drafts: &[PlacedDraft]) -> Vec<ThreadRow> {
    let open_rows = threads
        .iter()
        .filter(|placed| placed.thread.is_open())
        .map(|placed| {
            let thread = &placed.thread;
            let label = thread
                .notes
                .first()
                .map(|note| first_line(&note.shown))
                .unwrap_or_default();
            let location = match &thread.spot {
                Spot::General => SharedString::from("Overview"),
                Spot::Diff(anchor) | Spot::Outdated(anchor) => short_location(anchor),
            };
            ThreadRow {
                label,
                location,
                goal: ThreadGoal::Thread(thread.thread_id.clone()),
            }
        });
    let draft_rows = drafts.iter().map(|placed| ThreadRow {
        label: first_line(&placed.draft.body),
        location: short_location(&placed.draft.anchor),
        goal: ThreadGoal::Draft(placed.draft.draft_id),
    });
    open_rows.chain(draft_rows).collect()
}

#[allow(clippy::too_many_arguments)]
pub fn view(
    overlay: &Overlay,
    mode: Option<DiffMode>,
    whitespace: Option<bool>,
    viewed: Option<bool>,
    files: &[Arc<str>],
    threads: &[ThreadRow],
    mr: bool,
    edit: bool,
    change_rows: Vec<(&'static str, Box<dyn Action>)>,
    window: &Window,
    cx: &App,
) -> Command {
    let command = palette(overlay.state(), window);

    match overlay {
        Overlay::Commands(_) => {
            let diff_mode = mode.map(|mode| match mode {
                DiffMode::Split => command_item("Unified diff", Box::new(ToggleDiffMode)),
                _ => command_item("Split diff", Box::new(ToggleDiffMode)),
            });
            let hide_whitespace = whitespace.map(|hidden| {
                let label = if hidden {
                    "Show whitespace changes"
                } else {
                    "Hide whitespace changes"
                };
                command_item(label, Box::new(ToggleWhitespace))
            });

            let hide_viewed = viewed.map(|hidden| {
                let label = if hidden {
                    "Show viewed files"
                } else {
                    "Hide viewed files"
                };
                command_item(label, Box::new(ToggleViewedHidden))
            });
            let mark_viewed = mode
                .map(|_| command_item("Mark viewed and go to next", Box::new(MarkViewedAndNext)));
            let file_tree = whitespace
                .map(|_| command_item("Show files as tree or list", Box::new(ToggleFileTree)));
            let refresh =
                whitespace.map(|_| command_item("Refresh the review", Box::new(RefreshReview)));
            let go_to_file = whitespace.map(|_| command_item("Go to file", Box::new(GoToFile)));
            let switch_review =
                whitespace.map(|_| command_item("Switch review", Box::new(SwitchReview)));
            let go_to_thread =
                (!threads.is_empty()).then(|| command_item("Go to thread…", Box::new(GoToThread)));
            let finish_review = whitespace.map(|_| {
                if mr {
                    command_item("Submit review", Box::new(SubmitReview))
                } else {
                    command_item("Export review", Box::new(ExportReview))
                }
            });

            let command = command.placeholder("Search commands").items(
                [
                    command_item("Toggle files panel", Box::new(ToggleSidebar)),
                    command_item("Focus files panel", Box::new(FocusSidebar)),
                    command_item("Toggle assistant panel", Box::new(ToggleAssistant)),
                    command_item("Toggle terminal panel", Box::new(ToggleTerminal)),
                    command_item("Toggle zen mode", Box::new(ToggleZen)),
                ]
                .into_iter()
                .chain(diff_mode)
                .chain(hide_whitespace)
                .chain(hide_viewed)
                .chain(go_to_thread)
                .chain([command_item(
                    "Keyboard shortcuts",
                    Box::new(ShowKeyboardShortcuts),
                )])
                .chain(mark_viewed)
                .chain(file_tree)
                .chain(refresh)
                .chain(go_to_file)
                .chain(switch_review)
                .chain([command_item("Switch project", Box::new(SwitchProject))])
                .chain(finish_review)
                .chain(
                    change_rows
                        .into_iter()
                        .map(|(label, action)| command_item(label, action)),
                )
                .chain([
                    command_item("Open folder…", Box::new(OpenFolder)),
                    command_item("Toggle theme", Box::new(ToggleTheme)),
                    command_item("Settings", Box::new(OpenSettings)),
                ]),
            );
            palette_footer(command, "Run")
        }
        Overlay::Files(_) => {
            let command = command
                .placeholder("Search files")
                .items(files.iter().map(|path| {
                    let (folder, name) = match path.rsplit_once('/') {
                        Some((folder, name)) => (Some(display_text(folder)), display_text(name)),
                        None => (None, display_text(path)),
                    };
                    let full = display_text(path);
                    CommandItem::new().label(full.clone()).child(move |_, cx| {
                        file_row(name.clone(), folder.clone(), cx)
                            .id("file-tip")
                            .tooltip(text_tooltip(full.clone()))
                    })
                }));
            palette_footer(command, "Open")
        }
        Overlay::Threads(_) => {
            let command = command
                .placeholder("Search threads")
                .items(threads.iter().map(|row| {
                    let label = row.label.clone();
                    let location = row.location.clone();
                    CommandItem::new().label(label.clone()).child(move |_, cx| {
                        command_row(label.clone(), Some(location.clone()), cx)
                            .test_text(label.clone())
                    })
                }));
            palette_footer(command, "Open")
        }
        Overlay::Shortcuts(_) => {
            let rows: [(&'static str, Box<dyn Action>); 9] = [
                ("Command palette", Box::new(OpenCommandPalette)),
                ("Refresh the review", Box::new(RefreshReview)),
                ("Files panel", Box::new(ToggleSidebar)),
                ("Focus files panel", Box::new(FocusSidebar)),
                ("Assistant panel", Box::new(ToggleAssistant)),
                ("Terminal panel", Box::new(ToggleTerminal)),
                ("Zen mode", Box::new(ToggleZen)),
                ("Settings", Box::new(OpenSettings)),
                ("Keyboard shortcuts", Box::new(ShowKeyboardShortcuts)),
            ];
            let pairs: [KeyPair; 4] = [
                (
                    "Next or previous line",
                    Box::new(NextLine),
                    Box::new(PreviousLine),
                ),
                (
                    "Next or previous change",
                    Box::new(NextChange),
                    Box::new(PreviousChange),
                ),
                (
                    "Next or previous thread",
                    Box::new(NextThread),
                    Box::new(PreviousThread),
                ),
                (
                    "Next or previous file",
                    Box::new(NextFile),
                    Box::new(PreviousFile),
                ),
            ];
            let navigate: [(&'static str, Box<dyn Action>); 2] = [
                ("Go to file", Box::new(GoToFile)),
                ("Open in editor", Box::new(OpenInEditor)),
            ];
            let mut navigate_items = pair_items(pairs, cx);
            navigate_items.extend(shortcut_items(navigate, cx));
            let review: [(&'static str, Box<dyn Action>); 9] = [
                ("Comment", Box::new(Comment)),
                ("Suggest change", Box::new(SuggestChange)),
                ("Mark viewed and go to next", Box::new(MarkViewedAndNext)),
                ("Unified or split", Box::new(ToggleDiffMode)),
                ("Stage file and go to next", Box::new(StageFile)),
                ("Stage hunk and go to next", Box::new(StageHunk)),
                ("Stage hunk and go back", Box::new(StageHunkAndPrevious)),
                ("Write commit message", Box::new(WriteCommit)),
                ("Commit", Box::new(Commit)),
            ];
            let add_label = if edit {
                "Save"
            } else if mr {
                "Add to review"
            } else {
                "Comment"
            };
            let mut comment_box: Vec<(&'static str, Box<dyn Action>)> =
                vec![(add_label, Box::new(AddComment))];
            if mr && !edit {
                comment_box.push(("Comment now", Box::new(CommentNow)));
            }
            comment_box.push(("Cancel", Box::new(CancelComment)));
            let reply_field = mr.then(|| {
                let add: (&'static str, Box<dyn Action>) =
                    ("Add the reply to your review", Box::new(AddComment));
                ("Reply field", shortcut_items([add], cx))
            });
            let command = [
                ("Navigate", navigate_items),
                ("Review", shortcut_items(review, cx)),
                ("Comment box", shortcut_items(comment_box, cx)),
            ]
            .into_iter()
            .chain(reply_field)
            .filter(|(_, items)| !items.is_empty())
            .fold(
                command.placeholder("Search shortcuts"),
                |command, (label, items)| {
                    command.group(CommandGroup::new().label(label).items(items))
                },
            );

            let command = command.group(
                CommandGroup::new()
                    .label("App")
                    .items(shortcut_items(rows, cx)),
            );
            palette_footer(command, "Run")
        }
    }
}

fn command_item(label: &'static str, action: Box<dyn Action>) -> CommandItem {
    CommandItem::new()
        .label(label)
        .action(action.boxed_clone())
        .child(move |_, cx| command_row(label, key_text(action.as_ref(), cx), cx))
}

fn shortcut_items(
    rows: impl IntoIterator<Item = (&'static str, Box<dyn Action>)>,
    cx: &App,
) -> Vec<CommandItem> {
    rows.into_iter()
        .filter_map(|(label, action)| {
            let keys = key_text(action.as_ref(), cx)?;
            Some(shortcut_item(label, keys, action))
        })
        .collect()
}

fn pair_items(rows: impl IntoIterator<Item = KeyPair>, cx: &App) -> Vec<CommandItem> {
    rows.into_iter()
        .filter_map(|(label, next, previous)| {
            let keys = format!(
                "{} / {}",
                key_text(next.as_ref(), cx)?,
                key_text(previous.as_ref(), cx)?
            );
            Some(shortcut_item(label, keys.into(), next))
        })
        .collect()
}

fn shortcut_item(label: &'static str, keys: SharedString, action: Box<dyn Action>) -> CommandItem {
    CommandItem::new()
        .label(label)
        .action(action)
        .child(move |_, cx| shortcut_row(label, keys.clone(), cx))
}
