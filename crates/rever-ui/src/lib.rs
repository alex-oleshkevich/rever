mod chrome;
mod keys;
mod menu;
mod palette;
mod picker;
mod rem_scope;
mod theme;
mod tree;
mod workbench;

use gpui_kit::component::TitleBar;
use gpui_kit::{
    App, Bounds, Global, Pixels, Size, TitlebarOptions, WindowBounds, WindowDecorations,
    WindowOptions,
};

pub use chrome::{
    EMPTY_MAX_WIDTH, empty_state, failed_state, icon_button, inset_ring, muted_picker,
    notice_button, outline_button, page_tab, panel_head, panel_title, picker, primary_button,
    segment_button, segment_group, setting_frame, setting_row, start_row, status_bar, status_note,
    tab_button, text_button, title_bar, window_controls,
};
pub use keys::{hint, key_text, keycaps};
pub use menu::{MENU_ROW_HEIGHT, menu, menu_entry, menu_entry_with_disabled};
pub use palette::{
    command_row, disabled_option_row, file_row, option_row, palette, palette_footer, palette_layer,
    shortcut_row,
};
pub use picker::{
    PickerItem, PickerOpened, PickerPicked, PickerRows, PickerSection, PickerState, picker_popover,
    popover_frame,
};
pub use rem_scope::{KIT_REM_SCALE, kit_rem, rem_scope};
pub use theme::{Palette, apply_theme, first_installed, set_fonts};
pub use tree::path_tree;
pub use workbench::{Panel, Panels, PanelsChanged, Side, WorkbenchState, workbench};

#[derive(Clone, Copy, Debug)]
pub struct Metrics {
    pub title_bar: Pixels,
    pub status_bar: Pixels,
    pub panel_head: Pixels,
    pub control: Pixels,
    pub window_control_width: Pixels,
    pub window_min: Size<Pixels>,
    pub window_initial: Size<Pixels>,
}

impl Global for Metrics {}

pub fn init(metrics: Metrics, cx: &mut App) {
    cx.set_global(metrics);
    theme::find_system_fonts(cx);
}

pub fn window_options(app_id: &str, title: &str, cx: &App) -> WindowOptions {
    let metrics = cx.global::<Metrics>();

    WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some(title.to_string().into()),
            ..TitleBar::title_bar_options()
        }),
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            metrics.window_initial,
            cx,
        ))),
        window_min_size: Some(metrics.window_min),
        window_decorations: Some(WindowDecorations::Client),
        app_id: Some(app_id.to_string()),
        ..TitleBar::window_options()
    }
}

pub fn restored_bounds(saved: WindowBounds, cx: &App) -> WindowBounds {
    let metrics = cx.global::<Metrics>();
    let saved_bounds = saved.get_bounds();
    let size = Size {
        width: saved_bounds.size.width.max(metrics.window_min.width),
        height: saved_bounds.size.height.max(metrics.window_min.height),
    };
    let candidate = Bounds {
        origin: saved_bounds.origin,
        size,
    };
    let on_screen = cx
        .displays()
        .iter()
        .any(|display| display.bounds().contains(&candidate.center()));
    let bounds = if on_screen {
        candidate
    } else {
        Bounds::centered(None, size, cx)
    };
    match saved {
        WindowBounds::Windowed(_) => WindowBounds::Windowed(bounds),
        WindowBounds::Maximized(_) => WindowBounds::Maximized(bounds),
        WindowBounds::Fullscreen(_) => WindowBounds::Fullscreen(bounds),
    }
}
