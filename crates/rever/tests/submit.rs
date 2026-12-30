#![cfg(unix)]
#![allow(clippy::disallowed_methods, clippy::disallowed_types)]

use std::fs;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use gpui_kit::base::test_support::texts;
use gpui_kit::component::diff::{DiffLinePosition, DiffSide};
use gpui_kit::test::{ElementSnapshot, TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Bounds, ElementId, Entity, Focusable, FutureExt as _,
    Modifiers, MouseButton, Pixels, PlatformInput, Point, Role, ScrollDelta, ScrollEvent,
    ScrollSource, Size, TestAppContext, TouchPhase, Window, point, px, size,
};
use rever::drafts::place_drafts;
use rever::review_pane::{Cursor, ReviewPane};
use rever::submit::{done_text, listed};
use rever::targets::active_review;
use rever::workspace::{Workspace, apply_settings, bind_keys};
use rever_core::{
    Anchor, Core, CoreConfig, DiffRefs, DraftInput, Forge, JobId, LineRef, LineSide, Load,
    ProjectLoad, Review, Settings, Source, State, Target, UiMsg, Verdict,
};
use rever_testkit::{Answer, FakeGitLab, MrOrigin, Request, build_mr_origin, own_git};
use rever_ui::Metrics;
use tempfile::TempDir;

const TIMEOUT: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(10);
const TOKEN: &str = "glpat-e17-secret";
const GITHUB_TOKEN: &str = "ghp_e29secret";
const NEWEST_NOTE: u64 = 1136;
const TOLERANCE: Pixels = px(1.);
const POPOVER_PADDING: Pixels = px(16.);
const TALL_WINDOW: Size<Pixels> = size(px(1280.), px(2000.));
const SMALL_WINDOW: Size<Pixels> = size(px(800.), px(500.));
const LONG_LIST: usize = 30;
const SUMMARY_LINES: usize = 10;
const FAILURE_CHARS: usize = 200;
const SCROLL_STEP: Pixels = px(60.);
const MAX_SCROLLS: usize = 200;
const MAX_TABS: usize = 40;

const METRICS: Metrics = Metrics {
    title_bar: px(34.),
    status_bar: px(30.),
    panel_head: px(32.),
    control: px(28.),
    window_control_width: px(46.),
    window_min: size(px(800.), px(500.)),
    window_initial: size(px(1280.), px(1080.)),
};

type ReadState = Box<dyn Fn() -> Arc<State>>;

struct Env {
    dir: TempDir,
    origin: MrOrigin,
    server: FakeGitLab,
    host: String,
    window: AnyWindowHandle,
    workspace: Entity<Workspace>,
    state: ReadState,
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

fn fixture_server(origin: &MrOrigin) -> FakeGitLab {
    FakeGitLab::start(origin.answer(TOKEN))
}

fn serving(
    own: impl Fn(&Request) -> Option<Answer> + Send + Sync + 'static,
) -> impl FnOnce(&MrOrigin) -> FakeGitLab {
    move |origin: &MrOrigin| {
        let answer = origin.answer(TOKEN);
        FakeGitLab::start(move |request| own(request).unwrap_or_else(|| answer(request)))
    }
}

fn holding(
    method: &'static str,
    path: &'static str,
    hold: Receiver<()>,
) -> impl FnOnce(&MrOrigin) -> FakeGitLab {
    let hold = Mutex::new(hold);
    serving(move |request| {
        if request.method == method && request.path.contains(path) {
            let _ = hold.lock().unwrap().recv();
        }
        None
    })
}

fn uploads(request: &Request) -> bool {
    request.method == "POST" && request.path.ends_with("/merge_requests/482/draft_notes")
}

fn rate_limited() -> Answer {
    Answer {
        status: 429,
        headers: vec![("Retry-After".into(), "30".into())],
        body: br#"{"message":"429 Too Many Requests"}"#.to_vec(),
    }
}

async fn launch(
    cx: &mut TestAppContext,
    root: &Path,
    repo: &Path,
) -> (AnyWindowHandle, Entity<Workspace>, ReadState) {
    let config = CoreConfig {
        config_dir: root.join("config"),
        state_dir: root.join("state"),
        search_path: Some(root.join("bin").into()),
        home_dir: None,
        visual: None,
        editor: None,
        keyring: None,
        ssh: rever_core::SshConfig::default(),
    };
    let core = Core::start(config).unwrap();
    core.send(UiMsg::OpenProject(Source::Local {
        path: repo.to_path_buf(),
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
    let state: ReadState = Box::new(move || receiver.borrow().clone());

    (window, workspace, state)
}

async fn start(cx: &mut TestAppContext, serve: impl FnOnce(&MrOrigin) -> FakeGitLab) -> Env {
    start_account(cx, ("", TOKEN), serve).await
}

fn github_server(origin: &MrOrigin) -> FakeGitLab {
    FakeGitLab::start(origin.github_answer(GITHUB_TOKEN))
}

async fn start_github(cx: &mut TestAppContext, serve: impl FnOnce(&MrOrigin) -> FakeGitLab) -> Env {
    start_account(cx, ("forge = \"github\"\n", GITHUB_TOKEN), serve).await
}

// the account's extra settings line and its stored token
async fn start_account(
    cx: &mut TestAppContext,
    (forge, token): (&str, &str),
    serve: impl FnOnce(&MrOrigin) -> FakeGitLab,
) -> Env {
    init_app(cx);
    let dir = TempDir::new().unwrap();
    let origin = build_mr_origin(dir.path());
    let server = serve(&origin);
    let url = server.url.clone();
    origin.set_origin(&format!("{url}/acme/api.git"));
    let host = url.trim_start_matches("http://").to_string();

    own_git(&dir.path().join("bin"));
    fs::create_dir_all(dir.path().join("config")).unwrap();
    fs::write(
        dir.path().join("config/settings.toml"),
        format!("[[accounts]]\nurl = \"{url}\"\n{forge}"),
    )
    .unwrap();
    fs::create_dir_all(dir.path().join("state")).unwrap();
    fs::write(
        dir.path().join("state/tokens.json"),
        format!(r#"{{"{url}":"{token}"}}"#),
    )
    .unwrap();

    let (window, workspace, state) = launch(cx, dir.path(), &origin.repo).await;
    Env {
        dir,
        origin,
        server,
        host,
        window,
        workspace,
        state,
    }
}

async fn restart(cx: &mut TestAppContext, env: Env, between: impl FnOnce(&Path)) -> Env {
    let Env {
        dir,
        origin,
        server,
        host,
        window,
        workspace,
        state,
    } = env;
    drop((workspace, state));
    cx.update_window(window, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
    fs::OpenOptions::new()
        .write(true)
        .open(dir.path().join("state/rever.lock"))
        .unwrap()
        .lock()
        .unwrap();
    between(&dir.path().join("state"));

    let (window, workspace, state) = launch(cx, dir.path(), &origin.repo).await;
    Env {
        dir,
        origin,
        server,
        host,
        window,
        workspace,
        state,
    }
}

fn json_files(folder: &Path) -> Vec<PathBuf> {
    fs::read_dir(folder)
        .unwrap()
        .flatten()
        .flat_map(|entry| {
            let path = entry.path();
            if path.is_dir() {
                json_files(&path)
            } else if path
                .extension()
                .is_some_and(|extension| extension == "json")
            {
                vec![path]
            } else {
                Vec::new()
            }
        })
        .collect()
}

fn on_disk(folder: &Path, text: &str) -> bool {
    json_files(folder)
        .iter()
        .any(|path| fs::read_to_string(path).is_ok_and(|content| content.contains(text)))
}

fn store_as_sent(folder: &Path, body: &str) {
    let field = format!(r#""body":"{body}""#);
    let mut marked = 0;
    for path in json_files(folder) {
        let content = fs::read_to_string(&path).unwrap();
        if content.contains(&field) {
            let with_mark = format!(r#"{field},"sent":{NEWEST_NOTE}"#);
            fs::write(&path, content.replace(&field, &with_mark)).unwrap();
            marked += 1;
        }
    }
    assert_eq!(marked, 1);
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

fn keystrokes(cx: &mut TestAppContext, window: AnyWindowHandle, keys: &str) {
    cx.simulate_keystrokes(window, keys);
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

fn click_point(cx: &mut TestAppContext, window: AnyWindowHandle, at: Point<Pixels>) {
    cx.update_window(window, |_, window, cx| {
        window.pointer_move(at, None, cx);
        window.pointer_down(at, MouseButton::Left, cx);
        window.pointer_up(at, MouseButton::Left, cx);
    })
    .unwrap();
    settle(cx, window);
}

fn has_element(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<ElementId>) -> bool {
    cx.update_window(window, |_, window, _| window.try_find(id).is_some())
        .unwrap()
}

fn label(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> Option<String> {
    cx.update_window(window, |_, window, _| {
        window
            .try_find(id)
            .and_then(|element| element.label().map(str::to_string))
    })
    .unwrap()
}

fn has_label(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str) -> bool {
    cx.update_window(window, |_, window, _| {
        !window.find_all_by_label(label).is_empty()
    })
    .unwrap()
}

fn label_center(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str) -> Point<Pixels> {
    cx.update_window(window, |_, window, _| {
        window.find_by_label(label).bounds().center()
    })
    .unwrap()
}

fn shows(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) -> bool {
    cx.update_window(window, |_, window, _| {
        texts(window)
            .iter()
            .any(|shown| shown.visible() && shown.text() == text)
    })
    .unwrap()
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

fn cursor(cx: &TestAppContext, env: &Env) -> Option<Cursor> {
    let pane = pane(cx, env);
    cx.read(|cx| pane.read(cx).cursor().cloned())
}

fn on_new_line(path: &'static str, line: usize) -> Option<Cursor> {
    Some(Cursor::Line(DiffLinePosition::new(
        path,
        DiffSide::Modified,
        line,
    )))
}

fn diff_focused(cx: &mut TestAppContext, env: &Env) -> bool {
    let pane = pane(cx, env);
    let diff = cx.read(|cx| pane.read(cx).diff().clone());
    cx.update_window(env.window, |_, window, cx| {
        diff.focus_handle(cx).is_focused(window)
    })
    .unwrap()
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
    click_point(cx, window, at);
}

fn threads_loaded(state: &State) -> bool {
    active_review(state).is_some_and(|review| {
        matches!(review.target, Target::Mr { .. })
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
    open_as(cx, env, "!482");
}

fn open_as(cx: &mut TestAppContext, env: &Env, query: &str) {
    open_mr(cx, env.window, query);
    wait_state(cx, env, "the MR with its comments", threads_loaded);
    wait_ready(cx, env);
}

fn narrow_to_token(cx: &mut TestAppContext, env: &Env) {
    click(cx, env.window, "sidebar-tab-history");
    click(cx, env.window, format!("check-{}", env.origin.head));
    wait_state(cx, env, "the commit of src/token.rs", |s| {
        active_review(s).is_some_and(|review| {
            review.target != review.history
                && review.load == Load::Ready
                && review
                    .files
                    .iter()
                    .all(|file| &*file.new_path == "src/token.rs")
        })
    });
    wait_ready(cx, env);
}

fn review_of(state: &State) -> Arc<Review> {
    active_review(state).expect("a review").clone()
}

fn bodies(state: &State) -> Vec<String> {
    active_review(state)
        .map(|review| {
            review
                .drafts
                .iter()
                .map(|draft| draft.body.to_string())
                .collect()
        })
        .unwrap_or_default()
}

fn draft_id(state: &State, body: &str) -> u64 {
    review_of(state)
        .drafts
        .iter()
        .find(|draft| &*draft.body == body)
        .expect("the draft")
        .draft_id
        .0
}

fn mark_of(state: &State, body: &str) -> Option<u64> {
    review_of(state)
        .drafts
        .iter()
        .find(|draft| &*draft.body == body)
        .expect("the draft")
        .sent
}

fn notes_with(state: &State, body: &str) -> usize {
    review_of(state).threads.found.as_ref().map_or(0, |found| {
        found
            .threads
            .iter()
            .flat_map(|thread| &thread.notes)
            .filter(|note| &*note.body == body)
            .count()
    })
}

fn new_line(path: &str, line: u32) -> Anchor {
    let line = LineRef {
        side: LineSide::New,
        line,
    };
    Anchor::Line {
        path: path.into(),
        start: line,
        end: line,
    }
}

fn save(
    cx: &mut TestAppContext,
    env: &Env,
    anchor: Anchor,
    quote: &str,
    body: &str,
    at: Option<DiffRefs>,
) {
    let review_id = review_of(&(env.state)()).review_id;
    let draft = DraftInput {
        draft_id: None,
        anchor,
        quote: quote.into(),
        body: body.into(),
        at,
    };
    send(cx, env, UiMsg::SaveDraft(review_id, draft));
    wait_state(cx, env, body, |s| {
        bodies(s).iter().any(|saved| saved == body)
    });
}

fn save_on_token(cx: &mut TestAppContext, env: &Env, body: &str) {
    let anchor = new_line("src/token.rs", 2);
    save(cx, env, anchor, "+    retry();", body, None);
}

fn save_general(cx: &mut TestAppContext, env: &Env, body: &str) {
    save(cx, env, Anchor::General, "", body, None);
}

fn save_outdated(cx: &mut TestAppContext, env: &Env, body: &str) {
    let refs = review_of(&(env.state)()).diff_refs.clone().unwrap();
    let old = DiffRefs {
        head_sha: "f".repeat(40).into(),
        ..refs
    };
    let anchor = new_line("src/gone.rs", 1);
    save(cx, env, anchor, "+x", body, Some(old));
    wait_state(cx, env, "the outdated mark", |s| {
        review_of(s)
            .drafts
            .iter()
            .any(|draft| draft.outdated && &*draft.body == body)
    });
}

fn submit_count(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<String> {
    cx.update_window(window, |_, window, _| {
        let button = window.find("submit-review").bounds();
        texts(window)
            .iter()
            .filter(|shown| shown.visible() && button.contains(&shown.bounds().center()))
            .filter(|shown| shown.text().parse::<usize>().is_ok())
            .map(|shown| shown.text().to_string())
            .collect()
    })
    .unwrap()
}

fn palette_labels(cx: &mut TestAppContext, window: AnyWindowHandle, query: &str) -> Vec<String> {
    keystrokes(cx, window, "secondary-shift-p");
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

fn summary(window: &Window) -> Option<String> {
    window
        .try_find_by_label("Summary")
        .map(|field| field.value().unwrap_or_default().to_string())
}

fn summary_says(cx: &mut TestAppContext, window: AnyWindowHandle) -> Option<String> {
    cx.update_window(window, |_, window, _| summary(window))
        .unwrap()
}

fn summary_focused(cx: &mut TestAppContext, window: AnyWindowHandle) -> bool {
    cx.update_window(window, |_, window, _| {
        window.find_by_label("Summary").focused() == Some(true)
    })
    .unwrap()
}

fn popover_open(cx: &mut TestAppContext, window: AnyWindowHandle) -> bool {
    summary_says(cx, window).is_some()
}

fn send_button(window: &Window) -> Option<ElementSnapshot> {
    let mut found = window.find_all_by_label("Submit review");
    if found.is_empty() {
        found = window.find_all_by_label("Submitting…");
    }
    (found.len() == 2).then(|| found.pop()).flatten()
}

fn popover(window: &Window) -> Option<(Vec<ElementId>, Bounds<Pixels>)> {
    let summary = window.try_find_by_label("Summary")?;
    let button = send_button(window)?;
    let shared = summary
        .path()
        .iter()
        .zip(button.path())
        .take_while(|(a, b)| a == b)
        .count();
    let top_left = point(
        summary.bounds().left() - POPOVER_PADDING,
        summary.bounds().top() - POPOVER_PADDING,
    );
    let bottom_right = point(
        summary.bounds().right() + POPOVER_PADDING,
        button.bounds().bottom() + POPOVER_PADDING,
    );

    Some((
        summary.path()[..shared].to_vec(),
        Bounds::from_corners(top_left, bottom_right),
    ))
}

fn popover_texts(window: &Window, text: &str) -> Vec<Bounds<Pixels>> {
    let Some((path, area)) = popover(window) else {
        return Vec::new();
    };
    let mut found: Vec<_> = texts(window)
        .iter()
        .filter(|shown| shown.visible() && shown.text() == text)
        .filter(|shown| shown.path().starts_with(&path) && area.contains(&shown.bounds().center()))
        .map(|shown| shown.bounds())
        .collect();
    found.sort_by_key(|bounds| bounds.top());
    found
}

fn in_popover(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) -> usize {
    cx.update_window(window, |_, window, _| popover_texts(window, text).len())
        .unwrap()
}

fn popover_text(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) -> Bounds<Pixels> {
    cx.update_window(window, |_, window, _| {
        popover_texts(window, text).first().copied()
    })
    .unwrap()
    .unwrap_or_else(|| panic!("{text:?} is not in the popover"))
}

fn popover_elements(window: &Window, label: &str) -> Vec<ElementSnapshot> {
    let Some((path, area)) = popover(window) else {
        return Vec::new();
    };
    window
        .find_all_by_label(label)
        .into_iter()
        .filter(|found| found.path().starts_with(&path) && area.contains(&found.bounds().center()))
        .collect()
}

fn popover_buttons(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    label: &str,
) -> Vec<Point<Pixels>> {
    cx.update_window(window, |_, window, _| {
        popover_elements(window, label)
            .iter()
            .map(|button| button.bounds().center())
            .collect()
    })
    .unwrap()
}

fn send_disabled(cx: &mut TestAppContext, window: AnyWindowHandle) -> bool {
    cx.update_window(window, |_, window, _| {
        send_button(window)
            .expect("the popover's button")
            .disabled()
            == Some(true)
    })
    .unwrap()
}

fn send_tooltip(cx: &mut TestAppContext, window: AnyWindowHandle) -> Option<String> {
    cx.update_window(window, |_, window, _| {
        send_button(window).and_then(|button| button.description().map(str::to_string))
    })
    .unwrap()
}

fn click_send(cx: &mut TestAppContext, window: AnyWindowHandle) {
    let at = cx
        .update_window(window, |_, window, _| {
            send_button(window)
                .expect("the popover's button")
                .bounds()
                .center()
        })
        .unwrap();
    click_point(cx, window, at);
}

fn tab_to(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    focused: impl Fn(&Window) -> bool,
    what: &str,
) {
    step_to(cx, window, "tab", focused, what);
}

fn step_to(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    key: &str,
    focused: impl Fn(&Window) -> bool,
    what: &str,
) {
    for _ in 0..MAX_TABS {
        press(cx, window, key);
        if cx
            .update_window(window, |_, window, _| focused(window))
            .unwrap()
        {
            return;
        }
    }
    panic!("{key} never reached {what}");
}

fn load_of(state: &State) -> Option<&Load> {
    state.submission.load.as_ref()
}

fn failed_check(state: &State) -> Option<String> {
    match load_of(state) {
        Some(Load::Failed(reason)) => Some(reason.to_string()),
        _ => None,
    }
}

fn checked(state: &State) -> bool {
    load_of(state) == Some(&Load::Ready) && threads_loaded(state)
}

fn open_popover(cx: &mut TestAppContext, env: &Env) {
    click(cx, env.window, "submit-review");
    let hidden = !(env.state)().hide_viewed;
    send(cx, env, UiMsg::HideViewed(hidden));
    wait_state(cx, env, "the popover's check", |s| s.hide_viewed == hidden);
}

fn open_checked(cx: &mut TestAppContext, env: &Env) {
    open_popover(cx, env);
    wait_state(cx, env, "the drafts on the server", checked);
    wait_until(cx, env.window, "the end of the check", |window, _| {
        !texts(window)
            .iter()
            .any(|shown| shown.text().starts_with("Checking "))
    });
}

fn wait_for_problem(cx: &mut TestAppContext, env: &Env) -> String {
    wait_state(cx, env, "the failed submit", |s| {
        s.submission.problem.is_some() && s.posts.is_empty()
    });
    let problem: String = (env.state)().submission.problem.as_deref().unwrap().into();
    wait_until(cx, env.window, "the reason", |window, _| {
        texts(window).iter().any(|shown| shown.text() == problem)
    });
    problem
}

// AC 40
// GIVEN !482 with two drafts
// THEN "submit-review" says "Submit review" and "2"
// AND there is no "export-review"
// AND the palette has "Submit review", not "Export review"
// GIVEN the uncommitted changes
// THEN it is the other way round
#[gpui_kit::test]
async fn a_merge_request_offers_submit_in_place_of_export(cx: &mut TestAppContext) {
    let env = start(cx, fixture_server).await;

    assert!(has_element(cx, env.window, "export-review"));
    assert!(!has_element(cx, env.window, "submit-review"));
    let local = palette_labels(cx, env.window, "review");
    assert!(local.iter().any(|row| row == "Export review"), "{local:?}");
    assert!(!local.iter().any(|row| row == "Submit review"), "{local:?}");

    open_loaded(cx, &env);
    save_on_token(cx, &env, "Why?");
    save_general(cx, &env, "Later");

    assert_eq!(
        label(cx, env.window, "submit-review").as_deref(),
        Some("Submit review")
    );
    assert_eq!(submit_count(cx, env.window), ["2"]);
    assert!(!has_element(cx, env.window, "export-review"));
    let mr = palette_labels(cx, env.window, "review");
    assert!(mr.iter().any(|row| row == "Submit review"), "{mr:?}");
    assert!(!mr.iter().any(|row| row == "Export review"), "{mr:?}");
}

// AC 41
// GIVEN !482 with a draft "Why?" on new 2 of src/token.rs
// WHEN "submit-review" is clicked
// THEN the summary has the focus
// AND the rows show "Why?" and "token.rs:2"
// WHEN Esc is pressed
// THEN the popover is gone and the diff has the focus
// WHEN it is opened again after "LGTM" was typed
// THEN "LGTM" is there
// AND also after a restart
#[gpui_kit::test]
async fn the_popover_takes_the_focus_and_keeps_the_summary(cx: &mut TestAppContext) {
    let env = start(cx, fixture_server).await;
    open_loaded(cx, &env);
    press(cx, env.window, "]");
    save_on_token(cx, &env, "Why?");
    assert!(diff_focused(cx, &env));

    open_popover(cx, &env);
    assert!(summary_focused(cx, env.window));
    assert_eq!(in_popover(cx, env.window, "Why?"), 1);
    assert_eq!(in_popover(cx, env.window, "token.rs:2"), 1);

    press(cx, env.window, "escape");
    assert!(!popover_open(cx, env.window));
    assert!(diff_focused(cx, &env));

    open_popover(cx, &env);
    input(cx, env.window, "LGTM");
    press(cx, env.window, "escape");
    open_popover(cx, &env);
    assert_eq!(summary_says(cx, env.window).as_deref(), Some("LGTM"));
    press(cx, env.window, "escape");
    wait_until(cx, env.window, "the summary on disk", |_, _| {
        on_disk(&env.dir.path().join("state"), "LGTM")
    });

    let env = restart(cx, env, |_| {}).await;
    open_loaded(cx, &env);
    open_popover(cx, &env);
    wait_until(cx, env.window, "the stored summary", |window, _| {
        summary(window).as_deref() == Some("LGTM")
    });
}

// AC 42
// GIVEN !482 on its Overview with a draft "Why?" on new 2 of src/token.rs
// WHEN its row is clicked in the popover
// THEN the popover is closed
// AND the cursor is on that line
#[gpui_kit::test]
async fn a_row_goes_to_its_line(cx: &mut TestAppContext) {
    let env = start(cx, fixture_server).await;
    open_loaded(cx, &env);
    save_on_token(cx, &env, "Why?");
    assert_ne!(cursor(cx, &env), on_new_line("src/token.rs", 2));

    open_checked(cx, &env);
    let row = popover_text(cx, env.window, "Why?").center();
    click_point(cx, env.window, row);

    assert!(!popover_open(cx, env.window));
    assert_eq!(cursor(cx, &env), on_new_line("src/token.rs", 2));
}

// AC 43
// GIVEN GET /user answers 403 with {"error":"insufficient_granular_scope"}
// WHEN the popover is opened
// THEN "The token lacks a permission: rever needs User: Read" shows
// AND the button is disabled
#[gpui_kit::test]
async fn a_check_without_a_user_says_so(cx: &mut TestAppContext) {
    let serve = serving(|request| {
        (request.path == "/api/v4/user").then(|| Answer {
            status: 403,
            headers: Vec::new(),
            body: br#"{"error":"insufficient_granular_scope"}"#.to_vec(),
        })
    });
    let env = start(cx, serve).await;
    open_loaded(cx, &env);
    save_general(cx, &env, "Why?");

    open_popover(cx, &env);
    wait_state(cx, &env, "the failed check", |s| failed_check(s).is_some());

    let reason = "The token lacks a permission: rever needs User: Read";
    assert_eq!(failed_check(&(env.state)()).as_deref(), Some(reason));
    wait_until(cx, env.window, "the reason", |window, _| {
        popover_texts(window, reason).len() == 1
    });
    assert_eq!(in_popover(cx, env.window, reason), 1);
    assert!(send_disabled(cx, env.window));
}

// AC 43
// GIVEN a held check
// THEN "Checking HOST…" shows
// AND the button is disabled
#[gpui_kit::test]
async fn a_running_check_disables_the_button(cx: &mut TestAppContext) {
    let (release, hold) = std::sync::mpsc::channel();
    let env = start(cx, holding("GET", "/482/draft_notes", hold)).await;
    open_loaded(cx, &env);
    save_general(cx, &env, "Why?");

    open_popover(cx, &env);

    let checking = format!("Checking {}…", env.host);
    assert_eq!(in_popover(cx, env.window, &checking), 1);
    assert!(send_disabled(cx, env.window));

    drop(release);
    wait_state(cx, &env, "the drafts on the server", checked);
}

// AC 43
// GIVEN a stopped server
// WHEN the popover is opened
// THEN the reason and "Retry" show
// AND the button is disabled
// WHEN the server is back and "Retry" is pressed with Enter
// THEN the summary has the focus
// AND the button gets enabled
// AND Esc closes the popover
#[gpui_kit::test]
async fn an_unreachable_server_offers_retry(cx: &mut TestAppContext) {
    let mut env = start(cx, fixture_server).await;
    open_loaded(cx, &env);
    save_general(cx, &env, "Why?");
    env.server.stop();

    open_popover(cx, &env);
    wait_state(cx, &env, "the failed check", |s| {
        failed_check(s).is_some()
            && active_review(s).is_some_and(|review| matches!(review.threads.load, Load::Failed(_)))
    });

    let reason = failed_check(&(env.state)()).unwrap();
    wait_until(cx, env.window, "the reason", |window, _| {
        popover_texts(window, &reason).len() == 1
    });
    assert_eq!(in_popover(cx, env.window, &reason), 1);
    assert_eq!(popover_buttons(cx, env.window, "Retry").len(), 1);
    assert!(send_disabled(cx, env.window));

    let port = env.server.url.rsplit(':').next().unwrap().parse().unwrap();
    env.server = FakeGitLab::start_on(port, false, env.origin.answer(TOKEN));
    tab_to(
        cx,
        env.window,
        |window| {
            popover_elements(window, "Retry")
                .first()
                .is_some_and(|retry| retry.focused() == Some(true))
        },
        "Retry",
    );
    press(cx, env.window, "enter");

    assert!(summary_focused(cx, env.window));
    wait_state(cx, &env, "the drafts on the server", checked);
    assert!(!send_disabled(cx, env.window));
    press(cx, env.window, "escape");
    assert!(!popover_open(cx, env.window));
}

// AC 44
// GIVEN nothing to send
// THEN the disabled button's tooltip is "Nothing to submit yet"
// WHEN a letter is typed
// THEN the button is enabled
// GIVEN a commit unchecked
// THEN the tooltip is "Check all commits to submit"
#[gpui_kit::test]
async fn the_disabled_button_says_why(cx: &mut TestAppContext) {
    let env = start(cx, fixture_server).await;
    open_loaded(cx, &env);

    open_checked(cx, &env);
    assert!(send_disabled(cx, env.window));
    assert_eq!(
        send_tooltip(cx, env.window).as_deref(),
        Some("Nothing to submit yet")
    );
    input(cx, env.window, "L");
    assert!(!send_disabled(cx, env.window));
    press(cx, env.window, "escape");

    narrow_to_token(cx, &env);
    open_popover(cx, &env);
    assert!(send_disabled(cx, env.window));
    assert_eq!(
        send_tooltip(cx, env.window).as_deref(),
        Some("Check all commits to submit")
    );
}

// AC 45
// GIVEN a browser draft and a draft of rever's
// WHEN the popover is checked
// THEN "Your drafts on HOST are posted too" stands above the browser draft
// AND the browser draft above rever's own
#[gpui_kit::test]
async fn browser_drafts_are_listed_first(cx: &mut TestAppContext) {
    let env = start(cx, fixture_server).await;
    env.origin.draft("From the browser");
    open_loaded(cx, &env);
    save_general(cx, &env, "Why?");

    open_checked(cx, &env);

    let heading = format!("Your drafts on {} are posted too", env.host);
    let heading = popover_text(cx, env.window, &heading);
    let browser = popover_text(cx, env.window, "From the browser");
    let own = popover_text(cx, env.window, "Why?");
    assert!(heading.top() < browser.top(), "{heading:?} {browser:?}");
    assert!(browser.top() < own.top(), "{browser:?} {own:?}");
}

async fn submit_while_held(cx: &mut TestAppContext, by_keys: bool) {
    let (release, hold) = std::sync::mpsc::channel();
    let env = start(cx, holding("POST", "/draft_notes/bulk_publish", hold)).await;
    open_loaded(cx, &env);
    press(cx, env.window, "]");
    save_on_token(cx, &env, "Why?");
    let press_button = |cx: &mut TestAppContext| {
        if by_keys {
            let focused = |window: &Window| {
                send_button(window).is_some_and(|button| button.focused() == Some(true))
            };
            tab_to(cx, env.window, focused, "Submit review");
            press(cx, env.window, "enter");
        } else {
            click_send(cx, env.window);
        }
    };
    let submitting = |cx: &mut TestAppContext| {
        assert_eq!(
            label(cx, env.window, "submit-review").as_deref(),
            Some("Submitting…")
        );
        let buttons = cx
            .update_window(env.window, |_, window, _| {
                window.find_all_by_label("Submitting…").len()
            })
            .unwrap();
        assert_eq!(buttons, 2);
        assert_eq!(in_popover(cx, env.window, "Why?"), 1);
        assert_eq!(in_popover(cx, env.window, "LGTM"), 1);
        assert!(popover_buttons(cx, env.window, "Delete").is_empty());
        assert_eq!(summary_says(cx, env.window).as_deref(), Some(""));
    };

    open_checked(cx, &env);
    input(cx, env.window, "LGTM");
    press_button(cx);
    wait_until(cx, env.window, "the publish", |_, _| {
        env.server
            .requests()
            .iter()
            .any(|request| request.path.ends_with("/draft_notes/bulk_publish"))
    });

    submitting(cx);
    assert!(shows(cx, env.window, "Posting…"));
    let draft = draft_id(&(env.state)(), "Why?");
    assert!(!has_element(cx, env.window, ("edit-draft", draft)));

    let requests = env.server.requests().len();
    press(cx, env.window, "escape");
    assert!(!popover_open(cx, env.window));
    open_popover(cx, &env);
    submitting(cx);
    assert_eq!(load_of(&(env.state)()), Some(&Load::Ready));
    assert_eq!(env.server.requests().len(), requests);

    drop(release);
    wait_status(cx, env.window, "Commented on !482, 2 comments posted");
    assert!(!popover_open(cx, env.window));
    assert!(diff_focused(cx, &env));

    save_general(cx, &env, "Again?");
    open_checked(cx, &env);
    press_button(cx);
    wait_status(cx, env.window, "Commented on !482, 1 comment posted");
    assert_eq!(notes_with(&(env.state)(), "LGTM"), 1);
}

// AC 46
// GIVEN a held publish, one draft and "LGTM" typed
// WHEN the button is clicked with the mouse
// THEN "Submitting…" is in the title bar and the popover
// AND the rows "Why?" and "LGTM" are there without "Delete"
// AND the summary box is empty
// AND "Posting…" is at the draft, without "Edit"
// AND closing and opening shows the same and sends no request
// WHEN released
// THEN the popover is closed, the diff has the focus
// AND the status bar says "Commented on !482, 2 comments posted"
// WHEN another draft is written and submitted
// THEN "LGTM" is on GitLab once
#[gpui_kit::test]
async fn a_click_submits_the_review(cx: &mut TestAppContext) {
    submit_while_held(cx, false).await;
}

// AC 46
// GIVEN a held publish, one draft and "LGTM" typed
// WHEN the button is reached with Tab and pressed with Enter
// THEN the same goes as for the click
#[gpui_kit::test]
async fn the_keyboard_submits_the_review(cx: &mut TestAppContext) {
    submit_while_held(cx, true).await;
}

// AC 47
// GIVEN a refused submit with the summary "LGTM"
// THEN the popover is open with the reason
// AND "LGTM" is a row with "Overview"
// AND the summary box is empty
// AND the button is enabled
// WHEN it is pressed again and accepted
// THEN the popover is closed
// AND the status bar says "Commented on !482, 2 comments posted"
// AND "LGTM" is on GitLab once
#[gpui_kit::test]
async fn a_refused_submit_keeps_the_summary_as_a_draft(cx: &mut TestAppContext) {
    let refused = AtomicBool::new(false);
    let serve = serving(move |request| {
        (uploads(request) && !refused.swap(true, Ordering::SeqCst)).then(rate_limited)
    });
    let env = start(cx, serve).await;
    open_loaded(cx, &env);
    press(cx, env.window, "]");
    save_on_token(cx, &env, "Why?");

    open_checked(cx, &env);
    input(cx, env.window, "LGTM");
    click_send(cx, env.window);
    let problem = wait_for_problem(cx, &env);

    let reason = format!(
        "{} rate limit: try again in 30 s. Nothing was posted yet",
        env.host
    );
    assert_eq!(problem, reason);
    assert!(popover_open(cx, env.window));
    wait_until(cx, env.window, "the reason", |window, _| {
        popover_texts(window, &reason).len() == 1
    });
    assert_eq!(in_popover(cx, env.window, &reason), 1);
    // Added after the live run: the summary's row is the first, or it seems lost
    let summary = popover_text(cx, env.window, "LGTM");
    assert!(summary.bottom() <= popover_text(cx, env.window, "Why?").top());
    assert_eq!(in_popover(cx, env.window, "LGTM"), 1);
    assert_eq!(in_popover(cx, env.window, "Overview"), 1);
    assert_eq!(summary_says(cx, env.window).as_deref(), Some(""));
    assert!(!send_disabled(cx, env.window));

    click_send(cx, env.window);
    wait_status(cx, env.window, "Commented on !482, 2 comments posted");

    assert!(!popover_open(cx, env.window));
    assert_eq!(notes_with(&(env.state)(), "LGTM"), 1);
}

// AC 46a
// GIVEN "LGTM" typed
// WHEN the button is clicked and the popover closed at once
// THEN "LGTM" is on GitLab once, and neither the summary box nor the review keeps it
#[gpui_kit::test]
async fn closing_right_after_the_press_brings_no_summary_back(cx: &mut TestAppContext) {
    let env = start(cx, fixture_server).await;
    open_loaded(cx, &env);
    open_checked(cx, &env);
    input(cx, env.window, "LGTM");

    // in one update: no answer of the core comes between the press and the closing
    cx.update_window(env.window, |_, window, cx| {
        let at = send_button(window).expect("the button").bounds().center();
        window.pointer_move(at, None, cx);
        window.pointer_down(at, MouseButton::Left, cx);
        window.pointer_up(at, MouseButton::Left, cx);
        window.press("escape", cx);
    })
    .unwrap();
    settle(cx, env.window);
    wait_status(cx, env.window, "Commented on !482, 1 comment posted");

    assert_eq!(notes_with(&(env.state)(), "LGTM"), 1);
    let state = (env.state)();
    assert_eq!(&*active_review(&state).unwrap().message.text, "");
    open_checked(cx, &env);
    assert_eq!(summary_says(cx, env.window).as_deref(), Some(""));
}

// AC 48
// GIVEN !482 with the diff shown
// WHEN "Yes" is typed in the reply field of the thread 3… and Ctrl+Enter pressed
// THEN it is "Pending" in the thread, with no request and no reply field there
// WHEN the draft is deleted
// THEN the field is back
// GIVEN the same on the Overview with "Comment on the merge request"
// THEN the field stays
#[gpui_kit::test]
async fn ctrl_enter_in_a_reply_field_adds_to_the_review(cx: &mut TestAppContext) {
    let env = start(cx, fixture_server).await;
    open_loaded(cx, &env);
    cx.simulate_window_resize(env.window, TALL_WINDOW);
    settle(cx, env.window);
    press(cx, env.window, "]");
    let written = || {
        env.server
            .requests()
            .iter()
            .filter(|request| request.method != "GET")
            .count()
    };

    click(cx, env.window, ("reply", 1130u64));
    input(cx, env.window, "Yes");
    keystrokes(cx, env.window, "secondary-enter");
    wait_state(cx, &env, "the pending reply", |s| bodies(s) == ["Yes"]);

    let review = review_of(&(env.state)());
    assert_eq!(
        review.drafts[0].anchor,
        Anchor::Reply {
            thread_id: "3".repeat(40).into()
        }
    );
    assert!(shows(cx, env.window, "Pending"));
    assert!(!has_element(cx, env.window, ("reply", 1130u64)));
    assert_eq!(composer_says(cx, &env), None);
    assert_eq!(written(), 0);

    click(
        cx,
        env.window,
        ("delete-draft", review.drafts[0].draft_id.0),
    );
    wait_state(cx, &env, "no draft", |s| bodies(s).is_empty());
    assert!(has_element(cx, env.window, ("reply", 1130u64)));

    click(cx, env.window, "change-/overview");
    let field = label_center(cx, env.window, "Comment on the merge request");
    click_point(cx, env.window, field);
    input(cx, env.window, "Yes");
    keystrokes(cx, env.window, "secondary-enter");
    wait_state(cx, &env, "the pending comment", |s| bodies(s) == ["Yes"]);

    assert!(shows(cx, env.window, "Pending"));
    assert!(has_label(cx, env.window, "Comment on the merge request"));
    assert_eq!(written(), 0);

    let draft = draft_id(&(env.state)(), "Yes");
    click(cx, env.window, ("delete-draft", draft));
    wait_state(cx, &env, "no draft", |s| bodies(s).is_empty());
    assert!(has_label(cx, env.window, "Comment on the merge request"));
}

// AC 49
// GIVEN an edit that failed and an outdated draft
// THEN the count is 1
// AND only the outdated one is listed, with "Outdated"
#[gpui_kit::test]
async fn a_failed_edit_is_not_part_of_the_review(cx: &mut TestAppContext) {
    let serve = serving(|request| {
        (request.method == "PUT").then(|| Answer {
            status: 503,
            headers: Vec::new(),
            body: Vec::new(),
        })
    });
    let env = start(cx, serve).await;
    open_loaded(cx, &env);
    press(cx, env.window, "]");
    wait_until(cx, env.window, "the note's Edit", |window, _| {
        window.try_find(("edit-note", 1130u64)).is_some()
    });
    cx.update_window(env.window, |_, window, cx| {
        let edit = window.find(("edit-note", 1130u64)).bounds().center();
        window.pointer_move(edit, None, cx);
    })
    .unwrap();
    settle(cx, env.window);
    click(cx, env.window, ("edit-note", 1130u64));
    keystrokes(cx, env.window, "secondary-a");
    input(cx, env.window, "Twice?");
    keystrokes(cx, env.window, "secondary-enter");
    wait_state(cx, &env, "the failed edit", |s| {
        bodies(s) == ["Twice?"] && !s.notices.is_empty()
    });
    save_outdated(cx, &env, "Keep it?");

    assert_eq!(submit_count(cx, env.window), ["1"]);
    open_checked(cx, &env);
    assert_eq!(in_popover(cx, env.window, "Keep it?"), 1);
    assert_eq!(in_popover(cx, env.window, "Outdated"), 1);
    assert_eq!(in_popover(cx, env.window, "Twice?"), 0);
}

// AC 49a
// GIVEN a draft of a submit that ended with 429
// WHEN it is deleted in the diff and "Draft deleted" is clicked
// THEN it is back with sent: Some(1136)
// GIVEN a row with "Not in this diff" whose draft was stored with that sent
// WHEN it is deleted in the popover and "Draft deleted" is clicked
// THEN it is back with sent: Some(1136)
#[gpui_kit::test]
async fn undo_brings_the_mark_of_a_draft_back(cx: &mut TestAppContext) {
    let serve = serving(|request| uploads(request).then(rate_limited));
    let env = start(cx, serve).await;
    open_loaded(cx, &env);
    press(cx, env.window, "]");
    save_on_token(cx, &env, "Why?");
    open_checked(cx, &env);
    click_send(cx, env.window);
    wait_for_problem(cx, &env);
    press(cx, env.window, "escape");
    assert_eq!(mark_of(&(env.state)(), "Why?"), Some(NEWEST_NOTE));

    let draft = draft_id(&(env.state)(), "Why?");
    click(cx, env.window, ("delete-draft", draft));
    wait_state(cx, &env, "no draft", |s| bodies(s).is_empty());
    assert_eq!(
        label(cx, env.window, "undo-comment").as_deref(),
        Some("Draft deleted")
    );
    click(cx, env.window, "undo-comment");
    wait_state(cx, &env, "the draft again", |s| bodies(s) == ["Why?"]);
    assert_eq!(mark_of(&(env.state)(), "Why?"), Some(NEWEST_NOTE));

    let gone = new_line("src/gone.rs", 1);
    save(cx, &env, gone, "+x", "Lost", None);
    wait_until(cx, env.window, "the draft on disk", |_, _| {
        on_disk(&env.dir.path().join("state"), "Lost")
    });
    let env = restart(cx, env, |folder| store_as_sent(folder, "Lost")).await;
    open_loaded(cx, &env);
    wait_state(cx, &env, "the stored drafts", |s| bodies(s).len() == 2);
    open_checked(cx, &env);
    assert_eq!(in_popover(cx, env.window, "Not in this diff"), 1);

    let delete = popover_buttons(cx, env.window, "Delete");
    assert_eq!(delete.len(), 1);
    click_point(cx, env.window, delete[0]);
    wait_state(cx, &env, "the draft gone", |s| bodies(s) == ["Why?"]);
    press(cx, env.window, "escape");
    click(cx, env.window, "undo-comment");
    wait_state(cx, &env, "the draft again", |s| bodies(s).len() == 2);
    assert_eq!(mark_of(&(env.state)(), "Lost"), Some(NEWEST_NOTE));
}

// AC 50
// GIVEN two comments written with a commit unchecked, (a) in a file the whole MR doesn't show,
//       (b) on src/token.rs new 2 with a quote other than the MR's line
// WHEN all commits are checked
// THEN both are listed with "Not in this diff" and "Delete"
// AND they are not counted
// AND they are not sent
// AND while the diff loads, neither is called that
#[gpui_kit::test]
async fn comments_outside_the_diff_are_not_sent(cx: &mut TestAppContext) {
    let env = start(cx, fixture_server).await;
    open_loaded(cx, &env);
    narrow_to_token(cx, &env);
    let file = new_line("src/gone.rs", 1);
    save(cx, &env, file, "+x", "Lost file", None);
    let line = new_line("src/token.rs", 2);
    save(cx, &env, line, "+    wait();", "Lost line", None);

    click(cx, env.window, format!("check-{}", env.origin.head));
    wait_state(cx, &env, "all commits", |s| {
        active_review(s)
            .is_some_and(|review| review.target == review.history && review.load == Load::Ready)
    });
    wait_ready(cx, &env);
    save_on_token(cx, &env, "Why?");

    let mut loading = review_of(&(env.state)()).as_ref().clone();
    let placed = place_drafts(&loading.files, &loading.drafts);
    assert_eq!(listed(&loading, &placed, |_| false).gone.len(), 2);
    loading.load = Load::Loading { job_id: JobId(1) };
    loading.files = Arc::from([]);
    let placed = place_drafts(&loading.files, &loading.drafts);
    assert!(listed(&loading, &placed, |_| false).gone.is_empty());

    assert_eq!(submit_count(cx, env.window), ["1"]);
    open_checked(cx, &env);
    assert_eq!(in_popover(cx, env.window, "Lost file"), 1);
    assert_eq!(in_popover(cx, env.window, "Lost line"), 1);
    assert_eq!(in_popover(cx, env.window, "Not in this diff"), 2);
    assert_eq!(popover_buttons(cx, env.window, "Delete").len(), 2);

    click_send(cx, env.window);
    wait_status(cx, env.window, "Commented on !482, 1 comment posted");

    let state = (env.state)();
    assert_eq!(bodies(&state), ["Lost file", "Lost line"]);
    assert_eq!(notes_with(&state, "Lost file"), 0);
    assert_eq!(notes_with(&state, "Lost line"), 0);
    assert!(env.origin.draft_notes().is_empty());
}

// AC 51
// GIVEN a composer open on a listed draft "Why?" with changed text
// WHEN the review is submitted
// THEN the listed text is posted
// AND the changed one is still in the composer
#[gpui_kit::test]
async fn an_open_composer_keeps_its_changed_text(cx: &mut TestAppContext) {
    let env = start(cx, fixture_server).await;
    open_loaded(cx, &env);
    press(cx, env.window, "]");
    save_on_token(cx, &env, "Why?");
    let draft = draft_id(&(env.state)(), "Why?");
    click(cx, env.window, ("edit-draft", draft));
    input(cx, env.window, " Really?");
    assert_eq!(composer_says(cx, &env).as_deref(), Some("Why? Really?"));

    open_checked(cx, &env);
    assert_eq!(in_popover(cx, env.window, "Why?"), 1);
    click_send(cx, env.window);
    wait_status(cx, env.window, "Commented on !482, 1 comment posted");

    let state = (env.state)();
    assert_eq!(notes_with(&state, "Why?"), 1);
    assert_eq!(notes_with(&state, "Why? Really?"), 0);
    assert_eq!(composer_says(cx, &env).as_deref(), Some("Why? Really?"));
}

fn wheel(window: &mut Window, at: Point<Pixels>, down: Pixels, cx: &mut App) {
    let event = ScrollEvent {
        position: at,
        delta: ScrollDelta::Pixels(point(px(0.), -down)),
        modifiers: Modifiers::default(),
        touch_phase: TouchPhase::Moved,
        source: ScrollSource::Pointer,
    };
    window.dispatch_event(PlatformInput::Scroll(event), cx);
}

// AC 52
// GIVEN a window of 800 × 500, 30 drafts, a summary of 10 lines and a failure text of
//       200 characters
// THEN the popover's bottom and the button are inside the window
// AND the last row can be scrolled to
#[gpui_kit::test]
async fn a_full_popover_stays_in_a_small_window(cx: &mut TestAppContext) {
    let serve = serving(|request| {
        uploads(request).then(|| Answer {
            status: 400,
            headers: Vec::new(),
            body: format!(r#"{{"message":"{}"}}"#, "x".repeat(FAILURE_CHARS)).into_bytes(),
        })
    });
    let env = start(cx, serve).await;
    open_loaded(cx, &env);
    for number in 0..LONG_LIST {
        save_general(cx, &env, &format!("Draft {number}"));
    }
    cx.simulate_window_resize(env.window, SMALL_WINDOW);
    settle(cx, env.window);

    open_checked(cx, &env);
    click_send(cx, env.window);
    let problem = wait_for_problem(cx, &env);
    assert!(problem.chars().count() >= FAILURE_CHARS, "{problem}");
    let field = label_center(cx, env.window, "Summary");
    click_point(cx, env.window, field);
    for _ in 1..SUMMARY_LINES {
        input(cx, env.window, "line");
        keystrokes(cx, env.window, "enter");
    }
    input(cx, env.window, "line");
    assert_eq!(
        summary_says(cx, env.window).map(|text| text.lines().count()),
        Some(SUMMARY_LINES)
    );

    let (button, top) = cx
        .update_window(env.window, |_, window, _| {
            (
                send_button(window).expect("the popover's button").bounds(),
                window.find_by_label("Summary").bounds().top(),
            )
        })
        .unwrap();
    assert!(top >= METRICS.title_bar, "{top:?}");
    assert!(button.left() >= px(0.) && button.right() <= SMALL_WINDOW.width);
    assert!(
        button.bottom() + POPOVER_PADDING <= SMALL_WINDOW.height + TOLERANCE,
        "{button:?}"
    );

    let last = format!("Draft {}", LONG_LIST - 1);
    for _ in 0..MAX_SCROLLS {
        if in_popover(cx, env.window, &last) == 1 {
            break;
        }
        cx.update_window(env.window, |_, window, cx| {
            let rows: Vec<_> = (0..LONG_LIST)
                .filter_map(|number| {
                    popover_texts(window, &format!("Draft {number}"))
                        .first()
                        .copied()
                })
                .collect();
            // the first can be half hidden, with its center above the list
            let spot = rows.get(1).copied().unwrap_or_else(|| {
                let shown = radios(window).into_iter().rfind(|radio| radio.visible());
                shown.map_or(button, |radio| radio.bounds())
            });
            wheel(window, spot.center(), SCROLL_STEP, cx);
        })
        .unwrap();
        settle(cx, env.window);
    }
    let row = popover_text(cx, env.window, &last);
    assert!(
        row.bottom() <= button.top() + TOLERANCE,
        "{row:?} {button:?}"
    );
}

// the radios stand above the summary, so outside the area of `popover`
fn radios(window: &Window) -> Vec<ElementSnapshot> {
    let mut found = window.find_all_by_role(Role::RadioButton);
    found.sort_by_key(|radio| radio.bounds().top());
    found
}

fn labels_of(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    wanted: impl Fn(&ElementSnapshot) -> bool,
) -> Vec<String> {
    cx.update_window(window, |_, window, _| {
        radios(window)
            .iter()
            .filter(|radio| wanted(radio))
            .filter_map(|radio| radio.label().map(str::to_string))
            .collect()
    })
    .unwrap()
}

fn verdicts(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<String> {
    labels_of(cx, window, |_| true)
}

fn selected_verdicts(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<String> {
    labels_of(cx, window, |radio| radio.checked() == Some(true))
}

fn focused_verdicts(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<String> {
    labels_of(cx, window, |radio| radio.focused() == Some(true))
}

fn choose(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str) {
    let at = cx
        .update_window(window, |_, window, _| {
            radios(window)
                .iter()
                .find(|radio| radio.label() == Some(label))
                .map(|radio| radio.bounds().center())
        })
        .unwrap()
        .unwrap_or_else(|| panic!("no verdict {label:?}"));
    click_point(cx, window, at);
}

fn wait_selected(cx: &mut TestAppContext, env: &Env, label: &str) {
    wait_until(cx, env.window, label, |window, _| {
        radios(window)
            .iter()
            .any(|radio| radio.label() == Some(label) && radio.checked() == Some(true))
    });
}

fn approves(request: &Request) -> bool {
    request.method == "POST" && request.path.ends_with("/merge_requests/482/approve")
}

fn writes(env: &Env) -> Vec<String> {
    env.server
        .requests()
        .iter()
        .filter(|request| request.method != "GET")
        .map(|request| format!("{} {}", request.method, request.path))
        .collect()
}

// AC 55
// GIVEN !482 with nothing to send, checked
// WHEN "Approve" is selected and the button pressed
// THEN the only write is the approval
// AND the popover is closed and the status bar says "Approved !482"
// AND opened again, "Comment" is selected
#[gpui_kit::test]
async fn an_approval_alone_is_submitted(cx: &mut TestAppContext) {
    let env = start(cx, fixture_server).await;
    open_loaded(cx, &env);
    open_checked(cx, &env);
    wait_selected(cx, &env, "Comment");
    assert_eq!(
        verdicts(cx, env.window),
        ["Comment", "Approve", "Request changes"]
    );
    assert_eq!(selected_verdicts(cx, env.window), ["Comment"]);
    assert!(send_disabled(cx, env.window));

    choose(cx, env.window, "Approve");
    assert!(!send_disabled(cx, env.window));
    click_send(cx, env.window);
    wait_status(cx, env.window, "Approved !482");

    assert!(!popover_open(cx, env.window));
    assert_eq!(
        writes(&env),
        ["POST /api/v4/projects/acme%2Fapi/merge_requests/482/approve"]
    );
    open_checked(cx, &env);
    wait_selected(cx, &env, "Comment");
}

// AC 56
// GIVEN a draft and "Approve"
// WHEN submitted
// THEN the status bar says "Approved !482, 1 comment posted"
#[gpui_kit::test]
async fn an_approval_with_a_comment_says_both(cx: &mut TestAppContext) {
    let env = start(cx, fixture_server).await;
    open_loaded(cx, &env);
    save_general(cx, &env, "Why?");
    open_checked(cx, &env);
    wait_selected(cx, &env, "Comment");

    choose(cx, env.window, "Approve");
    click_send(cx, env.window);

    wait_status(cx, env.window, "Approved !482, 1 comment posted");
    assert!(!popover_open(cx, env.window));
}

// AC 57
// GIVEN a draft, "Approve", and the approval answers 401 the first time
// WHEN submitted
// THEN the popover stays with "Your comments are posted, but !482 wasn't approved: HOST doesn't let
//      your account approve this"
// AND the draft is gone and "Approve" is still selected
// WHEN submitted again
// THEN the status bar says "Approved !482"
#[gpui_kit::test]
async fn a_refused_approval_stays_selected(cx: &mut TestAppContext) {
    let refused = AtomicBool::new(false);
    let serve = serving(move |request| {
        (approves(request) && !refused.swap(true, Ordering::SeqCst)).then(|| Answer {
            status: 401,
            headers: Vec::new(),
            body: br#"{"message":"401 Unauthorized"}"#.to_vec(),
        })
    });
    let env = start(cx, serve).await;
    open_loaded(cx, &env);
    save_general(cx, &env, "Why?");
    open_checked(cx, &env);
    wait_selected(cx, &env, "Comment");

    choose(cx, env.window, "Approve");
    click_send(cx, env.window);
    let problem = wait_for_problem(cx, &env);

    let reason = format!(
        "Your comments are posted, but !482 wasn't approved: {} doesn't let your account approve \
         this",
        env.host
    );
    assert_eq!(problem, reason);
    assert!(popover_open(cx, env.window));
    wait_until(cx, env.window, "the reason", |window, _| {
        popover_texts(window, &reason).len() == 1
    });
    assert_eq!(in_popover(cx, env.window, &reason), 1);
    wait_state(cx, &env, "no draft", |s| bodies(s).is_empty() && checked(s));
    wait_selected(cx, &env, "Approve");

    click_send(cx, env.window);
    wait_status(cx, env.window, "Approved !482");
    assert!(!popover_open(cx, env.window));
}

// AC 63
// GIVEN the popover with "Approve" selected
// WHEN it is closed and opened
// THEN "Approve" is still selected
// WHEN !490 is opened
// THEN "Comment" is selected
#[gpui_kit::test]
async fn the_verdict_is_kept_until_another_review(cx: &mut TestAppContext) {
    // the fixture keeps a review only for !482
    let serve = |origin: &MrOrigin| {
        let answer = origin.answer(TOKEN);
        FakeGitLab::start(move |request| {
            let mut request = request.clone();
            for end in ["draft_notes", "approvals", "reviewers"] {
                let (from, to) = (format!("/490/{end}"), format!("/482/{end}"));
                request.path = request.path.replace(&from, &to);
            }
            answer(&request)
        })
    };
    let env = start(cx, serve).await;
    open_loaded(cx, &env);
    open_checked(cx, &env);
    wait_selected(cx, &env, "Comment");
    choose(cx, env.window, "Approve");

    press(cx, env.window, "escape");
    assert!(!popover_open(cx, env.window));
    open_checked(cx, &env);
    wait_selected(cx, &env, "Approve");
    press(cx, env.window, "escape");

    open_mr(cx, env.window, "!490");
    wait_state(cx, &env, "!490 with its comments", |s| {
        threads_loaded(s)
            && active_review(s)
                .is_some_and(|review| matches!(review.target, Target::Mr { number: 490, .. }))
    });
    wait_ready(cx, &env);
    open_checked(cx, &env);

    wait_selected(cx, &env, "Comment");
}

// AC 64
// GIVEN only Comment is offered
// THEN there is no radio group
#[gpui_kit::test]
async fn a_single_verdict_is_not_drawn(cx: &mut TestAppContext) {
    let env = start(cx, fixture_server).await;
    env.origin.set_may_approve(false);
    open_loaded(cx, &env);
    save_general(cx, &env, "Why?");

    open_checked(cx, &env);
    wait_until(cx, env.window, "the enabled button", |window, _| {
        send_button(window).is_some_and(|button| button.disabled() != Some(true))
    });

    assert!(verdicts(cx, env.window).is_empty());
}

// AC 65
// GIVEN the checked popover with the focus in the summary
// WHEN Tab (backwards, the radios stand above it) and the arrow keys are used
// THEN every verdict is reached and selected, and Enter on the button submits it
#[gpui_kit::test]
async fn the_keyboard_picks_a_verdict(cx: &mut TestAppContext) {
    let env = start(cx, fixture_server).await;
    open_loaded(cx, &env);
    let to_verdicts = |cx: &mut TestAppContext| {
        let focused = |window: &Window| {
            radios(window)
                .iter()
                .any(|radio| radio.focused() == Some(true))
        };
        step_to(cx, env.window, "shift-tab", focused, "the verdicts");
        assert_eq!(focused_verdicts(cx, env.window), ["Comment"]);
    };
    let arrow = |cx: &mut TestAppContext, key: &str, label: &str| {
        press(cx, env.window, key);
        assert_eq!(focused_verdicts(cx, env.window), [label]);
        assert_eq!(selected_verdicts(cx, env.window), [label]);
    };
    let press_submit = |cx: &mut TestAppContext| {
        let focused = |window: &Window| {
            send_button(window).is_some_and(|button| button.focused() == Some(true))
        };
        tab_to(cx, env.window, focused, "Submit review");
        press(cx, env.window, "enter");
    };

    open_checked(cx, &env);
    wait_selected(cx, &env, "Comment");
    assert!(summary_focused(cx, env.window));
    to_verdicts(cx);
    arrow(cx, "down", "Approve");
    arrow(cx, "down", "Request changes");
    arrow(cx, "up", "Approve");
    press_submit(cx);
    wait_status(cx, env.window, "Approved !482");

    open_checked(cx, &env);
    // approved: GitLab no longer takes a second approval
    wait_until(cx, env.window, "the two verdicts", |window, _| {
        radios(window).len() == 2
    });
    to_verdicts(cx);
    arrow(cx, "down", "Request changes");
    press_submit(cx);
    wait_status(cx, env.window, "Requested changes on !482");

    // still offered, so only the success can have put it back
    open_checked(cx, &env);
    wait_selected(cx, &env, "Comment");
}

// AC 56
// GIVEN a submit that posted some comments, or none
// THEN the message names the verdict and the number
#[test]
fn the_success_texts_name_the_verdict() {
    let cases = [
        (0, Verdict::Approve, "Approved !482"),
        (2, Verdict::Approve, "Approved !482, 2 comments posted"),
        (0, Verdict::RequestChanges, "Requested changes on !482"),
        (
            1,
            Verdict::RequestChanges,
            "Requested changes on !482, 1 comment posted",
        ),
        (3, Verdict::Comment, "Commented on !482, 3 comments posted"),
    ];
    for (comments, verdict, text) in cases {
        assert_eq!(done_text(Forge::GitLab, 482, comments, verdict), text);
    }
}

// E29 AC 65 and 66
// GIVEN a comment review with 2 comments and an approval with none
// WHEN the success texts are made for GitHub and for GitLab
// THEN they are "Commented on #482, 2 comments posted" and "Approved #482"
// AND "Commented on !482, 2 comments posted" and "Approved !482" as today
#[test]
fn the_success_texts_name_the_pull_request() {
    let cases = [
        (
            Forge::GitHub,
            2,
            Verdict::Comment,
            "Commented on #482, 2 comments posted",
        ),
        (Forge::GitHub, 0, Verdict::Approve, "Approved #482"),
        (
            Forge::GitLab,
            2,
            Verdict::Comment,
            "Commented on !482, 2 comments posted",
        ),
        (Forge::GitLab, 0, Verdict::Approve, "Approved !482"),
    ];
    for (forge, comments, verdict, text) in cases {
        assert_eq!(done_text(forge, 482, comments, verdict), text);
    }
}

// AC 46b
// GIVEN "LGTM" typed in the summary
// WHEN Tab is pressed
// THEN the focus leaves the summary, whose text stays the same, and Shift+Tab goes back
#[gpui_kit::test]
async fn tab_leaves_the_summary(cx: &mut TestAppContext) {
    let env = start(cx, fixture_server).await;
    open_loaded(cx, &env);
    open_checked(cx, &env);
    input(cx, env.window, "LGTM");

    press(cx, env.window, "tab");

    assert_eq!(summary_says(cx, env.window).as_deref(), Some("LGTM"));
    assert!(!summary_focused(cx, env.window));
    press(cx, env.window, "shift-tab");
    assert!(summary_focused(cx, env.window));
}

// AC 52a
// GIVEN 30 drafts, of which the list shows a few
// WHEN Tab is pressed from the summary on, and then Shift+Tab
// THEN every row gets the focus on the way to the button, and again on the way back
// AND a row is as wide as the summary
#[gpui_kit::test]
async fn tab_reaches_every_row_of_a_long_list(cx: &mut TestAppContext) {
    let env = start(cx, fixture_server).await;
    open_loaded(cx, &env);
    for number in 0..LONG_LIST {
        save_general(cx, &env, &format!("Draft {number}"));
    }
    open_checked(cx, &env);
    let focused = |cx: &mut TestAppContext| {
        cx.update_window(env.window, |_, window, _| {
            (0..LONG_LIST).find(|number| {
                window
                    .find_all_by_label(&format!("Draft {number}"))
                    .iter()
                    .any(|row| row.focused() == Some(true))
            })
        })
        .unwrap()
    };

    let (row, summary) = cx
        .update_window(env.window, |_, window, _| {
            let row = window.find_by_label("Draft 0").bounds();
            (row, window.find_by_label("Summary").bounds())
        })
        .unwrap();
    assert!(row.size.width >= summary.size.width, "{row:?}");

    for number in 0..LONG_LIST {
        press(cx, env.window, "tab");
        settle(cx, env.window);
        assert_eq!(focused(cx), Some(number));
    }
    press(cx, env.window, "tab");
    assert_eq!(focused(cx), None);
    for number in (0..LONG_LIST).rev() {
        press(cx, env.window, "shift-tab");
        settle(cx, env.window);
        assert_eq!(focused(cx), Some(number));
    }
}

// E29 AC 135: the popover submits a GitHub review.
// GIVEN #482 with a draft on new 2
// WHEN it is submitted in the popover with "Approve"
// THEN the status bar says "Approved #482, 1 comment posted" and the popover closes
#[gpui_kit::test]
async fn a_github_review_is_submitted(cx: &mut TestAppContext) {
    let env = start_github(cx, github_server).await;
    open_as(cx, &env, "#482");
    save_on_token(cx, &env, "Why?");
    open_checked(cx, &env);
    wait_selected(cx, &env, "Comment");

    choose(cx, env.window, "Approve");
    click_send(cx, env.window);

    wait_status(cx, env.window, "Approved #482, 1 comment posted");
    assert!(!popover_open(cx, env.window));
}

// E29 AC 136: an outdated draft can't be part of a GitHub review.
// GIVEN #482 with an outdated draft and nothing else
// WHEN the popover opens
// THEN its row says "Outdated, not sent"
// AND "Submit review" is disabled with "Nothing to submit yet"
#[gpui_kit::test]
async fn an_outdated_draft_is_left_out_of_a_github_review(cx: &mut TestAppContext) {
    let env = start_github(cx, github_server).await;
    open_as(cx, &env, "#482");
    save_outdated(cx, &env, "Old");

    open_checked(cx, &env);

    assert_eq!(in_popover(cx, env.window, "Old"), 1);
    let why = "Outdated, not sent";
    assert_eq!(in_popover(cx, env.window, why), 1);
    assert!(send_disabled(cx, env.window));
    assert_eq!(
        send_tooltip(cx, env.window).as_deref(),
        Some("Nothing to submit yet")
    );
}

// E29 AC 137: a review started in the browser shows in the popover.
// GIVEN #482 with the browser's pending comment 2301
// WHEN the popover opens
// THEN it says "Your drafts on HOST are posted too" and lists "From the browser"
#[gpui_kit::test]
async fn a_pending_github_review_is_listed(cx: &mut TestAppContext) {
    let env = start_github(cx, |origin: &MrOrigin| {
        let answer = origin.github_answer(GITHUB_TOKEN);
        answer(&Request {
            method: "POST".into(),
            path: "/pending".into(),
            authorization: None,
            headers: Vec::new(),
            body: Vec::new(),
        });
        FakeGitLab::start(answer)
    })
    .await;
    open_as(cx, &env, "#482");

    open_checked(cx, &env);

    let heading = format!("Your drafts on {} are posted too", env.host);
    assert_eq!(in_popover(cx, env.window, &heading), 1);
    assert_eq!(in_popover(cx, env.window, "From the browser"), 1);
}
