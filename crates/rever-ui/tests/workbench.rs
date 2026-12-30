use std::{cell::RefCell, rc::Rc};

use gpui_kit::component::theme::ThemeMode;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    AppContext, Context, Entity, IntoElement, ParentElement, Pixels, Render, Styled,
    TestAppContext, Window, WindowHandle, canvas, div, point, px, size,
};
use rever_ui::{
    Palette, Panel, Panels, PanelsChanged, Side, WorkbenchState, apply_theme, workbench,
};

const LEFT_SIZE: f32 = 270.;
const BOTTOM_SIZE: f32 = 240.;
const RIGHT_SIZE: f32 = 360.;
const WINDOW_WIDTH: f32 = 1280.;
const WINDOW_HEIGHT: f32 = 800.;
const NARROW_WIDTH: f32 = 800.;
const NARROW_HEIGHT: f32 = 600.;
const CENTER_MIN: f32 = 320.;
const DRAG: f32 = 60.;
const OVERSHOOT_DRAG: f32 = 300.;
const BOTTOM_MAX: f32 = 600.;
const CAPPED_BOTTOM_MAX: f32 = 400.;
const TOLERANCE: f32 = 1.;
const UI_FONT_SIZE: f32 = 14.;
const CODE_FONT_SIZE: f32 = 13.;
const FRAMES: usize = 3;
const BOTTOM_OPEN_SIZE: f32 = 700.;
const SHORT_BOTTOM_LIMIT: f32 = 552.;
const TALL_HEIGHT: f32 = 1000.;
const TALL_BOTTOM_LIMIT: f32 = 702.;
const SHRINK_DRAG: f32 = 100.;
const BOTTOM_AFTER_SHRINK: f32 = 600.;
const DRAWN_TOLERANCE: f32 = 5.;

thread_local! {
    static RIGHT_EDGES: RefCell<Vec<f32>> = const { RefCell::new(Vec::new()) };
}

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

fn render_one_frame(window: WindowHandle<Host>, cx: &mut TestAppContext) {
    cx.update_window(window.into(), |_, window, cx| {
        window.simulate_next_frame(cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
}

fn render_frames(window: WindowHandle<Host>, cx: &mut TestAppContext) {
    for _ in 0..FRAMES {
        render_one_frame(window, cx);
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
            canvas(
                |bounds, _, _| {
                    RIGHT_EDGES.with_borrow_mut(|edges| edges.push(f32::from(bounds.right())))
                },
                |_, _, _, _| {},
            )
            .size_full(),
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

fn open_with_open_bottom(
    cx: &mut TestAppContext,
) -> (
    Entity<WorkbenchState>,
    WindowHandle<Host>,
    Rc<RefCell<Vec<PanelsChanged>>>,
) {
    init_dark_theme(cx);
    let initial = Panels {
        bottom: Panel {
            open: true,
            size: px(BOTTOM_OPEN_SIZE),
        },
        ..panels(false, false)
    };
    let state = cx.new(|cx| WorkbenchState::new(initial, cx));
    let events = record(&state, cx);
    let window = cx.open_window(size(px(WINDOW_WIDTH), px(WINDOW_HEIGHT)), {
        let state = state.clone();
        move |_, _| Host {
            state,
            bottom_max: px(SHORT_BOTTOM_LIMIT),
        }
    });

    (state, window, events)
}

fn set_bottom_max(window: WindowHandle<Host>, cx: &mut TestAppContext, bottom_max: f32) {
    window
        .update(cx, |host, _, cx| {
            host.bottom_max = px(bottom_max);
            cx.notify();
        })
        .unwrap();
}

fn grow_to_tall_window(window: WindowHandle<Host>, cx: &mut TestAppContext) {
    cx.simulate_window_resize(window.into(), size(px(WINDOW_WIDTH), px(TALL_HEIGHT)));
    set_bottom_max(window, cx, TALL_BOTTOM_LIMIT);
    render_frames(window, cx);
}

fn bottom_height(window: WindowHandle<Host>, window_height: f32, cx: &mut TestAppContext) -> f32 {
    cx.update_window(window.into(), |_, window, _| {
        let handle = window
            .within("workbench-rows")
            .find(("resizable-handle", 0usize))
            .bounds();
        window_height - f32::from(handle.top())
    })
    .unwrap()
}

fn assert_bottom_size(state: &Entity<WorkbenchState>, expected: f32, cx: &mut TestAppContext) {
    state.read_with(cx, |state, _| {
        assert_near(state.panels().bottom.size, expected)
    });
}

// AC 127
// GIVEN the dark theme is applied
// AND a 1280x800 window showing the workbench with the bottom panel open at 700 px, its limit 552 px
// WHEN three frames are rendered
// AND the window is resized to 1280x1000 with the limit set to 702 px
// AND three frames are rendered
// THEN at 800 px the bottom panel is drawn at 552 px, within 5 px
// AND at 1000 px it is drawn 700 px high, within 5 px
// AND panels().bottom.size is 700 px at both
// AND no PanelsChanged is emitted
#[gpui_kit::test]
fn bottom_panel_keeps_its_size_when_the_window_grows(cx: &mut TestAppContext) {
    let (state, window, events) = open_with_open_bottom(cx);
    render_frames(window, cx);

    let short = bottom_height(window, WINDOW_HEIGHT, cx);
    assert!(
        (short - SHORT_BOTTOM_LIMIT).abs() <= DRAWN_TOLERANCE,
        "{short} px"
    );
    assert_bottom_size(&state, BOTTOM_OPEN_SIZE, cx);

    grow_to_tall_window(window, cx);

    let tall = bottom_height(window, TALL_HEIGHT, cx);
    assert!(
        (tall - BOTTOM_OPEN_SIZE).abs() <= DRAWN_TOLERANCE,
        "{tall} px"
    );
    assert_bottom_size(&state, BOTTOM_OPEN_SIZE, cx);
    assert!(events.borrow().is_empty());
}

// AC 128
// GIVEN the dark theme is applied
// AND a 1280x1000 window showing the workbench with the bottom panel open at 700 px, its limit 702 px
// WHEN the row handle between the center and the bottom panel is dragged 100 px down
// THEN the last PanelsChanged has bottom.size 600 px, within 1 px
// AND panels().bottom.size is 600 px, within 1 px
#[gpui_kit::test]
fn dragging_the_bottom_edge_down_shrinks_the_panel(cx: &mut TestAppContext) {
    let (state, window, events) = open_with_open_bottom(cx);
    render_frames(window, cx);
    grow_to_tall_window(window, cx);

    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        let handle = window
            .within("workbench-rows")
            .find(("resizable-handle", 0usize))
            .bounds()
            .center();
        window.drag(handle, handle + point(px(0.), px(SHRINK_DRAG)), cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();

    let dragged = events.take().last().expect("a PanelsChanged").0;
    assert_near(dragged.bottom.size, BOTTOM_AFTER_SHRINK);
    assert_bottom_size(&state, BOTTOM_AFTER_SHRINK, cx);
}

// AC 142
// GIVEN the dark theme is applied
// AND AC 127 at 800 px: the bottom panel open at 700 px, drawn at its 552 px limit, with the right panel open
// WHEN zen is on, the window grows to 1280x1000 with the limit 702 px, zen goes off
// AND the right panel's edge is dragged 60 px
// THEN panels().bottom.size == px(700.), also in the last PanelsChanged
// AND the bottom panel is drawn 700 px high, within 5 px
#[gpui_kit::test]
fn bottom_panel_keeps_its_size_when_the_window_grows_in_zen(cx: &mut TestAppContext) {
    let (state, window, events) = open_with_open_bottom(cx);
    cx.update_window(window.into(), |_, window, cx| {
        state.update(cx, |state, cx| state.toggle(Side::Right, window, cx))
    })
    .unwrap();
    render_frames(window, cx);
    let toggle_zen = |cx: &mut TestAppContext| {
        state.update(cx, |state, cx| state.toggle_zen(cx));
        render_frames(window, cx);
    };

    toggle_zen(cx);
    grow_to_tall_window(window, cx);
    toggle_zen(cx);
    events.borrow_mut().clear();
    cx.update_window(window.into(), |_, window, cx| {
        let handle = window
            .within("workbench-columns")
            .find(("resizable-handle", 1usize))
            .bounds()
            .center();
        window.drag(handle, handle - point(px(DRAG), px(0.)), cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    render_frames(window, cx);

    let dragged = events.take().last().expect("a PanelsChanged").0;
    assert_eq!(dragged.bottom.size, px(BOTTOM_OPEN_SIZE));
    state.read_with(cx, |state, _| {
        assert_eq!(state.panels().bottom.size, px(BOTTOM_OPEN_SIZE))
    });
    let tall = bottom_height(window, TALL_HEIGHT, cx);
    assert!(
        (tall - BOTTOM_OPEN_SIZE).abs() <= DRAWN_TOLERANCE,
        "{tall} px"
    );
}

// GIVEN the dark theme is applied
// AND an 800x600 window showing the workbench with left (270) and right (360) open
// WHEN three frames are rendered
// THEN the distance between column handles 0 and 1, the center column's width, is at least 320 px
// AND panels() is unchanged
// AND no PanelsChanged is emitted
#[gpui_kit::test]
fn narrow_window_keeps_center_at_its_minimum(cx: &mut TestAppContext) {
    let initial = panels(true, true);
    let (state, window) = open_workbench(initial, (NARROW_WIDTH, NARROW_HEIGHT), cx);
    let events = record(&state, cx);

    render_frames(window, cx);

    let [left_x, right_x] = handle_xs(window, cx);
    assert!(
        right_x - left_x >= CENTER_MIN - TOLERANCE,
        "{} is narrower than {CENTER_MIN}",
        right_x - left_x
    );
    state.read_with(cx, |state, _| assert_eq!(state.panels(), initial));
    assert!(events.borrow().is_empty());
}

// GIVEN the dark theme is applied
// AND an 800x600 window showing the workbench with left (270) and right (360) open
// WHEN the window is widened to 1280x800
// AND three frames are rendered
// THEN column handle 0 is centered at x 270 px, within 1 px
// AND column handle 1 is centered at x 920 px, within 1 px
// AND panels() is unchanged
// AND no PanelsChanged is emitted
#[gpui_kit::test]
fn widening_restores_chosen_side_sizes(cx: &mut TestAppContext) {
    let initial = panels(true, true);
    let (state, window) = open_workbench(initial, (NARROW_WIDTH, NARROW_HEIGHT), cx);
    let events = record(&state, cx);
    render_frames(window, cx);

    widen(window, cx);

    let [left_x, right_x] = handle_xs(window, cx);
    assert_near(px(left_x), 270.);
    assert_near(px(right_x), 920.);
    state.read_with(cx, |state, _| assert_eq!(state.panels(), initial));
    assert!(events.borrow().is_empty());
}

fn open_workbench(
    initial: Panels,
    window_size: (f32, f32),
    cx: &mut TestAppContext,
) -> (Entity<WorkbenchState>, WindowHandle<Host>) {
    init_dark_theme(cx);
    let state = cx.new(|cx| WorkbenchState::new(initial, cx));
    let window = cx.open_window(size(px(window_size.0), px(window_size.1)), {
        let state = state.clone();
        move |_, _| Host {
            state,
            bottom_max: px(BOTTOM_MAX),
        }
    });

    (state, window)
}

fn handle_xs(window: WindowHandle<Host>, cx: &mut TestAppContext) -> [f32; 2] {
    cx.update_window(window.into(), |_, window, _| {
        [0usize, 1].map(|index| {
            f32::from(
                window
                    .within("workbench-columns")
                    .find(("resizable-handle", index))
                    .bounds()
                    .center()
                    .x,
            )
        })
    })
    .unwrap()
}

fn right_panel_edge() -> f32 {
    RIGHT_EDGES.with_borrow(|edges| edges.last().copied().unwrap_or_default())
}

fn widen(window: WindowHandle<Host>, cx: &mut TestAppContext) {
    cx.simulate_window_resize(window.into(), size(px(WINDOW_WIDTH), px(WINDOW_HEIGHT)));
    render_frames(window, cx);
}

// GIVEN the dark theme is applied
// AND a 900x600 window showing the workbench with left (200) and right (600) open
// WHEN three frames are rendered
// THEN column handle 0 is centered at x 180 px, within 1 px
// AND column handle 1 is centered at x 500 px, within 1 px
// AND the center column is at least 320 px wide
// AND the right panel ends at x 900 px, within 1 px
#[gpui_kit::test]
fn unequal_sides_keep_center_at_its_minimum(cx: &mut TestAppContext) {
    let mut initial = panels(true, true);
    initial.left.size = px(200.);
    initial.right.size = px(600.);
    let (_, window) = open_workbench(initial, (900., NARROW_HEIGHT), cx);

    render_frames(window, cx);

    let [left_x, right_x] = handle_xs(window, cx);
    assert_near(px(left_x), 180.);
    assert_near(px(right_x), 500.);
    assert!(right_x - left_x >= CENTER_MIN - TOLERANCE);
    assert_near(px(right_panel_edge()), 900.);
}

// GIVEN the dark theme is applied
// AND an 800x600 window showing the workbench with left (270) open and right (360) closed
// WHEN the right panel is toggled open
// AND three frames are rendered
// AND the window is widened to 1280x800
// AND three frames are rendered
// THEN panels() has left 270 px and right 360 px, within 1 px
// AND column handle 0 is centered at x 270 px, within 1 px
// AND column handle 1 is centered at x 920 px, within 1 px
#[gpui_kit::test]
fn opening_a_side_while_narrow_keeps_chosen_sizes(cx: &mut TestAppContext) {
    let (state, window) = open_workbench(panels(true, false), (NARROW_WIDTH, NARROW_HEIGHT), cx);
    render_frames(window, cx);

    cx.update_window(window.into(), |_, window, cx| {
        state.update(cx, |state, cx| state.toggle(Side::Right, window, cx))
    })
    .unwrap();
    render_frames(window, cx);
    widen(window, cx);

    let current = state.read_with(cx, |state, _| state.panels());
    assert_near(current.left.size, LEFT_SIZE);
    assert_near(current.right.size, RIGHT_SIZE);
    let [left_x, right_x] = handle_xs(window, cx);
    assert_near(px(left_x), 270.);
    assert_near(px(right_x), 920.);
}

// GIVEN the dark theme is applied
// AND an 800x600 window showing the workbench with left (270) and right (360) open
// WHEN the left panel's right edge is dragged 20 px to the left
// AND three frames are rendered
// AND the window is widened to 1280x800
// AND three frames are rendered
// THEN panels().right.size is 360 px, within 1 px
// AND panels().left.size is below 270 px
// AND column handle 0 is centered at panels().left.size, within 1 px
// AND column handle 1 is centered at x 920 px, within 1 px
#[gpui_kit::test]
fn dragging_while_narrow_keeps_the_other_chosen_size(cx: &mut TestAppContext) {
    let (state, window) = open_workbench(panels(true, true), (NARROW_WIDTH, NARROW_HEIGHT), cx);
    render_frames(window, cx);

    cx.update_window(window.into(), |_, window, cx| {
        let handle = window.find(("resizable-handle", 0usize)).bounds().center();
        window.drag(handle, handle - point(px(20.), px(0.)), cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    render_frames(window, cx);
    widen(window, cx);

    let current = state.read_with(cx, |state, _| state.panels());
    assert_near(current.right.size, RIGHT_SIZE);
    assert!(f32::from(current.left.size) < LEFT_SIZE);
    let [left_x, right_x] = handle_xs(window, cx);
    assert_near(px(left_x), f32::from(current.left.size));
    assert_near(px(right_x), 920.);
}

// GIVEN the dark theme is applied
// AND a 1280x800 window showing the workbench with left (270) and right (360) open
// WHEN the window is resized to 800x600
// AND one frame is rendered
// AND the app is left to settle with run_until_parked
// THEN the center column is at least 320 px wide
// AND the right panel ends at x 800 px, within 1 px
#[gpui_kit::test]
fn resize_settles_without_input(cx: &mut TestAppContext) {
    let (_, window) = open_workbench(panels(true, true), (WINDOW_WIDTH, WINDOW_HEIGHT), cx);
    render_frames(window, cx);

    cx.simulate_window_resize(window.into(), size(px(NARROW_WIDTH), px(NARROW_HEIGHT)));
    cx.update_window(window.into(), |_, window, cx| window.render_frame(cx))
        .unwrap();
    cx.run_until_parked();

    let [left_x, right_x] = handle_xs(window, cx);
    assert!(right_x - left_x >= CENTER_MIN - TOLERANCE);
    assert_near(px(right_panel_edge()), NARROW_WIDTH);
}

fn assert_fits(window: WindowHandle<Host>, width: f32, cx: &mut TestAppContext) {
    let [left_x, right_x] = handle_xs(window, cx);
    assert!(
        right_x - left_x >= CENTER_MIN - TOLERANCE,
        "the center is {} px wide",
        right_x - left_x
    );
    for edge in RIGHT_EDGES.take() {
        assert!(
            edge <= width + TOLERANCE,
            "a frame put the right panel's edge at {edge}"
        );
    }
}

// GIVEN the dark theme is applied
// AND an 800x600 window showing the workbench with left (270) open and right (360) closed
// WHEN the right panel is toggled open
// AND frames are rendered one at a time, six in all
// THEN after every frame the center column is at least 320 px wide
// AND after every frame the right panel ends at or before x 800 px
#[gpui_kit::test]
fn toggling_while_narrow_never_squeezes_the_center(cx: &mut TestAppContext) {
    let (state, window) = open_workbench(panels(true, false), (NARROW_WIDTH, NARROW_HEIGHT), cx);
    render_frames(window, cx);
    RIGHT_EDGES.take();

    cx.update_window(window.into(), |_, window, cx| {
        state.update(cx, |state, cx| state.toggle(Side::Right, window, cx))
    })
    .unwrap();
    for _ in 0..6 {
        render_one_frame(window, cx);
        assert_fits(window, NARROW_WIDTH, cx);
    }
}

// GIVEN the dark theme is applied
// AND an 800x600 window showing the workbench with left (270) and right (360) open
// WHEN the left panel's right edge is dragged 20 px to the left
// AND frames are rendered one at a time, six in all
// THEN after the drag and after every frame the center column is at least 320 px wide
// AND after the drag and after every frame the right panel ends at or before x 800 px
#[gpui_kit::test]
fn dragging_while_narrow_never_squeezes_the_center(cx: &mut TestAppContext) {
    let (_, window) = open_workbench(panels(true, true), (NARROW_WIDTH, NARROW_HEIGHT), cx);
    render_frames(window, cx);
    RIGHT_EDGES.take();

    cx.update_window(window.into(), |_, window, cx| {
        let handle = window.find(("resizable-handle", 0usize)).bounds().center();
        window.drag(handle, handle - point(px(20.), px(0.)), cx);
    })
    .unwrap();
    assert_fits(window, NARROW_WIDTH, cx);
    for _ in 0..6 {
        render_one_frame(window, cx);
        assert_fits(window, NARROW_WIDTH, cx);
    }
}

fn left_handle_x(window: WindowHandle<Host>, cx: &mut TestAppContext) -> f32 {
    cx.update_window(window.into(), |_, window, _| {
        f32::from(
            window
                .within("workbench-columns")
                .find(("resizable-handle", 0usize))
                .bounds()
                .center()
                .x,
        )
    })
    .unwrap()
}

// GIVEN the dark theme is applied
// AND an 800x600 window showing the workbench with left (264) and right (360) open
// WHEN the right panel is toggled closed, open and closed again, three cycles
// AND frames are rendered after each toggle
// THEN column handle 0 is centered at x 264 px when the left panel is alone, within 1 px
// AND at x 203.1 px when both are open, within 1 px
// AND no frame puts the right panel's edge past x 800 px
#[gpui_kit::test]
fn left_panel_returns_to_its_size_on_every_right_toggle(cx: &mut TestAppContext) {
    let mut initial = panels(true, true);
    initial.left.size = px(264.);
    let (state, window) = open_workbench(initial, (NARROW_WIDTH, NARROW_HEIGHT), cx);
    render_frames(window, cx);
    RIGHT_EDGES.take();

    for cycle in 0..3 {
        for right_open in [false, true] {
            cx.update_window(window.into(), |_, window, cx| {
                state.update(cx, |state, cx| state.toggle(Side::Right, window, cx))
            })
            .unwrap();
            render_frames(window, cx);

            let expected = if right_open { 480. * 264. / 624. } else { 264. };
            let left_x = left_handle_x(window, cx);
            assert!(
                (left_x - expected).abs() <= TOLERANCE,
                "cycle {cycle}, right open {right_open}: left is {left_x}, expected {expected}"
            );
            if right_open {
                assert_fits(window, NARROW_WIDTH, cx);
            }
            for edge in RIGHT_EDGES.take() {
                assert!(edge <= NARROW_WIDTH + TOLERANCE, "right edge at {edge}");
            }
        }
    }
}
