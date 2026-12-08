use std::{sync::Arc, time::Duration};

use gpui_kit::{
    Action, App, AppContext as _, Bounds, Context, Entity, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    Subscription, Task, Window, WindowBounds,
    component::{IconName, ThemeMode, button::Button, command::CommandState, h_flex, v_flex},
    div, point,
    prelude::FluentBuilder as _,
    px, size,
};
use rever_core::{Core, Layout, PanelLayout, Settings, State, Theme, UiMsg, WindowLayout};
use rever_ui::{
    Palette, Panel, Panels, PanelsChanged, Side, WorkbenchState, apply_theme, empty_state,
    icon_button, notice_button, palette_layer, panel_head, panel_title, picker, status_bar,
    tab_button, text_button, title_bar, window_controls, workbench,
};
use tracing::info;

use crate::{
    commands::{self, Overlay},
    keymap,
};

const MESSAGE_SECONDS: u64 = 4;
const CHANGES_TAB: usize = 1;
const GEAR_MARGIN: f32 = 6.;
const TOGGLE_WIDTH: f32 = 24.;
const TOGGLE_HEIGHT: f32 = 22.;
const MESSAGE_PADDING: f32 = 6.;
const NOTICE_GAP: f32 = 2.;
const BUTTON_GAP: f32 = 4.;
const EMPTY_BUTTON_MARGIN: f32 = 4.;
const TERMINAL_HEAD_GAP: f32 = 2.;

gpui_kit::actions!(
    rever,
    [
        ToggleSidebar,
        ToggleAssistant,
        ToggleTerminal,
        ToggleZen,
        OpenCommandPalette,
        ShowKeyboardShortcuts,
        ClosePalette
    ]
);

pub fn bind_keys(cx: &mut App) {
    keymap::init(cx);
    keymap::bind(&[], true, cx);
}

fn bind_keymap(core: &Core, state: &State, cx: &mut App) {
    let rejected = keymap::bind(&state.keymap, state.settings.single_key_shortcuts, cx);
    core.send(UiMsg::KeymapChecked(rejected));
}

pub fn apply_settings(settings: &Settings, cx: &mut App) {
    let (mode, palette) = match settings.theme {
        Theme::Dark => (ThemeMode::Dark, Palette::dark()),
        Theme::Light => (ThemeMode::Light, Palette::light()),
    };
    apply_theme(
        mode,
        palette,
        px(f32::from(settings.ui_font_size)),
        px(f32::from(settings.code_font_size)),
        cx,
    );
    info!(
        theme = ?settings.theme,
        ui_font_size = settings.ui_font_size,
        code_font_size = settings.code_font_size,
        "settings applied"
    );
}

fn panel(layout: PanelLayout) -> Panel {
    Panel {
        open: layout.open,
        size: px(f32::from(layout.size)),
    }
}

fn panel_layout(panel: Panel) -> PanelLayout {
    PanelLayout {
        open: panel.open,
        size: f32::from(panel.size).round() as u16,
    }
}

pub fn layout_from_bounds(bounds: WindowBounds) -> WindowLayout {
    let rect = bounds.get_bounds();
    WindowLayout {
        x: f32::from(rect.origin.x).round() as i32,
        y: f32::from(rect.origin.y).round() as i32,
        width: f32::from(rect.size.width).round() as u32,
        height: f32::from(rect.size.height).round() as u32,
        maximized: !matches!(bounds, WindowBounds::Windowed(_)),
    }
}

pub fn bounds_from_layout(layout: WindowLayout) -> WindowBounds {
    let bounds = Bounds {
        origin: point(px(layout.x as f32), px(layout.y as f32)),
        size: size(px(layout.width as f32), px(layout.height as f32)),
    };
    if layout.maximized {
        WindowBounds::Maximized(bounds)
    } else {
        WindowBounds::Windowed(bounds)
    }
}

pub struct Workspace {
    core: Core,
    state: Arc<State>,
    workbench: Entity<WorkbenchState>,
    focus: FocusHandle,
    sidebar_tab: usize,
    message: Option<SharedString>,
    message_task: Option<Task<()>>,
    window_layout: WindowLayout,
    overlay: Option<Overlay>,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub fn new(core: Core, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut receiver = core.state();
        let state = receiver.borrow().clone();
        bind_keymap(&core, &state, cx);
        let workbench = cx.new(|cx| {
            WorkbenchState::new(
                Panels {
                    left: panel(state.layout.sidebar),
                    bottom: panel(state.layout.terminal),
                    right: panel(state.layout.assistant),
                },
                cx,
            )
        });

        cx.spawn(async move |this, cx| {
            while receiver.changed().await.is_ok() {
                let state = receiver.borrow_and_update().clone();
                if this
                    .update(cx, |this, cx| this.set_state(state, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();

        let subscriptions = vec![
            cx.subscribe(&workbench, |this, _, event: &PanelsChanged, _| {
                let panels = event.0;
                this.core.send(UiMsg::SetLayout(Layout {
                    sidebar: panel_layout(panels.left),
                    terminal: panel_layout(panels.bottom),
                    assistant: panel_layout(panels.right),
                    window: this.state.layout.window,
                }));
            }),
            cx.observe_window_activation(window, |this, window, _| {
                if window.is_window_active() {
                    this.core.send(UiMsg::ReloadSettings);
                    this.core.send(UiMsg::ReloadKeymap);
                }
            }),
            cx.observe_window_bounds(window, |this, window, _| {
                this.window_layout = layout_from_bounds(window.window_bounds());
            }),
        ];

        let focus = cx.focus_handle();
        focus.focus(window, cx);

        Self {
            core,
            state,
            workbench,
            focus,
            sidebar_tab: CHANGES_TAB,
            message: None,
            message_task: None,
            window_layout: layout_from_bounds(window.window_bounds()),
            overlay: None,
            _subscriptions: subscriptions,
        }
    }

    fn set_state(&mut self, state: Arc<State>, cx: &mut Context<Self>) {
        if !Arc::ptr_eq(&self.state.settings, &state.settings) {
            apply_settings(&state.settings, cx);
        }
        if !Arc::ptr_eq(&self.state.keymap, &state.keymap)
            || self.state.settings.single_key_shortcuts != state.settings.single_key_shortcuts
        {
            bind_keymap(&self.core, &state, cx);
        }
        self.state = state;
        cx.notify();
    }

    fn open(
        &mut self,
        overlay: fn(Entity<CommandState>) -> Overlay,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = cx.new(|cx| CommandState::new(window, cx));
        state.focus_handle(cx).focus(window, cx);
        self.overlay = Some(overlay(state));
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.overlay = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn say(&mut self, text: &'static str, cx: &mut Context<Self>) {
        self.message = Some(text.into());
        self.message_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(MESSAGE_SECONDS))
                .await;
            this.update(cx, |this, cx| {
                this.message = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn toggle(&self, side: Side, cx: &mut Context<Self>) {
        self.workbench
            .update(cx, |workbench, cx| workbench.toggle(side, cx));
    }

    fn unavailable(&self, button: Button, cx: &mut Context<Self>) -> Button {
        button.on_click(cx.listener(|this, _, _, cx| this.say("Not available yet", cx)))
    }

    fn panel_toggle(
        &self,
        id: &'static str,
        icon: IconName,
        side: Side,
        label: &'static str,
        action: &dyn Action,
        cx: &mut Context<Self>,
    ) -> Button {
        let panels = self.workbench.read(cx).panels();
        let open = match side {
            Side::Left => panels.left.open,
            Side::Bottom => panels.bottom.open,
            Side::Right => panels.right.open,
        };

        icon_button(id, icon, open, cx)
            .w(px(TOGGLE_WIDTH))
            .h(px(TOGGLE_HEIGHT))
            .tooltip_with_action(label, action, Some("Workspace"))
            .accessibility_label(format!("Toggle {}", label.to_lowercase()))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(side, cx)))
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = *cx.global::<Palette>();
        let zen = self.workbench.read(cx).zen();

        let gear = self.unavailable(
            icon_button("open-settings", IconName::Settings, false, cx)
                .ml(px(GEAR_MARGIN))
                .tooltip("Settings")
                .accessibility_label("Settings"),
            cx,
        );
        let project_picker = self.unavailable(picker("project-picker", "Open a project", cx), cx);
        let title = title_bar(cx).child(
            h_flex()
                .size_full()
                .items_center()
                .gap(px(BUTTON_GAP))
                .child(project_picker)
                .child(div().flex_1())
                .child(gear)
                .child(window_controls(window, cx)),
        );

        let tabs = ["Explorer", "Changes", "History"]
            .into_iter()
            .enumerate()
            .map(|(index, label)| {
                tab_button(
                    format!("sidebar-tab-{}", label.to_lowercase()),
                    label,
                    self.sidebar_tab == index,
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.sidebar_tab = index;
                    cx.notify();
                }))
            })
            .collect::<Vec<_>>();
        let left = v_flex()
            .size_full()
            .child(panel_head(cx).children(tabs))
            .child(div().flex_1());

        let open_folder = self.unavailable(text_button("open-folder", "Open folder…", cx), cx);
        let open_forge =
            self.unavailable(text_button("open-forge", "Open forge repository…", cx), cx);
        let add_ssh = self.unavailable(text_button("add-ssh", "Add ssh remote…", cx), cx);
        let center = empty_state("Open a project", cx)
            .child(open_folder.mt(px(EMPTY_BUTTON_MARGIN)))
            .child(open_forge.mt(px(EMPTY_BUTTON_MARGIN)))
            .child(add_ssh.mt(px(EMPTY_BUTTON_MARGIN)));

        let bottom = v_flex()
            .size_full()
            .child(
                panel_head(cx)
                    .bg(palette.panel)
                    .gap(px(TERMINAL_HEAD_GAP))
                    .child(panel_title("Terminal", cx)),
            )
            .child(div().flex_1());

        let new_chat = self.unavailable(
            icon_button("new-chat", IconName::Plus, false, cx)
                .tooltip("New conversation")
                .accessibility_label("New conversation"),
            cx,
        );
        let right = v_flex()
            .size_full()
            .child(
                panel_head(cx)
                    .child(panel_title("Assistant", cx))
                    .child(div().flex_1())
                    .child(new_chat),
            )
            .child(div().flex_1());

        let notices = self
            .state
            .notices
            .iter()
            .map(|notice| {
                let notice_id = notice.notice_id;
                notice_button(
                    ("notice", notice_id.0),
                    SharedString::from(notice.text.clone()),
                    cx,
                )
                .on_click(cx.listener(move |this, _, _, _| {
                    this.core.send(UiMsg::DismissNotice(notice_id));
                }))
            })
            .collect::<Vec<_>>();
        let sidebar = self.panel_toggle(
            "toggle-sidebar",
            IconName::PanelLeft,
            Side::Left,
            "Files panel",
            &ToggleSidebar,
            cx,
        );
        let terminal = self.panel_toggle(
            "toggle-terminal",
            IconName::PanelBottom,
            Side::Bottom,
            "Terminal panel",
            &ToggleTerminal,
            cx,
        );
        let assistant = self.panel_toggle(
            "toggle-assistant",
            IconName::PanelRight,
            Side::Right,
            "Assistant panel",
            &ToggleAssistant,
            cx,
        );

        v_flex()
            .size_full()
            .relative()
            .text_base()
            .key_context("Workspace")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| this.toggle(Side::Left, cx)))
            .on_action(cx.listener(|this, _: &ToggleAssistant, _, cx| this.toggle(Side::Right, cx)))
            .on_action(cx.listener(|this, _: &ToggleTerminal, _, cx| this.toggle(Side::Bottom, cx)))
            .on_action(cx.listener(|this, _: &ToggleZen, window, cx| {
                this.workbench
                    .update(cx, |workbench, cx| workbench.toggle_zen(cx));
                this.focus.focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenCommandPalette, window, cx| {
                this.open(Overlay::Commands, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ShowKeyboardShortcuts, window, cx| {
                this.open(Overlay::Shortcuts, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ClosePalette, window, cx| this.close(window, cx)))
            .child(title)
            .child(div().flex_1().min_h_0().child(workbench(
                &self.workbench,
                left,
                center,
                bottom,
                right,
                cx,
            )))
            .when(!zen, |root| {
                root.child(
                    status_bar(cx)
                        .child(sidebar)
                        .when_some(self.message.clone(), |bar, message| {
                            bar.child(div().px(px(MESSAGE_PADDING)).child(message))
                        })
                        .child(
                            h_flex()
                                .min_w_0()
                                .overflow_hidden()
                                .gap(px(NOTICE_GAP))
                                .children(notices),
                        )
                        .child(div().flex_1())
                        .child(terminal)
                        .child(assistant),
                )
            })
            .when_some(self.overlay.as_ref(), |root, overlay| {
                let this = cx.entity().downgrade();
                let overlay_id = overlay.state().entity_id();
                let dismiss = this.clone();
                let command =
                    commands::view(overlay, window, cx).on_confirm(move |_, window, cx| {
                        this.update(cx, |this, cx| {
                            let current = this
                                .overlay
                                .as_ref()
                                .map(|overlay| overlay.state().entity_id());
                            if current == Some(overlay_id) {
                                this.close(window, cx);
                            }
                        })
                        .ok();
                    });

                root.child(palette_layer(
                    command,
                    move |window, cx| {
                        dismiss.update(cx, |this, cx| this.close(window, cx)).ok();
                    },
                    cx,
                ))
            })
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        self.core.send(UiMsg::SetWindow(self.window_layout));
        self.core.shutdown();
    }
}
