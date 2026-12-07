use gpui_kit::{Bounds, TestAppContext, WindowBounds, point, px, size};
use rever_ui::{Metrics, restored_bounds};

const METRICS: Metrics = Metrics {
    title_bar: px(38.),
    status_bar: px(28.),
    panel_head: px(36.),
    control: px(26.),
    window_control_width: px(44.),
    window_min: size(px(800.), px(500.)),
    window_initial: size(px(1280.), px(800.)),
};

fn init(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        rever_ui::init(METRICS, cx);
    });
}

// GIVEN gpui_kit and rever_ui are initialized with window_min 800 by 500
// AND the test display is 1920 by 1080 at the origin
// WHEN a windowed bounds at (100, 100) sized 1400 by 900 is restored
// THEN the restored bounds are the same
#[gpui_kit::test]
fn restored_bounds_keeps_onscreen(cx: &mut TestAppContext) {
    init(cx);
    let saved = WindowBounds::Windowed(Bounds {
        origin: point(px(100.), px(100.)),
        size: size(px(1400.), px(900.)),
    });

    let restored = cx.update(|cx| restored_bounds(saved, cx));

    assert_eq!(restored, saved);
}

// GIVEN gpui_kit and rever_ui are initialized with window_min 800 by 500
// AND the test display is 1920 by 1080 at the origin
// WHEN a windowed bounds at (5000, 5000) sized 1400 by 900 is restored
// THEN the restored bounds are windowed at (260, 90) sized 1400 by 900
#[gpui_kit::test]
fn restored_bounds_centers_offscreen(cx: &mut TestAppContext) {
    init(cx);
    let saved = WindowBounds::Windowed(Bounds {
        origin: point(px(5000.), px(5000.)),
        size: size(px(1400.), px(900.)),
    });

    let restored = cx.update(|cx| restored_bounds(saved, cx));

    assert_eq!(
        restored,
        WindowBounds::Windowed(Bounds {
            origin: point(px(260.), px(90.)),
            size: size(px(1400.), px(900.)),
        })
    );
}

// GIVEN gpui_kit and rever_ui are initialized with window_min 800 by 500
// AND the test display is 1920 by 1080 at the origin
// WHEN a maximized bounds at (100, 100) sized 1400 by 900 is restored
// THEN the restored bounds are the same maximized bounds
#[gpui_kit::test]
fn restored_bounds_keeps_maximized(cx: &mut TestAppContext) {
    init(cx);
    let saved = WindowBounds::Maximized(Bounds {
        origin: point(px(100.), px(100.)),
        size: size(px(1400.), px(900.)),
    });

    let restored = cx.update(|cx| restored_bounds(saved, cx));

    assert_eq!(restored, saved);
}

// GIVEN gpui_kit and rever_ui are initialized with window_min 800 by 500
// AND the test display is 1920 by 1080 at the origin
// WHEN a windowed bounds at (100, 100) sized 300 by 200 is restored
// THEN the restored bounds are windowed at (100, 100) sized 800 by 500
#[gpui_kit::test]
fn restored_bounds_clamps_to_min(cx: &mut TestAppContext) {
    init(cx);
    let saved = WindowBounds::Windowed(Bounds {
        origin: point(px(100.), px(100.)),
        size: size(px(300.), px(200.)),
    });

    let restored = cx.update(|cx| restored_bounds(saved, cx));

    assert_eq!(
        restored,
        WindowBounds::Windowed(Bounds {
            origin: point(px(100.), px(100.)),
            size: size(px(800.), px(500.)),
        })
    );
}
