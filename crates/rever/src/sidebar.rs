use std::sync::Arc;

use gpui_kit::{
    App, ClipboardItem, Context, Div, Entity, EventEmitter, Focusable as _, Hsla,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, SharedString, Stateful,
    Styled as _, Subscription, TestSupportExt as _, WeakEntity, Window,
    base::ObservedElement,
    component::{Icon, h_flex, list::ListItem, menu::PopupMenuItem, tree::TreeState},
    div, px,
};
use rever_core::{Change, FileStatus, Part, UiMsg};
use rever_ui::{MENU_ROW_HEIGHT, Palette, option_row};

use crate::targets::display_text;

// no git path starts with "/", so the id can't name a file
pub const OVERVIEW: &str = "/overview";
pub const ROW_HEIGHT: f32 = 26.;
pub const COMMIT_ROW_HEIGHT: f32 = 30.;
pub const INDENT_BASE: f32 = 12.;
const INDENT_STEP: f32 = 14.;
pub const TREE_ICON_SIZE: f32 = 14.;
const TREE_PADDING: f32 = 5.;
const TREE_GAP: f32 = 7.;
const GUIDE_WIDTH: f32 = 1.;
const ROW_PADDING_RIGHT: f32 = 6.;
pub const TREE_PADDING_TOP: f32 = 8.;
pub const TREE_PADDING_BOTTOM: f32 = 14.;

pub enum SidebarEvent {
    Send(UiMsg),
    Jump(Arc<str>),
    Show(Part, Arc<str>),
    Change(Change),
    Say(&'static str),
    Overview,
    ShowNew,
}

pub fn selected_file(tree: &Entity<TreeState>, window: &Window, cx: &App) -> Option<Arc<str>> {
    let tree = tree.read(cx);
    // a row's context menu sends `Confirm` through the view too
    if !tree.focus_handle(cx).is_focused(window) {
        return None;
    }
    let entry = tree.selected_entry()?;
    (!entry.is_folder()).then(|| Arc::from(&*entry.item().id))
}

// the kit's tree starts at row 1 when nothing is selected
pub fn select_first(tree: &Entity<TreeState>, cx: &mut App) {
    tree.update(cx, |tree, cx| {
        if tree.selected_index().is_none() && tree.entry(0).is_some() {
            tree.set_selected_index(Some(0), cx);
        }
    });
}

pub fn select_first_on_focus<V: 'static>(
    tree: &Entity<TreeState>,
    window: &mut Window,
    cx: &mut Context<V>,
) -> Subscription {
    let handle = tree.focus_handle(cx);
    let tree = tree.clone();
    cx.on_focus_in(&handle, window, move |_, window, cx| {
        // a mouse press focuses before its click selects, so the first row would flash
        if window.last_input_was_keyboard() {
            let tree = tree.clone();
            // a change made while the focus moves asks for no new frame
            cx.defer_in(window, move |_, _, cx| select_first(&tree, cx));
        }
    })
}

pub fn file_color(status: FileStatus, palette: &Palette) -> Hsla {
    match status {
        FileStatus::Added => palette.add,
        FileStatus::Deleted => palette.error,
        FileStatus::Modified | FileStatus::Renamed | FileStatus::TypeChanged => palette.modified,
    }
}

pub fn tree_row(path: &str, depth: usize, palette: &Palette) -> Div {
    h_flex()
        .relative()
        .w_full()
        .h(px(ROW_HEIGHT))
        .pl(px(TREE_PADDING + depth as f32 * INDENT_STEP))
        .pr(px(ROW_PADDING_RIGHT))
        .gap(px(TREE_GAP))
        .children((0..depth).map(|level| {
            div()
                .id(SharedString::from(format!("guide-{path}-{level}")))
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(INDENT_BASE + level as f32 * INDENT_STEP))
                .w(px(GUIDE_WIDTH))
                .bg(palette.line)
                .test_support()
        }))
}

pub fn focus_border(palette: &Palette) -> ObservedElement<Stateful<Div>> {
    div()
        .id("focus-border")
        .absolute()
        .inset_0()
        .border_1()
        .border_color(palette.accent)
        .test_support()
}

// the menu stops the press before the kit's row can see it
pub fn select_on_right_press(row: ListItem, tree: &Entity<TreeState>, index: usize) -> ListItem {
    let tree = tree.clone();
    row.on_mouse_down(MouseButton::Right, move |_, _, cx| {
        tree.update(cx, |tree, cx| tree.set_selected_index(Some(index), cx));
    })
}

pub fn folder_icon(path: &str, open: bool, palette: &Palette) -> impl IntoElement + use<> {
    let icon = if open {
        "icons/folder-open.svg"
    } else {
        "icons/folder-closed.svg"
    };

    div()
        .id(SharedString::from(format!("folder-icon-{path}")))
        .flex_none()
        .child(
            Icon::default()
                .path(icon)
                .size(px(TREE_ICON_SIZE))
                .text_color(palette.faint),
        )
        .test_support()
}

pub fn menu_row(label: &'static str, on_click: impl Fn(&mut App) + 'static) -> PopupMenuItem {
    PopupMenuItem::element(move |_, cx| option_row(label, None, cx).h(px(MENU_ROW_HEIGHT)))
        .accessibility_label(label)
        .on_click(move |_, _, cx| on_click(cx))
}

pub fn copy_path_item<V: EventEmitter<SidebarEvent>>(
    view: WeakEntity<V>,
    path: Arc<str>,
) -> PopupMenuItem {
    menu_row("Copy path", move |cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(display_text(&path).to_string()));
        view.update(cx, |_, cx| cx.emit(SidebarEvent::Say("Path copied")))
            .ok();
    })
}
