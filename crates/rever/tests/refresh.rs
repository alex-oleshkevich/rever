#![cfg(unix)]
#![allow(clippy::disallowed_methods, clippy::disallowed_types)]

use std::fs::{self, File};
use std::future::Future;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use gpui_kit::base::test_support::texts;
use gpui_kit::component::diff::{DiffLinePosition, DiffLineRange, DiffSide};
use gpui_kit::test::{TestAppContextExt, TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Bounds, ElementId, Entity, Focusable, FutureExt as _,
    MouseButton, Pixels, Point, Role, TestAppContext, VisualTestContext, Window, px, size,
};
use rever::review_pane::{Cursor, ReviewPane};
use rever::targets::active_review;
use rever::workspace::{Workspace, apply_settings, bind_keys};
use rever_core::{
    Anchor, Core, CoreConfig, DiffRefs, Draft, DraftInput, LineRef, LineSide, Load, ProjectLoad,
    Refresh, Settings, Source, Spot, State, Target, UiMsg,
};
use rever_testkit::{Answer, FakeGitLab, MrOrigin, build_mr_origin, own_git};
use rever_ui::Metrics;
use tempfile::TempDir;

const TIMEOUT: Duration = Duration::from_secs(10);
const TOKEN: &str = "glpat-e16-secret";
const LOOK_EVERY: Duration = Duration::from_secs(30);
const HELD: Duration = Duration::from_millis(200);
const PAST_MESSAGE: Duration = Duration::from_secs(5);

const METRICS: Metrics = Metrics {
    title_bar: px(34.),
    status_bar: px(30.),
    panel_head: px(32.),
    control: px(28.),
    window_control_width: px(46.),
    window_min: size(px(800.), px(500.)),
    window_initial: size(px(1280.), px(1080.)),
};

struct Env<R> {
    dir: TempDir,
    origin: MrOrigin,
    server: FakeGitLab,
    window: AnyWindowHandle,
    workspace: Entity<Workspace>,
    state: R,
}

macro_rules! wait_state {
    ($cx:expr, $env:expr, $ready:expr) => {{
        within($cx, $env.state.wait_for($ready)).await.unwrap();
        settle($cx, $env.window);
    }};
}

macro_rules! open_loaded {
    ($cx:expr, $env:expr) => {{
        open_mr($cx, $env.window, "!482");
        wait_state!($cx, $env, |s| threads_loaded(s));
        wait_ready($cx, &$env).await;
    }};
}

macro_rules! edit_on_overview {
    ($cx:expr, $env:expr, $path:expr) => {{
        let review = active_review(&$env.state.borrow()).unwrap().clone();
        let line = LineRef {
            side: LineSide::New,
            line: 1,
        };
        let gone = DraftInput {
            draft_id: None,
            anchor: Anchor::Line {
                path: $path.into(),
                start: line,
                end: line,
            },
            quote: "+x".into(),
            body: "Keep it?".into(),
            at: Some(DiffRefs {
                head_sha: "f".repeat(40).into(),
                ..review.diff_refs.clone().unwrap()
            }),
        };
        send($cx, &$env, UiMsg::SaveDraft(review.review_id, gone));
        wait_state!($cx, $env, |s| draft(s, "Keep it?")
            .is_some_and(|draft| draft.outdated));
        let draft_id = draft(&$env.state.borrow(), "Keep it?").unwrap().draft_id;
        click($cx, $env.window, "change-/overview");
        press($cx, $env.window, "end");
        wait_for_text($cx, $env.window, "Keep it?").await;
        click($cx, $env.window, ("edit-draft", draft_id.0));
        input($cx, $env.window, " Please.");
    }};
}

macro_rules! push_and_look {
    ($cx:expr, $env:expr) => {{
        $env.origin.push();
        refocus($cx, $env.window);
        wait_state!($cx, $env, |s| s.newer.is_some()
            && s.refresh == Refresh::Idle);
    }};
}

macro_rules! click_the_note {
    ($cx:expr, $env:expr) => {{
        let at = note_at($cx, $env.window);
        click_point($cx, $env.window, at);
        let head = $env.origin.next_head.clone();
        wait_state!($cx, $env, |s| shows_version(s, &head));
        wait_ready($cx, &$env).await;
    }};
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

async fn start<R>(
    cx: &mut TestAppContext,
    serve: impl FnOnce(&MrOrigin) -> FakeGitLab,
    receiver: fn(&Core) -> R,
) -> Env<R> {
    init_app(cx);
    let dir = TempDir::new().unwrap();
    let origin = build_mr_origin(dir.path());
    let server = serve(&origin);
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
        origin,
        server,
        window,
        workspace,
        state,
    }
}

fn settle(cx: &mut TestAppContext, window: AnyWindowHandle) {
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| window.render_frame(cx))
        .unwrap();
}

fn refocus(cx: &mut TestAppContext, window: AnyWindowHandle) {
    VisualTestContext::from_window(window, cx).deactivate_window();
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();
    settle(cx, window);
}

fn advance(cx: &mut TestAppContext, window: AnyWindowHandle, by: Duration) {
    cx.executor().advance_clock(by);
    settle(cx, window);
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
    press_button(cx, window, at, MouseButton::Left);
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

fn run_command(cx: &mut TestAppContext, window: AnyWindowHandle, query: &str) {
    press(cx, window, "secondary-shift-p");
    input(cx, window, query);
    press(cx, window, "enter");
}

fn palette_rows(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<String> {
    cx.update_window(window, |_, window, _| {
        window
            .within("palette")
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

async fn wait_ready<R>(cx: &mut TestAppContext, env: &Env<R>) {
    let pane = pane(cx, env);
    cx.wait_for(env.window, TIMEOUT, move |_, cx| pane.read(cx).is_ready())
        .await;
    settle(cx, env.window);
}

fn threads_loaded(state: &State) -> bool {
    active_review(state).is_some_and(|review| {
        matches!(review.target, Target::Mr { .. })
            && review.load == Load::Ready
            && review.threads.load == Load::Ready
            && review.threads.found.is_some()
    })
}

fn shows_version(state: &State, head: &str) -> bool {
    threads_loaded(state)
        && !matches!(state.refresh, Refresh::Looking(_) | Refresh::Running(_))
        && active_review(state).is_some_and(|review| {
            review
                .diff_refs
                .as_ref()
                .is_some_and(|refs| *refs.head_sha == *head)
        })
}

fn narrowed_to_token(state: &State) -> bool {
    active_review(state).is_some_and(|review| {
        review.target != review.history
            && review.load == Load::Ready
            && review
                .files
                .iter()
                .all(|file| &*file.new_path == "src/token.rs")
    })
}

fn pane<R>(cx: &TestAppContext, env: &Env<R>) -> Entity<ReviewPane> {
    cx.read(|cx| env.workspace.read(cx).review_pane().clone())
}

fn note_at(cx: &mut TestAppContext, window: AnyWindowHandle) -> Point<Pixels> {
    buttons(cx, window, "New push: refresh to see it")
        .first()
        .expect("the note")
        .center()
}

// every `git diff` of rever's waits until the gate is released
struct GitGate {
    path: PathBuf,
    _writer: File,
}

impl GitGate {
    fn close<R>(env: &Env<R>) -> GitGate {
        let bin = env.dir.path().join("bin");
        let path = bin.join("gate");
        assert!(
            Command::new("mkfifo")
                .arg(&path)
                .status()
                .unwrap()
                .success()
        );
        // open for reading too, which doesn't block: the hook's `cat` reads until this closes
        let writer = File::options().read(true).write(true).open(&path).unwrap();
        let hook = bin.join("before-diff");
        // `cat` fails once the gate is gone, and git must still run
        let body = format!("#!/bin/sh\ncat '{}' 2>/dev/null\nexit 0\n", path.display());
        fs::write(&hook, body).unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
        GitGate {
            path,
            _writer: writer,
        }
    }

    // the path goes first, so a later git doesn't wait; the writer then closes with `self`
    fn release(self) {
        fs::remove_file(&self.path).unwrap();
    }
}

fn loading_texts(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<String> {
    cx.update_window(window, |_, window, _| {
        texts(window)
            .iter()
            .filter(|shown| shown.visible() && shown.text().starts_with("Loading "))
            .map(|shown| shown.text().to_string())
            .collect()
    })
    .unwrap()
}

fn says_loading_the_mr(cx: &mut TestAppContext, window: AnyWindowHandle) {
    let shown = loading_texts(cx, window);
    assert!(
        !shown.is_empty() && shown.iter().all(|text| text == "Loading !482…"),
        "{shown:?}"
    );
}

fn loads_in_place(state: &State) -> bool {
    active_review(state).is_some_and(|review| {
        matches!(review.load, Load::Loading { .. }) && !review.files.is_empty()
    })
}

fn on_overview<R>(cx: &TestAppContext, env: &Env<R>) -> bool {
    let pane = pane(cx, env);
    cx.read(|cx| pane.read(cx).on_overview())
}

fn onto_the_diff<R>(cx: &mut TestAppContext, env: &Env<R>) {
    if on_overview(cx, env) {
        press(cx, env.window, "]");
    }
}

fn cursor<R>(cx: &TestAppContext, env: &Env<R>) -> Option<Cursor> {
    let pane = pane(cx, env);
    cx.read(|cx| pane.read(cx).cursor().cloned())
}

fn active_file<R>(cx: &TestAppContext, env: &Env<R>) -> Option<String> {
    let pane = pane(cx, env);
    cx.read(|cx| pane.read(cx).active_file().map(ToString::to_string))
}

fn on_new_line(path: &'static str, line: usize) -> Option<Cursor> {
    Some(Cursor::Line(DiffLinePosition::new(
        path,
        DiffSide::Modified,
        line,
    )))
}

fn onto_line_two<R>(cx: &mut TestAppContext, env: &Env<R>) {
    press(cx, env.window, "shift-n");
    press(cx, env.window, "shift-n");
    assert_eq!(cursor(cx, env), on_new_line("src/token.rs", 2));
}

fn new_side_text<R>(
    cx: &mut TestAppContext,
    env: &Env<R>,
    path: &'static str,
    line: usize,
) -> String {
    let pane = pane(cx, env);
    let diff = cx.read(|cx| pane.read(cx).diff().clone());
    cx.update(|cx| {
        diff.update(cx, |diff, cx| {
            let range = DiffLineRange::new(path, DiffSide::Modified, line, line);
            diff.set_selected_lines(Some(range), cx);
            diff.selected_text(cx)
        })
    })
}

fn text_bounds(window: &Window, text: &str) -> Vec<Bounds<Pixels>> {
    let mut found: Vec<_> = texts(window)
        .iter()
        .filter(|shown| shown.visible() && shown.text() == text)
        .map(|shown| shown.bounds())
        .collect();
    found.sort_by_key(|bounds| bounds.top());
    found
}

fn found(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) -> Vec<Bounds<Pixels>> {
    cx.update_window(window, |_, window, _| text_bounds(window, text))
        .unwrap()
}

fn shows(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) -> bool {
    !found(cx, window, text).is_empty()
}

fn noted(cx: &mut TestAppContext, window: AnyWindowHandle) -> bool {
    !buttons(cx, window, "New push: refresh to see it").is_empty()
}

fn top_of(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) -> Pixels {
    let bounds = found(cx, window, text);
    bounds
        .first()
        .unwrap_or_else(|| panic!("{text:?} is not shown"))
        .top()
}

fn top_in_body(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) -> Pixels {
    cx.update_window(window, |_, window, _| {
        let body = window.find("review-body").bounds();
        text_bounds(window, text)
            .iter()
            .find(|bounds| body.contains(&bounds.center()))
            .map(|bounds| bounds.top())
    })
    .unwrap()
    .unwrap_or_else(|| panic!("{text:?} is not in the diff"))
}

async fn wait_for_text(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) {
    cx.wait_for(window, TIMEOUT, |window, _| {
        !text_bounds(window, text).is_empty()
    })
    .await;
}

fn label_bounds(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str) -> Bounds<Pixels> {
    cx.update_window(window, |_, window, _| window.find_by_label(label).bounds())
        .unwrap()
}

fn status(cx: &mut TestAppContext, window: AnyWindowHandle) -> Option<String> {
    cx.update_window(window, |_, window, _| {
        window
            .try_find("status-message")
            .and_then(|element| element.label().map(str::to_string))
    })
    .unwrap()
}

fn buttons(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str) -> Vec<Bounds<Pixels>> {
    let mut found = cx
        .update_window(window, |_, window, _| {
            window
                .find_all_by_label(label)
                .iter()
                .map(|button| button.bounds())
                .collect::<Vec<_>>()
        })
        .unwrap();
    found.sort_by_key(|bounds| bounds.top());
    found
}

fn composer_says<R>(cx: &TestAppContext, env: &Env<R>) -> Option<String> {
    let pane = pane(cx, env);
    cx.read(|cx| {
        pane.read(cx)
            .composer_text()
            .map(|text| text.read(cx).value().to_string())
    })
}

fn composer_focused<R>(cx: &mut TestAppContext, env: &Env<R>) -> bool {
    let pane = pane(cx, env);
    let text = cx
        .read(|cx| pane.read(cx).composer_text().cloned())
        .expect("a composer");
    cx.update_window(env.window, |_, window, cx| {
        text.read(cx).focus_handle(cx).is_focused(window)
    })
    .unwrap()
}

fn send<R>(cx: &mut TestAppContext, env: &Env<R>, message: UiMsg) {
    pane(cx, env).update(cx, |_, cx| cx.emit(message));
    settle(cx, env.window);
}

fn draft(state: &State, body: &str) -> Option<Draft> {
    active_review(state)?
        .drafts
        .iter()
        .find(|draft| &*draft.body == body)
        .cloned()
}

fn next_version<R>(env: &Env<R>, state: &State) -> DiffRefs {
    DiffRefs {
        head_sha: env.origin.next_head.as_str().into(),
        ..active_review(state).unwrap().diff_refs.clone().unwrap()
    }
}

fn mr_gets(server: &FakeGitLab) -> usize {
    server
        .requests()
        .iter()
        .filter(|request| request.method == "GET" && request.path.ends_with("/merge_requests/482"))
        .count()
}

fn gated(
    closed: Arc<AtomicBool>,
    arrived: mpsc::Sender<()>,
    release: mpsc::Receiver<()>,
) -> impl FnOnce(&MrOrigin) -> FakeGitLab {
    let release = Mutex::new(release);
    move |origin: &MrOrigin| {
        let answer = origin.answer(TOKEN);
        FakeGitLab::start(move |request| {
            if request.path.ends_with("/merge_requests/482") && closed.load(Ordering::SeqCst) {
                arrived.send(()).ok();
                let _ = release.lock().unwrap().recv();
            }
            answer(request)
        })
    }
}

fn fails_once(origin: &MrOrigin) -> FakeGitLab {
    let answer = origin.answer(TOKEN);
    let refused = AtomicBool::new(false);
    FakeGitLab::start(move |request| {
        if request.path.ends_with("/merge_requests/482") && !refused.swap(true, Ordering::SeqCst) {
            return Answer {
                status: 503,
                headers: Vec::new(),
                body: Vec::new(),
            };
        }
        answer(request)
    })
}

// AC 38
// GIVEN !482 on screen with the cursor on src/token.rs
// WHEN the author pushes and the window loses and gets the focus
// THEN "New push: refresh to see it" shows, the files and the cursor are the same
// WHEN the focus is lost and got again at once
// THEN there is no request
// WHEN it happens after 30 s of the test clock
// THEN there is one more GET
#[gpui_kit::test]
async fn a_focus_looks_every_30_seconds(cx: &mut TestAppContext) {
    let mut env = start(cx, fixture_server, Core::state).await;
    open_loaded!(cx, env);
    onto_line_two(cx, &env);
    let files = active_review(&env.state.borrow()).unwrap().files.clone();
    let at = cursor(cx, &env);
    let gets = mr_gets(&env.server);
    assert!(!noted(cx, env.window));

    push_and_look!(cx, env);

    assert!(noted(cx, env.window));
    assert_eq!(active_review(&env.state.borrow()).unwrap().files, files);
    assert_eq!(cursor(cx, &env), at);
    assert_eq!(mr_gets(&env.server), gets + 1);

    refocus(cx, env.window);
    send(cx, &env, UiMsg::HideViewed(true));
    wait_state!(cx, env, |s| s.hide_viewed);
    assert_eq!(env.state.borrow().refresh, Refresh::Idle);
    assert_eq!(mr_gets(&env.server), gets + 1);

    advance(cx, env.window, LOOK_EVERY);
    refocus(cx, env.window);
    let server = &env.server;
    wait_state!(cx, env, |s| s.refresh == Refresh::Idle
        && mr_gets(server) == gets + 2);
    assert_eq!(mr_gets(&env.server), gets + 2);
}

// AC 39
// GIVEN the note of a push, the cursor on src/token.rs
// WHEN the note is clicked
// THEN "// Retries once." is on screen, the note is gone and the active file is src/token.rs
#[gpui_kit::test]
async fn the_note_loads_the_new_version_in_place(cx: &mut TestAppContext) {
    let mut env = start(cx, fixture_server, Core::state).await;
    open_loaded!(cx, env);
    onto_line_two(cx, &env);
    assert_eq!(active_file(cx, &env).as_deref(), Some("src/token.rs"));
    push_and_look!(cx, env);

    click_the_note!(cx, env);

    let first = new_side_text(cx, &env, "src/token.rs", 1);
    assert_eq!(first.trim_end(), "// Retries once.");
    assert!(!noted(cx, env.window));
    assert_eq!(active_file(cx, &env).as_deref(), Some("src/token.rs"));
}

// AC 39
// GIVEN the newest commit unchecked and the Overview open
// WHEN the author pushes and the note is clicked
// THEN the Overview stays
#[gpui_kit::test]
async fn the_overview_stays_over_a_refresh(cx: &mut TestAppContext) {
    let mut env = start(cx, fixture_server, Core::state).await;
    open_loaded!(cx, env);
    click(cx, env.window, "sidebar-tab-history");
    click(cx, env.window, format!("check-{}", env.origin.head));
    wait_state!(cx, env, |s| narrowed_to_token(s));
    wait_ready(cx, &env).await;
    click(cx, env.window, "sidebar-tab-changes");
    click(cx, env.window, "change-/overview");
    assert!(on_overview(cx, &env));
    push_and_look!(cx, env);

    click_the_note!(cx, env);

    assert!(on_overview(cx, &env));
}

// AC 40
// GIVEN a composer on src/log.rs line 1 with "Why?"
// WHEN the author pushes and the note is clicked
// THEN the composer is open at the header of src/log.rs with "Why?" and the focus
// AND a key typed now is added to it
// WHEN it is saved
// THEN the draft is outdated
#[gpui_kit::test]
async fn an_open_comment_on_a_changed_line_stays_open(cx: &mut TestAppContext) {
    let mut env = start(cx, fixture_server, Core::state).await;
    open_loaded!(cx, env);
    onto_the_diff(cx, &env);
    let at = buttons(cx, env.window, "Select Modified line 1")[0].center();
    click_point(cx, env.window, at);
    assert_eq!(cursor(cx, &env), on_new_line("src/log.rs", 1));
    press(cx, env.window, "c");
    input(cx, env.window, "Why?");
    push_and_look!(cx, env);

    click_the_note!(cx, env);

    assert_eq!(composer_says(cx, &env).as_deref(), Some("Why?"));
    assert!(composer_focused(cx, &env));
    let cancel = buttons(cx, env.window, "Cancel")[0].top();
    assert!(top_in_body(cx, env.window, "log.rs") < cancel);
    assert!(cancel < buttons(cx, env.window, "Select Modified line 1")[0].top());
    input(cx, env.window, "x");
    assert_eq!(composer_says(cx, &env).as_deref(), Some("Why?x"));

    keystrokes(cx, env.window, "secondary-enter");

    wait_state!(cx, env, |s| draft(s, "Why?x")
        .is_some_and(|draft| draft.outdated));
}

// AC 40
// GIVEN a composer on the file src/log.rs with "File"
// WHEN the author pushes and the note is clicked
// THEN it is still open with its text
// WHEN it is saved
// THEN it is a draft at v2
#[gpui_kit::test]
async fn an_open_file_comment_moves_to_the_new_version(cx: &mut TestAppContext) {
    let mut env = start(cx, fixture_server, Core::state).await;
    open_loaded!(cx, env);
    onto_the_diff(cx, &env);
    let v2 = next_version(&env, &env.state.borrow());
    let header = found(cx, env.window, "log.rs")
        .into_iter()
        .max_by_key(|bounds| bounds.left())
        .unwrap();
    press_button(cx, env.window, header.center(), MouseButton::Right);
    let row = label_bounds(cx, env.window, "Comment on file").center();
    click_point(cx, env.window, row);
    input(cx, env.window, "File");
    push_and_look!(cx, env);

    click_the_note!(cx, env);

    assert_eq!(composer_says(cx, &env).as_deref(), Some("File"));
    keystrokes(cx, env.window, "secondary-enter");
    wait_state!(cx, env, |s| draft(s, "File").is_some_and(|draft| !draft
        .outdated
        && draft.at.as_ref() == Some(&v2)));
}

// AC 40a
// GIVEN the reply "typed" open on thread 7 at the header of src/log.rs
// WHEN the author pushes and the note is clicked
// THEN "Comment kept as a draft" shows
// AND the Overview shows "typed" as "Pending" in that thread
#[gpui_kit::test]
async fn a_reply_whose_thread_leaves_the_diff_is_kept(cx: &mut TestAppContext) {
    let mut env = start(cx, fixture_server, Core::state).await;
    open_loaded!(cx, env);
    onto_the_diff(cx, &env);
    let asked = top_of(cx, env.window, "New module.");
    let at = buttons(cx, env.window, "Reply")
        .into_iter()
        .find(|bounds| bounds.top() >= asked)
        .expect("a Reply below the thread")
        .center();
    click_point(cx, env.window, at);
    input(cx, env.window, "typed");
    assert_eq!(composer_says(cx, &env).as_deref(), Some("typed"));
    push_and_look!(cx, env);

    click_the_note!(cx, env);
    wait_state!(cx, env, |s| draft(s, "typed").is_some());

    assert_eq!(composer_says(cx, &env), None);
    assert_eq!(
        status(cx, env.window).as_deref(),
        Some("Comment kept as a draft")
    );
    let reply = Anchor::Reply {
        thread_id: "7".repeat(40).into(),
    };
    assert_eq!(
        draft(&env.state.borrow(), "typed").map(|draft| draft.anchor),
        Some(reply)
    );
    click(cx, env.window, "change-/overview");
    keystrokes(cx, env.window, "end");
    wait_for_text(cx, env.window, "typed").await;
    assert!(shows(cx, env.window, "Pending"));
    assert!(top_of(cx, env.window, "New module.") < top_of(cx, env.window, "typed"));
}

// AC 40b
// GIVEN the outdated draft "Keep it?" on src/gone.rs, its "Edit" open on the Overview, " Please." typed
// WHEN HideWhitespace(true) is sent
// THEN the composer is still open with the text and the focus
// AND no "Comment kept as a draft" shows
// WHEN the author pushes and the note is clicked
// THEN the composer is still open with the text
#[gpui_kit::test]
async fn an_edit_of_an_outdated_draft_stays_open_over_a_reload(cx: &mut TestAppContext) {
    let mut env = start(cx, fixture_server, Core::state).await;
    open_loaded!(cx, env);
    edit_on_overview!(cx, env, "src/gone.rs");

    send(cx, &env, UiMsg::HideWhitespace(true));
    wait_state!(cx, env, |s| s.hide_whitespace
        && active_review(s).is_some_and(|review| review.load == Load::Ready));
    wait_ready(cx, &env).await;

    assert_eq!(composer_says(cx, &env).as_deref(), Some("Keep it? Please."));
    assert!(composer_focused(cx, &env));
    assert_ne!(
        status(cx, env.window).as_deref(),
        Some("Comment kept as a draft")
    );

    push_and_look!(cx, env);
    click_the_note!(cx, env);

    assert_eq!(composer_says(cx, &env).as_deref(), Some("Keep it? Please."));
}

// AC 40e
// GIVEN the outdated draft "Keep it?" on src/gone.rs, its "Edit" open on the Overview, " Please." typed
// WHEN HideWhitespace(true) is sent and git is held
// THEN a state with Load::Loading and the old files is drawn
// AND the composer is open with the text and the focus, and no "Comment kept as a draft" shows
// WHEN git answers and the loaded state is drawn
// THEN the same holds
#[gpui_kit::test]
async fn an_edit_stays_open_while_a_loading_state_is_drawn(cx: &mut TestAppContext) {
    let mut env = start(cx, fixture_server, Core::state).await;
    open_loaded!(cx, env);
    edit_on_overview!(cx, env, "src/gone.rs");

    let gate = GitGate::close(&env);
    send(cx, &env, UiMsg::HideWhitespace(true));
    wait_state!(cx, env, |s| s.hide_whitespace && loads_in_place(s));
    // the loading note is drawn from this state, so the pane has seen it
    advance(cx, env.window, HELD);
    says_loading_the_mr(cx, env.window);

    assert_eq!(composer_says(cx, &env).as_deref(), Some("Keep it? Please."));
    assert!(composer_focused(cx, &env));
    assert_ne!(
        status(cx, env.window).as_deref(),
        Some("Comment kept as a draft")
    );

    gate.release();
    wait_state!(cx, env, |s| active_review(s)
        .is_some_and(|review| review.load == Load::Ready));
    wait_ready(cx, &env).await;

    assert_eq!(composer_says(cx, &env).as_deref(), Some("Keep it? Please."));
    assert!(composer_focused(cx, &env));
    assert_ne!(
        status(cx, env.window).as_deref(),
        Some("Comment kept as a draft")
    );
}

// presses `key` after the new version reached the pane and before its diff is parsed
async fn key_waits_for_the_parsed_diff(cx: &mut TestAppContext, key: &str) {
    let mut env = start(cx, fixture_server, Core::state).await;
    open_loaded!(cx, env);
    onto_line_two(cx, &env);
    push_and_look!(cx, env);
    let pane = pane(cx, &env);
    let old_load = cx.read(|cx| pane.read(cx).shown());
    let head = env.origin.next_head.clone();
    let at = note_at(cx, env.window);

    // no `settle` from here: the app runs a task only when the test ticks the executor
    cx.update_window(env.window, |_, window, cx| {
        window.pointer_move(at, None, cx);
        window.pointer_down(at, MouseButton::Left, cx);
        window.pointer_up(at, MouseButton::Left, cx);
    })
    .unwrap();
    let started = Instant::now();
    while !shows_version(&env.state.borrow(), &head) {
        assert!(started.elapsed() < TIMEOUT, "no new version");
        thread::yield_now();
    }
    // the note leaves with the task that hands the new version to the pane
    while noted(cx, env.window) {
        assert!(started.elapsed() < TIMEOUT, "the app never got the version");
        if !cx.executor().tick() {
            thread::yield_now();
        }
        cx.update_window(env.window, |_, window, cx| window.render_frame(cx))
            .unwrap();
    }
    assert_eq!(cx.read(|cx| pane.read(cx).shown()), old_load);
    assert_eq!(cursor(cx, &env), on_new_line("src/token.rs", 2));
    assert_ne!(
        status(cx, env.window).as_deref(),
        Some("Wait for git to finish")
    );

    cx.update_window(env.window, |_, window, cx| {
        pane.update(cx, |pane, cx| pane.focus(window, cx));
        window.render_frame(cx);
        window.press(key, cx);
        window.render_frame(cx);
    })
    .unwrap();

    assert_eq!(composer_says(cx, &env), None);
    assert_eq!(
        status(cx, env.window).as_deref(),
        Some("Wait for git to finish")
    );

    settle(cx, env.window);
    wait_ready(cx, &env).await;
    assert_ne!(cx.read(|cx| pane.read(cx).shown()), old_load);
    press(cx, env.window, "c");

    assert_eq!(composer_says(cx, &env).as_deref(), Some(""));
}

// AC 40f
// GIVEN the note of a push, the cursor on src/token.rs line 2
// WHEN the note is clicked, the new version is in State and its diff isn't parsed yet
// AND "c" is pressed
// THEN "Wait for git to finish" shows and no composer opens
// WHEN the diff is there and "c" is pressed again
// THEN the composer opens
#[gpui_kit::test]
async fn a_comment_waits_for_the_parsed_diff(cx: &mut TestAppContext) {
    key_waits_for_the_parsed_diff(cx, "c").await;
}

// AC 40f
// GIVEN the note of a push, the cursor on src/token.rs line 2
// WHEN the note is clicked, the new version is in State and its diff isn't parsed yet
// AND "s" is pressed
// THEN "Wait for git to finish" shows and no composer opens
// WHEN the diff is there and "c" is pressed
// THEN the composer opens
#[gpui_kit::test]
async fn a_suggestion_waits_for_the_parsed_diff(cx: &mut TestAppContext) {
    key_waits_for_the_parsed_diff(cx, "s").await;
}

// AC 40c
// GIVEN the newest commit unchecked, so that src/log.rs is not in the diff
// AND an outdated draft on it, its "Edit" open on the Overview, " Please." typed
// WHEN the author pushes and the note is clicked, and the new diff still loads
// THEN the composer is still open and nothing is kept
// WHEN the diff is there, so that src/log.rs is in it
// THEN the composer closes, "Comment kept as a draft" shows and the text is saved
#[gpui_kit::test]
async fn an_edit_whose_row_leaves_the_overview_is_kept(cx: &mut TestAppContext) {
    let mut env = start(cx, fixture_server, Core::state).await;
    open_loaded!(cx, env);
    click(cx, env.window, "sidebar-tab-history");
    click(cx, env.window, format!("check-{}", env.origin.head));
    wait_state!(cx, env, |s| narrowed_to_token(s));
    wait_ready(cx, &env).await;
    click(cx, env.window, "sidebar-tab-changes");
    edit_on_overview!(cx, env, "src/log.rs");
    push_and_look!(cx, env);
    assert_eq!(composer_says(cx, &env).as_deref(), Some("Keep it? Please."));

    let gate = GitGate::close(&env);
    let at = note_at(cx, env.window);
    click_point(cx, env.window, at);
    wait_state!(cx, env, |s| loads_in_place(s));
    advance(cx, env.window, HELD);
    assert!(!loading_texts(cx, env.window).is_empty());
    assert_eq!(composer_says(cx, &env).as_deref(), Some("Keep it? Please."));
    assert_ne!(
        status(cx, env.window).as_deref(),
        Some("Comment kept as a draft")
    );
    gate.release();
    let head = env.origin.next_head.clone();
    wait_state!(cx, env, |s| shows_version(s, &head)
        && draft(s, "Keep it? Please.").is_some());
    wait_ready(cx, &env).await;

    assert_eq!(composer_says(cx, &env), None);
    assert_eq!(
        status(cx, env.window).as_deref(),
        Some("Comment kept as a draft")
    );
}

// AC 40c
// GIVEN only the newest commit checked, so that src/token.rs is not in the diff
// AND the reply "typed" open in its thread on the Overview
// WHEN the author pushes and the note is clicked, and the new diff still loads
// THEN the composer is still open and nothing is kept
// WHEN the diff is there, so that the thread is in it
// THEN the composer closes, "Comment kept as a draft" shows and the reply is saved
#[gpui_kit::test]
async fn a_reply_whose_row_leaves_the_overview_is_kept(cx: &mut TestAppContext) {
    let mut env = start(cx, fixture_server, Core::state).await;
    open_loaded!(cx, env);
    let older = active_review(&env.state.borrow()).unwrap().commits[1]
        .sha
        .clone();
    click(cx, env.window, "sidebar-tab-history");
    click(cx, env.window, format!("check-{older}"));
    wait_state!(cx, env, |s| active_review(s).is_some_and(|review| {
        review.load == Load::Ready
            && review.files.len() == 1
            && &*review.files[0].new_path == "src/log.rs"
    }));
    wait_ready(cx, &env).await;
    click(cx, env.window, "sidebar-tab-changes");
    click(cx, env.window, "change-/overview");
    press(cx, env.window, "end");
    let thread = "Should this retry more than once?";
    wait_for_text(cx, env.window, thread).await;
    let asked = top_of(cx, env.window, thread);
    let at = buttons(cx, env.window, "Reply")
        .into_iter()
        .find(|bounds| bounds.top() >= asked)
        .expect("a Reply below the thread")
        .center();
    click_point(cx, env.window, at);
    input(cx, env.window, "typed");
    assert_eq!(composer_says(cx, &env).as_deref(), Some("typed"));
    push_and_look!(cx, env);

    let gate = GitGate::close(&env);
    let at = note_at(cx, env.window);
    click_point(cx, env.window, at);
    wait_state!(cx, env, |s| loads_in_place(s));
    advance(cx, env.window, HELD);
    assert!(!loading_texts(cx, env.window).is_empty());
    assert_eq!(composer_says(cx, &env).as_deref(), Some("typed"));
    assert_ne!(
        status(cx, env.window).as_deref(),
        Some("Comment kept as a draft")
    );
    gate.release();
    let head = env.origin.next_head.clone();
    wait_state!(cx, env, |s| shows_version(s, &head)
        && draft(s, "typed").is_some());
    wait_ready(cx, &env).await;

    assert!(on_overview(cx, &env));
    assert_eq!(composer_says(cx, &env), None);
    assert_eq!(
        status(cx, env.window).as_deref(),
        Some("Comment kept as a draft")
    );
}

// AC 40d, AC 40g
// GIVEN a composer on src/token.rs line 2 with "Once?"
// WHEN the author pushes, the note is clicked and then "Comment now"
// THEN it is posted, and no "Outdated comments go to the Overview" shows
// AND the one POST has position.head_sha of v1 and new_line 2
// AND the thread stands on new line 3 of src/token.rs
#[gpui_kit::test]
async fn a_comment_that_only_moved_is_not_outdated(cx: &mut TestAppContext) {
    let mut env = start(cx, fixture_server, Core::state).await;
    open_loaded!(cx, env);
    onto_line_two(cx, &env);
    press(cx, env.window, "c");
    input(cx, env.window, "Once?");
    push_and_look!(cx, env);
    click_the_note!(cx, env);
    assert_eq!(composer_says(cx, &env).as_deref(), Some("Once?"));

    press(cx, env.window, "secondary-shift-enter");

    assert_eq!(composer_says(cx, &env), None);
    assert_ne!(
        status(cx, env.window).as_deref(),
        Some("Outdated comments go to the Overview")
    );
    wait_state!(cx, env, |s| s.posts.is_empty()
        && active_review(s)
            .and_then(|review| review.threads.found.as_ref())
            .is_some_and(|found| found
                .threads
                .iter()
                .any(|thread| &*thread.notes[0].body == "Once?")));

    let posts: Vec<_> = env
        .server
        .requests()
        .into_iter()
        .filter(|request| request.method == "POST")
        .collect();
    assert_eq!(posts.len(), 1);
    assert!(posts[0].path.ends_with("/merge_requests/482/discussions"));
    let sent = String::from_utf8_lossy(&posts[0].body);
    let head = format!(r#""head_sha":"{}""#, env.origin.head);
    assert!(sent.contains(&head), "{sent}");
    assert!(sent.contains(r#""new_line":2"#), "{sent}");

    let third = LineRef {
        side: LineSide::New,
        line: 3,
    };
    let moved = Spot::Diff(Anchor::Line {
        path: "src/token.rs".into(),
        start: third,
        end: third,
    });
    wait_state!(cx, env, |s| active_review(s)
        .and_then(|review| review.threads.found.as_ref())
        .is_some_and(|found| found.threads.iter().any(|thread| &*thread
            .notes[0]
            .body
            == "Once?"
            && thread.spot == moved)));
}

// AC 41
// GIVEN !482 with nothing new
// WHEN Ctrl+Shift+R is pressed
// THEN "Up to date" shows
// WHEN "Refresh the review" is run from the palette
// THEN "Up to date" shows again
// AND the shortcut list has the row "Refresh the review"
#[gpui_kit::test]
async fn a_refresh_with_nothing_new_says_so(cx: &mut TestAppContext) {
    let mut env = start(cx, fixture_server, Core::state).await;
    open_loaded!(cx, env);

    press(cx, env.window, "secondary-shift-r");
    wait_state!(cx, env, |s| matches!(s.refresh, Refresh::Done(_)));

    assert_eq!(status(cx, env.window).as_deref(), Some("Up to date"));
    let first = env.state.borrow().refresh;
    advance(cx, env.window, PAST_MESSAGE);
    assert_eq!(status(cx, env.window), None);

    run_command(cx, env.window, "Refresh the review");
    wait_state!(cx, env, |s| matches!(s.refresh, Refresh::Done(_))
        && s.refresh != first);

    assert_eq!(status(cx, env.window).as_deref(), Some("Up to date"));
    run_command(cx, env.window, "Keyboard shortcuts");
    input(cx, env.window, "Refresh the review");
    assert!(
        palette_rows(cx, env.window)
            .iter()
            .any(|row| row == "Refresh the review")
    );
}

// AC 42
// GIVEN !482 on its diff
// WHEN the answer to a refresh is held for 200 ms
// THEN "Loading !482…" shows and the diff is still drawn
// WHEN the answer to a look is held
// THEN no "Loading !482…" shows
#[gpui_kit::test]
async fn only_a_refresh_says_it_loads(cx: &mut TestAppContext) {
    let closed = Arc::new(AtomicBool::new(false));
    let (arrived, requests) = mpsc::channel();
    let (release, held) = mpsc::channel();
    let mut env = start(cx, gated(closed.clone(), arrived, held), Core::state).await;
    open_loaded!(cx, env);
    onto_the_diff(cx, &env);

    closed.store(true, Ordering::SeqCst);
    press(cx, env.window, "secondary-shift-r");
    wait_state!(cx, env, |s| matches!(s.refresh, Refresh::Running(_)));
    requests.recv_timeout(TIMEOUT).expect("the refresh");
    advance(cx, env.window, HELD);

    assert!(shows(cx, env.window, "Loading !482…"));
    assert!(!buttons(cx, env.window, "Select Modified line 1").is_empty());
    release.send(()).unwrap();
    wait_state!(cx, env, |s| matches!(s.refresh, Refresh::Done(_)));

    refocus(cx, env.window);
    wait_state!(cx, env, |s| matches!(s.refresh, Refresh::Looking(_)));
    requests.recv_timeout(TIMEOUT).expect("the look");
    advance(cx, env.window, HELD);

    assert!(!shows(cx, env.window, "Loading !482…"));
    release.send(()).unwrap();
    wait_state!(cx, env, |s| s.refresh == Refresh::Idle);
}

// AC 42a
// GIVEN !482 with the newest commit unchecked
// WHEN the answer to a refresh is held for 200 ms
// THEN "Loading !482…" shows, never a commit id
// WHEN after a push the git job of the new version is held for 200 ms
// THEN "Loading !482…" shows, never a commit id
#[gpui_kit::test]
async fn a_narrowed_refresh_loads_the_mr_not_a_commit(cx: &mut TestAppContext) {
    let closed = Arc::new(AtomicBool::new(false));
    let (arrived, requests) = mpsc::channel();
    let (release, held) = mpsc::channel();
    let mut env = start(cx, gated(closed.clone(), arrived, held), Core::state).await;
    open_loaded!(cx, env);
    click(cx, env.window, "sidebar-tab-history");
    click(cx, env.window, format!("check-{}", env.origin.head));
    wait_state!(cx, env, |s| narrowed_to_token(s));
    wait_ready(cx, &env).await;

    closed.store(true, Ordering::SeqCst);
    press(cx, env.window, "secondary-shift-r");
    wait_state!(cx, env, |s| matches!(s.refresh, Refresh::Running(_)));
    requests.recv_timeout(TIMEOUT).expect("the refresh");
    advance(cx, env.window, HELD);

    says_loading_the_mr(cx, env.window);
    closed.store(false, Ordering::SeqCst);
    release.send(()).unwrap();
    wait_state!(cx, env, |s| matches!(s.refresh, Refresh::Done(_)));

    env.origin.push();
    let gate = GitGate::close(&env);
    press(cx, env.window, "secondary-shift-r");
    wait_state!(cx, env, |s| matches!(s.refresh, Refresh::Running(_))
        && loads_in_place(s));
    advance(cx, env.window, HELD);

    says_loading_the_mr(cx, env.window);
    gate.release();
    let head = env.origin.next_head.clone();
    wait_state!(cx, env, |s| shows_version(s, &head));
}

// AC 43
// GIVEN "Couldn't load !482" after a 503
// WHEN Ctrl+Shift+R is pressed
// THEN the MR is opened again, as with "Retry"
#[gpui_kit::test]
async fn the_refresh_key_retries_a_failed_open(cx: &mut TestAppContext) {
    let mut env = start(cx, fails_once, Core::state).await;
    open_mr(cx, env.window, "!482");
    wait_for_text(cx, env.window, "Couldn't load !482").await;

    press(cx, env.window, "secondary-shift-r");

    wait_state!(cx, env, |s| active_review(s).is_some_and(|review| {
        review.load == Load::Ready
            && review
                .files
                .iter()
                .any(|file| &*file.new_path == "src/log.rs")
            && matches!(review.target, Target::Mr { .. })
    }));
    assert_eq!(mr_gets(&env.server), 2);
}
