#![allow(clippy::disallowed_methods)]

use std::ffi::OsString;
use std::fs;
use std::future::Future;
use std::path::PathBuf;
#[cfg(unix)]
use std::sync::Arc;
use std::sync::{Mutex, mpsc};
use std::time::Duration;

use gpui_kit::base::test_support::texts;
use gpui_kit::test::{TestAppContextExt, TestEventExt as _, TestWindowExt};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, ClipboardItem, ElementId, FutureExt as _, MouseButton,
    TestAppContext, Window, px, size,
};
#[cfg(unix)]
use rever_core::{Load, ProjectLoad, Source, UiMsg};
#[cfg(unix)]
use rever_testkit::{editor_bin, repo_with_changes};
#[cfg(unix)]
use std::path::Path;

use rever::settings::{OpenSettings, account_line};
use rever::workspace::{Workspace, apply_settings, bind_keys};
use rever_core::{
    Account, AccountCheck, AccountError, Checked, Core, CoreConfig, Forge, OpenKeyring, Settings,
    TokenFrom,
};
#[cfg(unix)]
use rever_testkit::fake_gh;
#[cfg(not(target_os = "macos"))]
use rever_testkit::tls_ca;
use rever_testkit::{Answer, FakeGitLab, Request, good, good_github};
use rever_ui::Metrics;
use tempfile::TempDir;

const TIMEOUT: Duration = Duration::from_secs(10);
const TAB_LIMIT: usize = 40;
const SMALL_WIDTH: f32 = 640.;
const SMALL_HEIGHT: f32 = 420.;
const TOLERANCE: f32 = 1.;

const METRICS: Metrics = Metrics {
    title_bar: px(34.),
    status_bar: px(30.),
    panel_head: px(32.),
    control: px(28.),
    window_control_width: px(46.),
    window_min: size(px(800.), px(500.)),
    window_initial: size(px(1280.), px(800.)),
};

async fn within<T>(cx: &TestAppContext, future: impl Future<Output = T>) -> T {
    future.with_timeout(TIMEOUT, &cx.executor()).await.unwrap()
}

async fn start(
    cx: &mut TestAppContext,
    accounts: &str,
    tokens: Option<&str>,
    search_path: Option<OsString>,
) -> (TempDir, Core) {
    start_with(cx, accounts, tokens, search_path, None).await
}

async fn start_with(
    cx: &mut TestAppContext,
    accounts: &str,
    tokens: Option<&str>,
    search_path: Option<OsString>,
    keyring: Option<OpenKeyring>,
) -> (TempDir, Core) {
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
        search_path,
        home_dir: None,
        visual: None,
        editor: None,
        keyring,
        ssh: rever_core::SshConfig::default(),
    };
    fs::create_dir_all(&config.config_dir).unwrap();
    fs::write(config.config_dir.join("settings.toml"), accounts).unwrap();
    if let Some(text) = tokens {
        fs::create_dir_all(&config.state_dir).unwrap();
        fs::write(config.state_dir.join("tokens.json"), text).unwrap();
    }
    let core = Core::start(config).unwrap();
    (root, core)
}

#[cfg(unix)]
async fn open_ready(cx: &mut TestAppContext, core: &Core, path: &Path) {
    let mut state = core.state();
    core.send(UiMsg::OpenProject(Source::Local {
        path: path.to_path_buf(),
    }));
    within(
        cx,
        state.wait_for(|s| {
            s.projects
                .iter()
                .all(|project| matches!(project.load, ProjectLoad::Ready(_)))
                && s.reviews.values().any(|review| review.load == Load::Ready)
        }),
    )
    .await
    .unwrap();
}

async fn open_main(cx: &mut TestAppContext, core: Core) -> AnyWindowHandle {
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
    window
}

fn open_settings(cx: &mut TestAppContext, main: AnyWindowHandle) -> AnyWindowHandle {
    cx.dispatch_action(main, OpenSettings);
    let settings = cx
        .windows()
        .into_iter()
        .find(|window| *window != main)
        .unwrap();
    settle(cx, settings);
    settle(cx, settings);
    settings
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

fn click_within(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    scope: &'static str,
    id: &'static str,
) {
    cx.update_window(window, |_, window, cx| window.within(scope).click(id, cx))
        .unwrap();
    settle(cx, window);
}

fn activate(cx: &mut TestAppContext, window: AnyWindowHandle) {
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
}

fn has(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> bool {
    cx.update_window(window, |_, window, _| window.try_find(id).is_some())
        .unwrap()
}

fn label_of(window: &Window, id: &'static str) -> Option<String> {
    window
        .try_find(id)
        .and_then(|element| element.label().map(str::to_string))
}

fn label(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> Option<String> {
    cx.update_window(window, |_, window, _| label_of(window, id))
        .unwrap()
}

fn value(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> Option<String> {
    cx.update_window(window, |_, window, _| {
        window
            .try_find(id)
            .and_then(|element| element.value().map(str::to_string))
    })
    .unwrap()
}

fn shown_within(window: &Window, scope: &'static str) -> Vec<String> {
    let scope = ElementId::from(scope);
    texts(window)
        .iter()
        .filter(|shown| shown.visible() && shown.path().contains(&scope))
        .map(|shown| shown.text().to_string())
        .collect()
}

fn texts_within(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    scope: &'static str,
) -> Vec<String> {
    cx.update_window(window, |_, window, _| shown_within(window, scope))
        .unwrap()
}

async fn wait_for_text(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    scope: &'static str,
    text: &str,
) {
    cx.wait_for(window, TIMEOUT, |window, _| {
        shown_within(window, scope)
            .iter()
            .any(|shown| shown == text)
    })
    .await;
}

fn focused(window: &mut Window, id: &'static str) -> bool {
    window.try_find(id).and_then(|element| element.focused()) == Some(true)
}

fn tab_until(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    at: impl Fn(&mut Window) -> bool,
) -> bool {
    for _ in 0..TAB_LIMIT {
        if cx.update_window(window, |_, window, _| at(window)).unwrap() {
            return true;
        }
        cx.simulate_keystrokes(window, "tab");
    }
    cx.update_window(window, |_, window, _| at(window)).unwrap()
}

fn span(window: &Window, id: &'static str) -> (f32, f32) {
    let bounds = window.find(id).bounds();
    let top = f32::from(bounds.origin.y);
    (top, top + f32::from(bounds.size.height))
}

fn assert_inside_page(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) {
    let (top, bottom) = cx
        .update_window(window, |_, window, _| span(window, id))
        .unwrap();
    let (page_top, page_bottom) = cx
        .update_window(window, |_, window, _| span(window, "settings-page"))
        .unwrap();
    assert!(
        top >= page_top - TOLERANCE && bottom <= page_bottom + TOLERANCE,
        "{id} is {top}..{bottom}, outside settings-page {page_top}..{page_bottom}"
    );
}

fn arriving(
    answer: impl Fn(&Request) -> Answer + Send + Sync + 'static,
) -> (FakeGitLab, mpsc::Receiver<()>) {
    let (arrived_tx, arrived) = mpsc::channel();
    let arrived_tx = Mutex::new(arrived_tx);
    let fake = FakeGitLab::start(move |request| {
        let _ = arrived_tx.lock().unwrap().send(());
        answer(request)
    });
    (fake, arrived)
}

fn held_answer() -> (FakeGitLab, mpsc::Receiver<()>, mpsc::Sender<()>) {
    let (release, gate) = mpsc::channel::<()>();
    let gate = Mutex::new(Some(gate));
    let (fake, arrived) = arriving(move |request| {
        let held = gate.lock().unwrap().take();
        if let Some(held) = held {
            let _ = held.recv();
        }
        unauthorized(request)
    });
    (fake, arrived, release)
}

fn disabled(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> Option<bool> {
    cx.update_window(window, |_, window, _| {
        window.try_find(id).and_then(|element| element.disabled())
    })
    .unwrap()
}

fn span_of(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> (f32, f32) {
    cx.update_window(window, |_, window, _| span(window, id))
        .unwrap()
}

fn unauthorized(_: &Request) -> Answer {
    Answer {
        status: 401,
        headers: Vec::new(),
        body: Vec::new(),
    }
}

fn host_of(url: &str) -> &str {
    url.trim_start_matches("http://")
}

fn three_accounts() -> &'static str {
    r#"[[accounts]]
url = "https://gitlab.com"

[[accounts]]
url = "https://git.acme.internal"

[[accounts]]
url = "https://git.example.org"
"#
}

fn clipboard_text(cx: &mut TestAppContext) -> Option<String> {
    cx.read_from_clipboard().and_then(|item| item.text())
}

// AC 42
// GIVEN a project is open and the settings window is in user scope
// WHEN "settings-nav-Accounts" is clicked
// THEN the title is "Accounts", "No accounts" is shown and there is no "account-0"
// WHEN "scope-project" is clicked
// THEN there is no "settings-nav-Accounts"
// AND the title is "Diff"
#[cfg(unix)]
#[gpui_kit::test]
async fn accounts_page_in_user_scope(cx: &mut TestAppContext) {
    let fixture = repo_with_changes();
    let bin = TempDir::new().unwrap();
    let (_root, core) = start(cx, "", None, Some(editor_bin(bin.path()).into_os_string())).await;
    open_ready(cx, &core, fixture.path()).await;
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);

    click(cx, settings, "settings-nav-Accounts");
    assert_eq!(
        texts_within(cx, settings, "settings-page-title"),
        ["Accounts"]
    );
    assert_eq!(texts_within(cx, settings, "no-accounts"), ["No accounts"]);
    assert!(!has(cx, settings, "account-0"));

    click(cx, settings, "scope-project");
    assert!(!has(cx, settings, "settings-nav-Accounts"));
    assert_eq!(texts_within(cx, settings, "settings-page-title"), ["Diff"]);
}

// AC 43
// GIVEN settings.toml holds two accounts, the second with the CA "/x/acme-root.pem"
// WHEN the Accounts page is shown
// THEN "account-1" shows "git.acme.internal" and "GitLab · CA acme-root.pem"
// AND "account-url" shows "URL" and "The address of your GitLab, like gitlab.com."
// AND "account-token" shows "Token" and "A personal access token with the scope api."
// AND "account-ca" shows "CA certificate" and "For a server whose certificate this computer doesn't trust."
#[gpui_kit::test]
async fn rows_and_texts(cx: &mut TestAppContext) {
    let accounts = r#"[[accounts]]
url = "https://gitlab.com"

[[accounts]]
url = "https://git.acme.internal"
ca = "/x/acme-root.pem"
"#;
    let (_root, core) = start(cx, accounts, None, None).await;
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);
    click(cx, settings, "settings-nav-Accounts");

    let row = texts_within(cx, settings, "account-1");
    assert!(
        row.iter().any(|text| text == "git.acme.internal"),
        "{row:?}"
    );
    assert!(
        row.iter().any(|text| text == "GitLab · CA acme-root.pem"),
        "{row:?}"
    );
    for (scope, title, description) in [
        (
            "account-url",
            "URL",
            "The address of your server, like gitlab.com or github.com.",
        ),
        (
            "account-token",
            "Token",
            "A personal access token with the scope api.",
        ),
        (
            "account-ca",
            "CA certificate",
            "For a server whose certificate this computer doesn't trust.",
        ),
    ] {
        let shown = texts_within(cx, settings, scope);
        assert!(shown.iter().any(|text| text == title), "{scope}: {shown:?}");
        assert!(
            shown.iter().any(|text| text == description),
            "{scope}: {shown:?}"
        );
    }
}

// AC 44
// GIVEN no keyring, the URL and the token typed, and a server that answers "good"
// WHEN "connect" is clicked
// THEN "account-error" says "This system has no keyring. The token can go in a file that only your user can read"
// AND "keep" is shown
// WHEN the token is deleted
// THEN "keep" is gone
// WHEN the token is typed again
// THEN "keep" is back
// WHEN "keep" is clicked
// THEN "account-0" says "GitLab 19.6.2 · Connected"
// AND "keep", "account-error" and "no-accounts" are gone
// AND the URL field is empty
// WHEN the URL is typed again and "connect" is clicked
// THEN "account-error" says "Enter a token"
#[gpui_kit::test]
async fn keep_in_a_file_then_connected(cx: &mut TestAppContext) {
    let fake = FakeGitLab::start(good);
    let (_root, core) = start(cx, "", None, None).await;
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);
    click(cx, settings, "settings-nav-Accounts");

    click(cx, settings, "url");
    input(cx, settings, &fake.url);
    click(cx, settings, "token");
    input(cx, settings, "glpat-e13-secret");
    click(cx, settings, "connect");
    wait_for_text(
        cx,
        settings,
        "account-error",
        "This system has no keyring. The token can go in a file that only your user can read",
    )
    .await;
    assert!(has(cx, settings, "keep"));

    click(cx, settings, "token");
    press(cx, settings, "secondary-a");
    press(cx, settings, "backspace");
    assert!(!has(cx, settings, "keep"));
    input(cx, settings, "glpat-e13-secret");
    assert!(has(cx, settings, "keep"));

    click(cx, settings, "keep");
    wait_for_text(cx, settings, "account-0", "GitLab 19.6.2 · Connected").await;
    assert!(!has(cx, settings, "keep"));
    assert!(!has(cx, settings, "account-error"));
    assert!(!has(cx, settings, "no-accounts"));
    assert!(value(cx, settings, "url").is_none_or(|text| text.is_empty()));

    click(cx, settings, "url");
    input(cx, settings, &fake.url);
    click(cx, settings, "connect");
    wait_for_text(cx, settings, "account-error", "Enter a token").await;
}

// AC 45
// GIVEN a server that answers 401, and the URL and the token typed
// WHEN "enter" is pressed in the token input, and again once the error shows
// THEN "account-error" says "<HOST> rejected the token: it is wrong, expired or revoked"
// AND there is no "keep"
// AND the server got two requests
// AND the URL field still holds the URL
#[gpui_kit::test]
async fn a_failed_connect_keeps_the_fields(cx: &mut TestAppContext) {
    let (fake, arrived) = arriving(unauthorized);
    let (_root, core) = start(cx, "", None, None).await;
    let mut state = core.state();
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);
    click(cx, settings, "settings-nav-Accounts");
    click(cx, settings, "url");
    input(cx, settings, &fake.url);
    click(cx, settings, "token");
    input(cx, settings, "glpat-e13-secret");
    let error = format!(
        "{} rejected the token: it is wrong, expired or revoked",
        host_of(&fake.url)
    );

    press(cx, settings, "enter");
    arrived.recv_timeout(TIMEOUT).unwrap();
    wait_for_text(cx, settings, "account-error", &error).await;
    press(cx, settings, "enter");
    arrived.recv_timeout(TIMEOUT).unwrap();
    within(cx, state.wait_for(|s| !s.account_check.is_running()))
        .await
        .unwrap();
    wait_for_text(cx, settings, "account-error", &error).await;

    assert!(!has(cx, settings, "keep"));
    assert_eq!(fake.requests().len(), 2);
    assert_eq!(
        value(cx, settings, "url").as_deref(),
        Some(fake.url.as_str())
    );
}

// AC 45a
// GIVEN the settings window is 640 x 420 with three accounts, and a server that answers 401
// WHEN the URL is typed, the token is typed, and "enter" is pressed in the token input
// THEN "account-error" lies inside "settings-page"
// AND "connect" lies inside "settings-page"
#[gpui_kit::test]
async fn the_error_is_in_view(cx: &mut TestAppContext) {
    let fake = FakeGitLab::start(unauthorized);
    let (_root, core) = start(cx, three_accounts(), None, None).await;
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);
    click(cx, settings, "settings-nav-Accounts");
    cx.simulate_window_resize(settings, size(px(SMALL_WIDTH), px(SMALL_HEIGHT)));
    settle(cx, settings);
    activate(cx, settings);

    assert!(tab_until(cx, settings, |window| focused(window, "url")));
    input(cx, settings, &fake.url);
    assert!(tab_until(cx, settings, |window| focused(window, "token")));
    input(cx, settings, "glpat-e13-secret");
    press(cx, settings, "enter");

    wait_for_text(
        cx,
        settings,
        "account-error",
        &format!(
            "{} rejected the token: it is wrong, expired or revoked",
            host_of(&fake.url)
        ),
    )
    .await;
    settle(cx, settings);
    assert_inside_page(cx, settings, "account-error");
    assert_inside_page(cx, settings, "connect");
}

// AC 46
// GIVEN a server that holds its first answer until the test releases it, the URL and the token typed
// WHEN "enter" is pressed in the token input
// THEN "connect" reads "Connecting…"
// WHEN "x" is typed and "enter" is pressed
// THEN the server has got one request
// WHEN the answer is released with 401, and "enter" is pressed again
// THEN the second request carries "Bearer glpat-e13-secret"
#[gpui_kit::test]
async fn the_form_is_read_only_during_a_check(cx: &mut TestAppContext) {
    let (fake, arrived, release) = held_answer();
    let (_root, core) = start(cx, "", None, None).await;
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);
    click(cx, settings, "settings-nav-Accounts");
    click(cx, settings, "url");
    input(cx, settings, &fake.url);
    click(cx, settings, "token");
    input(cx, settings, "glpat-e13-secret");

    press(cx, settings, "enter");
    arrived.recv_timeout(TIMEOUT).unwrap();
    cx.wait_for(settings, TIMEOUT, |window, _| {
        label_of(window, "connect").as_deref() == Some("Connecting…")
    })
    .await;
    assert_eq!(disabled(cx, settings, "connect"), Some(true));
    input(cx, settings, "x");
    press(cx, settings, "enter");
    assert_eq!(fake.requests().len(), 1);

    release.send(()).unwrap();
    wait_for_text(
        cx,
        settings,
        "account-error",
        &format!(
            "{} rejected the token: it is wrong, expired or revoked",
            host_of(&fake.url)
        ),
    )
    .await;
    press(cx, settings, "enter");
    arrived.recv_timeout(TIMEOUT).unwrap();

    let requests = fake.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        requests[1].authorization.as_deref(),
        Some("Bearer glpat-e13-secret")
    );
}

// AC 47
// GIVEN two accounts: the first has its token in tokens.json, the second has none
// WHEN "test" is clicked in the first row, and then in the second
// THEN the first row says "GitLab 19.6.2 · Connected"
// AND the second says "GitLab · No token for <HOST>: connect again with one"
// WHEN "remove" is clicked in the first row
// THEN there is no "account-1"
// AND the first account is in neither settings.toml nor tokens.json
// AND its token is in neither
#[gpui_kit::test]
async fn test_and_remove(cx: &mut TestAppContext) {
    let first = FakeGitLab::start(good);
    let second = FakeGitLab::start(good);
    let accounts = format!(
        "[[accounts]]\nurl = \"{}\"\n\n[[accounts]]\nurl = \"{}\"\n",
        first.url, second.url
    );
    let tokens = format!("{{\"{}\": \"glpat-e13-secret\"}}", first.url);
    let (root, core) = start(cx, &accounts, Some(tokens.as_str()), None).await;
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);
    click(cx, settings, "settings-nav-Accounts");

    click_within(cx, settings, "account-0", "test");
    wait_for_text(cx, settings, "account-0", "GitLab 19.6.2 · Connected").await;
    click_within(cx, settings, "account-1", "test");
    wait_for_text(
        cx,
        settings,
        "account-1",
        &format!(
            "GitLab · No token for {}: connect again with one",
            host_of(&second.url)
        ),
    )
    .await;
    click_within(cx, settings, "account-0", "remove");
    cx.wait_for(settings, TIMEOUT, |window, _| {
        window.try_find("account-1").is_none()
    })
    .await;

    assert!(
        !texts_within(cx, settings, "account-0")
            .iter()
            .any(|text| text.contains(host_of(&first.url)))
    );
    let file = fs::read_to_string(root.path().join("config").join("settings.toml")).unwrap();
    assert!(!file.contains(&first.url));
    assert!(file.contains(&second.url));
    let stored = fs::read_to_string(root.path().join("state").join("tokens.json")).unwrap();
    assert!(!stored.contains(&first.url));
    assert!(!stored.contains("glpat-e13-secret"));
    assert_eq!(first.requests().len(), 2);
    assert!(second.requests().is_empty());
}

// AC 48
// GIVEN the Accounts page with no account
// WHEN "choose-ca" is clicked, and the file dialog answers "/x/acme-root.pem"
// THEN the dialog asked for one file, not a folder
// AND "choose-ca" reads "acme-root.pem"
// WHEN "clear-ca" is clicked
// THEN "choose-ca" reads "Choose…"
// AND there is no "clear-ca"
#[gpui_kit::test]
async fn choose_and_clear_a_ca(cx: &mut TestAppContext) {
    let (_root, core) = start(cx, "", None, None).await;
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);
    click(cx, settings, "settings-nav-Accounts");

    click(cx, settings, "choose-ca");
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|options| {
        assert!(options.files);
        assert!(!options.directories);
        assert!(!options.multiple);
        Some(vec![PathBuf::from("/x/acme-root.pem")])
    });
    cx.wait_for(settings, TIMEOUT, |window, _| {
        label_of(window, "choose-ca").as_deref() == Some("acme-root.pem")
    })
    .await;

    click(cx, settings, "clear-ca");
    assert_eq!(label(cx, settings, "choose-ca").as_deref(), Some("Choose…"));
    assert!(!has(cx, settings, "clear-ca"));
}

// AC 49
// GIVEN the clipboard holds "before", and the Accounts page is shown
// WHEN "secondary-a" and "secondary-c" are pressed in the token input, which holds a token
// THEN the clipboard still reads "before"
// WHEN "secondary-a" and "secondary-c" are pressed in the URL input, which holds "https://gitlab.com"
// THEN the clipboard reads "https://gitlab.com"
#[gpui_kit::test]
async fn the_token_cannot_be_copied(cx: &mut TestAppContext) {
    let (_root, core) = start(cx, "", None, None).await;
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);
    click(cx, settings, "settings-nav-Accounts");
    cx.write_to_clipboard(ClipboardItem::new_string("before".to_string()));

    click(cx, settings, "token");
    input(cx, settings, "glpat-e13-secret");
    press(cx, settings, "secondary-a");
    press(cx, settings, "secondary-c");
    assert_eq!(clipboard_text(cx).as_deref(), Some("before"));

    click(cx, settings, "url");
    input(cx, settings, "https://gitlab.com");
    press(cx, settings, "secondary-a");
    press(cx, settings, "secondary-c");
    assert_eq!(clipboard_text(cx).as_deref(), Some("https://gitlab.com"));
}

// AC 50
// GIVEN the settings window is 640 x 420 with three accounts, on the Accounts page
// WHEN "tab" is pressed until "connect" has the focus
// THEN "connect" lies inside "settings-page"
// WHEN "escape" is pressed
// THEN the window is closed
#[gpui_kit::test]
async fn the_keyboard_reaches_the_last_button(cx: &mut TestAppContext) {
    let (_root, core) = start(cx, three_accounts(), None, None).await;
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);
    click(cx, settings, "settings-nav-Accounts");
    cx.simulate_window_resize(settings, size(px(SMALL_WIDTH), px(SMALL_HEIGHT)));
    settle(cx, settings);
    activate(cx, settings);

    assert!(tab_until(cx, settings, |window| focused(window, "connect")));
    assert_inside_page(cx, settings, "connect");
    cx.simulate_keystrokes(settings, "escape");
    assert_eq!(cx.windows().len(), 1);
}

// AC 51
// GIVEN the Accounts page is shown
// WHEN "gitlab" is typed in the search
// THEN "settings-no-match" is shown
// AND there is no "account-url"
#[gpui_kit::test]
async fn search_finds_no_accounts(cx: &mut TestAppContext) {
    let (_root, core) = start(cx, "", None, None).await;
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);
    click(cx, settings, "settings-nav-Accounts");
    click(cx, settings, "settings-search");

    input(cx, settings, "gitlab");

    assert!(has(cx, settings, "settings-no-match"));
    assert!(!has(cx, settings, "account-url"));
}

// AC 45b
// GIVEN the settings window is 640 x 420 with three accounts, and a server that holds its first answer
// WHEN the URL and the token are typed, and "enter" is pressed in the token input
// AND the request has arrived, and "s" is typed in the search, which lists every setting
// THEN "setting-SingleKeyShortcuts" lies below the visible part of "settings-page"
// WHEN the held answer is released with 401, and the core's check has ended
// THEN "setting-Theme" is where it was before the release
// WHEN the search is emptied
// THEN "account-error" says "<HOST> rejected the token: it is wrong, expired or revoked"
#[gpui_kit::test]
async fn a_late_failure_leaves_other_pages_alone(cx: &mut TestAppContext) {
    let (fake, arrived, release) = held_answer();
    let (_root, core) = start(cx, three_accounts(), None, None).await;
    let mut state = core.state();
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);
    click(cx, settings, "settings-nav-Accounts");
    cx.simulate_window_resize(settings, size(px(SMALL_WIDTH), px(SMALL_HEIGHT)));
    settle(cx, settings);
    activate(cx, settings);
    assert!(tab_until(cx, settings, |window| focused(window, "url")));
    input(cx, settings, &fake.url);
    assert!(tab_until(cx, settings, |window| focused(window, "token")));
    input(cx, settings, "glpat-e13-secret");
    press(cx, settings, "enter");
    arrived.recv_timeout(TIMEOUT).unwrap();

    click(cx, settings, "settings-search");
    input(cx, settings, "s");
    let (page_top, page_bottom) = span_of(cx, settings, "settings-page");
    let (_, last_bottom) = span_of(cx, settings, "setting-SingleKeyShortcuts");
    assert!(
        last_bottom > page_bottom,
        "setting-SingleKeyShortcuts ends at {last_bottom}, inside settings-page ending at {page_bottom}"
    );
    let before = span_of(cx, settings, "setting-Theme");
    assert!(
        before.0 >= page_top - TOLERANCE,
        "{before:?} above {page_top}"
    );

    release.send(()).unwrap();
    within(cx, state.wait_for(|s| !s.account_check.is_running()))
        .await
        .unwrap();
    settle(cx, settings);
    settle(cx, settings);
    let after = span_of(cx, settings, "setting-Theme");
    assert!(
        (after.0 - before.0).abs() <= TOLERANCE,
        "setting-Theme moved from {} to {}",
        before.0,
        after.0
    );

    click(cx, settings, "settings-search");
    press(cx, settings, "secondary-a");
    press(cx, settings, "backspace");
    assert!(tab_until(cx, settings, |window| focused(window, "connect")));
    wait_for_text(
        cx,
        settings,
        "account-error",
        &format!(
            "{} rejected the token: it is wrong, expired or revoked",
            host_of(&fake.url)
        ),
    )
    .await;
}

// AC 48a
// GIVEN a TLS server that answers "good", and the Accounts page with no account
// WHEN its host and port are typed without a scheme, and the token is typed
// AND "choose-ca" is clicked, and the file dialog answers the test CA
// AND "connect" is clicked, and "keep" is clicked, since there is no keyring
// THEN the core's account check is Connected
// AND settings.accounts[0].ca is the test CA
// AND "choose-ca" reads "Choose…" again
// AND there is no "clear-ca"
#[cfg(not(target_os = "macos"))]
#[gpui_kit::test]
async fn the_chosen_ca_is_used(cx: &mut TestAppContext) {
    let fake = FakeGitLab::start_on(0, true, good);
    let (_root, core) = start(cx, "", None, None).await;
    let mut state = core.state();
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);
    click(cx, settings, "settings-nav-Accounts");

    click(cx, settings, "url");
    input(cx, settings, fake.url.trim_start_matches("https://"));
    click(cx, settings, "token");
    input(cx, settings, "glpat-e13-secret");
    click(cx, settings, "choose-ca");
    assert!(cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| Some(vec![tls_ca()]));
    cx.wait_for(settings, TIMEOUT, |window, _| {
        label_of(window, "choose-ca").is_some_and(|label| label != "Choose…")
    })
    .await;

    click(cx, settings, "connect");
    cx.wait_for(settings, TIMEOUT, |window, _| {
        window.try_find("keep").is_some()
    })
    .await;
    click(cx, settings, "keep");
    within(
        cx,
        state.wait_for(|s| {
            matches!(s.account_check, AccountCheck::Connected(..)) && s.settings.accounts.len() == 1
        }),
    )
    .await
    .unwrap();
    assert_eq!(state.borrow().settings.accounts[0].ca, Some(tls_ca()));

    cx.wait_for(settings, TIMEOUT, |window, _| {
        label_of(window, "choose-ca").as_deref() == Some("Choose…")
    })
    .await;
    assert!(!has(cx, settings, "clear-ca"));
}

fn service_of(window: &mut Window) -> Option<String> {
    window
        .within("account-service")
        .try_find_by_label("Service")
        .and_then(|element| element.value().map(str::to_string))
}

fn service(cx: &mut TestAppContext, window: AnyWindowHandle) -> Option<String> {
    cx.update_window(window, |_, window, _| service_of(window))
        .unwrap()
}

async fn wait_for_service(cx: &mut TestAppContext, window: AnyWindowHandle, name: &str) {
    cx.wait_for(window, TIMEOUT, |window, _| {
        service_of(window).as_deref() == Some(name)
    })
    .await;
}

fn pick_service(cx: &mut TestAppContext, window: AnyWindowHandle, key: &str) {
    cx.update_window(window, |_, window, cx| {
        let at = window
            .within("account-service")
            .find_by_label("Service")
            .bounds()
            .center();
        window.pointer_move(at, None, cx);
        window.pointer_down(at, MouseButton::Left, cx);
        window.pointer_up(at, MouseButton::Left, cx);
    })
    .unwrap();
    settle(cx, window);
    press(cx, window, key);
    press(cx, window, "enter");
}

async fn retype_url(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) {
    click(cx, window, "url");
    press(cx, window, "secondary-a");
    press(cx, window, "backspace");
    input(cx, window, text);
    cx.wait_for(window, TIMEOUT, |window, _| {
        window
            .try_find("url")
            .and_then(|element| element.value().map(str::to_string))
            .as_deref()
            == Some(text)
    })
    .await;
    settle(cx, window);
}

// E29 AC 29
// GIVEN the Accounts page
// WHEN it opens
// THEN "account-service" shows "Service", "What runs at this address." and "GitLab"
// AND it stands between "account-url" and "account-token"
#[gpui_kit::test]
async fn the_service_row(cx: &mut TestAppContext) {
    let (_root, core) = start(cx, "", None, None).await;
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);
    click(cx, settings, "settings-nav-Accounts");

    wait_for_text(cx, settings, "account-service", "Service").await;
    wait_for_text(
        cx,
        settings,
        "account-service",
        "What runs at this address.",
    )
    .await;
    wait_for_service(cx, settings, "GitLab").await;
    let url = span_of(cx, settings, "account-url");
    let row = span_of(cx, settings, "account-service");
    let token = span_of(cx, settings, "account-token");
    assert!(url.1 <= row.0 + TOLERANCE, "{url:?} then {row:?}");
    assert!(row.1 <= token.0 + TOLERANCE, "{row:?} then {token:?}");
}

// E29 AC 30
// GIVEN the Accounts page
// WHEN "github.com" is typed in the URL
// THEN "account-service" shows "GitHub"
// AND "account-token" shows the GitHub text
#[gpui_kit::test]
async fn a_known_host_picks_its_service(cx: &mut TestAppContext) {
    let (_root, core) = start(cx, "", None, None).await;
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);
    click(cx, settings, "settings-nav-Accounts");

    click(cx, settings, "url");
    input(cx, settings, "github.com");

    wait_for_service(cx, settings, "GitHub").await;
    wait_for_text(
        cx,
        settings,
        "account-token",
        "A classic token with the scope repo, or a fine-grained one. Empty: the sign-in of gh.",
    )
    .await;
}

// E29 AC 31
// GIVEN the Accounts page with "github.com" typed, so the service is "GitHub"
// WHEN the URL becomes "git.acme.internal"
// THEN the service stays "GitHub"
// WHEN "GitLab" is picked by hand and "github.com" is typed
// THEN the service stays "GitLab"
#[gpui_kit::test]
async fn an_unknown_host_and_a_picked_service_stay(cx: &mut TestAppContext) {
    let (_root, core) = start(cx, "", None, None).await;
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);
    click(cx, settings, "settings-nav-Accounts");
    click(cx, settings, "url");
    input(cx, settings, "github.com");
    wait_for_service(cx, settings, "GitHub").await;

    retype_url(cx, settings, "git.acme.internal").await;
    assert_eq!(service(cx, settings).as_deref(), Some("GitHub"));

    pick_service(cx, settings, "up");
    wait_for_service(cx, settings, "GitLab").await;
    retype_url(cx, settings, "github.com").await;
    assert_eq!(service(cx, settings).as_deref(), Some("GitLab"));
}

// E29 AC 32
// GIVEN a GitHub Enterprise, no keyring, and "GitHub" picked in the select
// WHEN its URL and a token are typed, and "connect" and then "keep" are clicked
// THEN "account-0" says "GitHub 3.21.0 · Connected"
// AND the URL and the token are empty
// AND the service follows a known address again
#[gpui_kit::test]
async fn connect_a_github_from_the_form(cx: &mut TestAppContext) {
    let fake = FakeGitLab::start(good_github);
    let (_root, core) = start(cx, "", None, None).await;
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);
    click(cx, settings, "settings-nav-Accounts");
    pick_service(cx, settings, "down");
    wait_for_service(cx, settings, "GitHub").await;

    click(cx, settings, "url");
    input(cx, settings, &fake.url);
    click(cx, settings, "token");
    input(cx, settings, "ghp_e29secret");
    click(cx, settings, "connect");
    wait_for_text(
        cx,
        settings,
        "account-error",
        "This system has no keyring. The token can go in a file that only your user can read",
    )
    .await;
    click(cx, settings, "keep");

    wait_for_text(cx, settings, "account-0", "GitHub 3.21.0 · Connected").await;
    cx.wait_for(settings, TIMEOUT, |window, _| {
        ["url", "token"].into_iter().all(|id| {
            window
                .try_find(id)
                .and_then(|element| element.value().map(str::to_string))
                .is_none_or(|text| text.is_empty())
        })
    })
    .await;

    click(cx, settings, "url");
    input(cx, settings, "gitlab.com");
    wait_for_service(cx, settings, "GitLab").await;
}

// E29 AC 33
// GIVEN GitHub and GitLab accounts with and without a version, a CA and another token source
// WHEN account_line writes each row
// THEN it reads as the row texts of the plan
#[test]
fn account_rows_name_the_forge_and_the_token() {
    let account = |forge, ca: Option<&str>| Account {
        url: "https://git.acme.internal".to_string(),
        forge,
        ca: ca.map(PathBuf::from),
    };
    let line = |forge, ca, version, token_from| {
        let account = account(forge, ca);
        let check = AccountCheck::Tested(
            account.url.clone(),
            Checked {
                version,
                token_from,
            },
        );
        account_line(&account, &check)
    };
    let github_variable = TokenFrom::Env("REVER_TOKEN_GITHUB_COM".to_string());
    let gitlab_variable = TokenFrom::Env("REVER_TOKEN_X".to_string());

    assert_eq!(
        &*line(Forge::GitHub, None, None, TokenFrom::Stored),
        "GitHub · Connected"
    );
    assert_eq!(
        &*line(Forge::GitHub, None, Some([3, 21, 0]), TokenFrom::Stored),
        "GitHub 3.21.0 · Connected"
    );
    assert_eq!(
        &*line(
            Forge::GitHub,
            Some("/x/acme-root.pem"),
            Some([3, 21, 0]),
            TokenFrom::Stored
        ),
        "GitHub 3.21.0 · CA acme-root.pem · Connected"
    );
    assert_eq!(
        &*line(Forge::GitHub, None, None, TokenFrom::Gh),
        "GitHub · token from gh · Connected"
    );
    assert_eq!(
        &*line(Forge::GitHub, None, None, github_variable),
        "GitHub · token from REVER_TOKEN_GITHUB_COM · Connected"
    );
    assert_eq!(
        &*line(
            Forge::GitLab,
            Some("/x/x.pem"),
            Some([19, 6, 2]),
            gitlab_variable
        ),
        "GitLab 19.6.2 · CA x.pem · token from REVER_TOKEN_X · Connected"
    );

    let account = account(Forge::GitHub, None);
    let failed = AccountCheck::Failed(
        Some(account.url.clone()),
        AccountError::Failed(
            "No token for github.com: connect again with one, or sign in with gh auth login"
                .to_string(),
        ),
    );
    assert_eq!(
        &*account_line(&account, &failed),
        "GitHub · No token for github.com: connect again with one, or sign in with gh auth login"
    );
}

// E29 AC 34
// GIVEN the settings window is 640 x 420 with two accounts, and a server that answers 401
// WHEN "tab" is pressed until "connect" has the focus
// THEN "connect" lies inside "settings-page"
// WHEN the URL and the token are typed, and "enter" is pressed in the token input
// THEN "account-error" and "connect" lie inside "settings-page"
#[gpui_kit::test]
async fn the_service_row_keeps_connect_in_view(cx: &mut TestAppContext) {
    let fake = FakeGitLab::start(unauthorized);
    let accounts = r#"[[accounts]]
url = "https://gitlab.com"

[[accounts]]
url = "https://git.acme.internal"
"#;
    let (_root, core) = start(cx, accounts, None, None).await;
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);
    click(cx, settings, "settings-nav-Accounts");
    cx.simulate_window_resize(settings, size(px(SMALL_WIDTH), px(SMALL_HEIGHT)));
    settle(cx, settings);
    activate(cx, settings);

    assert!(tab_until(cx, settings, |window| focused(window, "connect")));
    settle(cx, settings);
    assert_inside_page(cx, settings, "connect");

    assert!(tab_until(cx, settings, |window| focused(window, "url")));
    input(cx, settings, &fake.url);
    assert!(tab_until(cx, settings, |window| focused(window, "token")));
    input(cx, settings, "glpat-e13-secret");
    press(cx, settings, "enter");
    wait_for_text(
        cx,
        settings,
        "account-error",
        &format!(
            "{} rejected the token: it is wrong, expired or revoked",
            host_of(&fake.url)
        ),
    )
    .await;
    settle(cx, settings);
    assert_inside_page(cx, settings, "account-error");
    assert_inside_page(cx, settings, "connect");
}

// E29 AC 20d
// GIVEN a gh that prints a token, a keyring that fails, and "GitHub" picked in the select
// WHEN the URL is typed and "connect" is clicked with an empty token
// THEN "account-error" shows the keyring's error
// AND it does not say "The token can go in a file"
#[cfg(unix)]
#[gpui_kit::test]
async fn a_keyring_error_with_gh_offers_no_file(cx: &mut TestAppContext) {
    let fake = FakeGitLab::start(good_github);
    let bin = TempDir::new().unwrap();
    fake_gh(bin.path(), "echo gho_e29secret");
    let keyring: OpenKeyring = Arc::new(|| panic!("a keyring that fails"));
    let search_path = Some(bin.path().as_os_str().to_owned());
    let (_root, core) = start_with(cx, "", None, search_path, Some(keyring)).await;
    let main = open_main(cx, core).await;
    let settings = open_settings(cx, main);
    click(cx, settings, "settings-nav-Accounts");
    pick_service(cx, settings, "down");
    wait_for_service(cx, settings, "GitHub").await;

    click(cx, settings, "url");
    input(cx, settings, &fake.url);
    click(cx, settings, "connect");

    cx.wait_for(settings, TIMEOUT, |window, _| {
        shown_within(window, "account-error")
            .iter()
            .any(|shown| shown.starts_with("The keyring "))
    })
    .await;
    assert!(
        !texts_within(cx, settings, "account-error")
            .iter()
            .any(|shown| shown.contains("The token can go in a file"))
    );
    assert!(!has(cx, settings, "keep"));
}
