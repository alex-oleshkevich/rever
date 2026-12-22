use std::{cell::Cell, rc::Rc};

use gpui_kit::base::{ResizeHandleRenderer, ResizeHandleState, h_resizable, v_resizable};
use gpui_kit::component::{
    ResizablePanelEvent, ResizablePanelGroup, ResizableState, resizable_panel,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, Axis, Context, Div, Entity, EventEmitter, IntoElement,
    ParentElement as _, Pixels, Styled as _, Subscription, Window, canvas, div, px,
};

use crate::theme::Palette;

const SIDE_MIN: f32 = 180.;
const SIDE_MAX: f32 = 620.;
const BOTTOM_MIN: f32 = 120.;
const CENTER_MIN: f32 = 320.;
const LEFT_INDEX: usize = 0;
const RIGHT_INDEX: usize = 2;
const BOTTOM_INDEX: usize = 1;
const LINE_WIDTH: f32 = 1.;
const BAND_WIDTH: f32 = 4.;
const BAND_OPACITY: f32 = 0.5;
const SIZE_TOLERANCE: f32 = 1.;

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
    refitted: Cell<Option<[f32; 2]>>,
    width: Cell<f32>,
    bottom_max: Cell<f32>,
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
            cx.observe(&columns, |_, _, cx| {
                let this = cx.weak_entity();
                cx.defer(move |cx| {
                    this.update(cx, |this, cx| this.refit(cx)).ok();
                });
            }),
        ];

        Self {
            panels,
            zen: false,
            columns,
            rows,
            refitted: Cell::new(None),
            width: Cell::new(0.),
            bottom_max: Cell::new(f32::MAX),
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
        if std::mem::take(&mut self.zen) {
            self.bottom_max.set(0.);
        }

        if panel.open {
            let (size, resizable) = (panel.size, resizable.clone());
            // Callbacks run before the frame draws: the second one lands after the draw that reveals the panel.
            cx.on_next_frame(window, move |_, window, cx| {
                cx.on_next_frame(window, move |_, window, cx| {
                    resizable.update(cx, |state, cx| state.resize_panel(index, size, window, cx));
                });
            });
        } else {
            // Hiding a panel does not notify the columns, so nothing else would grow the remaining side back.
            cx.on_next_frame(window, |this, _, cx| this.refit(cx));
        }

        cx.emit(PanelsChanged(self.panels));
        cx.notify();
    }

    pub fn toggle_zen(&mut self, cx: &mut Context<Self>) {
        self.zen = !self.zen;
        // zen skips the refit, so the next draw counts the limit as grown
        if !self.zen {
            self.bottom_max.set(0.);
        }
        cx.notify();
    }

    fn chosen(&self) -> [f32; 2] {
        [self.panels.left, self.panels.right].map(|panel| {
            if panel.open && !self.zen {
                f32::from(panel.size)
            } else {
                0.
            }
        })
    }

    fn squeezed(&self, cx: &App) -> Option<[f32; 2]> {
        let measured = f32::from(self.columns.read(cx).container_size());
        let width = if measured > 0. {
            measured
        } else {
            self.width.get()
        };
        squeeze(width, self.chosen())
    }

    fn fitted(&self, cx: &App) -> [f32; 2] {
        self.squeezed(cx).unwrap_or_else(|| self.chosen())
    }

    fn fitted_bottom(&self) -> f32 {
        f32::from(self.panels.bottom.size).min(self.bottom_max.get())
    }

    fn read_sizes(&mut self, cx: &mut Context<Self>) {
        if self.zen {
            return;
        }

        let mut panels = self.panels;
        let columns = self.columns.read(cx).sizes();
        let bottom = self.rows.read(cx).sizes().get(BOTTOM_INDEX).copied();
        let fitted = self.fitted(cx);
        for (panel, index, fitted) in [
            (&mut panels.left, LEFT_INDEX, fitted[0]),
            (&mut panels.right, RIGHT_INDEX, fitted[1]),
        ] {
            if let Some(size) = columns.get(index).filter(|_| panel.open)
                && (f32::from(*size) - fitted).abs() > SIZE_TOLERANCE
            {
                panel.size = *size;
            }
        }
        if let Some(size) = bottom.filter(|_| panels.bottom.open)
            && (f32::from(size) - self.fitted_bottom()).abs() > SIZE_TOLERANCE
        {
            panels.bottom.size = size;
        }

        self.refitted.set(None);
        if panels != self.panels {
            self.panels = panels;
            cx.emit(PanelsChanged(panels));
            cx.notify();
        }
    }

    // Runs deferred, after a resize event's read_sizes. A fresh state re-measures each side at its fitted width,
    // so a later widening grows it back.
    fn refit(&mut self, cx: &mut Context<Self>) {
        if self.zen {
            return;
        }

        let fitted = self.fitted(cx);
        let columns = self.columns.read(cx);
        let sides = [
            (self.panels.left, LEFT_INDEX, fitted[0]),
            (self.panels.right, RIGHT_INDEX, fitted[1]),
        ];
        if self.refitted.get() != Some(fitted) && is_short(columns, &sides) {
            self.width.set(f32::from(columns.container_size()));
            self.refitted.set(Some(fitted));
            reset(&self.columns, cx);
        }
    }

    fn refit_bottom(&mut self, cx: &mut Context<Self>) {
        let bottom = [(self.panels.bottom, BOTTOM_INDEX, self.fitted_bottom())];
        if !self.zen && is_short(self.rows.read(cx), &bottom) {
            reset(&self.rows, cx);
        }
    }
}

fn is_short(group: &ResizableState, panels: &[(Panel, usize, f32)]) -> bool {
    !group.is_resizing()
        && group.container_size() > px(0.)
        && panels.iter().any(|&(panel, index, fitted)| {
            panel.open
                && group
                    .sizes()
                    .get(index)
                    .is_some_and(|size| f32::from(*size) < fitted - SIZE_TOLERANCE)
        })
}

fn reset(group: &Entity<ResizableState>, cx: &mut App) {
    group.update(cx, |state, cx| {
        *state = ResizableState::default();
        cx.notify();
    });
}

fn squeeze(width: f32, chosen: [f32; 2]) -> Option<[f32; 2]> {
    let room = (width - CENTER_MIN).max(0.);
    let total: f32 = chosen.iter().sum();
    if width <= 0. || total <= room {
        return None;
    }

    Some(chosen.map(|own| {
        let share = room * own / total;
        let other = total - own;
        let share = if other > 0. && room - share < SIDE_MIN {
            room - SIDE_MIN
        } else {
            share
        };
        share.max(SIDE_MIN)
    }))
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
    let weak = state.downgrade();
    let state = state.read(cx);
    let panels = state.panels;
    let zen = state.zen;
    let palette = cx.global::<Palette>();
    let measured = f32::from(state.columns.read(cx).container_size());
    if measured > 0. {
        state.width.set(measured);
    }
    let limit = f32::from(bottom_max);
    // the kit drops a notify raised while drawing, so a grown limit would reach no observer
    let regrow = (limit > state.bottom_max.replace(limit)).then(|| {
        canvas(
            move |_, window, cx| {
                window.defer(cx, move |_, cx| {
                    weak.update(cx, |this, cx| this.refit_bottom(cx)).ok();
                });
            },
            |_, _, _, _| {},
        )
    });
    let squeezed = state.squeezed(cx);
    let side_range =
        |index: usize| px(SIDE_MIN)..px(squeezed.map_or(SIDE_MAX, |sizes| sizes[index]));

    let rows = v_resizable("workbench-rows")
        .with_handle_appearance(divider())
        .with_state(&state.rows)
        .child(resizable_panel().child(clipped(center).children(regrow)))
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
                .size_range(side_range(0))
                .fixed()
                .visible(panels.left.open && !zen)
                .bg(palette.panel)
                .child(clipped(left).border_r_1().border_color(palette.line)),
        )
        .child(
            resizable_panel()
                .size_range(px(CENTER_MIN)..Pixels::MAX)
                .bg(palette.editor)
                .child(rows),
        )
        .child(
            resizable_panel()
                .size(panels.right.size)
                .size_range(side_range(1))
                .fixed()
                .visible(panels.right.open && !zen)
                .bg(palette.panel)
                .child(clipped(right).border_l_1().border_color(palette.line)),
        )
}
