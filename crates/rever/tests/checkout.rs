#![cfg(unix)]
#![allow(clippy::disallowed_methods, clippy::disallowed_types)]

use std::fs;
use std::future::Future;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use gpui_kit::base::test_support::texts;
use gpui_kit::test::{TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, ElementId, Entity, FutureExt as _, MouseButton, Pixels,
    Point, Role, TestAppContext, Window, px, size,
};
use rever::review_pane::ReviewPane;
use rever::settings::OpenSettings;
use rever::targets::active_review;
use rever::workspace::{Workspace, apply_settings, bind_keys};
use rever_core::{
    Core, CoreConfig, Load, ProjectLoad, ReviewId, Settings, Source, State, Target, UiMsg,
};
use rever_testkit::{Answer, FakeGitLab, MrOrigin, Request, build_mr_origin, fake_editor, own_git};
use rever_ui::Metrics;
use tempfile::TempDir;

const TIMEOUT: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(10);
const LOADING_DELAY: Duration = Duration::from_millis(150);
const TOOLTIP_WAIT: Duration = Duration::from_millis(600);
const TOKEN: &str = "glpat-e30-secret";
const CHECKING_OUT: &str = "Checking out !482…";
const NO_EDITOR: &str = "Couldn't open in editor: set $VISUAL or install Zed";

const METRICS: Metrics = Metrics {
    title_bar: px(34.),
    status_bar: px(30.),
    panel_head: px(32.),
    control: px(28.),
    window_control_width: px(46.),
    window_min: size(px(800.), px(500.)),
    window_initial: size(px(1280.), px(800.)),
};

type ReadState = Box<dyn Fn() -> Arc<State>>;
type Serve = Box<dyn Fn(&Request) -> Answer + Send + Sync>;

struct Env {
    dir: TempDir,
    host: String,
    window: AnyWindowHandle,
    workspace: Entity<Workspace>,
    state: ReadState,
    _server: FakeGitLab,
}

struct Setup {
    account: bool,
    editor: bool,
}

const WITH_ACCOUNT: Setup = Setup {
    account: true,
    editor: false,
};

async fn within<T>(cx: &TestAppContext, future: impl Future<Output = T>) -> T {
    future.with_timeout(TIMEOUT, &cx.executor()).await.unwrap()
}

async fn start(
    cx: &mut TestAppContext,
    setup: Setup,
    serve: impl FnOnce(&MrOrigin) -> Serve,
) -> Env {
    start_forge(cx, setup, "", serve).await
}

// `forge` is the account's extra settings line
async fn start_forge(
    cx: &mut TestAppContext,
    setup: Setup,
    forge: &str,
    serve: impl FnOnce(&MrOrigin) -> Serve,
) -> Env {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        rever_ui::init(METRICS, cx);
        apply_settings(&Settings::default(), cx);
        bind_keys(cx);
    });
    let dir = TempDir::new().unwrap();
    let origin = build_mr_origin(dir.path());
    let answer = serve(&origin);
    let server = FakeGitLab::start(move |request: &Request| answer(request));
    let url = server.url.clone();
    origin.set_origin(&format!("{url}/acme/api.git"));
    let bin = own_git(&dir.path().join("bin"));
    if setup.editor {
        fake_editor(&bin, "fake-visual", &dir.path().join("editor.txt"), 0);
    }

    let config = CoreConfig {
        config_dir: dir.path().join("config"),
        state_dir: dir.path().join("state"),
        search_path: Some(bin.into()),
        home_dir: None,
        visual: setup.editor.then(|| "fake-visual".into()),
        editor: None,
        keyring: None,
        ssh: rever_core::SshConfig::default(),
    };
    fs::create_dir_all(&config.config_dir).unwrap();
    if setup.account {
        fs::write(
            config.config_dir.join("settings.toml"),
            format!("[[accounts]]\nurl = \"{url}\"\n{forge}"),
        )
        .unwrap();
        fs::create_dir_all(&config.state_dir).unwrap();
        fs::write(
            config.state_dir.join("tokens.json"),
            format!(r#"{{"{url}":"{TOKEN}"}}"#),
        )
        .unwrap();
    }

    let core = Core::start(config).unwrap();
    core.send(UiMsg::OpenProject(Source::Local {
        path: origin.repo.clone(),
    }));
    let mut receiver = core.state();
    within(
        cx,
        receiver.wait_for(|s| {
            s.projects
                .iter()
                .all(|project| matches!(project.load, ProjectLoad::Ready(_)))
                && s.reviews.values().any(|review| review.load == Load::Ready)
        }),
    )
    .await
    .unwrap();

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

    Env {
        dir,
        host: url.trim_start_matches("http://").to_string(),
        window,
        workspace,
        state: Box::new(move || receiver.borrow().clone()),
        _server: server,
    }
}

fn plain(origin: &MrOrigin) -> Serve {
    Box::new(origin.answer(TOKEN))
}

// Answers the API with `status` once the flag is set; git's paths stay open.
fn failing(origin: &MrOrigin, status: u16, on: Arc<AtomicBool>) -> Serve {
    let answer = origin.answer(TOKEN);
    Box::new(move |request: &Request| {
        if on.load(Ordering::SeqCst) && request.path.starts_with("/api/v4/") {
            return Answer {
                status,
                headers: Vec::new(),
                body: Vec::new(),
            };
        }
        answer(request)
    })
}

fn settle(cx: &mut TestAppContext, window: AnyWindowHandle) {
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| window.render_frame(cx))
        .unwrap();
}

fn wait_until(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    what: &str,
    mut done: impl FnMut(&mut Window, &mut App) -> bool,
) {
    let started = Instant::now();
    loop {
        settle(cx, window);
        if cx
            .update_window(window, |_, window, cx| done(window, cx))
            .unwrap()
        {
            return;
        }
        assert!(started.elapsed() < TIMEOUT, "never saw {what}");
        thread::sleep(POLL);
    }
}

fn wait_state(cx: &mut TestAppContext, env: &Env, what: &str, ready: impl Fn(&State) -> bool) {
    wait_until(cx, env.window, what, |_, _| ready(&(env.state)()));
}

fn shows_text(window: &Window, text: &str) -> bool {
    texts(window)
        .iter()
        .any(|shown| shown.visible() && shown.text() == text)
}

fn wait_text(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) {
    wait_until(cx, window, text, |window, _| shows_text(window, text));
}

fn input(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) {
    cx.update_window(window, |_, window, cx| window.input(text, cx))
        .unwrap();
    settle(cx, window);
}

fn click(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<ElementId>) {
    cx.update_window(window, |_, window, cx| window.click(id, cx))
        .unwrap();
    settle(cx, window);
}

fn press_at(cx: &mut TestAppContext, window: AnyWindowHandle, at: Point<Pixels>) {
    cx.update_window(window, |_, window, cx| {
        window.pointer_move(at, None, cx);
        window.pointer_down(at, MouseButton::Left, cx);
        window.pointer_up(at, MouseButton::Left, cx);
    })
    .unwrap();
    settle(cx, window);
}

fn has(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> bool {
    cx.update_window(window, |_, window, _| window.try_find(id).is_some())
        .unwrap()
}

fn open_mr(cx: &mut TestAppContext, window: AnyWindowHandle) {
    click(cx, window, "target-picker");
    input(cx, window, "!482");
    let mut at = None;
    wait_until(cx, window, "the row Open !482", |window, _| {
        at = window
            .find_all_by_role(Role::ListBoxOption)
            .iter()
            .find(|row| row.label() == Some("Open !482"))
            .map(|row| row.bounds().center());
        at.is_some()
    });
    press_at(cx, window, at.unwrap());
}

fn pane(cx: &TestAppContext, env: &Env) -> Entity<ReviewPane> {
    cx.read(|cx| env.workspace.read(cx).review_pane().clone())
}

fn send(cx: &mut TestAppContext, env: &Env, message: UiMsg) {
    pane(cx, env).update(cx, |_, cx| cx.emit(message));
    settle(cx, env.window);
}

fn review_id(env: &Env) -> ReviewId {
    active_review(&(env.state)()).expect("a review").review_id
}

fn open_loaded(cx: &mut TestAppContext, env: &Env) {
    open_mr(cx, env.window);
    wait_state(cx, env, "!482 with its comments", |state| {
        active_review(state).is_some_and(|review| {
            matches!(review.history, Target::Mr { .. })
                && review.load == Load::Ready
                && review.threads.load == Load::Ready
                && review.threads.found.is_some()
        })
    });
    let pane = pane(cx, env);
    wait_until(cx, env.window, "the diff", |_, cx| pane.read(cx).is_ready());
}

fn notice_id(cx: &mut TestAppContext, env: &Env, text: &str) -> u64 {
    wait_state(cx, env, text, |state| {
        state.notices.iter().any(|notice| &*notice.text == text)
    });
    let notice_id = (env.state)()
        .notices
        .iter()
        .find(|notice| &*notice.text == text)
        .expect("the notice")
        .notice_id
        .0;
    wait_until(cx, env.window, text, |window, _| {
        window.try_find(("notice", notice_id)).is_some()
    });
    notice_id
}

fn wait_tooltip(cx: &mut TestAppContext, env: &Env, notice_id: u64, tooltip: &str) {
    cx.update_window(env.window, |_, window, cx| {
        let at = window.find(("notice", notice_id)).bounds().center();
        window.pointer_move(at, None, cx);
    })
    .unwrap();
    settle(cx, env.window);
    cx.executor().advance_clock(TOOLTIP_WAIT);
    wait_text(cx, env.window, tooltip);
}

fn click_notice(cx: &mut TestAppContext, env: &Env, text: &str) {
    let notice_id = notice_id(cx, env, text);
    click(cx, env.window, ("notice", notice_id));
    wait_state(cx, env, "the notice to go", |state| {
        !state.notices.iter().any(|notice| &*notice.text == text)
    });
}

fn settings_windows(cx: &mut TestAppContext, env: &Env) -> Vec<AnyWindowHandle> {
    cx.windows()
        .into_iter()
        .filter(|window| *window != env.window)
        .collect()
}

fn page_title(window: &Window) -> Vec<String> {
    let scope = ElementId::from("settings-page-title");
    texts(window)
        .iter()
        .filter(|shown| shown.visible() && shown.path().contains(&scope))
        .map(|shown| shown.text().to_string())
        .collect()
}

// Waits for the one settings window to show this page.
fn wait_page(cx: &mut TestAppContext, env: &Env, title: &str) -> AnyWindowHandle {
    let started = Instant::now();
    loop {
        cx.run_until_parked();
        if let [settings] = settings_windows(cx, env)[..] {
            settle(cx, settings);
            let shown = cx
                .update_window(settings, |_, window, _| page_title(window))
                .unwrap();
            if shown == [title] {
                return settings;
            }
        }
        assert!(started.elapsed() < TIMEOUT, "never saw the page {title}");
        thread::sleep(POLL);
    }
}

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

// AC 28
// GIVEN the token is refused with 401 at a refresh
// WHEN the notice "HOST rejected the token: it is wrong, expired or revoked" is clicked
// THEN the notice is gone and the settings window shows Accounts
// AND the same with the window already open on Appearance, and in project scope on Diff
// AND there is one settings window, in scope User
#[gpui_kit::test]
async fn a_rejected_token_notice_opens_accounts(cx: &mut TestAppContext) {
    let refused = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&refused);
    let env = start(cx, WITH_ACCOUNT, |origin| failing(origin, 401, flag)).await;
    open_loaded(cx, &env);
    refused.store(true, Ordering::SeqCst);
    let text = format!(
        "{} rejected the token: it is wrong, expired or revoked",
        env.host
    );
    let refresh = |cx: &mut TestAppContext| send(cx, &env, UiMsg::Refresh(review_id(&env)));

    refresh(cx);
    click_notice(cx, &env, &text);
    let settings = wait_page(cx, &env, "Accounts");

    click(cx, settings, "settings-nav-Appearance");
    wait_page(cx, &env, "Appearance");
    refresh(cx);
    click_notice(cx, &env, &text);
    wait_page(cx, &env, "Accounts");

    click(cx, settings, "scope-project");
    wait_page(cx, &env, "Diff");
    assert!(!has(cx, settings, "settings-nav-Accounts"));
    refresh(cx);
    click_notice(cx, &env, &text);
    wait_page(cx, &env, "Accounts");
    assert!(has(cx, settings, "settings-nav-Accounts"));
    assert!(settings_windows(cx, &env) == [settings]);
}

// AC 29
// GIVEN a notice about something else than your account
// WHEN it is clicked
// THEN it is only dismissed, and its tooltip is "<text> (click to dismiss)"
// GIVEN no account
// WHEN !482 is typed and the notice is clicked
// THEN Accounts shows
// AND the tooltip is "<text> (click to open Accounts)"
#[gpui_kit::test]
async fn only_an_account_notice_opens_accounts(cx: &mut TestAppContext) {
    let setup = Setup {
        account: false,
        editor: false,
    };
    let env = start(cx, setup, plain).await;

    send(
        cx,
        &env,
        UiMsg::OpenInEditor(review_id(&env), "src/limit.rs".into(), 1),
    );
    let other = notice_id(cx, &env, NO_EDITOR);
    wait_tooltip(cx, &env, other, &format!("{NO_EDITOR} (click to dismiss)"));
    click_notice(cx, &env, NO_EDITOR);
    assert!(settings_windows(cx, &env).is_empty());

    open_mr(cx, env.window);
    let text = format!("No account for {}. Add it in Settings, Accounts", env.host);
    let notice = notice_id(cx, &env, &text);
    wait_tooltip(
        cx,
        &env,
        notice,
        &format!("{text} (click to open Accounts)"),
    );
    click_notice(cx, &env, &text);
    wait_page(cx, &env, "Accounts");
}

// AC 30
// GIVEN a checkout that waits
// WHEN 150 ms have passed
// THEN the status bar shows "Checking out !482…"
// WHEN it ends
// THEN not
#[gpui_kit::test]
async fn a_slow_checkout_is_said(cx: &mut TestAppContext) {
    let setup = Setup {
        account: true,
        editor: true,
    };
    let env = start(cx, setup, plain).await;
    open_loaded(cx, &env);
    let waiting: PathBuf = env.dir.path().join("waiting");
    let gate = env.dir.path().join("gate");
    script(
        &env.dir.path().join("bin/before-worktree"),
        &format!(
            "case \"$*\" in *'worktree add'*) ;; *) exit 0 ;; esac\n\
             : > '{}'\n\
             i=0\n\
             while [ ! -e '{}' ] && [ $i -lt 1000 ]; do sleep 0.01; i=$((i+1)); done",
            waiting.display(),
            gate.display()
        ),
    );

    send(
        cx,
        &env,
        UiMsg::OpenInEditor(review_id(&env), "src/log.rs".into(), 1),
    );
    wait_until(cx, env.window, "git worktree add", |_, _| waiting.exists());
    cx.executor().advance_clock(LOADING_DELAY);
    wait_text(cx, env.window, CHECKING_OUT);

    fs::write(&gate, "").unwrap();
    let editor = env.dir.path().join("editor.txt");
    wait_until(cx, env.window, "the editor", |_, _| editor.exists());
    wait_until(cx, env.window, "the note to go", |window, _| {
        !shows_text(window, CHECKING_OUT)
    });
}

fn open_refused_mr(cx: &mut TestAppContext, env: &Env) {
    open_mr(cx, env.window);
    wait_text(cx, env.window, "Couldn't load !482");
    wait_until(cx, env.window, "Retry", |window, _| {
        window.try_find("retry-load").is_some()
    });
}

// AC 30a
// GIVEN the token is refused with 401
// WHEN !482 is opened
// THEN the page "Couldn't load !482" has the buttons Retry and Open Accounts
// AND the second opens Accounts
#[gpui_kit::test]
async fn a_rejected_token_page_opens_accounts(cx: &mut TestAppContext) {
    let refused = Arc::new(AtomicBool::new(true));
    let env = start(cx, WITH_ACCOUNT, |origin| failing(origin, 401, refused)).await;

    open_refused_mr(cx, &env);

    let mut at = None;
    wait_until(cx, env.window, "Open Accounts", |window, _| {
        at = window
            .try_find_by_label("Open Accounts")
            .map(|button| button.bounds().center());
        at.is_some()
    });
    press_at(cx, env.window, at.unwrap());
    wait_page(cx, &env, "Accounts");
}

// AC 30a
// GIVEN the API answers 503
// WHEN !482 is opened
// THEN only Retry stands on the page
#[gpui_kit::test]
async fn another_failure_only_offers_retry(cx: &mut TestAppContext) {
    let down = Arc::new(AtomicBool::new(true));
    let env = start(cx, WITH_ACCOUNT, |origin| failing(origin, 503, down)).await;

    open_refused_mr(cx, &env);

    let offered = cx
        .update_window(env.window, |_, window, _| {
            window.try_find_by_label("Open Accounts").is_some()
        })
        .unwrap();
    assert!(!offered);
}

// AC 31
// GIVEN the app
// WHEN OpenSettings comes from the menu
// THEN settings open on Appearance
#[gpui_kit::test]
async fn settings_still_open_on_appearance(cx: &mut TestAppContext) {
    let env = start(cx, WITH_ACCOUNT, plain).await;

    cx.dispatch_action(env.window, OpenSettings);

    wait_page(cx, &env, "Appearance");
}

// E29 AC 64
// GIVEN a GitHub pull request open, and a checkout that waits
// WHEN 150 ms have passed
// THEN the status bar shows "Checking out #482…"
// WHEN it ends
// THEN not
#[gpui_kit::test]
async fn a_slow_checkout_of_a_pull_request_is_said(cx: &mut TestAppContext) {
    let setup = Setup {
        account: true,
        editor: true,
    };
    let serve = |origin: &MrOrigin| -> Serve { Box::new(origin.github_answer(TOKEN)) };
    let env = start_forge(cx, setup, "forge = \"github\"\n", serve).await;
    open_loaded(cx, &env);
    let waiting: PathBuf = env.dir.path().join("waiting");
    let gate = env.dir.path().join("gate");
    script(
        &env.dir.path().join("bin/before-worktree"),
        &format!(
            "case \"$*\" in *'worktree add'*) ;; *) exit 0 ;; esac\n\
             : > '{}'\n\
             i=0\n\
             while [ ! -e '{}' ] && [ $i -lt 1000 ]; do sleep 0.01; i=$((i+1)); done",
            waiting.display(),
            gate.display()
        ),
    );

    send(
        cx,
        &env,
        UiMsg::OpenInEditor(review_id(&env), "src/log.rs".into(), 1),
    );
    wait_until(cx, env.window, "git worktree add", |_, _| waiting.exists());
    cx.executor().advance_clock(LOADING_DELAY);
    wait_text(cx, env.window, "Checking out #482…");

    fs::write(&gate, "").unwrap();
    wait_until(cx, env.window, "the note to go", |window, _| {
        !shows_text(window, "Checking out #482…")
    });
}
