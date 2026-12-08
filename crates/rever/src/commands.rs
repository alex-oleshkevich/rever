use gpui_kit::component::Disableable as _;
use gpui_kit::component::command::{Command, CommandGroup, CommandItem, CommandState};
use gpui_kit::{Action, App, Entity, Window};
use rever_ui::{key_text, option_row, palette, shortcut_row};

use crate::settings::OpenSettings;
use crate::workspace::{
    OpenCommandPalette, OpenFolder, ShowKeyboardShortcuts, ToggleAssistant, ToggleSidebar,
    ToggleTerminal, ToggleZen,
};

pub enum Overlay {
    Commands(Entity<CommandState>),
    Shortcuts(Entity<CommandState>),
}

impl Overlay {
    pub fn state(&self) -> &Entity<CommandState> {
        match self {
            Self::Commands(state) | Self::Shortcuts(state) => state,
        }
    }
}

pub fn view(overlay: &Overlay, window: &Window, cx: &App) -> Command {
    let command = palette(overlay.state(), window);

    match overlay {
        Overlay::Commands(_) => command.items([
            command_item("Toggle files panel", Box::new(ToggleSidebar)),
            command_item("Toggle assistant panel", Box::new(ToggleAssistant)),
            command_item("Toggle terminal panel", Box::new(ToggleTerminal)),
            command_item("Toggle zen mode", Box::new(ToggleZen)),
            command_item("Keyboard shortcuts", Box::new(ShowKeyboardShortcuts)),
            command_item("Open folder…", Box::new(OpenFolder)),
            command_item("Open settings", Box::new(OpenSettings)),
        ]),
        Overlay::Shortcuts(_) => {
            let rows: [(&'static str, Box<dyn Action>); 6] = [
                ("Command palette", Box::new(OpenCommandPalette)),
                ("Files panel", Box::new(ToggleSidebar)),
                ("Assistant panel", Box::new(ToggleAssistant)),
                ("Terminal panel", Box::new(ToggleTerminal)),
                ("Zen mode", Box::new(ToggleZen)),
                ("Keyboard shortcuts", Box::new(ShowKeyboardShortcuts)),
            ];
            let items = rows.into_iter().filter_map(|(label, action)| {
                let keys = key_text(action.as_ref(), cx)?;
                Some(
                    CommandItem::new()
                        .label(label)
                        .disabled(true)
                        .child(move |_, cx| shortcut_row(label, keys.clone(), cx)),
                )
            });

            command.group(CommandGroup::new().label("App").items(items))
        }
    }
}

fn command_item(label: &'static str, action: Box<dyn Action>) -> CommandItem {
    CommandItem::new()
        .label(label)
        .action(action.boxed_clone())
        .child(move |_, cx| option_row(label, key_text(action.as_ref(), cx), cx))
}
