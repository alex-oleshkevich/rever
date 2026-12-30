use std::rc::Rc;

use gpui_kit::base::TestTextExt as _;
use gpui_kit::component::IndexPath;
use gpui_kit::component::button::Button;
use gpui_kit::component::command::{CommandGroup, CommandItem, CommandState};
use gpui_kit::component::popover::Popover;
use gpui_kit::{
    Anchor, App, AppContext as _, BoxShadow, Context, ElementId, Entity, EventEmitter,
    Focusable as _, IntoElement as _, ParentElement as _, Pixels, SharedString, Size,
    StyleRefinement, Styled as _, Window, div, px,
};

use crate::chrome::PICKER_MAX_WIDTH;
use crate::palette::{named_row, palette};
use crate::rem_scope::{kit_rem, rem_scope};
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
// the kit's py_1p5 around a row
const ITEM_PADDING_REMS: f32 = 0.375;
const NOTE_PADDING_X: f32 = 10.;
const NOTE_PADDING_Y: f32 = 8.;
const NOTE_TEXT_SIZE: f32 = 12.;
// gpui rounds each padding and gap to device pixels on its own
const ROUNDING_SLACK: f32 = 4.;

#[derive(Clone, Debug, PartialEq)]
pub struct PickerItem {
    pub label: SharedString,
    pub detail: Option<SharedString>,
    pub current: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PickerSection {
    pub heading: Option<SharedString>,
    pub items: Vec<PickerItem>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PickerRows {
    pub sections: Vec<PickerSection>,
    pub note: Option<SharedString>,
}

impl From<Vec<Vec<PickerItem>>> for PickerRows {
    fn from(sections: Vec<Vec<PickerItem>>) -> Self {
        let sections = sections
            .into_iter()
            .map(|items| PickerSection {
                heading: None,
                items,
            })
            .collect();

        Self {
            sections,
            note: None,
        }
    }
}

pub struct PickerOpened;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PickerPicked {
    pub section: usize,
    pub row: usize,
}

#[derive(PartialEq)]
struct Drawn {
    rows: Rc<PickerRows>,
    rem: Pixels,
    viewport: Size<Pixels>,
}

pub struct PickerState {
    command: Entity<CommandState>,
    open: bool,
    drawn: Option<Drawn>,
}

impl EventEmitter<PickerOpened> for PickerState {}
impl EventEmitter<PickerPicked> for PickerState {}

impl PickerState {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let command = cx.new(|cx| CommandState::new(window, cx));
        // the workspace builds rows from the query, so it must re-render on each keystroke
        cx.observe(&command, |_, _, cx| cx.notify()).detach();
        Self {
            command,
            open: false,
            drawn: None,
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
            let first = self.drawn.take().and_then(|drawn| {
                let mut sections = drawn.rows.sections.iter();
                sections.position(|section| !section.items.is_empty())
            });
            self.command.update(cx, |command, cx| {
                command.set_query("", window, cx);
                // the kit keeps the highlight of the last time
                if let Some(section) = first {
                    let index = IndexPath::new(0).section(section);
                    command.set_selected_index(Some(index), window, cx);
                }
            });
            cx.emit(PickerOpened);
        }
        cx.notify();
    }
}

// no `.checked`: the kit only draws a check icon for it
fn command_item(item: &PickerItem, rem: Pixels) -> CommandItem {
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
        .child(move |window, cx| {
            let colors = cx.global::<Palette>();
            let color = if current { colors.accent } else { colors.text };
            // a list with headings is drawn at the kit's rem; the row keeps its height and text
            let extra = (window.rem_size() - rem) * ITEM_PADDING_REMS;
            named_row(label.clone(), detail.clone(), color, cx)
                .text_size(rem * DETAIL_TEXT_REMS)
                .my(-extra)
        })
}

// where the highlighted item went; None when it stayed or is gone, so the kit's choice stands
fn moved_to(drawn: &PickerRows, rows: &PickerRows, highlighted: IndexPath) -> Option<IndexPath> {
    let item = drawn
        .sections
        .get(highlighted.section)?
        .items
        .get(highlighted.row)?;
    let same = |other: &PickerItem| other.label == item.label && other.detail == item.detail;

    // checked first: of two rows that read alike, the second one must stay highlighted
    let stayed = rows
        .sections
        .get(highlighted.section)
        .and_then(|section| section.items.get(highlighted.row))
        .is_some_and(same);
    if stayed {
        return None;
    }

    rows.sections
        .iter()
        .enumerate()
        .find_map(|(section, rows)| {
            let row = rows.items.iter().position(same)?;
            Some(IndexPath::new(row).section(section))
        })
}

// shortcut: longest by characters, not by pixels; shape more rows if a wide-glyph name gets cut
fn longest<'a>(texts: impl Iterator<Item = &'a SharedString>) -> Option<&'a SharedString> {
    texts.max_by_key(|text| text.chars().count())
}

fn picker_width(sections: &[PickerSection], list_rem: Pixels, window: &Window) -> Pixels {
    let items = || sections.iter().flat_map(|section| &section.items);
    let shaped = |text: &SharedString, size: Pixels| {
        let run = window.text_style().to_run(text.len());
        let line = window
            .text_system()
            .shape_line(text.clone(), size, &[run], None);
        line.width
    };

    let mut width = list_rem * ROW_INSET_REMS + px(POPOVER_FRAME + ROUNDING_SLACK);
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
    rows: impl Into<PickerRows>,
    cx: &App,
) -> Popover {
    let picker = state.read(cx);
    let command = picker.command.clone();
    let focus = command.read(cx).focus_handle(cx);
    let rows = Rc::new(rows.into());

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
            move |_, window, cx| {
                let confirm = state.clone();
                let cancel = state.clone();

                let rem = window.rem_size();
                // an empty heading group counts too, so the search field doesn't jump
                let headed = rows
                    .sections
                    .iter()
                    .any(|section| section.heading.is_some());
                let list_rem = if headed { kit_rem(cx) } else { rem };

                let drawn = Drawn {
                    rows: rows.clone(),
                    rem,
                    viewport: window.viewport_size(),
                };
                let last = state.update(cx, |picker, _| picker.drawn.replace(drawn));
                let same = state.read(cx).drawn == last;
                // the kit lays out every row again for each new `Command`, and draws this state
                if same {
                    return rem_scope(list_rem, command.clone().into_any_element());
                }

                let highlighted = command.read(cx).selected_index();
                let moved = last
                    .zip(highlighted)
                    .and_then(|(last, old)| moved_to(&last.rows, &rows, old));
                if let Some(index) = moved {
                    let command = command.clone();
                    // the kit knows the new rows only after it drew them
                    window.defer(cx, move |window, cx| {
                        command.update(cx, |command, cx| {
                            command.set_selected_index(Some(index), window, cx);
                        });
                    });
                }

                let mut list = palette(&command, window)
                    .w(picker_width(&rows.sections, list_rem, window) - px(POPOVER_FRAME))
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

                for (index, section) in rows.sections.iter().enumerate() {
                    if index > 0 && section.heading.is_none() && !section.items.is_empty() {
                        list = list.separator();
                    }
                    let mut group = CommandGroup::new()
                        .items(section.items.iter().map(|item| command_item(item, rem)));
                    if let Some(heading) = &section.heading {
                        group = group.label(heading.clone());
                    }
                    list = list.group(group);
                }

                // a footer, not a row: the kit filters rows by the query, disabled ones too
                if let Some(note) = rows.note.clone() {
                    list = list.footer(move |_, _, cx| {
                        let colors = cx.global::<Palette>();
                        div()
                            .px(px(NOTE_PADDING_X))
                            .py(px(NOTE_PADDING_Y))
                            .border_t_1()
                            .border_color(colors.line)
                            .text_size(px(NOTE_TEXT_SIZE))
                            .text_color(colors.faint)
                            .child(div().child(note.clone()).test_text(note.clone()))
                    });
                }

                rem_scope(list_rem, list.into_any_element())
            }
        });

    popover_frame(popover, cx)
}
