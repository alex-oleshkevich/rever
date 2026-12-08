use std::rc::Rc;

use gpui_kit::component::button::Button;
use gpui_kit::component::command::{CommandGroup, CommandItem, CommandState};
use gpui_kit::component::popover::Popover;
use gpui_kit::{
    Anchor, App, AppContext as _, Context, ElementId, Entity, EventEmitter, Focusable as _,
    SharedString, Styled as _, Window, px,
};

use crate::{option_row, palette};

const PICKER_MIN_WIDTH: f32 = 220.;

#[derive(Clone, Debug, PartialEq)]
pub struct PickerItem {
    pub label: SharedString,
    pub detail: Option<SharedString>,
    pub current: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PickerPicked {
    pub section: usize,
    pub row: usize,
}

pub struct PickerState {
    command: Entity<CommandState>,
    open: bool,
}

impl EventEmitter<PickerPicked> for PickerState {}

impl PickerState {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            command: cx.new(|cx| CommandState::new(window, cx)),
            open: false,
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn set_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.open = open;
        if open {
            self.command
                .update(cx, |command, cx| command.set_query("", window, cx));
        }
        cx.notify();
    }
}

fn command_item(item: &PickerItem) -> CommandItem {
    let label = item.label.clone();
    let detail = item.detail.clone();

    CommandItem::new()
        .label(item.label.clone())
        .checked(item.current)
        .child(move |_, cx| option_row(label.clone(), detail.clone(), cx))
}

pub fn picker_popover(
    id: impl Into<ElementId>,
    trigger: Button,
    state: &Entity<PickerState>,
    sections: Vec<Vec<PickerItem>>,
    cx: &App,
) -> Popover {
    let picker = state.read(cx);
    let command = picker.command.clone();
    let focus = command.read(cx).focus_handle(cx);
    let sections = Rc::new(sections);

    Popover::new(id)
        .anchor(Anchor::TopLeft)
        .trigger(trigger)
        .open(picker.open)
        .track_focus(&focus)
        .min_w(px(PICKER_MIN_WIDTH))
        .on_open_change({
            let state = state.clone();
            move |open, window, cx| {
                state.update(cx, |picker, cx| picker.set_open(*open, window, cx));
            }
        })
        .content({
            let state = state.clone();
            move |_, window, _| {
                let confirm = state.clone();
                let cancel = state.clone();
                let mut list = palette(&command, window)
                    .on_confirm(move |index_path, window, cx| {
                        confirm.update(cx, |picker, cx| {
                            picker.set_open(false, window, cx);
                            cx.emit(PickerPicked {
                                section: index_path.section,
                                row: index_path.row,
                            });
                        });
                    })
                    .on_cancel(move |window, cx| {
                        cancel.update(cx, |picker, cx| picker.set_open(false, window, cx));
                    });

                for (index, section) in sections.iter().enumerate() {
                    if index > 0 {
                        list = list.separator();
                    }
                    list = list.group(CommandGroup::new().items(section.iter().map(command_item)));
                }

                list
            }
        })
}
