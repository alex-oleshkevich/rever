use std::{cell::RefCell, rc::Rc};

use gpui_kit::component::theme::ThemeMode;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    AppContext, Context, Entity, IntoElement, ParentElement, Pixels, Render, Styled,
    TestAppContext, Window, div, point, px, size,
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
const TOLERANCE: f32 = 1.;
const UI_FONT_SIZE: f32 = 14.;
const CODE_FONT_SIZE: f32 = 13.;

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

struct Host {
    state: Entity<WorkbenchState>,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(workbench(&self.state, div(), div(), div(), div(), cx))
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
        move |_, _| Host { state }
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
    cx.update(gpui_kit::init);
    let state = cx.new(|cx| WorkbenchState::new(panels(true, true), cx));
    let events = record(&state, cx);

    state.update(cx, |state, cx| state.toggle(Side::Left, cx));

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
    cx.update(gpui_kit::init);
    let initial = panels(true, true);
    let state = cx.new(|cx| WorkbenchState::new(initial, cx));
    let events = record(&state, cx);

    state.update(cx, |state, cx| state.toggle_zen(cx));

    state.read_with(cx, |state, _| {
        assert!(state.zen());
        assert_eq!(state.panels(), initial);
    });
    assert!(events.borrow().is_empty());

    state.update(cx, |state, cx| state.toggle(Side::Right, cx));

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
        move |_, _| Host { state }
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
        move |_, _| Host { state }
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
