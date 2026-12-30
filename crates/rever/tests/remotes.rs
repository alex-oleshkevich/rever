#![cfg(unix)]
#![allow(clippy::disallowed_methods, clippy::disallowed_types)]

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use gpui_kit::base::test_support::texts;
use gpui_kit::test::{TestAppContextExt, TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, ElementId, Entity, MouseButton, Pixels, Point, Role,
    TestAppContext, VisualTestContext, Window, px, size,
};
use rever::workspace::{RefreshReview, Workspace, apply_settings, bind_keys};
use rever_core::{
    Core, CoreConfig, Load, ProjectLoad, Refresh, Settings, Source, SshConfig, State, UiMsg, Work,
};
use rever_testkit::{FakeSsh, build_clean_repo, build_staging_repo, fake_ssh, own_git};
use rever_ui::Metrics;
use tempfile::TempDir;

const METRICS: Metrics = Metrics {
    title_bar: px(34.),
    status_bar: px(30.),
    panel_head: px(32.),
    control: px(28.),
    window_control_width: px(46.),
    window_min: size(px(800.), px(500.)),
    window_initial: size(px(1280.), px(800.)),
};
const WAIT: Duration = Duration::from_secs(60);
const GATHER_MILLIS: u64 = 50;
const LOOK_EVERY: Duration = Duration::from_secs(30);
const REFUSED_CONNECTION: &str = "ssh: connect to host devbox port 22: Connection refused";
const OFFLINE_TEXT: &str =
    "Couldn't reach devbox: ssh: connect to host devbox port 22: Connection refused";
const REFUSED_KEY: &str = "me@devbox: Permission denied (publickey).";
const REFUSED_KEY_TEXT: &str = "devbox refused your key: load it with ssh-add, then retry";

struct Sandbox {
    _dir: TempDir,
    root: PathBuf,
    ssh: FakeSsh,
}

fn sandbox(cx: &mut TestAppContext) -> Sandbox {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        rever_ui::init(METRICS, cx);
        apply_settings(&Settings::default(), cx);
        bind_keys(cx);
    });

    let dir = TempDir::new_in("/tmp").unwrap();
    let root = dir.path().canonicalize().unwrap();
    let ssh = fake_ssh(&root.join("bin"), &root.join("server"));
    own_git(&root.join("bin"));
    fs::create_dir_all(root.join("home")).unwrap();
    fs::create_dir_all(root.join("config")).unwrap();
    Sandbox {
        _dir: dir,
        root,
        ssh,
    }
}

impl Sandbox {
    fn core(&self) -> Core {
        Core::start(CoreConfig {
            config_dir: self.root.join("config"),
            state_dir: self.root.join("state"),
            search_path: Some(self.root.join("bin").into()),
            home_dir: Some(self.root.join("home")),
            visual: None,
            editor: None,
            keyring: None,
            ssh: SshConfig {
                gather: Duration::from_millis(GATHER_MILLIS),
                ..SshConfig::default()
            },
        })
        .unwrap()
    }
}

async fn window(cx: &mut TestAppContext, core: Core) -> AnyWindowHandle {
    window_with_workspace(cx, core).await.0
}

async fn window_with_workspace(
    cx: &mut TestAppContext,
    core: Core,
) -> (AnyWindowHandle, Entity<Workspace>) {
    let (window, workspace) = cx
        .update(|cx| {
            let options = rever_ui::window_options("rever", "rever", cx);
            gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| Workspace::new(core, window, cx))
            })
        })
        .await
        .unwrap();
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
    settle(cx, window);
    (window, workspace)
}

fn settle(cx: &mut TestAppContext, window: AnyWindowHandle) {
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.simulate_next_frame(cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
}

fn click(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) {
    cx.update_window(window, |_, window, cx| window.click(id, cx))
        .unwrap();
    settle(cx, window);
}

fn click_at(cx: &mut TestAppContext, window: AnyWindowHandle, at: Point<Pixels>) {
    cx.update_window(window, |_, window, cx| {
        window.pointer_move(at, None, cx);
        window.pointer_down(at, MouseButton::Left, cx);
        window.pointer_up(at, MouseButton::Left, cx);
    })
    .unwrap();
    settle(cx, window);
}

fn input(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) {
    cx.update_window(window, |_, window, cx| window.input(text, cx))
        .unwrap();
    settle(cx, window);
}

fn press(cx: &mut TestAppContext, window: AnyWindowHandle, key: &str) {
    cx.update_window(window, |_, window, cx| window.press(key, cx))
        .unwrap();
    settle(cx, window);
}

fn label_of(window: &Window, id: &'static str) -> Option<String> {
    window
        .try_find(id)
        .and_then(|element| element.label().map(str::to_string))
}

fn value_of(window: &Window, id: &'static str) -> Option<String> {
    window
        .try_find(id)
        .and_then(|element| element.value().map(str::to_string))
}

fn focused(window: &Window, id: &'static str) -> bool {
    window.try_find(id).and_then(|element| element.focused()) == Some(true)
}

fn shown_within(window: &Window, scope: &'static str) -> Vec<String> {
    let scope = ElementId::from(scope);
    texts(window)
        .iter()
        .filter(|shown| shown.visible() && shown.path().contains(&scope))
        .map(|shown| shown.text().to_string())
        .collect()
}

fn title_texts(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<String> {
    cx.update_window(window, |_, window, _| {
        texts(window)
            .iter()
            .filter(|shown| shown.visible() && shown.bounds().origin.y < METRICS.title_bar)
            .map(|shown| shown.text().to_string())
            .collect()
    })
    .unwrap()
}

async fn until(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    condition: impl Fn(&mut Window) -> bool + 'static,
) {
    cx.wait_for(window, WAIT, move |window, _| condition(window))
        .await;
    settle(cx, window);
}

async fn until_state(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    core_state: impl Fn() -> bool + 'static,
) {
    until(cx, window, move |_| core_state()).await;
}

fn ready(state: &State) -> bool {
    state.projects.iter().any(|project| {
        Some(project.project_id) == state.active_project_id
            && matches!(project.load, ProjectLoad::Ready(_))
    })
}

// the window that is not the main one
fn other_window(cx: &mut TestAppContext, main: AnyWindowHandle) -> AnyWindowHandle {
    cx.run_until_parked();
    let settings = cx
        .windows()
        .into_iter()
        .find(|window| *window != main)
        .expect("a settings window");
    settle(cx, settings);
    settle(cx, settings);
    settings
}

// the Remotes page as "Add ssh remote…" on the start screen opens it
async fn remotes_page(cx: &mut TestAppContext, main: AnyWindowHandle) -> AnyWindowHandle {
    click(cx, main, "add-ssh");
    let settings = other_window(cx, main);
    until(cx, settings, |window| focused(window, "host")).await;
    settings
}

async fn assert_on_remotes_page(cx: &mut TestAppContext, settings: AnyWindowHandle) {
    until(cx, settings, |window| {
        shown_within(window, "settings-page-title") == ["Remotes"] && focused(window, "host")
    })
    .await;
    input(cx, settings, "typed");
    until(cx, settings, |window| {
        value_of(window, "host").as_deref() == Some("typed")
    })
    .await;
}

fn fill(cx: &mut TestAppContext, settings: AnyWindowHandle) {
    click(cx, settings, "host");
    input(cx, settings, "devbox");
    click(cx, settings, "folder");
    input(cx, settings, "work/api");
}

// E19 AC 37: the start screen leads to the Remotes page.
// GIVEN a window with no project
// WHEN "Add ssh remote…" is clicked
// THEN the Remotes page is shown with the focus in Host
#[gpui_kit::test]
async fn the_start_screen_opens_the_remotes_page(cx: &mut TestAppContext) {
    let sandbox = sandbox(cx);
    let main = window(cx, sandbox.core()).await;

    click(cx, main, "add-ssh");

    let settings = other_window(cx, main);
    assert_on_remotes_page(cx, settings).await;
}

// E19 AC 37: the project picker leads to the Remotes page.
// GIVEN the project picker open
// WHEN its row "Add ssh remote…" is clicked
// THEN the Remotes page is shown with the focus in Host
#[gpui_kit::test]
async fn the_project_picker_opens_the_remotes_page(cx: &mut TestAppContext) {
    let sandbox = sandbox(cx);
    let main = window(cx, sandbox.core()).await;
    click(cx, main, "project-picker");
    let row = cx
        .update_window(main, |_, window, _| {
            window
                .find_all_by_role(Role::ListBoxOption)
                .iter()
                .find(|row| row.label() == Some("Add ssh remote…"))
                .map(|row| row.bounds().center())
                .expect("the picker's row")
        })
        .unwrap();

    click_at(cx, main, row);

    let settings = other_window(cx, main);
    assert_on_remotes_page(cx, settings).await;
}

// E19 AC 38: a remote added in the form.
// GIVEN a repository at ~/work/api on devbox
// WHEN devbox and work/api are typed and Enter is pressed
// THEN the button reads "Connecting…"
// AND then the project is open, the fields are empty and the row shows devbox and ~/work/api
#[gpui_kit::test]
async fn a_remote_is_added_from_the_form(cx: &mut TestAppContext) {
    let sandbox = sandbox(cx);
    build_clean_repo(&sandbox.ssh.home().join("work/api"));
    let core = sandbox.core();
    let state = core.state();
    let main = window(cx, core).await;
    let settings = remotes_page(cx, main).await;
    // each run of ssh waits a second, so "Connecting…" can be seen
    sandbox.ssh.set("delay", "1");
    fill(cx, settings);

    press(cx, settings, "enter");

    until(cx, settings, |window| {
        label_of(window, "add").as_deref() == Some("Connecting…")
    })
    .await;
    let seen = state.clone();
    until_state(cx, settings, move || ready(&seen.borrow())).await;
    until(cx, settings, |window| {
        let row = shown_within(window, "remote-0");
        ["devbox", "~/work/api"]
            .iter()
            .all(|wanted| row.iter().any(|text| text == wanted))
    })
    .await;
    for field in ["host", "folder"] {
        until(cx, settings, move |window| {
            value_of(window, field).is_none_or(|text| text.is_empty())
        })
        .await;
    }
    settle(cx, main);
    let picker = cx
        .update_window(main, |_, window, _| label_of(window, "project-picker"))
        .unwrap();
    assert_eq!(picker.as_deref(), Some("api"));
}

// E19 AC 39: a remote that can't be added keeps what was typed.
// GIVEN ssh that fails with "Connection refused"
// WHEN devbox and work/api are typed and Enter is pressed
// THEN ssh's text stands under the form, the fields keep their text and Add is enabled
// WHEN ssh works again and Add is clicked
// THEN the project opens
#[gpui_kit::test]
async fn a_failed_add_keeps_the_fields(cx: &mut TestAppContext) {
    let sandbox = sandbox(cx);
    build_clean_repo(&sandbox.ssh.home().join("work/api"));
    let core = sandbox.core();
    let state = core.state();
    let main = window(cx, core).await;
    let settings = remotes_page(cx, main).await;
    sandbox.ssh.fail(255, REFUSED_CONNECTION);
    fill(cx, settings);

    press(cx, settings, "enter");

    until(cx, settings, |window| {
        shown_within(window, "remote-error") == [OFFLINE_TEXT]
    })
    .await;
    assert!(state.borrow().projects.is_empty());
    cx.update_window(settings, |_, window, _| {
        assert_eq!(value_of(window, "host").as_deref(), Some("devbox"));
        assert_eq!(value_of(window, "folder").as_deref(), Some("work/api"));
        assert_eq!(label_of(window, "add").as_deref(), Some("Add"));
        assert_ne!(window.find("add").disabled(), Some(true));
    })
    .unwrap();

    sandbox.ssh.unset("fail");
    click(cx, settings, "add");

    let seen = state.clone();
    until_state(cx, settings, move || ready(&seen.borrow())).await;
}

// E19 AC 40: a host of the ssh config is filled in by a click.
// GIVEN a config with Host devbox build
// WHEN the button devbox under "From your ssh config:" is clicked
// THEN devbox is in Host and the focus is in Folder
#[gpui_kit::test]
async fn a_suggested_host_fills_the_field(cx: &mut TestAppContext) {
    let sandbox = sandbox(cx);
    fs::create_dir_all(sandbox.root.join("home/.ssh")).unwrap();
    fs::write(sandbox.root.join("home/.ssh/config"), "Host devbox build\n").unwrap();
    let main = window(cx, sandbox.core()).await;
    let settings = remotes_page(cx, main).await;
    until(cx, settings, |window| {
        window
            .within("settings-page")
            .try_find_by_label("devbox")
            .is_some()
    })
    .await;
    let (heading, button) = cx
        .update_window(settings, |_, window, _| {
            (
                shown_within(window, "settings-page")
                    .iter()
                    .any(|text| text == "From your ssh config:"),
                window
                    .within("settings-page")
                    .find_by_label("devbox")
                    .bounds()
                    .center(),
            )
        })
        .unwrap();
    assert!(heading);

    click_at(cx, settings, button);

    until(cx, settings, |window| {
        value_of(window, "host").as_deref() == Some("devbox") && focused(window, "folder")
    })
    .await;
}

// E19 AC 41: the title bar names the server.
// GIVEN a local project web, and a server project api opened after it
// THEN the title bar shows api and devbox
// WHEN web is picked in the project picker
// THEN the title bar shows no host
#[gpui_kit::test]
async fn the_title_bar_shows_the_host_of_a_server_project(cx: &mut TestAppContext) {
    let sandbox = sandbox(cx);
    let server = sandbox.ssh.home().join("work/api");
    build_clean_repo(&server);
    let local = sandbox.root.join("web");
    build_clean_repo(&local);
    let core = sandbox.core();
    let state = core.state();
    core.send(UiMsg::OpenProject(Source::Local { path: local }));
    core.send(UiMsg::OpenProject(Source::Ssh {
        host: "devbox".into(),
        path: server.to_str().unwrap().into(),
    }));
    let main = window(cx, core).await;
    until(cx, main, move |window| {
        let state = state.borrow();
        state.projects.len() == 2
            && state
                .projects
                .iter()
                .all(|project| matches!(project.load, ProjectLoad::Ready(_)))
            && label_of(window, "project-picker").as_deref() == Some("api")
    })
    .await;

    let title = title_texts(cx, main);
    assert!(title.iter().any(|text| text == "devbox"), "{title:?}");

    click(cx, main, "project-picker");
    let row = cx
        .update_window(main, |_, window, _| {
            window
                .find_all_by_role(Role::ListBoxOption)
                .iter()
                .find(|row| row.label().is_some_and(|label| label.starts_with("web ")))
                .map(|row| row.bounds().center())
                .expect("the local project's row")
        })
        .unwrap();
    click_at(cx, main, row);
    until(cx, main, |window| {
        label_of(window, "project-picker").as_deref() == Some("web")
    })
    .await;

    let title = title_texts(cx, main);
    assert!(
        !title.iter().any(|text| text.contains("devbox")),
        "{title:?}"
    );
}

fn refocus(cx: &mut TestAppContext, window: AnyWindowHandle) {
    VisualTestContext::from_window(window, cx).deactivate_window();
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
    settle(cx, window);
}

fn advance(cx: &mut TestAppContext, window: AnyWindowHandle) {
    cx.executor().advance_clock(LOOK_EVERY);
    settle(cx, window);
}

fn shows_offline(window: &Window) -> bool {
    label_of(window, "offline").as_deref() == Some(OFFLINE_TEXT)
        || shown_within(window, "offline") == [OFFLINE_TEXT]
}

fn server_source(sandbox: &Sandbox) -> Source {
    let repo = sandbox.ssh.home().join("work/api");
    build_staging_repo(&repo);
    Source::Ssh {
        host: "devbox".into(),
        path: repo.to_str().unwrap().into(),
    }
}

// no ssh runs and nothing is loading
fn quiet(sandbox: &Sandbox, state: &State) -> bool {
    sandbox.ssh.runs().iter().all(|run| run.ended)
        && !matches!(state.refresh, Refresh::Running(_))
        && state
            .projects
            .iter()
            .all(|project| !matches!(project.load, ProjectLoad::Loading { .. }))
        && state
            .reviews
            .values()
            .all(|review| !matches!(review.load, Load::Loading { .. }))
}

// messages reach the core in order: once it has taken this one, it has taken all before it
async fn after_a_message(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    state: impl Fn() -> bool + 'static,
) {
    let was = state();
    press(cx, window, "secondary-b");
    until(cx, window, move |_| state() != was).await;
}

fn diff_shown(window: &Window) -> bool {
    window.try_find("header-f.txt").is_some()
}

// E19 AC 55: the diff stays, with why it may be old and a way to try again.
// GIVEN a server's review on screen
// WHEN ssh fails with "Connection refused" and the review is refreshed
// THEN the diff stays, and the status bar shows ssh's text and Retry
// WHEN the server is back and Retry is clicked
// THEN the review is loaded again and both are gone
#[gpui_kit::test]
async fn an_offline_review_shows_retry_in_the_status_bar(cx: &mut TestAppContext) {
    let sandbox = sandbox(cx);
    let source = server_source(&sandbox);
    let core = sandbox.core();
    let state = core.state();
    core.send(UiMsg::OpenProject(source));
    let main = window(cx, core).await;
    until(cx, main, |window| diff_shown(window)).await;
    sandbox.ssh.fail(255, REFUSED_CONNECTION);

    cx.dispatch_action(main, RefreshReview);
    settle(cx, main);

    until(cx, main, |window| {
        shows_offline(window) && window.try_find("offline-retry").is_some()
    })
    .await;
    cx.update_window(main, |_, window, _| assert!(diff_shown(window)))
        .unwrap();

    sandbox.ssh.unset("fail");
    let failed = sandbox.ssh.runs().len();
    click(cx, main, "offline-retry");

    until(cx, main, |window| {
        window.try_find("offline").is_none() && window.try_find("offline-retry").is_none()
    })
    .await;
    assert!(sandbox.ssh.runs().len() > failed);
    assert!(state.borrow().reviews.values().all(|r| r.offline.is_none()));
    cx.update_window(main, |_, window, _| assert!(diff_shown(window)))
        .unwrap();
}

// E19 AC 56: a look at the window tries an offline review again, at most every 30 s.
// GIVEN an offline review
// WHEN the window becomes active 30 s later, with the server still away
// THEN it is tried
// WHEN it becomes active again at once, with the server back
// THEN nothing is sent
// WHEN it becomes active 30 s later
// THEN the review is loaded
#[gpui_kit::test]
async fn a_look_tries_an_offline_review(cx: &mut TestAppContext) {
    let sandbox = std::rc::Rc::new(sandbox(cx));
    let source = server_source(&sandbox);
    let core = sandbox.core();
    let state = core.state();
    core.send(UiMsg::OpenProject(source));
    let main = window(cx, core).await;
    until(cx, main, |window| diff_shown(window)).await;
    sandbox.ssh.fail(255, REFUSED_CONNECTION);
    cx.dispatch_action(main, RefreshReview);
    until(cx, main, |window| shows_offline(window)).await;
    let (fake, seen) = (sandbox.clone(), state.clone());
    until(cx, main, move |_| quiet(&fake, &seen.borrow())).await;
    let runs = sandbox.ssh.runs().len();

    advance(cx, main);
    refocus(cx, main);

    let (fake, seen) = (sandbox.clone(), state.clone());
    until(cx, main, move |_| {
        fake.ssh.runs().len() > runs && quiet(&fake, &seen.borrow())
    })
    .await;
    let runs = sandbox.ssh.runs().len();
    sandbox.ssh.unset("fail");

    refocus(cx, main);

    let seen = state.clone();
    after_a_message(cx, main, move || seen.borrow().layout.sidebar.open).await;
    assert!(quiet(&sandbox, &state.borrow()));
    assert_eq!(sandbox.ssh.runs().len(), runs);

    advance(cx, main);
    refocus(cx, main);

    let seen = state.clone();
    until(cx, main, move |window| {
        seen.borrow().reviews.values().all(|r| r.offline.is_none())
            && window.try_find("offline").is_none()
    })
    .await;
}

// E19 AC 56: a look tries a project that couldn't be reached.
// GIVEN a server's project that failed with "Couldn't reach …", and the server back
// WHEN the window becomes active 30 s later
// THEN the project is loaded
#[gpui_kit::test]
async fn a_look_tries_an_unreached_project(cx: &mut TestAppContext) {
    let sandbox = std::rc::Rc::new(sandbox(cx));
    let source = server_source(&sandbox);
    sandbox.ssh.fail(255, REFUSED_CONNECTION);
    let core = sandbox.core();
    let state = core.state();
    core.send(UiMsg::OpenProject(source));
    let main = window(cx, core).await;
    let (fake, seen) = (sandbox.clone(), state.clone());
    until(cx, main, move |_| {
        failed_with(&seen.borrow(), OFFLINE_TEXT) && quiet(&fake, &seen.borrow())
    })
    .await;
    // a try that the new window itself may have made ends first
    let seen = state.clone();
    after_a_message(cx, main, move || seen.borrow().layout.sidebar.open).await;
    let (fake, seen) = (sandbox.clone(), state.clone());
    until(cx, main, move |_| quiet(&fake, &seen.borrow())).await;
    sandbox.ssh.unset("fail");

    advance(cx, main);
    refocus(cx, main);

    let seen = state.clone();
    until(cx, main, move |_| ready(&seen.borrow())).await;
}

// E19 AC 56: a failure that a new try can't cure is left alone.
// GIVEN a server's project that failed because the key was refused
// WHEN the window becomes active 30 s later
// THEN nothing is sent
#[gpui_kit::test]
async fn a_look_leaves_another_failure_alone(cx: &mut TestAppContext) {
    let sandbox = std::rc::Rc::new(sandbox(cx));
    let source = server_source(&sandbox);
    sandbox.ssh.fail(255, REFUSED_KEY);
    let core = sandbox.core();
    let state = core.state();
    core.send(UiMsg::OpenProject(source));
    let main = window(cx, core).await;
    let (fake, seen) = (sandbox.clone(), state.clone());
    until(cx, main, move |_| {
        failed_with(&seen.borrow(), REFUSED_KEY_TEXT) && quiet(&fake, &seen.borrow())
    })
    .await;
    let runs = sandbox.ssh.runs().len();
    sandbox.ssh.unset("fail");

    advance(cx, main);
    refocus(cx, main);

    let seen = state.clone();
    after_a_message(cx, main, move || seen.borrow().layout.sidebar.open).await;
    assert!(failed_with(&state.borrow(), REFUSED_KEY_TEXT));
    assert!(quiet(&sandbox, &state.borrow()));
    assert_eq!(sandbox.ssh.runs().len(), runs);
}

fn failed_with(state: &State, wanted: &str) -> bool {
    state
        .projects
        .iter()
        .any(|project| matches!(&project.load, ProjectLoad::Failed(text) if &**text == wanted))
}

// a child writes it, or a fork of another test can hold it open and exec fails as busy
fn script(path: &Path, body: &str) {
    let mut child = Command::new("sh")
        .arg("-c")
        .arg(r#"cat > "$1" && chmod 755 "$1""#)
        .arg("sh")
        .arg(path)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(format!("#!/bin/sh\n{body}\n").as_bytes())
        .unwrap();
    assert!(child.wait().unwrap().success());
}

fn pick_project(cx: &mut TestAppContext, main: AnyWindowHandle, name: &str) {
    cx.update_window(main, |_, window, _| window.activate_window())
        .unwrap();
    click(cx, main, "project-picker");
    let row = cx
        .update_window(main, |_, window, _| {
            window
                .find_all_by_role(Role::ListBoxOption)
                .iter()
                .find(|row| {
                    row.label()
                        .is_some_and(|label| label.starts_with(&format!("{name} ")))
                })
                .map(|row| row.bounds().center())
                .expect("the project's row")
        })
        .unwrap();
    click_at(cx, main, row);
}

// the Remotes page as the project picker's row opens it
fn remotes_page_from_picker(cx: &mut TestAppContext, main: AnyWindowHandle) -> AnyWindowHandle {
    click(cx, main, "project-picker");
    let row = cx
        .update_window(main, |_, window, _| {
            window
                .find_all_by_role(Role::ListBoxOption)
                .iter()
                .find(|row| row.label() == Some("Add ssh remote…"))
                .map(|row| row.bounds().center())
                .expect("the picker's row")
        })
        .unwrap();
    click_at(cx, main, row);
    other_window(cx, main)
}

// each run of ssh waits this long, so that the comment is typed while the remote is tested
const HELD_SECS: u64 = 10;

// a comment typed on a local project while "Add" is testing `folder` on devbox
async fn typed_while_adding(
    cx: &mut TestAppContext,
    sandbox: &Sandbox,
    folder: &str,
) -> (
    AnyWindowHandle,
    AnyWindowHandle,
    Entity<Workspace>,
    impl Fn() -> std::sync::Arc<State> + 'static,
) {
    let local = sandbox.root.join("web");
    build_clean_repo(&local);
    fs::write(local.join("a.txt"), "changed\n").unwrap();
    let core = sandbox.core();
    let receiver = core.state();
    core.send(UiMsg::OpenProject(Source::Local { path: local }));
    let (main, workspace) = window_with_workspace(cx, core).await;
    until(cx, main, |window| {
        !window
            .find_all_by_label("Select Modified line 1")
            .is_empty()
    })
    .await;
    let settings = remotes_page_from_picker(cx, main);
    until(cx, settings, |window| focused(window, "host")).await;
    click(cx, settings, "host");
    input(cx, settings, "devbox");
    click(cx, settings, "folder");
    input(cx, settings, folder);
    sandbox.ssh.set("delay", &HELD_SECS.to_string());
    press(cx, settings, "enter");
    until(cx, settings, |window| {
        label_of(window, "add").as_deref() == Some("Connecting…")
    })
    .await;

    cx.update_window(main, |_, window, _| window.activate_window())
        .unwrap();
    settle(cx, main);
    let line = cx
        .update_window(main, |_, window, _| {
            window.find_all_by_label("Select Modified line 1")[0]
                .bounds()
                .center()
        })
        .unwrap();
    click_at(cx, main, line);
    press(cx, main, "c");
    input(cx, main, "Why changed?");
    cx.update_window(settings, |_, window, _| {
        assert_eq!(label_of(window, "add").as_deref(), Some("Connecting…"));
    })
    .unwrap();
    // the run that was started sleeps on, those after it don't
    sandbox.ssh.unset("delay");

    (main, settings, workspace, move || receiver.borrow().clone())
}

fn composer_text(cx: &mut TestAppContext, workspace: &Entity<Workspace>) -> Option<String> {
    cx.read(|cx| {
        let pane = workspace.read(cx).review_pane().read(cx);
        pane.composer_text()
            .map(|text| text.read(cx).value().to_string())
    })
}

fn has_draft(state: &State, body: &str) -> bool {
    state
        .reviews
        .values()
        .any(|review| review.drafts.iter().any(|draft| &*draft.body == body))
}

// E19 AC 105, 108: adding a remote doesn't lose the comment typed while it was tested.
// GIVEN "Add" testing a remote, and a comment typed meanwhile in the main window
// WHEN the test passes
// THEN the comment is a draft of its review
#[gpui_kit::test]
async fn adding_a_remote_keeps_the_comment_as_a_draft(cx: &mut TestAppContext) {
    let sandbox = sandbox(cx);
    build_clean_repo(&sandbox.ssh.home().join("work/api"));
    let (main, settings, _, state) = typed_while_adding(cx, &sandbox, "work/api").await;

    let seen = std::rc::Rc::new(state);
    let now = seen.clone();
    until_state(cx, settings, move || {
        let state = now();
        ready(&state)
            && state.projects.iter().any(|project| {
                Some(project.project_id) == state.active_project_id
                    && matches!(project.source, Source::Ssh { .. })
            })
    })
    .await;
    pick_project(cx, main, "web");
    until_state(cx, main, move || has_draft(&seen(), "Why changed?")).await;
}

// E19 AC 108: a failed test leaves the comment being written alone.
// GIVEN "Add" testing a folder that isn't there, and a comment typed meanwhile
// WHEN the test fails
// THEN the composer is open with the text
#[gpui_kit::test]
async fn a_failed_add_leaves_the_composer_open(cx: &mut TestAppContext) {
    let sandbox = sandbox(cx);
    let (main, settings, workspace, state) = typed_while_adding(cx, &sandbox, "work/gone").await;

    until(cx, settings, |window| {
        shown_within(window, "remote-error") == ["The folder doesn't exist"]
    })
    .await;
    settle(cx, main);

    assert_eq!(
        composer_text(cx, &workspace).as_deref(),
        Some("Why changed?")
    );
    assert!(!has_draft(&state(), "Why changed?"));
}

// whether the first remote's Remove is disabled, and its tooltip
fn remove_button(window: &mut Window) -> (Option<bool>, Option<String>) {
    let scope = window.within("remote-0");
    let button = scope.find("remove");
    (button.disabled(), button.description().map(str::to_string))
}

// E19 AC 106: Remove waits for git.
// GIVEN a commit that waits in a server's hook, and a local project active
// WHEN the Remotes page is shown
// THEN Remove is disabled with "Git is still working there"
// WHEN the commit has ended and Remove is clicked
// THEN the remote is gone
#[gpui_kit::test]
async fn remove_is_disabled_while_git_works_there(cx: &mut TestAppContext) {
    let sandbox = sandbox(cx);
    let source = server_source(&sandbox);
    let local = sandbox.root.join("web");
    build_clean_repo(&local);
    let started = sandbox.root.join("started");
    let go = sandbox.root.join("go");
    script(
        &sandbox.ssh.home().join("work/api/.git/hooks/pre-commit"),
        &format!(
            ": > '{}'\nwhile [ ! -f '{}' ]; do sleep 0.1; done",
            started.display(),
            go.display()
        ),
    );
    let core = sandbox.core();
    let state = core.state();
    core.send(UiMsg::OpenProject(Source::Local { path: local }));
    core.send(UiMsg::OpenProject(source));
    let main = window(cx, core).await;
    until(cx, main, |window| diff_shown(window)).await;
    cx.simulate_keystrokes(main, "secondary-k c");
    settle(cx, main);
    input(cx, main, "x");
    cx.simulate_keystrokes(main, "secondary-enter");
    settle(cx, main);
    until(cx, main, move |_| started.exists()).await;
    pick_project(cx, main, "web");

    let settings = remotes_page_from_picker(cx, main);

    until(cx, settings, |window| window.try_find("remote-0").is_some()).await;
    let shown = cx
        .update_window(settings, |_, window, _| remove_button(window))
        .unwrap();
    assert_eq!(
        shown,
        (Some(true), Some("Git is still working there".to_string()))
    );

    fs::write(&go, "").unwrap();
    until(cx, settings, |window| remove_button(window).0 != Some(true)).await;
    assert!(state.borrow().projects.iter().any(|project| {
        matches!(project.source, Source::Ssh { .. }) && matches!(project.work, Work::Done { .. })
    }));
    cx.update_window(settings, |_, window, cx| {
        window.within("remote-0").click("remove", cx)
    })
    .unwrap();

    until(cx, settings, |window| {
        window.try_find("no-remotes").is_some()
    })
    .await;
}
