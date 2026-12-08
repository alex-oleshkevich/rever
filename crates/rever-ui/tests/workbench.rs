use std::{cell::RefCell, rc::Rc};

use gpui_kit::component::theme::ThemeMode;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    AppContext, Context, Entity, IntoElement, ParentElement, Pixels, Render, Styled,
    TestAppContext, Window, WindowHandle, div, point, px, size,
};
use rever_ui::{
    Palette, Panel, Panels, PanelsChanged, Side, WorkbenchState, apply_theme, workbench,
};

const LEFT_SIZE: f32 = 270.;
const BOTTOM_SIZE: f32 = 240.;
const RIGHT_SIZE: f32 = 360.;
const WINDOW_WIDTH: f32 = 1280.;
const WINDOW_HEIGHT: f32 = 800.;
const DRAG: f32 = 60.;
const OVERSHOOT_DRAG: f32 = 300.;
const BOTTOM_MAX: f32 = 600.;
const CAPPED_BOTTOM_MAX: f32 = 400.;
const TOLERANCE: f32 = 1.;
const UI_FONT_SIZE: f32 = 14.;
const CODE_FONT_SIZE: f32 = 13.;
const FRAMES: usize = 3;

fn panels(left_open: bool, right_open: bool) -> Panels {
    Panels {
        left: Panel {
            open: left_open,
            size: px(LEFT_SIZE),
        },
        bottom: Panel {
            open: false,
            size: px(BOTTOM_SIZE),
        },
        right: Panel {
            open: right_open,
            size: px(RIGHT_SIZE),
        },
    }
}

fn record(
    state: &Entity<WorkbenchState>,
    cx: &mut TestAppContext,
) -> Rc<RefCell<Vec<PanelsChanged>>> {
    let events = Rc::new(RefCell::new(Vec::new()));
    let sink = events.clone();
    cx.update(|cx| {
        cx.subscribe(state, move |_, event: &PanelsChanged, _| {
            sink.borrow_mut().push(*event)
        })
        .detach()
    });
    events
}

fn assert_near(actual: Pixels, expected: f32) {
    let actual = f32::from(actual);
    assert!(
        (actual - expected).abs() <= TOLERANCE,
        "{actual} is not within {TOLERANCE} of {expected}"
    );
}

fn render_frames(window: WindowHandle<Host>, cx: &mut TestAppContext) {
    for _ in 0..FRAMES {
        cx.update_window(window.into(), |_, window, cx| {
            window.simulate_next_frame(cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
    }
}

fn init_dark_theme(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        apply_theme(
            ThemeMode::Dark,
            Palette::dark(),
            px(UI_FONT_SIZE),
            px(CODE_FONT_SIZE),
            cx,
        );
    });
}

struct Host {
    state: Entity<WorkbenchState>,
    bottom_max: Pixels,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(workbench(
            &self.state,
            div(),
            div(),
            div(),
            div(),
            self.bottom_max,
            cx,
        ))
    }
}

fn drag_left_edge(initial: Panels, cx: &mut TestAppContext) -> Vec<PanelsChanged> {
    cx.update(|cx| {
        gpui_kit::init(cx);
        apply_theme(
            ThemeMode::Dark,
            Palette::dark(),
            px(UI_FONT_SIZE),
            px(CODE_FONT_SIZE),
            cx,
        );
    });
    let state = cx.new(|cx| WorkbenchState::new(initial, cx));
    let events = record(&state, cx);
    let window = cx.open_window(size(px(WINDOW_WIDTH), px(WINDOW_HEIGHT)), {
        let state = state.clone();
        move |_, _| Host {
            state,
            bottom_max: px(BOTTOM_MAX),
        }
    });

    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        let handle = window.find(("resizable-handle", 0usize)).bounds().center();
        window.drag(handle, handle + point(px(DRAG), px(0.)), cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    events.take()
}

// GIVEN gpui_kit is initialized
// WHEN a WorkbenchState is created with some panels
// THEN panels() returns them
// AND zen() is false
#[gpui_kit::test]
fn new_keeps_panels(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let initial = panels(true, true);

    let state = cx.new(|cx| WorkbenchState::new(initial, cx));

    state.read_with(cx, |state, _| {
        assert_eq!(state.panels(), initial);
        assert!(!state.zen());
    });
}

// GIVEN a WorkbenchState with the left panel open
// WHEN toggle(Side::Left) is called
// THEN panels().left.open is false
// AND exactly one PanelsChanged is emitted, carrying the new panels
#[gpui_kit::test]
fn toggle_flips_and_emits(cx: &mut TestAppContext) {
    init_dark_theme(cx);
    let state = cx.new(|cx| WorkbenchState::new(panels(true, true), cx));
    let events = record(&state, cx);
    let window = cx.open_window(size(px(WINDOW_WIDTH), px(WINDOW_HEIGHT)), {
        let state = state.clone();
        move |_, _| Host {
            state,
            bottom_max: px(BOTTOM_MAX),
        }
    });

    cx.update_window(window.into(), |_, window, cx| {
        state.update(cx, |state, cx| state.toggle(Side::Left, window, cx))
    })
    .unwrap();

    let expected = panels(false, true);
    state.read_with(cx, |state, _| assert_eq!(state.panels(), expected));
    assert_eq!(*events.borrow(), vec![PanelsChanged(expected)]);
}

// GIVEN a WorkbenchState with the right panel open
// WHEN toggle_zen() is called
// THEN zen() is true
// AND panels() is unchanged
// AND no PanelsChanged is emitted
// WHEN toggle(Side::Right) is called
// THEN zen() is false
// AND panels().right.open is false
// AND exactly one PanelsChanged is emitted
#[gpui_kit::test]
fn zen_hides_without_saving(cx: &mut TestAppContext) {
    init_dark_theme(cx);
    let initial = panels(true, true);
    let state = cx.new(|cx| WorkbenchState::new(initial, cx));
    let events = record(&state, cx);
    let window = cx.open_window(size(px(WINDOW_WIDTH), px(WINDOW_HEIGHT)), {
        let state = state.clone();
        move |_, _| Host {
            state,
            bottom_max: px(BOTTOM_MAX),
        }
    });

    state.update(cx, |state, cx| state.toggle_zen(cx));

    state.read_with(cx, |state, _| {
        assert!(state.zen());
        assert_eq!(state.panels(), initial);
    });
    assert!(events.borrow().is_empty());

    cx.update_window(window.into(), |_, window, cx| {
        state.update(cx, |state, cx| state.toggle(Side::Right, window, cx))
    })
    .unwrap();

    let expected = panels(true, false);
    state.read_with(cx, |state, _| {
        assert!(!state.zen());
        assert_eq!(state.panels(), expected);
    });
    assert_eq!(*events.borrow(), vec![PanelsChanged(expected)]);
}

// GIVEN the dark theme is applied
// AND a 1280x800 window showing the workbench with left (270) and right (360) open
// WHEN the left panel's right edge is dragged 60 px to the right
// THEN one PanelsChanged is emitted
// AND its left.size is 330 px, within 1 px
// AND its right.size is 360 px, within 1 px
#[gpui_kit::test]
fn drag_saves_left_size(cx: &mut TestAppContext) {
    let events = drag_left_edge(panels(true, true), cx);

    assert_eq!(events.len(), 1);
    let dragged = events[0].0;
    assert_near(dragged.left.size, LEFT_SIZE + DRAG);
    assert_near(dragged.right.size, RIGHT_SIZE);
}

// GIVEN the dark theme is applied
// AND a 1280x800 window showing the workbench with left (270) open and right (360) closed
// WHEN the left panel's right edge is dragged 60 px to the right
// THEN one PanelsChanged is emitted
// AND its left.size is 330 px, within 1 px
// AND its right.size is still 360 px, within 1 px
// AND the right panel is still closed
#[gpui_kit::test]
fn drag_keeps_closed_panel_size(cx: &mut TestAppContext) {
    let events = drag_left_edge(panels(true, false), cx);

    assert_eq!(events.len(), 1);
    let dragged = events[0].0;
    assert_near(dragged.left.size, LEFT_SIZE + DRAG);
    assert_near(dragged.right.size, RIGHT_SIZE);
    assert!(!dragged.right.open);
}

// GIVEN the dark theme is applied
// AND a 1280x800 window showing the workbench with left (270), right (360) and bottom (240) open
// WHEN the row handle between the center and the bottom panel is dragged 60 px up
// THEN the last PanelsChanged has bottom.size 300 px, within 1 px
// AND bottom.open is true
#[gpui_kit::test]
fn drag_saves_bottom_size(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        apply_theme(
            ThemeMode::Dark,
            Palette::dark(),
            px(UI_FONT_SIZE),
            px(CODE_FONT_SIZE),
            cx,
        );
    });
    let initial = Panels {
        bottom: Panel {
            open: true,
            size: px(BOTTOM_SIZE),
        },
        ..panels(true, true)
    };
    let state = cx.new(|cx| WorkbenchState::new(initial, cx));
    let events = record(&state, cx);
    let window = cx.open_window(size(px(WINDOW_WIDTH), px(WINDOW_HEIGHT)), {
        let state = state.clone();
        move |_, _| Host {
            state,
            bottom_max: px(BOTTOM_MAX),
        }
    });

    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        let handle = window
            .within("workbench-rows")
            .find(("resizable-handle", 0usize))
            .bounds()
            .center();
        window.drag(handle, handle + point(px(0.), px(-DRAG)), cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    let dragged = events.take().last().expect("a PanelsChanged").0;
    assert_near(dragged.bottom.size, BOTTOM_SIZE + DRAG);
    assert!(dragged.bottom.open);
}

// GIVEN the dark theme is applied
// AND a 1280x800 window showing the workbench with left (270) and right (360) open
// WHEN zen is toggled on
// AND the left panel's right edge is dragged 60 px to the right, where its handle was
// THEN no PanelsChanged is emitted
// AND panels() is unchanged
#[gpui_kit::test]
fn drag_in_zen_saves_nothing(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        apply_theme(
            ThemeMode::Dark,
            Palette::dark(),
            px(UI_FONT_SIZE),
            px(CODE_FONT_SIZE),
            cx,
        );
    });
    let initial = panels(true, true);
    let state = cx.new(|cx| WorkbenchState::new(initial, cx));
    let events = record(&state, cx);
    let window = cx.open_window(size(px(WINDOW_WIDTH), px(WINDOW_HEIGHT)), {
        let state = state.clone();
        move |_, _| Host {
            state,
            bottom_max: px(BOTTOM_MAX),
        }
    });
    let edge = cx
        .update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            window.find(("resizable-handle", 0usize)).bounds().center()
        })
        .unwrap();

    state.update(cx, |state, cx| state.toggle_zen(cx));
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.drag(edge, edge + point(px(DRAG), px(0.)), cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    assert!(events.borrow().is_empty());
    state.read_with(cx, |state, _| assert_eq!(state.panels(), initial));
}

// GIVEN the dark theme is applied
// AND a 1280x800 window showing the workbench with every panel closed
// WHEN the bottom panel is toggled open
// AND three frames are rendered
// THEN the row handle is centered at y 560 px, within 1 px
// AND bottom is open with a size of 240 px, within 1 px
// AND every PanelsChanged carries a bottom size of 240 px, within 1 px
#[gpui_kit::test]
fn closed_bottom_opens_at_its_size(cx: &mut TestAppContext) {
    init_dark_theme(cx);
    let state = cx.new(|cx| WorkbenchState::new(panels(false, false), cx));
    let events = record(&state, cx);
    let window = cx.open_window(size(px(WINDOW_WIDTH), px(WINDOW_HEIGHT)), {
        let state = state.clone();
        move |_, _| Host {
            state,
            bottom_max: px(BOTTOM_MAX),
        }
    });

    cx.update_window(window.into(), |_, window, cx| {
        state.update(cx, |state, cx| state.toggle(Side::Bottom, window, cx))
    })
    .unwrap();
    render_frames(window, cx);

    let handle_y = cx
        .update_window(window.into(), |_, window, _| {
            window
                .within("workbench-rows")
                .find(("resizable-handle", 0usize))
                .bounds()
                .center()
                .y
        })
        .unwrap();
    assert_near(handle_y, 560.);
    let current = state.read_with(cx, |state, _| state.panels());
    assert!(current.bottom.open);
    assert_near(current.bottom.size, BOTTOM_SIZE);
    for event in events.borrow().iter() {
        assert_near(event.0.bottom.size, BOTTOM_SIZE);
    }
}

// GIVEN the dark theme is applied
// AND a 1280x800 window showing the workbench with every panel closed
// WHEN the left panel is toggled open
// AND three frames are rendered
// WHEN the right panel is toggled open
// AND three frames are rendered
// THEN column handle 0 is centered at x 270 px, within 1 px
// AND column handle 1 is centered at x 920 px, within 1 px
// AND left is 270 px wide, within 1 px
// AND right is 360 px wide, within 1 px
#[gpui_kit::test]
fn closed_side_panels_open_at_their_size(cx: &mut TestAppContext) {
    init_dark_theme(cx);
    let state = cx.new(|cx| WorkbenchState::new(panels(false, false), cx));
    let window = cx.open_window(size(px(WINDOW_WIDTH), px(WINDOW_HEIGHT)), {
        let state = state.clone();
        move |_, _| Host {
            state,
            bottom_max: px(BOTTOM_MAX),
        }
    });

    for side in [Side::Left, Side::Right] {
        cx.update_window(window.into(), |_, window, cx| {
            state.update(cx, |state, cx| state.toggle(side, window, cx))
        })
        .unwrap();
        render_frames(window, cx);
    }

    let left_x = cx
        .update_window(window.into(), |_, window, _| {
            window
                .within("workbench-columns")
                .find(("resizable-handle", 0usize))
                .bounds()
                .center()
                .x
        })
        .unwrap();
    let right_x = cx
        .update_window(window.into(), |_, window, _| {
            window
                .within("workbench-columns")
                .find(("resizable-handle", 1usize))
                .bounds()
                .center()
                .x
        })
        .unwrap();
    assert_near(left_x, 270.);
    assert_near(right_x, 920.);
    let current = state.read_with(cx, |state, _| state.panels());
    assert_near(current.left.size, LEFT_SIZE);
    assert_near(current.right.size, RIGHT_SIZE);
}

// GIVEN the dark theme is applied
// AND a 1280x800 window showing the workbench with left (270), right (360) and bottom (240) open
// AND bottom_max is 400 px
// WHEN the row handle between the center and the bottom panel is dragged 300 px up
// THEN the last PanelsChanged has bottom.size 400 px, within 1 px
#[gpui_kit::test]
fn drag_stops_at_bottom_max(cx: &mut TestAppContext) {
    init_dark_theme(cx);
    let initial = Panels {
        bottom: Panel {
            open: true,
            size: px(BOTTOM_SIZE),
        },
        ..panels(true, true)
    };
    let state = cx.new(|cx| WorkbenchState::new(initial, cx));
    let events = record(&state, cx);
    let window = cx.open_window(size(px(WINDOW_WIDTH), px(WINDOW_HEIGHT)), {
        let state = state.clone();
        move |_, _| Host {
            state,
            bottom_max: px(CAPPED_BOTTOM_MAX),
        }
    });

    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        let handle = window
            .within("workbench-rows")
            .find(("resizable-handle", 0usize))
            .bounds()
            .center();
        window.drag(handle, handle + point(px(0.), px(-OVERSHOOT_DRAG)), cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    let dragged = events.take().last().expect("a PanelsChanged").0;
    assert_near(dragged.bottom.size, CAPPED_BOTTOM_MAX);
}
