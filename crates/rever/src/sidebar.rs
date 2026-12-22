use std::sync::Arc;

use gpui_kit::{
    ClipboardItem, EventEmitter, Hsla, Styled as _, WeakEntity, component::menu::PopupMenuItem, px,
};
use rever_core::{FileStatus, UiMsg};
use rever_ui::{Palette, option_row};

pub const ROW_HEIGHT: f32 = 26.;
pub const COMMIT_ROW_HEIGHT: f32 = 30.;
pub const INDENT_BASE: f32 = 12.;
pub const INDENT_STEP: f32 = 14.;
pub const MENU_ROW_HEIGHT: f32 = 30.;

pub enum SidebarEvent {
    Send(UiMsg),
    Jump(Arc<str>),
    Say(&'static str),
}

pub fn file_color(status: FileStatus, palette: &Palette) -> Hsla {
    match status {
        FileStatus::Added => palette.add,
        FileStatus::Deleted => palette.error,
        FileStatus::Modified | FileStatus::Renamed | FileStatus::TypeChanged => palette.modified,
    }
}

pub fn menu_row(
    label: &'static str,
    on_click: impl Fn(&mut gpui_kit::App) + 'static,
) -> PopupMenuItem {
    PopupMenuItem::element(move |_, cx| option_row(label, None, cx).h(px(MENU_ROW_HEIGHT)))
        .accessibility_label(label)
        .on_click(move |_, _, cx| on_click(cx))
}

pub fn copy_path_item<V: EventEmitter<SidebarEvent>>(
    view: WeakEntity<V>,
    path: Arc<str>,
) -> PopupMenuItem {
    menu_row("Copy path", move |cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(path.to_string()));
        view.update(cx, |_, cx| cx.emit(SidebarEvent::Say("Path copied")))
            .ok();
    })
}
