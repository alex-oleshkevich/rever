#![allow(clippy::disallowed_methods)]

use std::fs;
use std::path::Path;

use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{AnyWindowHandle, AppContext as _, Role, TestAppContext, px, size};
use rever::workspace::{Workspace, apply_settings, bind_keys};
use rever_core::{Core, CoreConfig, Load, ProjectLoad, Settings, Source, UiMsg};
use rever_testkit::repo_with_changes;
use rever_ui::Metrics;
use tempfile::TempDir;

const METRICS: Metrics = Metrics {
    title_bar: px(38.),
    status_bar: px(28.),
    panel_head: px(36.),
    control: px(26.),
    window_control_width: px(44.),
    window_min: size(px(800.), px(500.)),
    window_initial: size(px(1280.), px(800.)),
};

async fn harness<R>(
    cx: &mut TestAppContext,
    receiver: fn(&Core) -> R,
) -> (TempDir, AnyWindowHandle, R) {
    harness_in(cx, None, receiver).await
}

async fn harness_in<R>(
    cx: &mut TestAppContext,
    folder: Option<&Path>,
    receiver: fn(&Core) -> R,
) -> (TempDir, AnyWindowHandle, R) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        rever_ui::init(METRICS, cx);
        apply_settings(&Settings::default(), cx);
        bind_keys(cx);
    });

    let root = TempDir::new().unwrap();
    let config = CoreConfig {
        config_dir: root.path().join("config"),
        state_dir: root.path().join("state"),
        search_path: std::env::var_os("PATH"),
        home_dir: None,
    };
    fs::create_dir_all(&config.config_dir).unwrap();
    let core = Core::start(config).unwrap();
    if let Some(path) = folder {
        core.send(UiMsg::OpenProject(Source::Local {
            path: path.to_path_buf(),
        }));
        core.state()
            .wait_for(|s| {
                s.projects
                    .iter()
                    .all(|project| matches!(project.load, ProjectLoad::Ready(_)))
                    && s.reviews.values().any(|review| review.load == Load::Ready)
            })
            .await
            .unwrap();
    }
    let state = receiver(&core);

    let (window, _) = cx
        .update(|cx| {
            let options = rever_ui::window_options("rever", "rever", cx);
            gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| Workspace::new(core, window, cx))
            })
        })
        .await
        .unwrap();
    settle(cx, window);

    (root, window, state)
}

fn settle(cx: &mut TestAppContext, window: AnyWindowHandle) {
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| window.render_frame(cx))
        .unwrap();
}

fn press(cx: &mut TestAppContext, window: AnyWindowHandle, key: &str) {
    cx.update_window(window, |_, window, cx| window.press(key, cx))
        .unwrap();
    settle(cx, window);
}

fn input(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) {
    cx.update_window(window, |_, window, cx| window.input(text, cx))
        .unwrap();
    settle(cx, window);
}

fn click(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) {
    cx.update_window(window, |_, window, cx| window.click(id, cx))
        .unwrap();
    settle(cx, window);
}

fn is_open(cx: &mut TestAppContext, window: AnyWindowHandle) -> bool {
    cx.update_window(window, |_, window, _| window.try_find("palette").is_some())
        .unwrap()
}

fn has_row(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str) -> bool {
    cx.update_window(window, |_, window, _| {
        window.within("palette").try_find_by_label(label).is_some()
    })
    .unwrap()
}

fn has_label(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str) -> bool {
    cx.update_window(window, |_, window, _| {
        window.try_find_by_label(label).is_some()
    })
    .unwrap()
}

fn has_picker_row(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str) -> bool {
    cx.update_window(window, |_, window, _| {
        window
            .find_all_by_role(Role::ListBoxOption)
            .iter()
            .any(|row| row.label() == Some(label))
    })
    .unwrap()
}

// GIVEN a rever window with no project, on a real PATH, and the project picker open
// WHEN the button "project-picker" is clicked
// THEN the row "Open folder…" shows
// WHEN escape is pressed
// THEN the row is gone
// AND the palette is not open
// AND the next secondary-b closes the sidebar (focus is back on the workspace)
#[gpui_kit::test]
async fn escape_closes_the_project_picker(cx: &mut TestAppContext) {
    let (_root, window, mut state) = harness(cx, Core::state).await;
    assert!(!has_picker_row(cx, window, "Open folder…"));
    click(cx, window, "project-picker");
    assert!(has_picker_row(cx, window, "Open folder…"));

    press(cx, window, "escape");

    assert!(!has_picker_row(cx, window, "Open folder…"));
    assert!(!is_open(cx, window));

    press(cx, window, "secondary-b");

    state.wait_for(|s| !s.layout.sidebar.open).await.unwrap();
}

// GIVEN a rever window on a real PATH
// WHEN secondary-shift-p is pressed
// THEN the palette has the row "Open folder…"
// WHEN "open folder" is typed and enter is pressed
// THEN the platform has a pending path prompt for directories only, one path
// WHEN the prompt answers with a temp dir
// THEN state.projects[0].source is Source::Local with that dir
// AND state.active_project_id is Some of projects[0].project_id
#[gpui_kit::test]
async fn palette_opens_the_folder_prompt(cx: &mut TestAppContext) {
    let (_root, window, mut state) = harness(cx, Core::state).await;
    let dir = TempDir::new().unwrap();
    press(cx, window, "secondary-shift-p");
    assert!(has_row(cx, window, "Open folder…"));
    assert!(!cx.did_prompt_for_paths());

    input(cx, window, "open folder");
    press(cx, window, "enter");

    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|options| {
        assert!(!options.files);
        assert!(options.directories);
        assert!(!options.multiple);
        Some(vec![dir.path().to_path_buf()])
    });
    settle(cx, window);

    state.wait_for(|s| !s.projects.is_empty()).await.unwrap();
    let state = state.borrow();
    assert_eq!(
        state.projects[0].source,
        Source::Local {
            path: dir.path().to_path_buf()
        }
    );
    assert_eq!(state.active_project_id, Some(state.projects[0].project_id));
}

// GIVEN a core whose active project is already Ready with a WorkingTree review before the window opens
// WHEN the Workspace is created
// THEN opening the "target-picker" shows the row "Uncommitted changes"
// AND the status bar shows "Opened <name>"
#[gpui_kit::test]
async fn window_opens_on_a_loaded_project(cx: &mut TestAppContext) {
    let fixture = repo_with_changes();
    let (_root, window, state) = harness_in(cx, Some(fixture.path()), Core::state).await;
    let name = state.borrow().projects[0].name.to_string();

    assert!(has_label(cx, window, &format!("Opened {name}")));
    click(cx, window, "target-picker");

    assert!(has_picker_row(cx, window, "Uncommitted changes"));
}

// GIVEN a rever window with the project picker open
// WHEN secondary-shift-p is pressed
// THEN the palette is open
// AND the picker's row "Add ssh remote…" is gone
// WHEN escape is pressed
// THEN the palette is not open
// AND the next secondary-b closes the sidebar (focus is back on the workspace)
#[gpui_kit::test]
async fn palette_closes_an_open_picker(cx: &mut TestAppContext) {
    let (_root, window, mut state) = harness(cx, Core::state).await;
    click(cx, window, "project-picker");
    assert!(has_picker_row(cx, window, "Add ssh remote…"));

    press(cx, window, "secondary-shift-p");

    assert!(is_open(cx, window));
    assert!(!has_picker_row(cx, window, "Add ssh remote…"));

    press(cx, window, "escape");

    assert!(!is_open(cx, window));

    press(cx, window, "secondary-b");

    state.wait_for(|s| !s.layout.sidebar.open).await.unwrap();
}
