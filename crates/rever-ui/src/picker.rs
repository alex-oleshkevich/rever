use std::rc::Rc;

use gpui_kit::component::button::Button;
use gpui_kit::component::command::{CommandGroup, CommandItem, CommandState};
use gpui_kit::component::popover::Popover;
use gpui_kit::{
    Anchor, App, AppContext as _, BoxShadow, Context, ElementId, Entity, EventEmitter,
    Focusable as _, Pixels, SharedString, StyleRefinement, Styled as _, Window, px,
};

use crate::chrome::PICKER_MAX_WIDTH;
use crate::palette::{named_row, palette};
use crate::theme::Palette;

const PICKER_MIN_WIDTH: f32 = 220.;
const POPOVER_PADDING: f32 = 4.;
const POPOVER_BORDER: f32 = 1.;
const POPOVER_RADIUS: f32 = 6.;
const SHADOW_OFFSET_Y: f32 = 12.;
const SHADOW_BLUR: f32 = 20.;
// both sides of the popover's padding and border
const POPOVER_FRAME: f32 = 2. * (POPOVER_PADDING + POPOVER_BORDER);
// both sides of the list (p_1) and row (px_2)
const ROW_INSET_REMS: f32 = 1.5;
// named_row's gap, and the text size of the kit's command row (text_sm)
const DETAIL_GAP: f32 = 8.;
const DETAIL_TEXT_REMS: f32 = 0.875;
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
        let command = cx.new(|cx| CommandState::new(window, cx));
        // the workspace builds rows from the query, so it must re-render on each keystroke
        cx.observe(&command, |_, _, cx| cx.notify()).detach();
        Self {
            command,
            open: false,
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn query(&self, cx: &App) -> SharedString {
        self.command.read(cx).query(cx)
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

// no `.checked`: the kit only draws a check icon for it
fn command_item(item: &PickerItem) -> CommandItem {
    let label = item.label.clone();
    let detail = item.detail.clone();
    let current = item.current;
    let keywords = detail.as_ref().map(|detail| format!("{detail}/{label}"));
    let name = detail.as_ref().map_or_else(
        || label.clone(),
        |detail| format!("{label} {detail}").into(),
    );

    CommandItem::new()
        // the accessible name: two projects can share a label
        .label(name)
        .keywords(keywords)
        .child(move |_, cx| {
            let colors = cx.global::<Palette>();
            let color = if current { colors.accent } else { colors.text };
            named_row(label.clone(), detail.clone(), color, cx)
        })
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

    let mut width = window.rem_size() * ROW_INSET_REMS + px(POPOVER_FRAME + ROUNDING_SLACK);
    if let Some(label) = longest(items().map(|item| &item.label)) {
        width += shaped(label, window.rem_size());
    }
    if let Some(detail) = longest(items().filter_map(|item| item.detail.as_ref())) {
        width += px(DETAIL_GAP) + shaped(detail, window.rem_size() * DETAIL_TEXT_REMS);
    }

    width
        .ceil()
        .max(px(PICKER_MIN_WIDTH))
        .min(px(PICKER_MAX_WIDTH))
}

// apply last: it replaces the padding, shadow and radius the kit's popover sets
pub fn popover_frame(popover: Popover, cx: &App) -> Popover {
    let colors = cx.global::<Palette>();

    popover
        .p(px(POPOVER_PADDING))
        .border(px(POPOVER_BORDER))
        .border_color(colors.line_strong)
        .rounded(px(POPOVER_RADIUS))
        .shadow(vec![
            BoxShadow::new(px(0.), px(SHADOW_OFFSET_Y), colors.shadow).blur_radius(px(SHADOW_BLUR)),
        ])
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

    let popover = Popover::new(id)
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
                let mut list = palette(&command, window)
                    .w(picker_width(&sections, window) - px(POPOVER_FRAME))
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
        });

    popover_frame(popover, cx)
}
