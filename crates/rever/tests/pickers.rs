#![allow(clippy::disallowed_methods)]

use std::fs;
use std::path::Path;
use std::time::Duration;

use gpui_kit::base::test_support::texts;
use gpui_kit::test::{TestAppContextExt, TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::{AnyWindowHandle, AppContext as _, MouseButton, Role, TestAppContext, px, size};
use rever::workspace::{SwitchProject, SwitchReview, Workspace, apply_settings, bind_keys};
use rever_core::{Core, CoreConfig, Load, ProjectLoad, Settings, Source, UiMsg};
use rever_testkit::{build_repo_with_changes, repo_with_changes};
use rever_ui::Metrics;
use tempfile::TempDir;

const UI_TIMEOUT: Duration = Duration::from_secs(5);
const NOTHING: &str = "zzzz";
const START_ROWS: [&str; 5] = [
    "open-folder",
    "add-ssh",
    "start-palette",
    "start-settings",
    "start-shortcuts",
];

const METRICS: Metrics = Metrics {
    title_bar: px(34.),
    status_bar: px(30.),
    panel_head: px(32.),
    control: px(28.),
    window_control_width: px(46.),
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
    harness_saved(cx, folder, None, receiver).await
}

async fn harness_saved<R>(
    cx: &mut TestAppContext,
    folder: Option<&Path>,
    saved: Option<&str>,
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
        visual: None,
        editor: None,
        keyring: None,
        ssh: rever_core::SshConfig::default(),
    };
    fs::create_dir_all(&config.config_dir).unwrap();
    if let Some(text) = saved {
        fs::create_dir_all(&config.state_dir).unwrap();
        fs::write(config.state_dir.join("projects.json"), text).unwrap();
    }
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

fn has_placeholder(cx: &mut TestAppContext, window: AnyWindowHandle, placeholder: &str) -> bool {
    cx.update_window(window, |_, window, _| {
        window
            .elements()
            .iter()
            .any(|element| element.placeholder() == Some(placeholder))
    })
    .unwrap()
}

fn footer_shows(cx: &mut TestAppContext, window: AnyWindowHandle, action: &str) -> bool {
    cx.update_window(window, |_, window, _| {
        let Some(footer) = window.try_find("palette-footer") else {
            return false;
        };
        let area = footer.bounds();
        texts(window).iter().any(|shown| {
            shown.visible() && shown.text() == action && area.contains(&shown.bounds().center())
        })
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

// AC 9
// GIVEN a rever window with a project whose review is loaded
// WHEN secondary-shift-p is pressed
// THEN the input placeholder "Search commands" exists
// AND the footer shows "Run"
// WHEN escape is pressed, then secondary-p
// THEN the input placeholder "Search files" exists
// AND the footer shows "Open"
// WHEN escape is pressed, then ? is pressed
// THEN the input placeholder "Search shortcuts" exists
// AND there is no footer
// Superseded 2026-12-23 (E26, Changed): the shortcut list's footer shows "Run"
#[gpui_kit::test]
async fn palettes_name_their_search_and_action(cx: &mut TestAppContext) {
    let fixture = repo_with_changes();
    let (_root, window, _state) = harness_in(cx, Some(fixture.path()), Core::state).await;

    press(cx, window, "secondary-shift-p");
    assert!(has_placeholder(cx, window, "Search commands"));
    assert!(footer_shows(cx, window, "Run"));
    press(cx, window, "escape");

    press(cx, window, "secondary-p");
    assert!(has_placeholder(cx, window, "Search files"));
    assert!(footer_shows(cx, window, "Open"));
    press(cx, window, "escape");

    press(cx, window, "?");
    assert!(has_placeholder(cx, window, "Search shortcuts"));
    assert!(footer_shows(cx, window, "Run"));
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

fn shows(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) -> bool {
    cx.update_window(window, |_, window, _| {
        texts(window)
            .iter()
            .any(|shown| shown.visible() && shown.text() == text)
    })
    .unwrap()
}

fn assert_no_matches_only_without_matches(cx: &mut TestAppContext, window: AnyWindowHandle) {
    assert!(!shows(cx, window, "No matches"));

    input(cx, window, NOTHING);
    assert!(shows(cx, window, "No matches"));

    for _ in NOTHING.chars() {
        press(cx, window, "backspace");
    }
    assert!(!shows(cx, window, "No matches"));
}

// AC 164 (the command palette)
// GIVEN the command palette is open
// WHEN "zzzz" is typed, which matches nothing
// THEN the list reads "No matches"
// AND with matches, before and after, that text is gone
#[gpui_kit::test]
async fn the_command_palette_says_no_matches(cx: &mut TestAppContext) {
    let (_root, window, _state) = harness(cx, Core::state).await;
    press(cx, window, "secondary-shift-p");
    assert!(has_row(cx, window, "Toggle zen mode"));

    assert_no_matches_only_without_matches(cx, window);
}

// AC 164 (Go to file)
// GIVEN Go to file is open on a project with files
// WHEN "zzzz" is typed, which matches nothing
// THEN the list reads "No matches"
// AND with matches, before and after, that text is gone
#[gpui_kit::test]
async fn go_to_file_says_no_matches(cx: &mut TestAppContext) {
    let fixture = repo_with_changes();
    let (_root, window, _state) = harness_in(cx, Some(fixture.path()), Core::state).await;
    press(cx, window, "secondary-p");
    cx.wait_for(window, UI_TIMEOUT, |window, _| {
        !window
            .within("palette")
            .find_all_by_role(Role::ListBoxOption)
            .is_empty()
    })
    .await;
    settle(cx, window);

    assert_no_matches_only_without_matches(cx, window);
}

// AC 164 (the shortcut list)
// GIVEN the shortcut list is open
// WHEN "zzzz" is typed, which matches nothing
// THEN the list reads "No matches"
// AND with matches, before and after, that text is gone
#[gpui_kit::test]
async fn the_shortcut_list_says_no_matches(cx: &mut TestAppContext) {
    let (_root, window, _state) = harness(cx, Core::state).await;
    press(cx, window, "?");
    assert!(is_open(cx, window));

    assert_no_matches_only_without_matches(cx, window);
}

// AC 164 (the project picker)
// GIVEN the project picker is open
// WHEN "zzzz" is typed, which matches nothing
// THEN the list reads "No matches"
// AND with matches, before and after, that text is gone
#[gpui_kit::test]
async fn the_project_picker_says_no_matches(cx: &mut TestAppContext) {
    let (_root, window, _state) = harness(cx, Core::state).await;
    click(cx, window, "project-picker");
    assert!(has_picker_row(cx, window, "Open folder…"));

    assert_no_matches_only_without_matches(cx, window);
}

// AC 164 (the target picker)
// GIVEN the target picker is open
// WHEN "zzzz" is typed, which matches nothing
// THEN the list reads "No matches"
// AND with matches, before and after, that text is gone
#[gpui_kit::test]
async fn the_target_picker_says_no_matches(cx: &mut TestAppContext) {
    let fixture = repo_with_changes();
    let (_root, window, _state) = harness_in(cx, Some(fixture.path()), Core::state).await;
    click(cx, window, "target-picker");
    assert!(has_picker_row(cx, window, "Uncommitted changes"));

    assert_no_matches_only_without_matches(cx, window);
}

fn run_command(cx: &mut TestAppContext, window: AnyWindowHandle, query: &str) {
    press(cx, window, "secondary-shift-p");
    input(cx, window, query);
    press(cx, window, "enter");
}

fn picker_rows(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<String> {
    cx.update_window(window, |_, window, _| {
        window
            .find_all_by_role(Role::ListBoxOption)
            .iter()
            .filter_map(|row| row.label().map(str::to_string))
            .collect()
    })
    .unwrap()
}

// AC 16
// GIVEN projects.json holding ["/b", "/a"], and nothing opened
// WHEN the project picker is opened
// THEN the rows are /b, /a, "Open folder…", "Add ssh remote…"
#[gpui_kit::test]
async fn project_picker_lists_the_remembered_projects_first(cx: &mut TestAppContext) {
    let (_root, window, _state) =
        harness_saved(cx, None, Some(r#"["/b","/a"]"#), Core::state).await;

    click(cx, window, "project-picker");

    assert_eq!(
        picker_rows(cx, window),
        ["/b", "/a", "Open folder…", "Add ssh remote…"]
    );
}

// AC 29
// GIVEN a review open
// WHEN the palette's Switch project… is run, and zzzz typed
// THEN "No matches" is shown
// WHEN escape is pressed
// THEN the palette is closed
// WHEN secondary-shift-p is pressed
// THEN the palette is open, so the focus was not lost
// Superseded 2026-12-23 (E27, Changed): the palette row is "Switch project", without the ellipsis
#[gpui_kit::test]
async fn escape_after_switch_project_keeps_the_focus(cx: &mut TestAppContext) {
    let fixture = repo_with_changes();
    let (_root, window, _state) = harness_in(cx, Some(fixture.path()), Core::state).await;

    run_command(cx, window, "Switch project");
    input(cx, window, NOTHING);
    assert!(shows(cx, window, "No matches"));

    press(cx, window, "escape");
    assert!(!is_open(cx, window));

    press(cx, window, "secondary-shift-p");
    assert!(is_open(cx, window));
}

// AC 52
// GIVEN no project
// WHEN the action SwitchReview is dispatched
// THEN no picker row is shown
// WHEN secondary-shift-p is pressed
// THEN the palette is open, so the focus was not lost
#[gpui_kit::test]
async fn switch_review_without_a_review_does_nothing(cx: &mut TestAppContext) {
    let (_root, window, _state) = harness(cx, Core::state).await;

    cx.update_window(window, |_, window, cx| {
        window.dispatch_action(Box::new(SwitchReview), cx)
    })
    .unwrap();
    settle(cx, window);
    assert!(picker_rows(cx, window).is_empty());

    press(cx, window, "secondary-shift-p");
    assert!(is_open(cx, window));
}

// AC 58
// GIVEN the project picker open
// WHEN the action SwitchProject is dispatched again, and zzzz typed
// THEN "No matches" is shown, so the picker kept the focus
#[gpui_kit::test]
async fn switch_project_twice_keeps_the_picker_focused(cx: &mut TestAppContext) {
    let fixture = repo_with_changes();
    let (_root, window, _state) = harness_in(cx, Some(fixture.path()), Core::state).await;
    run_command(cx, window, "Switch project");

    cx.update_window(window, |_, window, cx| {
        window.dispatch_action(Box::new(SwitchProject), cx)
    })
    .unwrap();
    settle(cx, window);
    input(cx, window, NOTHING);

    assert!(shows(cx, window, "No matches"));
}

// AC 59
// GIVEN the palette open
// WHEN the action SwitchProject is dispatched, and zzzz typed
// THEN the palette is closed
// AND "No matches" is shown, so the picker has the focus
#[gpui_kit::test]
async fn switch_project_closes_an_open_palette(cx: &mut TestAppContext) {
    let fixture = repo_with_changes();
    let (_root, window, _state) = harness_in(cx, Some(fixture.path()), Core::state).await;
    press(cx, window, "secondary-shift-p");
    assert!(is_open(cx, window));

    cx.update_window(window, |_, window, cx| {
        window.dispatch_action(Box::new(SwitchProject), cx)
    })
    .unwrap();
    settle(cx, window);
    assert!(!is_open(cx, window));

    input(cx, window, NOTHING);
    assert!(shows(cx, window, "No matches"));
}

// AC 61
// GIVEN a project whose folder is missing, so there is no review
// WHEN the action SwitchReview is dispatched
// AND the folder comes back, and Retry is clicked
// THEN the review is shown
// AND no picker opens by itself
#[gpui_kit::test]
async fn switch_review_without_a_review_opens_nothing_later(cx: &mut TestAppContext) {
    let parent = TempDir::new().unwrap();
    let folder = parent.path().join("late-repo");
    let saved = format!("[{:?}]", folder.display().to_string());
    let (_root, window, mut state) = harness_saved(cx, None, Some(&saved), Core::state).await;
    run_command(cx, window, "Switch project");
    input(cx, window, "late-repo");
    press(cx, window, "enter");
    cx.wait_for(window, UI_TIMEOUT, |window, _| {
        window.try_find("retry-load").is_some()
    })
    .await;

    cx.update_window(window, |_, window, cx| {
        window.dispatch_action(Box::new(SwitchReview), cx)
    })
    .unwrap();
    settle(cx, window);
    build_repo_with_changes(&folder);
    click(cx, window, "retry-load");
    state
        .wait_for(|s| s.reviews.values().any(|review| review.load == Load::Ready))
        .await
        .unwrap();
    cx.wait_for(window, UI_TIMEOUT, |window, _| {
        window.try_find("target-picker").is_some()
    })
    .await;
    // a popover draws its rows one frame after it opened
    settle(cx, window);
    settle(cx, window);

    assert!(picker_rows(cx, window).is_empty());
}

fn exists(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> bool {
    cx.update_window(window, |_, window, _| window.try_find(id).is_some())
        .unwrap()
}

fn menu_rows(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<String> {
    cx.update_window(window, |_, window, _| {
        if window.try_find("popup-menu").is_none() {
            return Vec::new();
        }
        window
            .within("popup-menu")
            .find_all_by_role(Role::MenuItem)
            .iter()
            .filter_map(|row| row.label().map(str::to_string))
            .collect()
    })
    .unwrap()
}

fn click_menu_row(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str) {
    cx.update_window(window, |_, window, cx| {
        let at = window
            .within("popup-menu")
            .find_by_label(label)
            .bounds()
            .center();
        window.pointer_move(at, None, cx);
        window.pointer_down(at, MouseButton::Left, cx);
        window.pointer_up(at, MouseButton::Left, cx);
    })
    .unwrap();
    cx.run_until_parked();
}

// AC 19
// GIVEN the review of the repo_with_changes fixture open
// THEN "project-picker" is labelled with the folder's name
// AND its description is the project's name
// AND no element "open-settings" exists
#[gpui_kit::test]
async fn the_project_button_shows_the_folder_name(cx: &mut TestAppContext) {
    let fixture = repo_with_changes();
    let (_root, window, state) = harness_in(cx, Some(fixture.path()), Core::state).await;
    let folder = fixture
        .path()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let name = state.borrow().projects[0].name.to_string();

    cx.update_window(window, |_, window, _| {
        let picker = window.find("project-picker");
        assert_eq!(picker.label(), Some(folder.as_str()));
        assert_eq!(picker.description(), Some(name.as_str()));
        assert!(window.try_find("open-settings").is_none());
    })
    .unwrap();
}

// AC 20
// GIVEN a project open
// AND the menu rows are none before "app-menu" is clicked
// AND "app-menu" is no switch
// WHEN "app-menu" is clicked
// THEN the menu rows, read within "app-menu", are "Open folder…", "Command palette", "Settings", "Keyboard shortcuts" and "Quit"
#[gpui_kit::test]
async fn the_app_menu_lists_its_commands(cx: &mut TestAppContext) {
    let fixture = repo_with_changes();
    let (_root, window, _state) = harness_in(cx, Some(fixture.path()), Core::state).await;
    assert!(menu_rows(cx, window).is_empty());
    let switch = cx
        .update_window(window, |_, window, _| window.find("app-menu").checked())
        .unwrap();
    assert_eq!(switch, None);

    click(cx, window, "app-menu");
    settle(cx, window);

    assert_eq!(
        menu_rows(cx, window),
        [
            "Open folder…",
            "Command palette",
            "Settings",
            "Keyboard shortcuts",
            "Quit"
        ]
    );
}

// AC 23
// GIVEN a project open and one window
// WHEN "app-menu" is clicked, then the row "Settings" within the menu
// THEN there are two windows
#[gpui_kit::test]
async fn the_app_menu_settings_row_opens_a_second_window(cx: &mut TestAppContext) {
    let fixture = repo_with_changes();
    let (_root, window, _state) = harness_in(cx, Some(fixture.path()), Core::state).await;
    assert_eq!(cx.windows().len(), 1);

    click(cx, window, "app-menu");
    click_menu_row(cx, window, "Settings");

    assert_eq!(cx.windows().len(), 2);
}

// AC 23
// GIVEN a fresh window with no project and one window
// WHEN "app-menu" is clicked, then the row "Quit" within the menu
// THEN there is no window
#[gpui_kit::test]
async fn the_app_menu_quit_row_closes_the_window(cx: &mut TestAppContext) {
    let (_root, window, _state) = harness(cx, Core::state).await;
    assert_eq!(cx.windows().len(), 1);

    click(cx, window, "app-menu");
    click_menu_row(cx, window, "Quit");

    assert!(cx.windows().is_empty());
}

// AC 24
// GIVEN a window with no project
// THEN the buttons "open-folder", "add-ssh", "start-palette", "start-settings" and "start-shortcuts" exist
// WHEN "start-palette" is clicked
// THEN the palette is open
// WHEN escape is pressed, then secondary-b
// THEN the core's state shows the sidebar closed
#[gpui_kit::test]
async fn the_start_screen_has_its_five_rows(cx: &mut TestAppContext) {
    let (_root, window, mut state) = harness(cx, Core::state).await;
    for id in START_ROWS {
        assert!(exists(cx, window, id), "missing {id}");
    }
    assert!(state.borrow().layout.sidebar.open);

    click(cx, window, "start-palette");
    assert!(is_open(cx, window));

    press(cx, window, "escape");
    press(cx, window, "secondary-b");

    state.wait_for(|s| !s.layout.sidebar.open).await.unwrap();
}

// AC 43
// GIVEN a window with no project, 800 px wide
// WHEN the assistant panel is opened beside the open sidebar
// THEN each of the five start rows lies inside the center from left to right
#[gpui_kit::test]
async fn the_start_rows_stay_inside_a_narrow_center(cx: &mut TestAppContext) {
    let (_root, window, _state) = harness(cx, Core::state).await;
    cx.simulate_window_resize(window, METRICS.window_min);
    let bounds = |cx: &mut TestAppContext, id: &'static str| {
        cx.update_window(window, |_, window, _| window.find(id).bounds())
            .unwrap()
    };
    let wide = bounds(cx, "start");

    click(cx, window, "toggle-assistant");
    settle(cx, window);

    let center = bounds(cx, "start");
    assert!(center.size.width < wide.size.width);
    for id in START_ROWS {
        let row = bounds(cx, id);
        assert!(row.left() >= center.left(), "{id}");
        assert!(row.right() <= center.right(), "{id}");
    }
}
