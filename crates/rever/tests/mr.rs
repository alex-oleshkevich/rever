#![cfg(unix)]
#![allow(clippy::disallowed_methods)]

use std::fs;
use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use gpui_kit::base::test_support::texts;
use gpui_kit::test::{TestAppContextExt, TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, ElementId, FutureExt as _, MouseButton, Role, TestAppContext,
    Window, px, size,
};
use rever::targets::{active_review, mr_note, mr_sections, target_items};
use rever::workspace::{Workspace, apply_settings, bind_keys};
use rever_core::{
    Core, CoreConfig, Forge, JobId, Listing, Load, Mr, MrGroups, MrList, ProjectLoad, Settings,
    Source, State, Target, UiMsg, target_choices,
};
use rever_testkit::{Answer, FakeGitLab, MrOrigin, build_mr_origin, own_git};
use rever_ui::{Metrics, PickerItem, PickerSection};
use tempfile::TempDir;

const TIMEOUT: Duration = Duration::from_secs(10);
const LOADING_DELAY: Duration = Duration::from_millis(150);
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
    server: FakeGitLab,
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
    let serve = move |origin: &MrOrigin| {
        let answer = origin.answer("glpat-e14-secret");
        let refused = AtomicUsize::new(0);
        FakeGitLab::start(move |request| {
            let refuse = fail_once
                && request.path.ends_with("/merge_requests/482")
                && refused.fetch_add(1, Ordering::SeqCst) == 0;
            if refuse {
                return unavailable();
            }
            answer(request)
        })
    };
    start_with(cx, accounts, serve, receiver).await
}

fn unavailable() -> Answer {
    Answer {
        status: 503,
        headers: Vec::new(),
        body: Vec::new(),
    }
}

async fn start_with<R>(
    cx: &mut TestAppContext,
    accounts: bool,
    serve: impl FnOnce(&MrOrigin) -> FakeGitLab,
    receiver: fn(&Core) -> R,
) -> Env<R> {
    let account = accounts.then_some(("", "glpat-e14-secret"));
    start_account(cx, account, serve, receiver).await
}

async fn start_github<R>(
    cx: &mut TestAppContext,
    serve: impl FnOnce(&MrOrigin) -> FakeGitLab,
    receiver: fn(&Core) -> R,
) -> Env<R> {
    let account = Some(("forge = \"github\"\n", "ghp_e29secret"));
    start_account(cx, account, serve, receiver).await
}

// the account's extra settings line and its stored token
async fn start_account<R>(
    cx: &mut TestAppContext,
    account: Option<(&str, &str)>,
    serve: impl FnOnce(&MrOrigin) -> FakeGitLab,
    receiver: fn(&Core) -> R,
) -> Env<R> {
    init_app(cx);
    let dir = TempDir::new().unwrap();
    let origin = build_mr_origin(dir.path());
    let server = serve(&origin);
    let url = server.url.clone();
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
        ssh: rever_core::SshConfig::default(),
    };
    fs::create_dir_all(&config.config_dir).unwrap();
    if let Some((forge, token)) = account {
        fs::write(
            config.config_dir.join("settings.toml"),
            format!("[[accounts]]\nurl = \"{url}\"\n{forge}"),
        )
        .unwrap();
        fs::create_dir_all(&config.state_dir).unwrap();
        fs::write(
            config.state_dir.join("tokens.json"),
            format!(r#"{{"{url}":"{token}"}}"#),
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
        server,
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
    click_row(cx, window, |row| row == format!("Open {query}"));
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

fn mr_list(state: &State) -> Option<&MrList> {
    state.mr_lists.get(&state.active_project_id?)
}

fn listed(state: &State) -> bool {
    mr_list(state).is_some_and(|list| list.load == Load::Ready)
}

fn todays_rows(state: &State) -> Vec<String> {
    let ProjectLoad::Ready(repo) = &state.projects[0].load else {
        panic!("the project is not open");
    };
    target_items(&target_choices(repo), &Target::WorkingTree)
        .iter()
        .map(|item| item.label.to_string())
        .collect()
}

fn add_branch(origin: &MrOrigin, name: &str) {
    let ref_file = origin.repo.join(".git/refs/heads").join(name);
    fs::write(ref_file, format!("{}\n", origin.base)).unwrap();
}

// AC 28
// GIVEN a repo on an origin over http, with a GitLab account for it
// WHEN the target picker is opened and "!482" is typed
// THEN the only row is "Open !482"
// WHEN Enter is pressed
// THEN the button "target-picker" reads "!482"
// AND src/log.rs is in the review's files
// Superseded 2026-12-24 (E14, step 2): the rows are "!482 Fix token refresh race devbot", "Open !482"
// Superseded 2026-12-24 (E15, step 1): the button reads "!482 Fix token refresh race"
#[gpui_kit::test]
async fn a_number_opens_the_mr(cx: &mut TestAppContext) {
    let mut env = start(cx, true, false, Core::state).await;
    click(cx, env.window, "target-picker");
    within(cx, env.state.wait_for(|s| listed(s))).await.unwrap();
    settle(cx, env.window);
    input(cx, env.window, "!482");
    assert_eq!(
        picker_rows(cx, env.window),
        ["!482 Fix token refresh race devbot", "Open !482"]
    );

    press(cx, env.window, "enter");
    within(cx, env.state.wait_for(|s| review_has_file(s, "src/log.rs")))
        .await
        .unwrap();
    settle(cx, env.window);
    assert_eq!(
        label(cx, env.window, "target-picker").as_deref(),
        Some("!482 Fix token refresh race")
    );
}

// AC 29
// GIVEN a repo on an origin over http, with a GitLab account for it
// WHEN "main" is typed in the target picker
// THEN no row starts with "Open"
// WHEN "<S>/acme/api/-/merge_requests/482/diffs" is typed and its row is clicked
// THEN the button "target-picker" reads "!482"
// AND src/log.rs is in the review's files
// Superseded 2026-12-24 (E15, step 1): the button reads "!482 Fix token refresh race"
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
        Some("!482 Fix token refresh race")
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

    let notice = format!("No account for {}. Add it in Settings, Accounts", env.host);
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
// Superseded 2026-12-24 (E15, step 1): the button reads "!482 Fix token refresh race"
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
        Some("!482 Fix token refresh race")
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
// Superseded 2026-12-24 (E14, step 2): "!482" is typed once the list of merge requests is there
#[gpui_kit::test]
async fn the_explorer_waits_for_the_fetch(cx: &mut TestAppContext) {
    let mut env = start(cx, true, true, Core::state).await;
    click(cx, env.window, "sidebar-tab-explorer");
    click(cx, env.window, "target-picker");
    within(cx, env.state.wait_for(|s| listed(s))).await.unwrap();
    settle(cx, env.window);
    input(cx, env.window, "!482");
    press(cx, env.window, "enter");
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

fn listed_mr_entry(number: u64, title: &str, author: &str) -> Mr {
    Mr {
        number,
        title: title.into(),
        author: author.into(),
    }
}

fn list_of(load: Load, groups: Option<MrGroups>) -> MrList {
    MrList {
        forge: Forge::GitLab,
        project: "gitlab.com/acme/api".into(),
        load,
        groups: groups.map(Arc::new),
    }
}

fn full_groups(first_title: &str) -> MrGroups {
    MrGroups {
        review_requested: vec![listed_mr_entry(482, first_title, "devbot")],
        mine: vec![listed_mr_entry(475, "Cache the tenant lookup", "Dan Hale")],
        open: vec![listed_mr_entry(
            468,
            "Document the retry limits",
            "Priya\u{202e} Raman",
        )],
        more: true,
    }
}

fn section(heading: &str, label: &str, detail: Option<&str>, current: bool) -> PickerSection {
    PickerSection {
        heading: Some(heading.to_string().into()),
        items: vec![PickerItem {
            label: label.to_string().into(),
            detail: detail.map(|detail| detail.to_string().into()),
            current,
        }],
    }
}

fn full_sections(first_label: &str) -> [PickerSection; 3] {
    [
        section("Review requested", first_label, Some("devbot"), true),
        section("Mine", "!475 Cache the tenant lookup", None, false),
        section(
            "Open",
            "!468 Document the retry limits",
            Some("Priya Raman"),
            false,
        ),
    ]
}

// AC 43
// GIVEN no list; a first load; a first load that failed with "x"; a ready and empty list
// WHEN the sections and the note are made
// THEN the three sections are default in all four
// AND the notes are none, "Loading merge requests…", "x" and "No open merge requests"
// GIVEN the fixture's list with !482 open and more
// THEN the headings are "Review requested", "Mine", "Open"
// AND !482 has the detail devbot and is current, !475 has no detail, !468 has "Priya Raman"
// AND the note is "Only the latest 100 are listed"
// GIVEN the same, failed with "x", with a U+202E in the first title
// THEN the same rows show, without it, and the note is "x"
#[test]
fn the_sections_of_the_list() {
    let empty = MrGroups {
        review_requested: Vec::new(),
        mine: Vec::new(),
        open: Vec::new(),
        more: false,
    };
    let loading = Load::Loading { job_id: JobId(1) };
    let without_rows = [
        (None, None),
        (
            Some(list_of(loading, None)),
            Some("Loading merge requests…"),
        ),
        (Some(list_of(Load::Failed("x".into()), None)), Some("x")),
        (
            Some(list_of(Load::Ready, Some(empty))),
            Some("No open merge requests"),
        ),
    ];

    for (list, note) in without_rows {
        let sections = mr_sections(list.as_ref(), &Target::WorkingTree);
        assert_eq!(sections, <[PickerSection; 3]>::default(), "{note:?}");
        assert_eq!(mr_note(list.as_ref()).as_deref(), note);
    }

    let open = Target::Mr {
        forge: Forge::GitLab,
        project: "gitlab.com/acme/api".into(),
        number: 482,
    };
    let ready = list_of(Load::Ready, Some(full_groups("Fix token refresh race")));
    assert_eq!(
        mr_sections(Some(&ready), &open),
        full_sections("!482 Fix token refresh race")
    );
    assert_eq!(
        mr_note(Some(&ready)).as_deref(),
        Some("Only the latest 100 are listed")
    );

    let failed = list_of(
        Load::Failed("x".into()),
        Some(full_groups("Fix \u{202e}race")),
    );
    assert_eq!(
        mr_sections(Some(&failed), &open),
        full_sections("!482 Fix race")
    );
    assert_eq!(mr_note(Some(&failed)).as_deref(), Some("x"));
}

// AC 44
// GIVEN an account, and a branch topic in the repository
// WHEN the target picker is opened and the list arrives
// THEN the rows are "Uncommitted changes", !482, !475, !468, then the branches
// WHEN "!482 Fix token refresh race devbot" is clicked
// THEN the button "target-picker" reads "!482"
// Superseded 2026-12-24 (E15, step 1): the button reads "!482 Fix token refresh race"
#[gpui_kit::test]
async fn a_listed_mr_opens(cx: &mut TestAppContext) {
    let serve = |origin: &MrOrigin| {
        add_branch(origin, "topic");
        FakeGitLab::start(origin.answer("glpat-e14-secret"))
    };
    let mut env = start_with(cx, true, serve, Core::state).await;
    click(cx, env.window, "target-picker");
    within(cx, env.state.wait_for(|s| listed(s))).await.unwrap();
    settle(cx, env.window);

    let mut expected = todays_rows(&env.state.borrow());
    assert!(expected.iter().any(|row| row == "topic"), "{expected:?}");
    expected.splice(
        1..1,
        [
            "!482 Fix token refresh race devbot",
            "!475 Cache the tenant lookup",
            "!468 Document the retry limits Priya Raman",
        ]
        .map(String::from),
    );
    assert_eq!(picker_rows(cx, env.window), expected);

    click_row(cx, env.window, |row| {
        row == "!482 Fix token refresh race devbot"
    });
    within(cx, env.state.wait_for(|s| review_has_file(s, "src/log.rs")))
        .await
        .unwrap();
    settle(cx, env.window);
    assert_eq!(
        label(cx, env.window, "target-picker").as_deref(),
        Some("!482 Fix token refresh race")
    );
}

// AC 45
// GIVEN the list is in the open target picker
// WHEN "priya" is typed
// THEN the only row is "!468 Document the retry limits Priya Raman"
#[gpui_kit::test]
async fn typing_filters_by_author(cx: &mut TestAppContext) {
    let mut env = start(cx, true, false, Core::state).await;
    click(cx, env.window, "target-picker");
    within(cx, env.state.wait_for(|s| listed(s))).await.unwrap();
    settle(cx, env.window);

    input(cx, env.window, "priya");

    assert_eq!(
        picker_rows(cx, env.window),
        ["!468 Document the retry limits Priya Raman"]
    );
}

// AC 46
// GIVEN the server holds the first answer, answers 503 to the second and is good after that
// WHEN the target picker is opened
// THEN "Loading merge requests…" shows
// WHEN the answer is released and the picker reopened
// THEN "HOST answered with error 503" shows
// WHEN the picker is reopened
// THEN no note shows and the list is there
// AND "Uncommitted changes" is the first row each time
#[gpui_kit::test]
async fn list_states_are_shown(cx: &mut TestAppContext) {
    let (release, held) = mpsc::channel::<()>();
    let held = Mutex::new(held);
    let asked = AtomicUsize::new(0);
    let serve = move |origin: &MrOrigin| {
        let answer = origin.answer("glpat-e14-secret");
        FakeGitLab::start(move |request| {
            if request.path == "/api/v4/user" {
                match asked.fetch_add(1, Ordering::SeqCst) {
                    0 => {
                        let _ = held.lock().unwrap().recv();
                    }
                    1 => return unavailable(),
                    _ => {}
                }
            }
            answer(request)
        })
    };
    let mut env = start_with(cx, true, serve, Core::state).await;
    let error = format!("{} answered with error 503", env.host);

    click(cx, env.window, "target-picker");
    wait_for_text(cx, env.window, "Loading merge requests…").await;
    assert_eq!(picker_rows(cx, env.window)[0], "Uncommitted changes");
    release.send(()).unwrap();
    within(cx, env.state.wait_for(|s| listed(s))).await.unwrap();
    press(cx, env.window, "escape");

    click(cx, env.window, "target-picker");
    wait_for_text(cx, env.window, &error).await;
    assert_eq!(picker_rows(cx, env.window)[0], "Uncommitted changes");
    press(cx, env.window, "escape");

    click(cx, env.window, "target-picker");
    within(cx, env.state.wait_for(|s| listed(s))).await.unwrap();
    settle(cx, env.window);
    for note in [
        "Loading merge requests…",
        "No open merge requests",
        "Only the latest 100 are listed",
        &error,
    ] {
        assert!(!shows(cx, env.window, note), "{note}");
    }
    let rows = picker_rows(cx, env.window);
    assert_eq!(rows[0], "Uncommitted changes");
    assert!(
        rows.iter()
            .any(|row| row == "!482 Fix token refresh race devbot"),
        "{rows:?}"
    );
}

// AC 47
// GIVEN no [[accounts]]
// WHEN the target picker is opened
// THEN the rows are those of today
// AND the server saw no request
#[gpui_kit::test]
async fn without_an_account_only_branches_are_listed(cx: &mut TestAppContext) {
    let env = start(cx, false, false, Core::state).await;

    click(cx, env.window, "target-picker");

    let expected = todays_rows(&env.state.borrow());
    assert_eq!(picker_rows(cx, env.window), expected);
    assert!(env.server.requests().is_empty());
    assert!(env.state.borrow().mr_lists.is_empty());
}

// AC 59
// GIVEN the list of merge requests, and a branch topic in the repository
// WHEN "topic" is picked, then "!468 Document the retry limits Priya Raman"
// THEN the button "target-picker" reads "topic", then "!468"
// WHEN "!482 Fix token refresh race devbot" is picked, its newest commit is unchecked, and it is picked again
// THEN GitLab was asked for !482 twice
#[gpui_kit::test]
async fn every_row_opens_its_target(cx: &mut TestAppContext) {
    let serve = |origin: &MrOrigin| {
        add_branch(origin, "topic");
        FakeGitLab::start(origin.answer("glpat-e14-secret"))
    };
    let mut env = start_with(cx, true, serve, Core::state).await;
    click(cx, env.window, "target-picker");
    within(cx, env.state.wait_for(|s| listed(s))).await.unwrap();
    settle(cx, env.window);

    for (row, shown) in [
        ("topic", "topic"),
        ("!468 Document the retry limits Priya Raman", "!468"),
        (
            "!482 Fix token refresh race devbot",
            "!482 Fix token refresh race",
        ),
    ] {
        click_row(cx, env.window, |label| label == row);
        within(
            cx,
            env.state.wait_for(|s| {
                active_review(s).is_some_and(|review| !matches!(review.load, Load::Loading { .. }))
            }),
        )
        .await
        .unwrap();
        settle(cx, env.window);
        assert_eq!(
            label(cx, env.window, "target-picker").as_deref(),
            Some(shown)
        );
        if row != "!482 Fix token refresh race devbot" {
            click(cx, env.window, "target-picker");
        }
    }
    let asked = || {
        let requests = env.server.requests();
        requests
            .iter()
            .filter(|request| request.path.ends_with("/merge_requests/482"))
            .count()
    };
    assert_eq!(asked(), 1);

    click(cx, env.window, "sidebar-tab-history");
    click(cx, env.window, format!("check-{}", env.origin.head));
    wait_for_label(cx, env.window, "Some commits hidden").await;
    pick(cx, env.window, "!482 Fix token refresh race devbot");
    within(cx, env.state.wait_for(|s| review_has_file(s, "src/log.rs")))
        .await
        .unwrap();
    assert_eq!(asked(), 2);
}

fn github_list(load: Load, groups: Option<MrGroups>) -> MrList {
    MrList {
        forge: Forge::GitHub,
        project: "github.com/acme/api".into(),
        ..list_of(load, groups)
    }
}

// E29 AC 63
// GIVEN a GitHub list: a first load, a ready and empty one, and a ready one with #482 open
// WHEN the sections and the note are made
// THEN the notes are "Loading pull requests…" and "No open pull requests"
// AND the rows are "#482 Fix token refresh race", "#475 …" and "#468 …", with #482 current
#[test]
fn the_sections_of_a_github_list() {
    let empty = MrGroups {
        review_requested: Vec::new(),
        mine: Vec::new(),
        open: Vec::new(),
        more: false,
    };
    let loading = github_list(Load::Loading { job_id: JobId(1) }, None);
    assert_eq!(
        mr_note(Some(&loading)).as_deref(),
        Some("Loading pull requests…")
    );
    let nothing = github_list(Load::Ready, Some(empty));
    assert_eq!(
        mr_note(Some(&nothing)).as_deref(),
        Some("No open pull requests")
    );

    let open = Target::Mr {
        forge: Forge::GitHub,
        project: "github.com/acme/api".into(),
        number: 482,
    };
    let ready = github_list(Load::Ready, Some(full_groups("Fix token refresh race")));
    let mut expected = full_sections("#482 Fix token refresh race");
    expected[1].items[0].label = "#475 Cache the tenant lookup".into();
    expected[2].items[0].label = "#468 Document the retry limits".into();
    assert_eq!(mr_sections(Some(&ready), &open), expected);
}

async fn wait_for_row(cx: &mut TestAppContext, window: AnyWindowHandle, wanted: &str) {
    cx.wait_for(window, TIMEOUT, |window, _| {
        window
            .find_all_by_role(Role::ListBoxOption)
            .iter()
            .any(|row| row.label() == Some(wanted))
    })
    .await;
}

async fn wait_for_button(cx: &mut TestAppContext, window: AnyWindowHandle, wanted: &str) {
    cx.wait_for(window, TIMEOUT, |window, _| {
        window
            .try_find("target-picker")
            .is_some_and(|button| button.label() == Some(wanted))
    })
    .await;
}

// E29 AC 63
// GIVEN a GitHub account, and the server holds the first list
// WHEN the target picker is opened
// THEN "Loading pull requests…" shows
// WHEN the list is released
// THEN "#482 Fix token refresh race devbot" is listed
// WHEN it is clicked
// THEN the button "target-picker" reads "#482 Fix token refresh race"
#[gpui_kit::test]
async fn a_listed_pull_request_opens(cx: &mut TestAppContext) {
    let (release, held) = mpsc::channel::<()>();
    let held = Mutex::new(held);
    let asked = AtomicUsize::new(0);
    let serve = move |origin: &MrOrigin| {
        let answer = origin.github_answer("ghp_e29secret");
        FakeGitLab::start(move |request| {
            if request.path == "/api/graphql" && asked.fetch_add(1, Ordering::SeqCst) == 0 {
                let _ = held.lock().unwrap().recv();
            }
            answer(request)
        })
    };
    let env = start_github(cx, serve, Core::state).await;

    click(cx, env.window, "target-picker");
    wait_for_text(cx, env.window, "Loading pull requests…").await;
    release.send(()).unwrap();
    wait_for_row(cx, env.window, "#482 Fix token refresh race devbot").await;

    click_row(cx, env.window, |row| {
        row == "#482 Fix token refresh race devbot"
    });
    wait_for_button(cx, env.window, "#482 Fix token refresh race").await;
}

// E29 AC 63
// GIVEN a GitHub account with no open pull request
// WHEN the target picker is opened
// THEN "No open pull requests" shows
#[gpui_kit::test]
async fn an_empty_github_list_says_so(cx: &mut TestAppContext) {
    let serve = |origin: &MrOrigin| {
        let answer = origin.github_answer("ghp_e29secret");
        FakeGitLab::start(move |request| {
            if request.path == "/api/graphql" {
                let none = r#"{"data":{"requested":{"nodes":[]},"mine":{"nodes":[]},"repository":{"pullRequests":{"nodes":[]}}}}"#;
                return Answer {
                    status: 200,
                    headers: vec![("Content-Type".into(), "application/json".into())],
                    body: none.into(),
                };
            }
            answer(request)
        })
    };
    let env = start_github(cx, serve, Core::state).await;

    click(cx, env.window, "target-picker");

    wait_for_text(cx, env.window, "No open pull requests").await;
}

// E29 AC 64
// GIVEN a GitHub account, and the server holds the pull request
// WHEN "#482" is opened
// THEN "Loading #482…" shows
// WHEN the server answers
// THEN the button "target-picker" reads "#482 Fix token refresh race"
// AND the Overview has "Comment on the pull request"
#[gpui_kit::test]
async fn a_pull_request_is_shown(cx: &mut TestAppContext) {
    let (release, held) = mpsc::channel::<()>();
    let held = Mutex::new(held);
    let asked = AtomicUsize::new(0);
    let serve = move |origin: &MrOrigin| {
        let answer = origin.github_answer("ghp_e29secret");
        FakeGitLab::start(move |request| {
            if request.path.ends_with("/pulls/482") && asked.fetch_add(1, Ordering::SeqCst) == 0 {
                let _ = held.lock().unwrap().recv();
            }
            answer(request)
        })
    };
    let mut env = start_github(cx, serve, Core::state).await;

    open_mr(cx, env.window, "#482");
    within(
        cx,
        env.state.wait_for(|s| {
            active_review(s).is_some_and(|review| matches!(review.load, Load::Loading { .. }))
        }),
    )
    .await
    .unwrap();
    settle(cx, env.window);
    // the note waits before it shows, on the test's clock
    cx.executor().advance_clock(LOADING_DELAY);
    wait_for_text(cx, env.window, "Loading #482…").await;

    release.send(()).unwrap();
    wait_for_button(cx, env.window, "#482 Fix token refresh race").await;
    wait_for_label(cx, env.window, "Comment on the pull request").await;
}
