use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::{Action, SharedString, Styled as _, px};

use crate::keys::key_text;
use crate::palette::option_row;

const MENU_MIN_WIDTH: f32 = 200.;
pub const MENU_ROW_HEIGHT: f32 = 26.;

pub fn menu(menu: PopupMenu) -> PopupMenu {
    menu.min_w(px(MENU_MIN_WIDTH))
}

pub fn menu_entry(
    menu: PopupMenu,
    label: impl Into<SharedString>,
    action: Box<dyn Action>,
) -> PopupMenu {
    let label = label.into();
    let row_label = label.clone();
    let row_action = action.boxed_clone();

    menu.item(
        PopupMenuItem::element(move |_, cx| {
            option_row(row_label.clone(), key_text(row_action.as_ref(), cx), cx)
                .h(px(MENU_ROW_HEIGHT))
        })
        .action(action)
        .accessibility_label(label),
    )
}
