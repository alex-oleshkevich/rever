use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::{Action, SharedString, Styled as _, px};

use crate::keys::key_text;
use crate::palette::{disabled_option_row, option_row};

const MENU_MIN_WIDTH: f32 = 200.;
pub const MENU_ROW_HEIGHT: f32 = 24.;

pub fn menu(menu: PopupMenu) -> PopupMenu {
    menu.min_w(px(MENU_MIN_WIDTH))
}

pub fn menu_entry(
    menu: PopupMenu,
    label: impl Into<SharedString>,
    action: Box<dyn Action>,
) -> PopupMenu {
    menu_entry_with_disabled(menu, label, false, action)
}

pub fn menu_entry_with_disabled(
    menu: PopupMenu,
    label: impl Into<SharedString>,
    disabled: bool,
    action: Box<dyn Action>,
) -> PopupMenu {
    let label = label.into();
    let row_label = label.clone();
    let row_action = action.boxed_clone();

    menu.item(
        PopupMenuItem::element(move |_, cx| {
            let label = row_label.clone();
            let keys = key_text(row_action.as_ref(), cx);
            let row = if disabled {
                disabled_option_row(label, keys, cx)
            } else {
                option_row(label, keys, cx)
            };

            row.h(px(MENU_ROW_HEIGHT))
        })
        .disabled(disabled)
        .action(action)
        .accessibility_label(label),
    )
}
