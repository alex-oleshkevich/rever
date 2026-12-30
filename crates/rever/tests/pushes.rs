#![cfg(unix)]
#![allow(clippy::disallowed_methods, clippy::disallowed_types)]

use std::fs;
use std::future::Future;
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
use rever::targets::{active_review, target_label};
use rever::workspace::{Workspace, apply_settings, bind_keys};
use rever_core::{
    Core, CoreConfig, Load, ProjectLoad, Refresh, Review, Settings, Source, State, SubmitInput,
    Target, UiMsg, Verdict,
};
use rever_testkit::{Answer, FakeGitLab, MrOrigin, Request, build_mr_origin, own_git};
use rever_ui::Metrics;
use tempfile::TempDir;

const TIMEOUT: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(10);
const MESSAGE_GONE: Duration = Duration::from_secs(5);
const TOKEN: &str = "glpat-e18-secret";
const TOLERANCE: Pixels = px(1.);
const TOOLTIP_WAIT: Duration = Duration::from_millis(600);

const SHOW_NEW: &str = "Show changes since last review";
const SHOW_ALL: &str = "Show all changes";
const SELECT_NEW: &str = "Select new since last review";
const DOT_TOOLTIP: &str = "New since your last review";
const REWRITTEN: &str = "History was rewritten, showing the full diff";
const DOTTED: &str = "Count the retries, new since your last review";
const SHOW_REBASE: &str = "Show rebase-only changes";
const HIDE_REBASE: &str = "Hide rebase-only changes";
const HIDDEN_1_3: &str = "Push 1 to push 3, rebase-only changes hidden";
const INCLUDED_1_3: &str = "Push 1 to push 3, rebase changes included";
const INCLUDED_3_4: &str = "Push 3 to push 4, rebase changes included";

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
    _dir: TempDir,
    origin: MrOrigin,
    server: FakeGitLab,
    window: AnyWindowHandle,
    workspace: Entity<Workspace>,
    state: ReadState,
}

async fn within<T>(cx: &TestAppContext, future: impl Future<Output = T>) -> T {
    future.with_timeout(TIMEOUT, &cx.executor()).await.unwrap()
}

async fn start(cx: &mut TestAppContext) -> Env {
    start_serving(cx, |origin| Box::new(origin.answer(TOKEN))).await
}

async fn start_serving(cx: &mut TestAppContext, serve: impl FnOnce(&MrOrigin) -> Serve) -> Env {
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
    fs::write(
        config.config_dir.join("settings.toml"),
        format!("[[accounts]]\nurl = \"{url}\"\n"),
    )
    .unwrap();
    fs::create_dir_all(&config.state_dir).unwrap();
    fs::write(
        config.state_dir.join("tokens.json"),
        format!(r#"{{"{url}":"{TOKEN}"}}"#),
    )
    .unwrap();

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
        _dir: dir,
        origin,
        server,
        window,
        workspace,
        state: Box::new(move || receiver.borrow().clone()),
    }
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

fn press_button(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    at: Point<Pixels>,
    button: MouseButton,
) {
    cx.update_window(window, |_, window, cx| {
        window.pointer_move(at, None, cx);
        window.pointer_down(at, button, cx);
        window.pointer_up(at, button, cx);
    })
    .unwrap();
    settle(cx, window);
}

fn has_element(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<ElementId>) -> bool {
    cx.update_window(window, |_, window, _| window.try_find(id).is_some())
        .unwrap()
}

fn label(cx: &mut TestAppContext, window: AnyWindowHandle, id: String) -> Option<String> {
    cx.update_window(window, |_, window, _| {
        window
            .try_find(id)
            .and_then(|element| element.label().map(str::to_string))
    })
    .unwrap()
}

fn right_click_commit(cx: &mut TestAppContext, window: AnyWindowHandle, sha: &str) {
    let id = format!("commit-{sha}");
    let at = cx
        .update_window(window, |_, window, _| window.find(id).bounds().center())
        .unwrap();
    press_button(cx, window, at, MouseButton::Right);
}

fn menu_rows(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<String> {
    cx.update_window(window, |_, window, _| {
        window
            .within("popup-menu")
            .find_all_by_role(Role::MenuItem)
            .iter()
            .filter_map(|row| row.label().map(str::to_string))
            .collect()
    })
    .unwrap()
}

fn click_label(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str) {
    let at = cx
        .update_window(window, |_, window, _| {
            window.find_by_label(label).bounds().center()
        })
        .unwrap();
    press_button(cx, window, at, MouseButton::Left);
}

fn run_command(cx: &mut TestAppContext, window: AnyWindowHandle, query: &str) {
    press(cx, window, "secondary-shift-p");
    input(cx, window, query);
    press(cx, window, "enter");
}

fn palette_labels(cx: &mut TestAppContext, window: AnyWindowHandle, query: &str) -> Vec<String> {
    press(cx, window, "secondary-shift-p");
    input(cx, window, query);
    let labels = cx
        .update_window(window, |_, window, _| {
            window
                .within("palette")
                .find_all_by_role(Role::ListBoxOption)
                .iter()
                .filter_map(|row| row.label().map(str::to_string))
                .collect()
        })
        .unwrap();
    press(cx, window, "escape");
    labels
}

fn wait_status(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) {
    wait_until(cx, window, text, |window, _| {
        window
            .try_find("status-message")
            .is_some_and(|message| message.label() == Some(text))
    });
}

fn pane(cx: &TestAppContext, env: &Env) -> Entity<ReviewPane> {
    cx.read(|cx| env.workspace.read(cx).review_pane().clone())
}

fn send(cx: &mut TestAppContext, env: &Env, message: UiMsg) {
    pane(cx, env).update(cx, |_, cx| cx.emit(message));
    settle(cx, env.window);
}

fn composer_says(cx: &TestAppContext, env: &Env) -> Option<String> {
    let pane = pane(cx, env);
    cx.read(|cx| {
        pane.read(cx)
            .composer_text()
            .map(|text| text.read(cx).value().to_string())
    })
}

fn open_mr(cx: &mut TestAppContext, window: AnyWindowHandle, query: &str) {
    click(cx, window, "target-picker");
    input(cx, window, query);
    let row = format!("Open {query}");
    let at = cx
        .update_window(window, |_, window, _| {
            window
                .find_all_by_role(Role::ListBoxOption)
                .iter()
                .find(|found| found.label() == Some(row.as_str()))
                .map(|found| found.bounds().center())
        })
        .unwrap()
        .expect("a matching picker row");
    press_button(cx, window, at, MouseButton::Left);
}

fn threads_loaded(state: &State) -> bool {
    active_review(state).is_some_and(|review| {
        matches!(review.history, Target::Mr { .. })
            && review.load == Load::Ready
            && review.threads.load == Load::Ready
            && review.threads.found.is_some()
    })
}

fn wait_ready(cx: &mut TestAppContext, env: &Env) {
    let pane = pane(cx, env);
    wait_until(cx, env.window, "the diff", |_, cx| pane.read(cx).is_ready());
}

fn open_loaded(cx: &mut TestAppContext, env: &Env) {
    open_mr(cx, env.window, "!482");
    wait_state(cx, env, "!482 with its comments", threads_loaded);
    wait_ready(cx, env);
}

fn review_of(state: &State) -> Arc<Review> {
    active_review(state).expect("a review").clone()
}

fn submit_at_one(cx: &mut TestAppContext, env: &Env) {
    open_loaded(cx, env);
    let review_id = review_of(&(env.state)()).review_id;
    send(cx, env, UiMsg::CheckSubmit(review_id));
    wait_state(cx, env, "the popover's check", |s| {
        s.submission.load == Some(Load::Ready) && threads_loaded(s)
    });
    let summary = SubmitInput {
        draft_ids: Vec::new(),
        browser: Vec::new(),
        summary: "LGTM".into(),
        verdict: Verdict::Comment,
    };
    send(cx, env, UiMsg::Submit(review_id, summary));
    let head = env.origin.head.clone();
    wait_state(cx, env, "the submitted review", |s| {
        s.submission.job_id.is_some()
            && s.posts.is_empty()
            && threads_loaded(s)
            && review_of(s).past.reviewed.as_deref() == Some(head.as_str())
    });
    wait_ready(cx, env);
}

fn push_and_refresh(cx: &mut TestAppContext, env: &Env, pushes: usize, head: &str) {
    for _ in 0..pushes {
        env.origin.push();
    }
    let review_id = review_of(&(env.state)()).review_id;
    send(cx, env, UiMsg::Refresh(review_id));
    wait_state(cx, env, "the new version and its new commits", |s| {
        threads_loaded(s)
            && !matches!(s.refresh, Refresh::Looking(_) | Refresh::Running(_))
            && review_of(s)
                .diff_refs
                .as_ref()
                .is_some_and(|refs| &*refs.head_sha == head)
            && !review_of(s).past.since.new.is_empty()
    });
    wait_ready(cx, env);
}

fn pushed_after_submit(cx: &mut TestAppContext, env: &Env) {
    submit_at_one(cx, env);
    push_and_refresh(cx, env, 1, &env.origin.next_head);
}

fn commits(env: &Env) -> Vec<(String, String)> {
    review_of(&(env.state)())
        .commits
        .iter()
        .map(|commit| (commit.sha.to_string(), commit.subject.to_string()))
        .collect()
}

fn show_history(cx: &mut TestAppContext, env: &Env) {
    click(cx, env.window, "sidebar-tab-history");
    let newest = format!("commit-{}", commits(env)[0].0);
    wait_until(cx, env.window, "the commits", |window, _| {
        window.try_find(newest.clone()).is_some()
    });
}

fn wait_dot(cx: &mut TestAppContext, env: &Env, sha: &str) {
    let dot = format!("new-{sha}");
    wait_until(cx, env.window, &dot, |window, _| {
        window.try_find(dot.clone()).is_some()
    });
}

fn checked(cx: &mut TestAppContext, env: &Env) -> Vec<(String, Option<bool>)> {
    commits(env)
        .into_iter()
        .map(|(sha, subject)| {
            let id = format!("check-{sha}");
            let state = cx
                .update_window(env.window, |_, window, _| window.find(id).checked())
                .unwrap();
            (subject, state)
        })
        .collect()
}

fn wait_target(cx: &mut TestAppContext, env: &Env, target: &Target) {
    wait_state(cx, env, "the target", |s| {
        review_of(s).target == *target && review_of(s).load == Load::Ready
    });
    wait_ready(cx, env);
}

fn comment_box(cx: &mut TestAppContext, env: &Env) {
    press(cx, env.window, "]");
    wait_until(cx, env.window, "line 1", |window, _| {
        !window
            .find_all_by_label("Select Modified line 1")
            .is_empty()
    });
    let at = cx
        .update_window(env.window, |_, window, _| {
            window.find_all_by_label("Select Modified line 1")[0]
                .bounds()
                .center()
        })
        .unwrap();
    press_button(cx, env.window, at, MouseButton::Left);
    press(cx, env.window, "c");
    input(cx, env.window, "Why?");
    assert_eq!(composer_says(cx, env).as_deref(), Some("Why?"));
}

fn kept(state: &State) -> bool {
    review_of(state)
        .drafts
        .iter()
        .any(|draft| &*draft.body == "Why?")
}

fn assert_nothing_offered(cx: &mut TestAppContext, env: &Env) {
    show_history(cx, env);
    right_click_commit(cx, env.window, &env.origin.head);
    assert_eq!(menu_rows(cx, env.window), ["Select all"]);
    press(cx, env.window, "escape");

    let rows = palette_labels(cx, env.window, "changes");
    assert!(
        !rows.iter().any(|row| row == SHOW_NEW || row == SHOW_ALL),
        "{rows:?}"
    );
    for (sha, _) in commits(env) {
        assert!(!has_element(cx, env.window, format!("new-{sha}")), "{sha}");
    }
}

// AC 17: History puts a dot on the commit pushed since the review
// GIVEN !482 submitted at 1, pushed to 2 and refreshed
// WHEN History is shown
// THEN "new-<next_head>" exists and no other "new-" does
// AND the subjects of all rows start at the same x
// WHEN the pointer rests on the dot
// THEN a tooltip shows "New since your last review"
#[gpui_kit::test]
async fn the_pushed_commit_has_a_dot(cx: &mut TestAppContext) {
    let env = start(cx).await;
    pushed_after_submit(cx, &env);

    show_history(cx, &env);
    wait_dot(cx, &env, &env.origin.next_head);

    let commits = commits(&env);
    assert_eq!(commits.len(), 3);
    for (sha, _) in &commits {
        let dotted = has_element(cx, env.window, format!("new-{sha}"));
        assert_eq!(dotted, *sha == env.origin.next_head, "{sha}");
    }
    let lefts: Vec<Pixels> = commits
        .iter()
        .map(|(sha, subject)| {
            let row = format!("commit-{sha}");
            cx.update_window(env.window, |_, window, _| {
                let row = window.find(row).bounds();
                texts(window)
                    .iter()
                    .find(|shown| {
                        shown.visible()
                            && shown.text() == subject
                            && row.contains(&shown.bounds().center())
                    })
                    .map(|shown| shown.bounds().left())
            })
            .unwrap()
            .unwrap_or_else(|| panic!("{subject} is not in its row"))
        })
        .collect();
    assert!(
        lefts
            .iter()
            .all(|left| (*left - lefts[0]).abs() <= TOLERANCE),
        "{lefts:?}"
    );

    let dot = format!("new-{}", env.origin.next_head);
    cx.update_window(env.window, |_, window, cx| {
        let at = window.find(dot).bounds().center();
        window.pointer_move(at, None, cx);
    })
    .unwrap();
    settle(cx, env.window);
    cx.executor().advance_clock(TOOLTIP_WAIT);
    wait_until(cx, env.window, DOT_TOOLTIP, |window, _| {
        texts(window)
            .iter()
            .any(|shown| shown.visible() && shown.text() == DOT_TOOLTIP)
    });
}

// AC 18: the menu checks only the new commit, and the palette brings all back
// GIVEN !482 submitted at 1 and pushed to 2
// WHEN "Select new since last review" is clicked
// THEN only "Count the retries" is checked and the files are src/log.rs and src/token.rs
// AND the status bar has "Some commits hidden"
// AND the palette has "Show all changes" and not "Show changes since last review"
// AND the menu has only "Select all"
// WHEN "Show all changes" runs
// THEN the target is the MR
#[gpui_kit::test]
async fn select_new_shows_only_the_pushed_commit(cx: &mut TestAppContext) {
    let env = start(cx).await;
    pushed_after_submit(cx, &env);
    show_history(cx, &env);
    let mr = review_of(&(env.state)()).history.clone();

    right_click_commit(cx, env.window, &env.origin.next_head);
    assert_eq!(menu_rows(cx, env.window), [SELECT_NEW, "Select all"]);
    click_label(cx, env.window, SELECT_NEW);

    let newest = Target::Commit {
        sha: env.origin.next_head.as_str().into(),
    };
    wait_target(cx, &env, &newest);
    wait_until(cx, env.window, "Some commits hidden", |window, _| {
        !window.find_all_by_label("Some commits hidden").is_empty()
    });
    assert_eq!(
        checked(cx, &env),
        [
            ("Count the retries".to_string(), Some(true)),
            ("Log every refresh".to_string(), Some(false)),
            ("Retry a failed refresh".to_string(), Some(false)),
        ]
    );
    let files: Vec<String> = review_of(&(env.state)())
        .files
        .iter()
        .map(|file| file.new_path.to_string())
        .collect();
    assert_eq!(files, ["src/log.rs", "src/token.rs"]);
    let rows = palette_labels(cx, env.window, "changes");
    assert!(rows.iter().any(|row| row == SHOW_ALL), "{rows:?}");
    assert!(!rows.iter().any(|row| row == SHOW_NEW), "{rows:?}");

    press(cx, env.window, "escape");
    right_click_commit(cx, env.window, &env.origin.next_head);
    assert_eq!(menu_rows(cx, env.window), ["Select all"]);
    press(cx, env.window, "escape");

    run_command(cx, env.window, SHOW_ALL);

    wait_target(cx, &env, &mr);
}

// AC 19: an MR never submitted offers nothing
// GIVEN !482 never submitted
// THEN the menu has only "Select all", the palette neither row, and no "new-" exists
#[gpui_kit::test]
async fn an_mr_never_submitted_offers_nothing_new(cx: &mut TestAppContext) {
    let env = start(cx).await;
    open_loaded(cx, &env);

    assert_nothing_offered(cx, &env);
}

// AC 19: an MR submitted at its head offers nothing
// GIVEN !482 submitted at its head
// THEN the menu has only "Select all", the palette neither row, and no "new-" exists
#[gpui_kit::test]
async fn an_mr_submitted_at_its_head_offers_nothing_new(cx: &mut TestAppContext) {
    let env = start(cx).await;
    submit_at_one(cx, &env);

    assert_nothing_offered(cx, &env);
}

// AC 20: a rewritten history shows the full diff and says why
// GIVEN the submit at 1, version 3 loaded, one commit unchecked and a comment box with "Why?"
// WHEN "Show changes since last review" runs
// THEN all commits are checked and "History was rewritten, showing the full diff" shows
// WHEN it runs again
// THEN the same text shows and the review id is the same
#[gpui_kit::test]
async fn a_rewritten_history_shows_everything_and_says_so(cx: &mut TestAppContext) {
    let env = start(cx).await;
    submit_at_one(cx, &env);
    push_and_refresh(cx, &env, 2, &env.origin.third_head);
    let mr = review_of(&(env.state)()).history.clone();
    show_history(cx, &env);
    click(cx, env.window, format!("check-{}", env.origin.third_head));
    wait_state(cx, &env, "one commit unchecked", |s| {
        review_of(s).target != mr && review_of(s).load == Load::Ready
    });
    wait_ready(cx, &env);
    comment_box(cx, &env);

    run_command(cx, env.window, SHOW_NEW);

    wait_target(cx, &env, &mr);
    wait_status(cx, env.window, REWRITTEN);
    let all = checked(cx, &env);
    assert_eq!(all.len(), 4);
    assert!(all.iter().all(|(_, on)| *on == Some(true)), "{all:?}");
    let review_id = review_of(&(env.state)()).review_id;

    cx.executor().advance_clock(MESSAGE_GONE);
    wait_until(cx, env.window, "the message gone", |window, _| {
        window
            .try_find("status-message")
            .is_none_or(|message| message.label() != Some(REWRITTEN))
    });
    run_command(cx, env.window, SHOW_NEW);

    wait_status(cx, env.window, REWRITTEN);
    assert_eq!(review_of(&(env.state)()).review_id, review_id);
}

// AC 21: an open comment is kept as a draft
// GIVEN an open comment box with "Why?"
// WHEN "Show changes since last review" runs
// THEN "Why?" is a draft
#[gpui_kit::test]
async fn show_new_keeps_the_open_comment(cx: &mut TestAppContext) {
    let env = start(cx).await;
    pushed_after_submit(cx, &env);
    comment_box(cx, &env);
    assert!(!kept(&(env.state)()));

    run_command(cx, env.window, SHOW_NEW);

    wait_state(cx, &env, "the kept comment", kept);
}

// AC 22: the dot is said to a screen reader
// GIVEN !482 submitted at 1 and pushed to 2
// THEN the checkbox of the dotted row is "Count the retries, new since your last review"
#[gpui_kit::test]
async fn the_dotted_checkbox_says_it_is_new(cx: &mut TestAppContext) {
    let env = start(cx).await;
    pushed_after_submit(cx, &env);

    show_history(cx, &env);
    wait_dot(cx, &env, &env.origin.next_head);

    let new = format!("check-{}", env.origin.next_head);
    assert_eq!(label(cx, env.window, new).as_deref(), Some(DOTTED));
    let old = format!("check-{}", env.origin.head);
    assert_eq!(
        label(cx, env.window, old).as_deref(),
        Some("Log every refresh")
    );
}

fn open_at(cx: &mut TestAppContext, env: &Env, version: usize) {
    for _ in 1..version {
        env.origin.push();
    }
    open_loaded(cx, env);
}

fn wait_element(cx: &mut TestAppContext, window: AnyWindowHandle, id: &str) {
    let id = id.to_string();
    wait_until(cx, window, &id.clone(), |window, _| {
        window.try_find(id.clone()).is_some()
    });
}

fn show_pushes(cx: &mut TestAppContext, env: &Env, newest: u32) {
    click(cx, env.window, "sidebar-tab-history");
    wait_element(cx, env.window, &format!("push-{newest}"));
}

fn wait_label(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str) {
    wait_until(cx, window, label, |window, _| {
        !window.find_all_by_label(label).is_empty()
    });
}

fn wait_no_label(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str) {
    wait_until(cx, window, "the label gone", |window, _| {
        window.find_all_by_label(label).is_empty()
    });
}

fn wait_text(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) {
    wait_until(cx, window, text, |window, _| {
        texts(window)
            .iter()
            .any(|shown| shown.visible() && shown.text() == text)
    });
}

fn texts_in(cx: &mut TestAppContext, window: AnyWindowHandle, id: &str) -> Vec<(String, Pixels)> {
    let id = id.to_string();
    cx.update_window(window, |_, window, _| {
        let area = window.find(id).bounds();
        texts(window)
            .iter()
            .filter(|shown| shown.visible() && area.contains(&shown.bounds().center()))
            .map(|shown| (shown.text().to_string(), shown.bounds().top()))
            .collect()
    })
    .unwrap()
}

fn says(cx: &mut TestAppContext, window: AnyWindowHandle, id: &str, text: &str) -> bool {
    texts_in(cx, window, id)
        .iter()
        .any(|(shown, _)| shown == text)
}

fn top_of_element(cx: &mut TestAppContext, window: AnyWindowHandle, id: String) -> Pixels {
    cx.update_window(window, |_, window, _| window.find(id).bounds().top())
        .unwrap()
}

fn hover(cx: &mut TestAppContext, window: AnyWindowHandle, id: String) {
    cx.update_window(window, |_, window, cx| {
        let at = window.find(id).bounds().center();
        window.pointer_move(at, None, cx);
    })
    .unwrap();
    settle(cx, window);
    cx.executor().advance_clock(TOOLTIP_WAIT);
}

fn box_checked(cx: &mut TestAppContext, window: AnyWindowHandle, id: String) -> Option<bool> {
    cx.update_window(window, |_, window, _| window.find(id).checked())
        .unwrap()
}

fn pushes_checked(cx: &mut TestAppContext, env: &Env, count: u32) -> Vec<bool> {
    (1..=count)
        .map(|number| box_checked(cx, env.window, format!("check-push-{number}")) == Some(true))
        .collect()
}

fn compared(state: &State, older: u32, newer: u32) -> bool {
    let review = review_of(state);
    matches!(
        &review.target,
        Target::Pushes { from, to, .. } if from.number == older && to.number == newer
    ) && review.load == Load::Ready
}

fn check_push(cx: &mut TestAppContext, env: &Env, number: u32) {
    click(cx, env.window, format!("check-push-{number}"));
}

fn wait_compared(cx: &mut TestAppContext, env: &Env, older: u32, newer: u32) {
    wait_state(cx, env, "the comparison", |s| compared(s, older, newer));
    wait_ready(cx, env);
}

fn compare_pushes(cx: &mut TestAppContext, env: &Env, older: u32, newer: u32) {
    check_push(cx, env, older);
    check_push(cx, env, newer);
    wait_compared(cx, env, older, newer);
}

fn paths(env: &Env) -> Vec<String> {
    review_of(&(env.state)())
        .files
        .iter()
        .map(|file| file.new_path.to_string())
        .collect()
}

fn has_later(env: &Env) -> bool {
    paths(env).iter().any(|path| path == "later.txt")
}

fn right_click_push(cx: &mut TestAppContext, env: &Env, number: u32) {
    let id = format!("push-{number}");
    let at = cx
        .update_window(env.window, |_, window, _| window.find(id).bounds().center())
        .unwrap();
    press_button(cx, env.window, at, MouseButton::Right);
}

fn assert_no_rebase_row(cx: &mut TestAppContext, env: &Env, number: u32) {
    right_click_push(cx, env, number);
    if has_element(cx, env.window, "popup-menu") {
        let rows = menu_rows(cx, env.window);
        assert!(!rows.iter().any(|row| row.contains("rebase")), "{rows:?}");
        press(cx, env.window, "escape");
    }
    let rows = palette_labels(cx, env.window, "rebase");
    assert!(!rows.iter().any(|row| row.contains("rebase")), "{rows:?}");
}

fn wait_selected(cx: &mut TestAppContext, env: &Env, id: &str) {
    let id = id.to_string();
    wait_until(cx, env.window, &id.clone(), |window, _| {
        window
            .try_find(id.clone())
            .is_some_and(|row| row.selected() == Some(true))
    });
}

// AC 43: History lists the pushes only when there are two
// GIVEN !482 with one version
// THEN History has no "Pushes" and no "Commits"
#[gpui_kit::test]
async fn one_push_shows_only_the_commits(cx: &mut TestAppContext) {
    let env = start(cx).await;
    open_loaded(cx, &env);
    show_history(cx, &env);

    assert!(!says(cx, env.window, "history", "Pushes"));
    assert!(!says(cx, env.window, "history", "Commits"));
    assert!(!has_element(cx, env.window, "push-1"));
}

// AC 43: the pushes stand above the commits
// GIVEN !482 with three versions
// THEN the rows are Pushes, Push 3, Push 2, Push 1, Commits and the commits
// AND "new base" stands only on Push 3
// AND Push 2 shows "Jan 7", its tooltip is its time and the first 7 of its head
#[gpui_kit::test]
async fn the_pushes_stand_above_the_commits(cx: &mut TestAppContext) {
    let env = start(cx).await;
    open_at(cx, &env, 3);
    show_pushes(cx, &env, 3);

    let history = texts_in(cx, env.window, "history");
    let heading = |name: &str| {
        history
            .iter()
            .find(|(text, _)| text == name)
            .map(|(_, top)| *top)
            .unwrap_or_else(|| panic!("no {name}: {history:?}"))
    };
    let (pushes, commits_heading) = (heading("Pushes"), heading("Commits"));
    let tops: Vec<Pixels> = [3, 2, 1]
        .map(|number| top_of_element(cx, env.window, format!("push-{number}")))
        .to_vec();
    let newest = format!("commit-{}", commits(&env)[0].0);
    let newest = top_of_element(cx, env.window, newest);
    let order = [pushes, tops[0], tops[1], tops[2], commits_heading, newest];
    assert!(order.windows(2).all(|pair| pair[0] < pair[1]), "{order:?}");

    for number in [1, 2, 3] {
        let row = format!("push-{number}");
        assert!(says(cx, env.window, &row, &format!("Push {number}")));
        assert_eq!(says(cx, env.window, &row, "new base"), number == 3, "{row}");
    }
    assert!(says(cx, env.window, "push-2", "Jan 7"));

    hover(cx, env.window, "push-2".into());
    let tooltip = format!("2026-01-07 14:05, {}", &env.origin.next_head[..7]);
    wait_text(cx, env.window, &tooltip);
}

// AC 44: checking two pushes compares them
// GIVEN !482 at version 3
// WHEN push 1 is checked
// THEN it is checked and the diff is the same review
// WHEN push 3 is checked
// THEN both are checked, no commit is, and later.txt isn't in the files
// AND the status bar has "Push 1 to push 3, rebase-only changes hidden"
// AC 45: a third push takes the older one's place
// WHEN push 2 is checked
// THEN 2 and 3 are checked, 1 isn't
// WHEN push 3 is unchecked
// THEN only 2 is checked, all commits are, and the note is gone
// WHEN !471 is opened and !482 again
// THEN no push is checked
#[gpui_kit::test]
async fn checking_pushes_compares_two(cx: &mut TestAppContext) {
    let env = start(cx).await;
    open_at(cx, &env, 3);
    show_pushes(cx, &env, 3);
    let review_id = review_of(&(env.state)()).review_id;
    let mr = review_of(&(env.state)()).history.clone();

    check_push(cx, &env, 1);

    assert_eq!(pushes_checked(cx, &env, 3), [true, false, false]);
    assert_eq!(review_of(&(env.state)()).review_id, review_id);
    assert_eq!(review_of(&(env.state)()).target, mr);

    check_push(cx, &env, 3);
    wait_compared(cx, &env, 1, 3);
    wait_label(cx, env.window, HIDDEN_1_3);

    assert_eq!(pushes_checked(cx, &env, 3), [true, false, true]);
    let commit_boxes = checked(cx, &env);
    assert!(
        commit_boxes.iter().all(|(_, on)| *on == Some(false)),
        "{commit_boxes:?}"
    );
    assert!(!has_later(&env), "{:?}", paths(&env));

    check_push(cx, &env, 2);
    wait_compared(cx, &env, 2, 3);
    wait_label(
        cx,
        env.window,
        "Push 2 to push 3, rebase-only changes hidden",
    );
    assert_eq!(pushes_checked(cx, &env, 3), [false, true, true]);

    check_push(cx, &env, 3);
    wait_target(cx, &env, &mr);
    wait_no_label(
        cx,
        env.window,
        "Push 2 to push 3, rebase-only changes hidden",
    );
    assert_eq!(pushes_checked(cx, &env, 3), [false, true, false]);
    let commit_boxes = checked(cx, &env);
    assert!(
        commit_boxes.iter().all(|(_, on)| *on == Some(true)),
        "{commit_boxes:?}"
    );

    open_mr(cx, env.window, "!471");
    wait_state(cx, &env, "!471", |s| {
        matches!(review_of(s).history, Target::Mr { number: 471, .. }) && threads_loaded(s)
    });
    wait_ready(cx, &env);
    open_mr(cx, env.window, "!482");
    wait_state(cx, &env, "!482 again", |s| {
        matches!(review_of(s).history, Target::Mr { number: 482, .. }) && threads_loaded(s)
    });
    wait_ready(cx, &env);
    show_pushes(cx, &env, 3);

    assert_eq!(pushes_checked(cx, &env, 3), [false, false, false]);
}

// AC 46: the rebase changes can be shown and hidden again
// GIVEN 1 and 3 compared
// WHEN Push 3 is right-clicked and "Show rebase-only changes" chosen
// THEN later.txt is there and the note says the rebase changes are included
// AND the menu has "Hide rebase-only changes"
// AND the palette rows do the same
#[gpui_kit::test]
async fn rebase_changes_can_be_shown(cx: &mut TestAppContext) {
    let env = start(cx).await;
    open_at(cx, &env, 3);
    show_pushes(cx, &env, 3);
    compare_pushes(cx, &env, 1, 3);
    wait_label(cx, env.window, HIDDEN_1_3);

    right_click_push(cx, &env, 3);
    let rows = menu_rows(cx, env.window);
    assert!(rows.iter().any(|row| row == SHOW_REBASE), "{rows:?}");
    click_label(cx, env.window, SHOW_REBASE);

    wait_label(cx, env.window, INCLUDED_1_3);
    wait_state(cx, &env, "later.txt", |s| {
        compared(s, 1, 3)
            && review_of(s)
                .files
                .iter()
                .any(|file| &*file.new_path == "later.txt")
    });
    wait_ready(cx, &env);
    right_click_push(cx, &env, 3);
    let rows = menu_rows(cx, env.window);
    assert!(rows.iter().any(|row| row == HIDE_REBASE), "{rows:?}");
    assert!(!rows.iter().any(|row| row == SHOW_REBASE), "{rows:?}");
    press(cx, env.window, "escape");

    run_command(cx, env.window, HIDE_REBASE);
    wait_label(cx, env.window, HIDDEN_1_3);
    wait_state(cx, &env, "no later.txt", |s| {
        compared(s, 1, 3)
            && !review_of(s)
                .files
                .iter()
                .any(|file| &*file.new_path == "later.txt")
    });
    wait_ready(cx, &env);

    run_command(cx, env.window, SHOW_REBASE);
    wait_label(cx, env.window, INCLUDED_1_3);
    wait_state(cx, &env, "later.txt again", |s| {
        compared(s, 1, 3)
            && review_of(s)
                .files
                .iter()
                .any(|file| &*file.new_path == "later.txt")
    });
}

// AC 47: no rebase row where there is nothing else to show
// GIVEN !482 at version 4
// THEN neither the menu nor the palette has a rebase row while nothing is compared
// AND while 1 and 2 are
// AND after the conflict of 3 and 4
#[gpui_kit::test]
async fn no_rebase_row_without_hidden_changes(cx: &mut TestAppContext) {
    let env = start(cx).await;
    open_at(cx, &env, 4);
    show_pushes(cx, &env, 4);

    assert_no_rebase_row(cx, &env, 4);

    compare_pushes(cx, &env, 1, 2);
    wait_label(cx, env.window, "Push 1 to push 2");
    assert_no_rebase_row(cx, &env, 2);

    check_push(cx, &env, 3);
    wait_compared(cx, &env, 2, 3);
    check_push(cx, &env, 4);
    wait_compared(cx, &env, 3, 4);
    wait_label(cx, env.window, INCLUDED_3_4);
    assert_no_rebase_row(cx, &env, 4);
}

// AC 48: a conflict shows the plain diff and says why
// GIVEN 3 and 4 compared
// THEN src/token.rs is shown and the note says the rebase changes are included
// AND its tooltip is "Push 3 conflicts with the new base. Click to show all changes"
// WHEN it is clicked
// THEN all commits show
#[gpui_kit::test]
async fn a_conflict_is_said_in_the_note(cx: &mut TestAppContext) {
    let env = start(cx).await;
    open_at(cx, &env, 4);
    show_pushes(cx, &env, 4);
    let mr = review_of(&(env.state)()).history.clone();

    compare_pushes(cx, &env, 3, 4);
    wait_label(cx, env.window, INCLUDED_3_4);

    assert_eq!(paths(&env), ["src/token.rs"]);
    let tooltip = cx
        .update_window(env.window, |_, window, _| {
            window
                .find_by_label(INCLUDED_3_4)
                .description()
                .map(str::to_string)
        })
        .unwrap();
    assert_eq!(
        tooltip.as_deref(),
        Some("Push 3 conflicts with the new base. Click to show all changes")
    );

    click_label(cx, env.window, INCLUDED_3_4);

    wait_target(cx, &env, &mr);
    wait_no_label(cx, env.window, INCLUDED_3_4);
    let commit_boxes = checked(cx, &env);
    assert!(
        commit_boxes.iter().all(|(_, on)| *on == Some(true)),
        "{commit_boxes:?}"
    );
}

// AC 49: a push that only rebased is an empty page
// GIVEN a version 3 that is only a rebase of 2
// WHEN 2 and 3 are compared
// THEN "No changes between push 2 and push 3" shows with "Show all changes"
// WHEN it is clicked
// THEN the MR shows
#[gpui_kit::test]
async fn a_rebase_alone_shows_no_changes(cx: &mut TestAppContext) {
    let env = start_serving(cx, |origin| {
        let answer = origin.answer(TOKEN);
        let (third, rebased) = (origin.third_head.clone(), origin.rebase_only_head.clone());
        Box::new(move |request: &Request| {
            let mut reply = answer(request);
            if request.path.starts_with("/api/") {
                let body = String::from_utf8_lossy(&reply.body).replace(&third, &rebased);
                reply.body = body.into();
            }
            reply
        })
    })
    .await;
    open_at(cx, &env, 3);
    show_pushes(cx, &env, 3);
    let mr = review_of(&(env.state)()).history.clone();

    check_push(cx, &env, 2);
    check_push(cx, &env, 3);
    wait_state(cx, &env, "the comparison", |s| compared(s, 2, 3));

    let empty = "No changes between push 2 and push 3";
    wait_text(cx, env.window, empty);
    wait_label(cx, env.window, SHOW_ALL);
    click_label(cx, env.window, SHOW_ALL);

    wait_target(cx, &env, &mr);
    assert!(!paths(&env).is_empty());
}

// AC 50: the arrows pass over the headings, Space checks a push
// GIVEN !482 at version 3
// WHEN History gets the focus
// THEN Push 3 is highlighted
// AND Down three times is the first commit, Up from Push 3 the last
// AND Space on Push 1, then on Push 3, compares them
#[gpui_kit::test]
async fn the_keys_move_over_pushes_and_commits(cx: &mut TestAppContext) {
    let env = start(cx).await;
    open_at(cx, &env, 3);
    show_pushes(cx, &env, 3);
    let commits = commits(&env);
    let first = format!("commit-{}", commits[0].0);
    let last = format!("commit-{}", commits[commits.len() - 1].0);

    press(cx, env.window, "secondary-shift-e");
    wait_selected(cx, &env, "push-3");

    for _ in 0..3 {
        press(cx, env.window, "down");
    }
    wait_selected(cx, &env, &first);
    for _ in 0..3 {
        press(cx, env.window, "up");
    }
    wait_selected(cx, &env, "push-3");
    press(cx, env.window, "up");
    wait_selected(cx, &env, &last);

    for _ in 0..3 {
        press(cx, env.window, "down");
    }
    wait_selected(cx, &env, "push-1");
    press(cx, env.window, "space");
    assert_eq!(pushes_checked(cx, &env, 3), [true, false, false]);
    for _ in 0..2 {
        press(cx, env.window, "up");
    }
    wait_selected(cx, &env, "push-3");
    press(cx, env.window, "space");

    wait_compared(cx, &env, 1, 3);
}

// AC 51: a failed list of pushes can be retried
// GIVEN the versions answered 503
// THEN a row "Couldn't load the pushes: HOST answered with error 503" with "Retry" shows
// WHEN the server recovers and "Retry" is clicked
// THEN the pushes are there
#[gpui_kit::test]
async fn failed_pushes_can_be_retried(cx: &mut TestAppContext) {
    let failing = Arc::new(AtomicBool::new(true));
    let fails = failing.clone();
    let env = start_serving(cx, move |origin| {
        let answer = origin.answer(TOKEN);
        Box::new(move |request: &Request| {
            let mut reply = answer(request);
            if fails.load(Ordering::SeqCst) && request.path.contains("/versions") {
                reply.status = 503;
            }
            reply
        })
    })
    .await;
    open_at(cx, &env, 2);
    click(cx, env.window, "sidebar-tab-history");
    wait_element(cx, env.window, "pushes-failed");

    let host = env.server.url.trim_start_matches("http://");
    let text = format!("Couldn't load the pushes: {host} answered with error 503");
    assert!(says(cx, env.window, "pushes-failed", &text));

    failing.store(false, Ordering::SeqCst);
    click_label(cx, env.window, "Retry");

    wait_element(cx, env.window, "push-2");
    assert!(has_element(cx, env.window, "push-1"));
    assert!(!has_element(cx, env.window, "pushes-failed"));
}

// AC 52: the pushes since the review have a dot
// GIVEN a submit at version 1, then version 3
// THEN "new-push-2" and "new-push-3" exist, "new-push-1" doesn't
#[gpui_kit::test]
async fn pushes_since_the_review_have_a_dot(cx: &mut TestAppContext) {
    let env = start(cx).await;
    submit_at_one(cx, &env);
    push_and_refresh(cx, &env, 2, &env.origin.third_head);
    show_pushes(cx, &env, 3);
    wait_element(cx, env.window, "new-push-3");

    assert!(has_element(cx, env.window, "new-push-2"));
    assert!(!has_element(cx, env.window, "new-push-1"));
}

// AC 53: comparing keeps the open comment and blocks Comment now
// GIVEN an open comment box with "Why?"
// WHEN two pushes are compared
// THEN "Why?" is a draft
// AND a new comment on a line has "Check all commits to comment now" on "Comment now"
#[gpui_kit::test]
async fn comparing_keeps_the_open_comment(cx: &mut TestAppContext) {
    let env = start(cx).await;
    open_at(cx, &env, 2);
    comment_box(cx, &env);
    assert!(!kept(&(env.state)()));
    show_pushes(cx, &env, 2);

    compare_pushes(cx, &env, 1, 2);
    wait_state(cx, &env, "the kept comment", kept);

    press(cx, env.window, "]");
    wait_label(cx, env.window, "Select Modified line 2");
    let at = cx
        .update_window(env.window, |_, window, _| {
            window.find_all_by_label("Select Modified line 2")[0]
                .bounds()
                .center()
        })
        .unwrap();
    press_button(cx, env.window, at, MouseButton::Left);
    press(cx, env.window, "c");
    input(cx, env.window, "More?");
    wait_label(cx, env.window, "Comment now");

    let reason = cx
        .update_window(env.window, |_, window, _| {
            window
                .find_by_label("Comment now")
                .description()
                .map(str::to_string)
        })
        .unwrap();
    assert_eq!(reason.as_deref(), Some("Check all commits to comment now"));
}

// AC 54: threads stand on the lines of the newer push if it is the MR's head
// GIVEN thread 3 and versions 1 and 2, the MR at 2
// WHEN they are compared
// THEN the thread stands on new line 3 of src/token.rs
#[gpui_kit::test]
async fn a_thread_stands_on_its_line_between_pushes(cx: &mut TestAppContext) {
    let env = start(cx).await;
    open_at(cx, &env, 2);
    show_pushes(cx, &env, 2);
    compare_pushes(cx, &env, 1, 2);

    press(cx, env.window, "]");
    let asked = "Should this retry more than once?";
    wait_label(cx, env.window, "Select Modified line 4");
    wait_until(cx, env.window, "thread 3 under line 3", |window, _| {
        let third = window.find_all_by_label("Select Modified line 3");
        let fourth = window.find_all_by_label("Select Modified line 4");
        let body = window.find("review-body").bounds();
        let (Some(third), Some(fourth)) = (third.first(), fourth.first()) else {
            return false;
        };
        texts(window).iter().any(|shown| {
            shown.visible()
                && shown.text() == asked
                && body.contains(&shown.bounds().center())
                && shown.bounds().top() >= third.bounds().bottom() - TOLERANCE
                && shown.bounds().top() < fourth.bounds().top()
        })
    });
}

// AC 55: the comparison is named after its pushes, the picker keeps the MR
// GIVEN 1 and 3 compared
// THEN target_label is "push 1 to push 3"
// AND the target picker reads "!482 Fix token refresh race"
#[gpui_kit::test]
async fn a_comparison_keeps_the_mr_as_title(cx: &mut TestAppContext) {
    let env = start(cx).await;
    open_at(cx, &env, 3);
    show_pushes(cx, &env, 3);
    compare_pushes(cx, &env, 1, 3);
    wait_label(cx, env.window, HIDDEN_1_3);

    let target = review_of(&(env.state)()).target.clone();
    assert_eq!(target_label(&target), "push 1 to push 3");
    assert_eq!(
        label(cx, env.window, "target-picker".into()).as_deref(),
        Some("!482 Fix token refresh race")
    );
}
