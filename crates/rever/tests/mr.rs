#![cfg(unix)]
#![allow(clippy::disallowed_methods)]

use std::fs;
use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use gpui_kit::base::test_support::texts;
use gpui_kit::test::{TestAppContextExt, TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, ElementId, FutureExt as _, MouseButton, Role, TestAppContext,
    Window, px, size,
};
use rever::targets::active_review;
use rever::workspace::{Workspace, apply_settings, bind_keys};
use rever_core::{
    Core, CoreConfig, Listing, Load, ProjectLoad, Settings, Source, State, Target, UiMsg,
};
use rever_testkit::{Answer, FakeGitLab, MrOrigin, build_mr_origin, own_git};
use rever_ui::Metrics;
use tempfile::TempDir;

const TIMEOUT: Duration = Duration::from_secs(10);
const QUIET: Duration = Duration::from_millis(300);

const METRICS: Metrics = Metrics {
    title_bar: px(34.),
    status_bar: px(30.),
    panel_head: px(32.),
    control: px(28.),
    window_control_width: px(46.),
    window_min: size(px(800.), px(500.)),
    window_initial: size(px(1280.), px(800.)),
};

struct Env<R> {
    _dir: TempDir,
    origin: MrOrigin,
    url: String,
    host: String,
    window: AnyWindowHandle,
    state: R,
}

async fn within<T>(cx: &TestAppContext, future: impl Future<Output = T>) -> T {
    future.with_timeout(TIMEOUT, &cx.executor()).await.unwrap()
}

fn init_app(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        rever_ui::init(METRICS, cx);
        apply_settings(&Settings::default(), cx);
        bind_keys(cx);
    });
}

async fn start<R>(
    cx: &mut TestAppContext,
    accounts: bool,
    fail_once: bool,
    receiver: fn(&Core) -> R,
) -> Env<R> {
    init_app(cx);
    let dir = TempDir::new().unwrap();
    let origin = build_mr_origin(dir.path());
    let answer = origin.answer("glpat-e14-secret");
    let refused = AtomicUsize::new(0);
    let server = FakeGitLab::start(move |request| {
        let refuse = fail_once
            && request.path.ends_with("/merge_requests/482")
            && refused.fetch_add(1, Ordering::SeqCst) == 0;
        if refuse {
            return Answer {
                status: 503,
                headers: Vec::new(),
                body: Vec::new(),
            };
        }
        answer(request)
    });
    let url = server.url;
    origin.set_origin(&format!("{url}/acme/api.git"));
    let host = url.trim_start_matches("http://").to_string();

    let config = CoreConfig {
        config_dir: dir.path().join("config"),
        state_dir: dir.path().join("state"),
        search_path: Some(own_git(&dir.path().join("bin")).into()),
        home_dir: None,
        visual: None,
        editor: None,
        keyring: None,
    };
    fs::create_dir_all(&config.config_dir).unwrap();
    if accounts {
        fs::write(
            config.config_dir.join("settings.toml"),
            format!("[[accounts]]\nurl = \"{url}\"\n"),
        )
        .unwrap();
        fs::create_dir_all(&config.state_dir).unwrap();
        fs::write(
            config.state_dir.join("tokens.json"),
            format!(r#"{{"{url}":"glpat-e14-secret"}}"#),
        )
        .unwrap();
    }

    let core = Core::start(config).unwrap();
    core.send(UiMsg::OpenProject(Source::Local {
        path: origin.repo.clone(),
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
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
    settle(cx, window);

    Env {
        _dir: dir,
        origin,
        url,
        host,
        window,
        state,
    }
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

fn click(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<ElementId>) {
    cx.update_window(window, |_, window, cx| window.click(id, cx))
        .unwrap();
    settle(cx, window);
}

fn click_row(cx: &mut TestAppContext, window: AnyWindowHandle, wanted: impl Fn(&str) -> bool) {
    let at = cx
        .update_window(window, |_, window, _| {
            window
                .find_all_by_role(Role::ListBoxOption)
                .iter()
                .find(|row| row.label().is_some_and(&wanted))
                .map(|row| row.bounds().center())
        })
        .unwrap()
        .expect("a matching picker row");
    cx.update_window(window, |_, window, cx| {
        window.pointer_down(at, MouseButton::Left, cx);
        window.pointer_up(at, MouseButton::Left, cx);
    })
    .unwrap();
    settle(cx, window);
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

fn open_mr(cx: &mut TestAppContext, window: AnyWindowHandle, query: &str) {
    click(cx, window, "target-picker");
    input(cx, window, query);
    press(cx, window, "enter");
}

fn pick(cx: &mut TestAppContext, window: AnyWindowHandle, target: &str) {
    click(cx, window, "target-picker");
    click_row(cx, window, |row| row == target);
}

fn label(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> Option<String> {
    cx.update_window(window, |_, window, _| {
        window
            .try_find(id)
            .and_then(|element| element.label().map(str::to_string))
    })
    .unwrap()
}

fn shows_text(window: &Window, text: &str) -> bool {
    texts(window)
        .iter()
        .any(|shown| shown.visible() && shown.text() == text)
}

fn shows(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) -> bool {
    cx.update_window(window, |_, window, _| shows_text(window, text))
        .unwrap()
}

async fn wait_for_text(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) {
    cx.wait_for(window, TIMEOUT, |window, _| shows_text(window, text))
        .await;
}

async fn wait_for_label(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) {
    cx.wait_for(window, TIMEOUT, |window, _| {
        window.try_find_by_label(text).is_some()
    })
    .await;
}

fn review_has_file(state: &State, path: &str) -> bool {
    active_review(state)
        .is_some_and(|review| review.files.iter().any(|file| &*file.new_path == path))
}

fn listing_has(state: &State, path: &str) -> bool {
    let Some(review) = active_review(state) else {
        return false;
    };
    let Listing::Ready(paths) = &review.listing else {
        return false;
    };
    paths.iter().any(|listed| &**listed == path)
}

fn review_failed(state: &State) -> bool {
    active_review(state).is_some_and(|review| matches!(review.load, Load::Failed(_)))
}

fn working_tree_has_draft(state: &State, body: &str) -> bool {
    active_review(state).is_some_and(|review| {
        review.target == Target::WorkingTree
            && review.drafts.iter().any(|draft| &*draft.body == body)
    })
}

// AC 28
// GIVEN a repo on an origin over http, with a GitLab account for it
// WHEN the target picker is opened and "!482" is typed
// THEN the only row is "Open !482"
// WHEN Enter is pressed
// THEN the button "target-picker" reads "!482"
// AND src/log.rs is in the review's files
#[gpui_kit::test]
async fn a_number_opens_the_mr(cx: &mut TestAppContext) {
    let mut env = start(cx, true, false, Core::state).await;
    click(cx, env.window, "target-picker");
    input(cx, env.window, "!482");
    assert_eq!(picker_rows(cx, env.window), ["Open !482"]);

    press(cx, env.window, "enter");
    within(cx, env.state.wait_for(|s| review_has_file(s, "src/log.rs")))
        .await
        .unwrap();
    settle(cx, env.window);
    assert_eq!(
        label(cx, env.window, "target-picker").as_deref(),
        Some("!482")
    );
}

// AC 29
// GIVEN a repo on an origin over http, with a GitLab account for it
// WHEN "main" is typed in the target picker
// THEN no row starts with "Open"
// WHEN "<S>/acme/api/-/merge_requests/482/diffs" is typed and its row is clicked
// THEN the button "target-picker" reads "!482"
// AND src/log.rs is in the review's files
#[gpui_kit::test]
async fn a_url_opens_the_mr(cx: &mut TestAppContext) {
    let mut env = start(cx, true, false, Core::state).await;
    click(cx, env.window, "target-picker");
    input(cx, env.window, "main");
    assert!(
        !picker_rows(cx, env.window)
            .iter()
            .any(|row| row.starts_with("Open"))
    );
    press(cx, env.window, "escape");

    click(cx, env.window, "target-picker");
    input(
        cx,
        env.window,
        &format!("{}/acme/api/-/merge_requests/482/diffs", env.url),
    );
    click_row(cx, env.window, |row| row.starts_with("Open "));
    within(cx, env.state.wait_for(|s| review_has_file(s, "src/log.rs")))
        .await
        .unwrap();
    settle(cx, env.window);
    assert_eq!(
        label(cx, env.window, "target-picker").as_deref(),
        Some("!482")
    );
}

// AC 30
// GIVEN the API answers 503 once for !482
// WHEN "!482" is opened
// THEN "Couldn't load !482" shows
// AND "127.0.0.1:PORT answered with error 503" shows
// WHEN retry-load is clicked
// THEN src/log.rs is in the review's files
#[gpui_kit::test]
async fn retry_opens_after_a_failure(cx: &mut TestAppContext) {
    let mut env = start(cx, true, true, Core::state).await;
    open_mr(cx, env.window, "!482");
    wait_for_text(cx, env.window, "Couldn't load !482").await;
    assert!(shows(
        cx,
        env.window,
        &format!("{} answered with error 503", env.host)
    ));

    click(cx, env.window, "retry-load");
    within(cx, env.state.wait_for(|s| review_has_file(s, "src/log.rs")))
        .await
        .unwrap();
}

// AC 31
// GIVEN no [[accounts]] and an origin over http
// WHEN "!482" is opened
// THEN the notice "No GitLab account for 127.0.0.1:PORT. Add it in Settings, Accounts" shows
// AND the button and the review are unchanged
#[gpui_kit::test]
async fn without_an_account_the_review_stays(cx: &mut TestAppContext) {
    let env = start(cx, false, false, Core::state).await;
    let button = label(cx, env.window, "target-picker");
    open_mr(cx, env.window, "!482");

    let notice = format!(
        "No GitLab account for {}. Add it in Settings, Accounts",
        env.host
    );
    wait_for_label(cx, env.window, &notice).await;
    assert_eq!(label(cx, env.window, "target-picker"), button);
    assert!(
        active_review(&env.state.borrow()).is_some_and(|review| review.target
            == Target::WorkingTree
            && review.load == Load::Ready)
    );
}

// AC 32
// GIVEN !482 is open
// WHEN History is opened and the newest commit is unchecked
// THEN the button "target-picker" reads "!482"
// AND "Some commits hidden" shows
#[gpui_kit::test]
async fn narrowing_keeps_the_number(cx: &mut TestAppContext) {
    let mut env = start(cx, true, false, Core::state).await;
    open_mr(cx, env.window, "!482");
    within(cx, env.state.wait_for(|s| review_has_file(s, "src/log.rs")))
        .await
        .unwrap();

    click(cx, env.window, "sidebar-tab-history");
    click(cx, env.window, format!("check-{}", env.origin.head));
    wait_for_label(cx, env.window, "Some commits hidden").await;
    assert_eq!(
        label(cx, env.window, "target-picker").as_deref(),
        Some("!482")
    );
}

// AC 33
// GIVEN a composer on the uncommitted changes with "Why?"
// WHEN "!482" is opened
// THEN "Comment kept as a draft" shows
// WHEN the uncommitted changes are picked
// THEN the draft "Why?" is there
#[gpui_kit::test]
async fn an_open_comment_is_kept(cx: &mut TestAppContext) {
    let mut env = start(cx, true, false, Core::state).await;
    press(cx, env.window, "c");
    input(cx, env.window, "Why?");

    open_mr(cx, env.window, "!482");
    wait_for_label(cx, env.window, "Comment kept as a draft").await;

    pick(cx, env.window, "Uncommitted changes");
    within(
        cx,
        env.state.wait_for(|s| working_tree_has_draft(s, "Why?")),
    )
    .await
    .unwrap();
}

// AC 34
// GIVEN the Explorer tab is open and the API answers 503 once for !482
// WHEN "!482" is opened
// THEN "Couldn't load !482" shows
// AND the state reports no change for 300 ms
// WHEN retry-load is clicked
// THEN the Explorer listing has src/limit.rs
#[gpui_kit::test]
async fn the_explorer_waits_for_the_fetch(cx: &mut TestAppContext) {
    let mut env = start(cx, true, true, Core::state).await;
    click(cx, env.window, "sidebar-tab-explorer");
    open_mr(cx, env.window, "!482");
    within(cx, env.state.wait_for(|s| review_failed(s)))
        .await
        .unwrap();
    wait_for_text(cx, env.window, "Couldn't load !482").await;

    let quiet = env
        .state
        .changed()
        .with_timeout(QUIET, &cx.executor())
        .await;
    assert!(quiet.is_err());

    click(cx, env.window, "retry-load");
    within(cx, env.state.wait_for(|s| listing_has(s, "src/limit.rs")))
        .await
        .unwrap();
}
