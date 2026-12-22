use std::rc::Rc;

use gpui_kit::component::button::Button;
use gpui_kit::component::command::{CommandGroup, CommandItem, CommandState};
use gpui_kit::component::popover::Popover;
use gpui_kit::{
    Anchor, App, AppContext as _, Context, ElementId, Entity, EventEmitter, Focusable as _, Pixels,
    SharedString, StyleRefinement, Styled as _, Window, px,
};

use crate::chrome::PICKER_MAX_WIDTH;
use crate::{option_row, palette};

const PICKER_MIN_WIDTH: f32 = 220.;
const POPOVER_PADDING_REMS: f32 = 0.75;
// both sides of the popover (p_3), list (p_1) and row (px_2), then gap_2 and the xsmall check
const ROW_INSET_REMS: f32 = 4.25;
// option_row's gap plus the detail's left padding, and its text size
const DETAIL_GAP: f32 = 32.;
const DETAIL_TEXT_SIZE: f32 = 12.;
// gpui rounds each padding and gap to device pixels on its own
const ROUNDING_SLACK: f32 = 4.;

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

// shortcut: longest by characters, not by pixels; shape more rows if a wide-glyph name gets cut
fn longest<'a>(texts: impl Iterator<Item = &'a SharedString>) -> Option<&'a SharedString> {
    texts.max_by_key(|text| text.chars().count())
}

fn picker_width(sections: &[Vec<PickerItem>], window: &Window) -> Pixels {
    let items = || sections.iter().flatten();
    let shaped = |text: &SharedString, size: Pixels| {
        let run = window.text_style().to_run(text.len());
        let line = window
            .text_system()
            .shape_line(text.clone(), size, &[run], None);
        line.width
    };

    let mut width = window.rem_size() * ROW_INSET_REMS + px(ROUNDING_SLACK);
    if let Some(label) = longest(items().map(|item| &item.label)) {
        width += shaped(label, window.rem_size());
    }
    if let Some(detail) = longest(items().filter_map(|item| item.detail.as_ref())) {
        width += px(DETAIL_GAP) + shaped(detail, px(DETAIL_TEXT_SIZE));
    }

    width
        .ceil()
        .max(px(PICKER_MIN_WIDTH))
        .min(px(PICKER_MAX_WIDTH))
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
        // lets a long title shrink instead of pushing the buttons after it out of the window
        .trigger_style(StyleRefinement::default().min_w_0())
        .open(picker.open)
        .track_focus(&focus)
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
                let padding = window.rem_size() * (2. * POPOVER_PADDING_REMS);
                let mut list = palette(&command, window)
                    .w(picker_width(&sections, window) - padding)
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
