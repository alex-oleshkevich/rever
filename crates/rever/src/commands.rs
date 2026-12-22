use gpui_kit::component::Disableable as _;
use gpui_kit::component::command::{Command, CommandGroup, CommandItem, CommandState};
use gpui_kit::component::diff::DiffMode;
use std::sync::Arc;

use gpui_kit::{Action, App, Entity, SharedString, Window};
use rever_ui::{key_text, option_row, palette, shortcut_row};

use crate::settings::OpenSettings;
use crate::workspace::{
    GoToFile, MarkViewedAndNext, OpenCommandPalette, OpenFolder, ShowKeyboardShortcuts,
    ToggleAssistant, ToggleDiffMode, ToggleFileTree, ToggleSidebar, ToggleTerminal,
    ToggleViewedHidden, ToggleWhitespace, ToggleZen,
};

pub enum Overlay {
    Commands(Entity<CommandState>),
    Shortcuts(Entity<CommandState>),
    Files(Entity<CommandState>),
}

impl Overlay {
    pub fn state(&self) -> &Entity<CommandState> {
        match self {
            Self::Commands(state) | Self::Shortcuts(state) | Self::Files(state) => state,
        }
    }
}

pub fn view(
    overlay: &Overlay,
    mode: Option<DiffMode>,
    whitespace: Option<bool>,
    viewed: Option<bool>,
    files: &[Arc<str>],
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
            let mark_viewed = mode.map(|_| {
                command_item(
                    "Mark file as viewed and go to next",
                    Box::new(MarkViewedAndNext),
                )
            });
            let file_tree = whitespace
                .map(|_| command_item("Show files as tree or list", Box::new(ToggleFileTree)));

            command.items(
                [
                    command_item("Toggle files panel", Box::new(ToggleSidebar)),
                    command_item("Toggle assistant panel", Box::new(ToggleAssistant)),
                    command_item("Toggle terminal panel", Box::new(ToggleTerminal)),
                    command_item("Toggle zen mode", Box::new(ToggleZen)),
                ]
                .into_iter()
                .chain(diff_mode)
                .chain(hide_whitespace)
                .chain(hide_viewed)
                .chain([command_item(
                    "Keyboard shortcuts",
                    Box::new(ShowKeyboardShortcuts),
                )])
                .chain(mark_viewed)
                .chain(file_tree)
                .chain([
                    command_item("Open folder…", Box::new(OpenFolder)),
                    command_item("Open settings", Box::new(OpenSettings)),
                ]),
            )
        }
        Overlay::Files(_) => command.items(
            files
                .iter()
                .map(|path| CommandItem::new().label(SharedString::from(path.to_string()))),
        ),
        Overlay::Shortcuts(_) => {
            let rows: [(&'static str, Box<dyn Action>); 7] = [
                ("Command palette", Box::new(OpenCommandPalette)),
                ("Files panel", Box::new(ToggleSidebar)),
                ("Assistant panel", Box::new(ToggleAssistant)),
                ("Terminal panel", Box::new(ToggleTerminal)),
                ("Zen mode", Box::new(ToggleZen)),
                ("Settings", Box::new(OpenSettings)),
                ("Keyboard shortcuts", Box::new(ShowKeyboardShortcuts)),
            ];
            let navigate: [(&'static str, Box<dyn Action>); 1] =
                [("Go to file", Box::new(GoToFile))];
            let review: [(&'static str, Box<dyn Action>); 2] = [
                ("Mark viewed and go to next", Box::new(MarkViewedAndNext)),
                ("Unified or split", Box::new(ToggleDiffMode)),
            ];
            let command = [
                ("Navigate", shortcut_items(navigate, cx)),
                ("Review", shortcut_items(review, cx)),
            ]
            .into_iter()
            .filter(|(_, items)| !items.is_empty())
            .fold(command, |command, (label, items)| {
                command.group(CommandGroup::new().label(label).items(items))
            });

            command.group(
                CommandGroup::new()
                    .label("App")
                    .items(shortcut_items(rows, cx)),
            )
        }
    }
}

fn command_item(label: &'static str, action: Box<dyn Action>) -> CommandItem {
    CommandItem::new()
        .label(label)
        .action(action.boxed_clone())
        .child(move |_, cx| option_row(label, key_text(action.as_ref(), cx), cx))
}

fn shortcut_items(
    rows: impl IntoIterator<Item = (&'static str, Box<dyn Action>)>,
    cx: &App,
) -> Vec<CommandItem> {
    rows.into_iter()
        .filter_map(|(label, action)| {
            let keys = key_text(action.as_ref(), cx)?;
            Some(
                CommandItem::new()
                    .label(label)
                    .disabled(true)
                    .child(move |_, cx| shortcut_row(label, keys.clone(), cx)),
            )
        })
        .collect()
}
