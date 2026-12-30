use std::time::Instant;

use gpui_kit::{
    AppContext, Bounds, Focusable, TestAppContext, WindowBounds, WindowOptions, px, size,
    test::TestWindowExt,
};
use rever::spike::SpikeView;
use rever_core::{Core, CoreConfig, Settings};
use tempfile::TempDir;

const WINDOW_WIDTH: f32 = 1400.;
const WINDOW_HEIGHT: f32 = 900.;

fn dirs() -> (TempDir, CoreConfig) {
    let root = TempDir::new().unwrap();
    let config = CoreConfig {
        config_dir: root.path().join("config"),
        state_dir: root.path().join("state"),
        search_path: None,
        home_dir: None,
        visual: None,
        editor: None,
        keyring: None,
        ssh: rever_core::SshConfig::default(),
    };
    (root, config)
}

// GIVEN a core started on empty temp dirs
// WHEN the state is read
// THEN the settings are the defaults
// WHEN the core shuts down
// THEN the state receiver's changed() returns an error
#[gpui_kit::test]
async fn core_publishes_settings_and_shuts_down(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (_root, config) = dirs();
    let core = Core::start(config).unwrap();
    let mut state = core.state();
    assert_eq!(*state.borrow().settings, Settings::default());

    core.shutdown();
    assert!(state.changed().await.is_err());
}

// GIVEN a core started on empty temp dirs
// WHEN the core shuts down at once
// THEN the state receiver's changed() returns an error
#[gpui_kit::test]
async fn shutdown_right_after_start_joins_cleanly(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (_root, config) = dirs();
    let core = Core::start(config).unwrap();
    core.shutdown();
    assert!(core.state().changed().await.is_err());
}

// GIVEN a window showing the spike view with no files
// WHEN the window has rendered
// THEN the diff's focus handle is focused
#[gpui_kit::test]
async fn spike_focuses_diff(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        rever::spike::bind_keys(cx);
    });
    let (handle, workspace) = cx
        .update(|cx| {
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        Default::default(),
                        size(px(WINDOW_WIDTH), px(WINDOW_HEIGHT)),
                    ))),
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    cx.new(|cx| {
                        SpikeView::new(Vec::<String>::new, Instant::now(), false, false, window, cx)
                    })
                },
            )
        })
        .await
        .unwrap();

    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .unwrap();
    let focused = cx
        .update_window(handle, |_, window, cx| {
            workspace
                .read(cx)
                .diff()
                .focus_handle(cx)
                .is_focused(window)
        })
        .unwrap();

    assert!(focused);
}
