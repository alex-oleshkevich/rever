use std::rc::Rc;

use gpui_kit::base::{ResizeHandleRenderer, ResizeHandleState, h_resizable, v_resizable};
use gpui_kit::component::{
    ResizablePanelEvent, ResizablePanelGroup, ResizableState, resizable_panel,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, Axis, Context, Div, Entity, EventEmitter, IntoElement,
    ParentElement as _, Pixels, Styled as _, Subscription, Window, div, px,
};

use crate::theme::Palette;

const SIDE_MIN: f32 = 180.;
const SIDE_MAX: f32 = 620.;
const BOTTOM_MIN: f32 = 120.;
const LEFT_INDEX: usize = 0;
const RIGHT_INDEX: usize = 2;
const BOTTOM_INDEX: usize = 1;
const LINE_WIDTH: f32 = 1.;
const BAND_WIDTH: f32 = 4.;
const BAND_OPACITY: f32 = 0.5;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Panel {
    pub open: bool,
    pub size: Pixels,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Panels {
    pub left: Panel,
    pub bottom: Panel,
    pub right: Panel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Bottom,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PanelsChanged(pub Panels);

pub struct WorkbenchState {
    panels: Panels,
    zen: bool,
    columns: Entity<ResizableState>,
    rows: Entity<ResizableState>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PanelsChanged> for WorkbenchState {}

impl WorkbenchState {
    pub fn new(panels: Panels, cx: &mut Context<Self>) -> Self {
        let columns = cx.new(|_| ResizableState::default());
        let rows = cx.new(|_| ResizableState::default());
        let subscriptions = vec![
            cx.subscribe(&columns, |this, _, _: &ResizablePanelEvent, cx| {
                this.read_sizes(cx)
            }),
            cx.subscribe(&rows, |this, _, _: &ResizablePanelEvent, cx| {
                this.read_sizes(cx)
            }),
        ];

        Self {
            panels,
            zen: false,
            columns,
            rows,
            _subscriptions: subscriptions,
        }
    }

    pub fn panels(&self) -> Panels {
        self.panels
    }

    pub fn zen(&self) -> bool {
        self.zen
    }

    pub fn toggle(&mut self, side: Side, window: &mut Window, cx: &mut Context<Self>) {
        let (panel, resizable, index) = match side {
            Side::Left => (&mut self.panels.left, &self.columns, LEFT_INDEX),
            Side::Bottom => (&mut self.panels.bottom, &self.rows, BOTTOM_INDEX),
            Side::Right => (&mut self.panels.right, &self.columns, RIGHT_INDEX),
        };
        panel.open = !panel.open;
        self.zen = false;

        if panel.open {
            let (size, resizable) = (panel.size, resizable.clone());
            // Callbacks run before the frame draws: the second one lands after the draw that reveals the panel.
            cx.on_next_frame(window, move |_, window, cx| {
                cx.on_next_frame(window, move |_, window, cx| {
                    resizable.update(cx, |state, cx| state.resize_panel(index, size, window, cx));
                });
            });
        }

        cx.emit(PanelsChanged(self.panels));
        cx.notify();
    }

    pub fn toggle_zen(&mut self, cx: &mut Context<Self>) {
        self.zen = !self.zen;
        cx.notify();
    }

    fn read_sizes(&mut self, cx: &mut Context<Self>) {
        if self.zen {
            return;
        }

        let mut panels = self.panels;
        let columns = self.columns.read(cx).sizes();
        let rows = self.rows.read(cx).sizes();
        if panels.left.open
            && let Some(size) = columns.get(LEFT_INDEX)
        {
            panels.left.size = *size;
        }
        if panels.right.open
            && let Some(size) = columns.get(RIGHT_INDEX)
        {
            panels.right.size = *size;
        }
        if panels.bottom.open
            && let Some(size) = rows.get(BOTTOM_INDEX)
        {
            panels.bottom.size = *size;
        }

        if panels != self.panels {
            self.panels = panels;
            cx.emit(PanelsChanged(panels));
            cx.notify();
        }
    }
}

fn clipped(content: impl IntoElement) -> Div {
    div().size_full().overflow_hidden().child(content)
}

fn divider() -> ResizeHandleRenderer {
    Rc::new(|handle, _, cx| {
        let accent = cx.global::<Palette>().accent;
        let horizontal = handle.axis() == Axis::Horizontal;
        let line = div().flex_none().map(|line| {
            if horizontal {
                line.w(px(LINE_WIDTH)).h_full()
            } else {
                line.h(px(LINE_WIDTH)).w_full()
            }
        });
        if handle.state() == ResizeHandleState::Idle {
            return Some(line.into_any_element());
        }

        let overhang = px((LINE_WIDTH - BAND_WIDTH) / 2.);
        let band = div()
            .absolute()
            .bg(accent)
            .opacity(BAND_OPACITY)
            .map(|band| {
                if horizontal {
                    band.w(px(BAND_WIDTH)).h_full().top_0().left(overhang)
                } else {
                    band.h(px(BAND_WIDTH)).w_full().left_0().top(overhang)
                }
            });

        Some(line.child(band).into_any_element())
    })
}

pub fn workbench(
    state: &Entity<WorkbenchState>,
    left: impl IntoElement,
    center: impl IntoElement,
    bottom: impl IntoElement,
    right: impl IntoElement,
    bottom_max: Pixels,
    cx: &App,
) -> ResizablePanelGroup {
    let state = state.read(cx);
    let panels = state.panels;
    let zen = state.zen;
    let palette = cx.global::<Palette>();
    let side_range = px(SIDE_MIN)..px(SIDE_MAX);

    let rows = v_resizable("workbench-rows")
        .with_handle_appearance(divider())
        .with_state(&state.rows)
        .child(resizable_panel().child(clipped(center)))
        .child(
            resizable_panel()
                .size(panels.bottom.size)
                .size_range(px(BOTTOM_MIN)..bottom_max)
                .fixed()
                .visible(panels.bottom.open && !zen)
                .child(clipped(bottom).border_t_1().border_color(palette.line)),
        );

    h_resizable("workbench-columns")
        .with_handle_appearance(divider())
        .with_state(&state.columns)
        .child(
            resizable_panel()
                .size(panels.left.size)
                .size_range(side_range.clone())
                .fixed()
                .visible(panels.left.open && !zen)
                .bg(palette.panel)
                .child(clipped(left).border_r_1().border_color(palette.line)),
        )
        .child(resizable_panel().bg(palette.editor).child(rows))
        .child(
            resizable_panel()
                .size(panels.right.size)
                .size_range(side_range)
                .fixed()
                .visible(panels.right.open && !zen)
                .bg(palette.panel)
                .child(clipped(right).border_l_1().border_color(palette.line)),
        )
}
