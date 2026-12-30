#![cfg(unix)]
#![allow(clippy::disallowed_methods, clippy::disallowed_types)]

use std::env;
use std::fs;
use std::future::Future;
use std::process::Command;
use std::slice;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use gpui_kit::base::test_support::texts;
use gpui_kit::component::diff::{DiffLinePosition, DiffSide};
use gpui_kit::http_client::{FakeHttpClient, Response};
use gpui_kit::test::{TestAppContextExt, TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Bounds, ElementId, Entity, Focusable, FutureExt as _,
    MouseButton, Pixels, Point, Role, ScrollDelta, Size, TestAppContext, Window, WindowOptions,
    point, px, size,
};
use rever::commands::thread_rows;
use rever::drafts::{Place, location, place_threads};
use rever::overview::{OverviewItem, overview_items};
use rever::review_pane::{Cursor, ReviewPane};
use rever::targets::active_review;
use rever::workspace::{Workspace, apply_settings, bind_keys};
use rever_core::{
    Anchor, Core, CoreConfig, DiffRefs, DraftInput, FileDiff, FileKind, FileStatus, Forge, JobId,
    LineRef, LineSide, Listing, Load, MrInfo, MrState, Note, ProjectId, ProjectLoad, Review,
    ReviewId, Settings, Source, Spot, State, Stored, Target, Thread, ThreadList, ThreadSource,
    Threads, UiMsg,
};
use rever_testkit::{Answer, FakeGitLab, MrOrigin, build_mr_origin, own_git};
use rever_ui::Metrics;
use tempfile::TempDir;

const TIMEOUT: Duration = Duration::from_secs(10);
const TOKEN: &str = "glpat-e14-secret";
const GITHUB_TOKEN: &str = "ghp_e29secret";
const PENDING_REVIEW: &str = r#"{"message":"Validation Failed","errors":[{"resource":"PullRequestReview","code":"custom","field":"user_id","message":"user_id can only have one pending review per pull request"}]}"#;
const NOTE_PADDING: Pixels = px(6.);
const GITHUB_NOTES: [u64; 9] = [2101, 2102, 2103, 2104, 2105, 2106, 3101, 3102, 4101];
const RESOLVED_ROW: Pixels = px(28.);
const COMMENT_WIDTH: Pixels = px(760.);
const LOW_WINDOW: Size<Pixels> = size(px(1280.), px(500.));
const FLAT_WINDOW: Size<Pixels> = size(px(760.), px(420.));
const NARROW_WINDOW: Size<Pixels> = size(px(560.), px(2000.));
const TALL_WINDOW: Size<Pixels> = size(px(1280.), px(2000.));
const STATUS_BAR: Pixels = px(30.);
const BORDERS: Pixels = px(3.);
const HEADER_PADDING: Pixels = px(8.);
const TABS_TO_ROW: usize = 5;
const SMALL_STACK: usize = 1 << 20;
const TOLERANCE: Pixels = px(1.);
const LINK_X: f32 = 4.;
const SCROLL_TOP: f32 = 5000.;
const MAX_TABS: usize = 40;
const CUT_OFF: Pixels = px(60.);
const FIXTURE_NOTES: [u64; 9] = [1126, 1129, 1130, 1131, 1132, 1133, 1134, 1135, 1136];

// taller than the app's own window, so the whole Overview is on screen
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
    _dir: TempDir,
    origin: MrOrigin,
    host: String,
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
    ($cx:expr, $env:expr, $query:expr) => {{
        open_mr($cx, $env.window, $query);
        wait_state!($cx, $env, |s| threads_loaded(s));
        wait_ready($cx, &$env).await;
    }};
}

macro_rules! add_draft {
    ($cx:expr, $env:expr) => {{
        let review_id = active_review(&$env.state.borrow()).unwrap().review_id;
        save_draft($cx, &$env, review_id);
        wait_state!($cx, $env, |s| has_draft(s));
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
    start_account(cx, "", TOKEN, serve, receiver).await
}

async fn start_github<R>(
    cx: &mut TestAppContext,
    serve: impl FnOnce(&MrOrigin) -> FakeGitLab,
    receiver: fn(&Core) -> R,
) -> Env<R> {
    start_account(cx, "forge = \"github\"\n", GITHUB_TOKEN, serve, receiver).await
}

// the account's extra settings line and its stored token
async fn start_account<R>(
    cx: &mut TestAppContext,
    forge: &str,
    token: &str,
    serve: impl FnOnce(&MrOrigin) -> FakeGitLab,
    receiver: fn(&Core) -> R,
) -> Env<R> {
    init_app(cx);
    let dir = TempDir::new().unwrap();
    let origin = build_mr_origin(dir.path());
    let url = serve(&origin).url;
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
        _dir: dir,
        origin,
        host,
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

fn threads_failed(state: &State) -> bool {
    active_review(state).is_some_and(|review| {
        review.load == Load::Ready && matches!(review.threads.load, Load::Failed(_))
    })
}

fn has_draft(state: &State) -> bool {
    active_review(state).is_some_and(|review| !review.drafts.is_empty())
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

fn on_overview<R>(cx: &TestAppContext, env: &Env<R>) -> bool {
    let pane = pane(cx, env);
    cx.read(|cx| pane.read(cx).on_overview())
}

fn cursor<R>(cx: &TestAppContext, env: &Env<R>) -> Option<Cursor> {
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

fn save_draft<R>(cx: &mut TestAppContext, env: &Env<R>, review_id: ReviewId) {
    let line = LineRef {
        side: LineSide::New,
        line: 1,
    };
    let draft = DraftInput {
        draft_id: None,
        anchor: Anchor::Line {
            path: "src/token.rs".into(),
            start: line,
            end: line,
        },
        quote: "+pub fn refresh() {".into(),
        body: "Check this".into(),
        at: None,
    };
    pane(cx, env).update(cx, |_, cx| cx.emit(UiMsg::SaveDraft(review_id, draft)));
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

fn top_of(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) -> Pixels {
    let bounds = found(cx, window, text);
    bounds
        .first()
        .unwrap_or_else(|| panic!("{text:?} is not shown"))
        .top()
}

// Changes repeats the file names, so a header is looked up inside the pane's body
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

async fn wait_for_label(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str) {
    cx.wait_for(window, TIMEOUT, |window, _| {
        !window.find_all_by_label(label).is_empty()
    })
    .await;
}

fn label_bounds(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str) -> Bounds<Pixels> {
    cx.update_window(window, |_, window, _| window.find_by_label(label).bounds())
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

fn selected(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> Option<bool> {
    cx.update_window(window, |_, window, _| window.find(id).selected())
        .unwrap()
}

fn change_rows(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<(String, String)> {
    cx.update_window(window, |_, window, _| {
        let shown = texts(window);
        let mut rows: Vec<(String, String)> = Vec::new();
        for element in window.elements() {
            let Some(id) = element.path().last().map(ToString::to_string) else {
                continue;
            };
            if !element.visible()
                || !id.starts_with("change-")
                || rows.iter().any(|(seen, _)| *seen == id)
            {
                continue;
            }
            let bounds = element.bounds();
            let text = shown
                .iter()
                .find(|text| text.visible() && bounds.contains(&text.bounds().origin))
                .map(|text| text.text().to_string())
                .unwrap_or_default();
            rows.push((id, text));
        }
        rows
    })
    .unwrap()
}

fn run_command(cx: &mut TestAppContext, window: AnyWindowHandle, query: &str) {
    press(cx, window, "secondary-shift-p");
    input(cx, window, query);
    press(cx, window, "enter");
}

fn palette_rows(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<(String, Vec<String>)> {
    cx.update_window(window, |_, window, _| {
        window
            .within("palette")
            .find_all_by_role(Role::ListBoxOption)
            .iter()
            .map(|row| {
                // the texts under the overlay lie inside the rows' bounds too
                let shown = texts(window)
                    .iter()
                    .filter(|shown| shown.visible() && shown.path().starts_with(row.path()))
                    .map(|shown| shown.text().to_string())
                    .collect();
                (row.label().unwrap_or_default().to_string(), shown)
            })
            .collect()
    })
    .unwrap()
}

fn pick_thread(cx: &mut TestAppContext, window: AnyWindowHandle, row: usize) {
    run_command(cx, window, "Go to thread");
    for _ in 0..row {
        press(cx, window, "down");
    }
    press(cx, window, "enter");
}

// AC 18
// GIVEN the fixture's !482
// WHEN it is opened
// THEN "Fix token refresh race", "devbot", the three general notes, "Internal note",
//      "Outdated threads" and "src/token.rs:31" show from top to bottom
// AND no "Draft", "Merged", "Closed" or "Not in this diff" shows
// AND the button reads "!482 Fix token refresh race"
// AND the first row of Changes is "Overview" and it is selected, as list too
#[gpui_kit::test]
async fn an_mr_opens_on_its_overview(cx: &mut TestAppContext) {
    let mut env = start(cx, fixture_server, Core::state).await;
    open_loaded!(cx, env, "!482");
    wait_for_text(cx, env.window, "Ask security before the merge.").await;

    // "Internal note" stands on the author line, above the third note's text
    let order = [
        "Fix token refresh race",
        "devbot",
        "Does this also fix the 401 spikes we saw on Monday?",
        "Yes. The new test reproduces it.",
        "Internal note",
        "Ask security before the merge.",
        "Outdated threads",
        "src/token.rs:31",
    ];
    let tops: Vec<_> = order
        .iter()
        .map(|text| top_of(cx, env.window, text))
        .collect();
    assert!(tops.windows(2).all(|pair| pair[0] < pair[1]), "{tops:?}");
    for text in ["Draft", "Merged", "Closed", "Not in this diff"] {
        assert!(!shows(cx, env.window, text), "{text}");
    }
    assert_eq!(
        label(cx, env.window, "target-picker").as_deref(),
        Some("!482 Fix token refresh race")
    );

    let first = ("change-/overview".to_string(), "Overview".to_string());
    assert_eq!(change_rows(cx, env.window).first(), Some(&first));
    assert_eq!(selected(cx, env.window, "change-/overview"), Some(true));

    run_command(cx, env.window, "Show files as tree or list");

    assert_eq!(change_rows(cx, env.window).first(), Some(&first));
    assert_eq!(selected(cx, env.window, "change-/overview"), Some(true));
}

// AC 18a
// GIVEN a thread on a file the diff doesn't have
// WHEN the diff still loads
// THEN the Overview has only its head and the comment field
// WHEN the diff is there
// THEN "Not in this diff" and the thread follow
#[test]
fn a_loading_diff_misses_nothing() {
    let gone = Spot::Diff(lines_of("src/gone.rs", LineSide::New, 1, 1));
    let mut review = review_of(mr_target(), Vec::new(), vec![thread_of("gone", gone, "x")]);
    let threads = place_threads(&review);

    review.load = Load::Loading { job_id: JobId(1) };
    assert_eq!(
        overview_items(&review, &threads),
        [OverviewItem::Head, OverviewItem::Field]
    );

    review.load = Load::Ready;
    assert_eq!(
        overview_items(&review, &threads),
        [
            OverviewItem::Head,
            OverviewItem::Field,
            OverviewItem::Heading("Not in this diff"),
            OverviewItem::Thread("gone".into()),
        ]
    );
}

// AC 18b
// GIVEN !482 on its Overview in a window 500 px high
// WHEN End is pressed
// THEN the last comment shows and the title doesn't
// WHEN Home is pressed
// THEN the title shows
// WHEN Down, Up and Page Down are pressed
// THEN the title is 21 px higher, back, and out of view
#[gpui_kit::test]
async fn keys_scroll_the_overview(cx: &mut TestAppContext) {
    let mut env = start(cx, fixture_server, Core::state).await;
    open_loaded!(cx, env, "!482");
    cx.simulate_window_resize(env.window, LOW_WINDOW);
    settle(cx, env.window);
    let title = "Fix token refresh race";
    let last = "Fixed by comparing Instants.";
    let at = top_of(cx, env.window, title);
    assert!(!shows(cx, env.window, last));

    press(cx, env.window, "end");
    assert!(shows(cx, env.window, last));
    assert!(!shows(cx, env.window, title));

    press(cx, env.window, "home");
    assert_eq!(top_of(cx, env.window, title), at);

    press(cx, env.window, "down");
    assert_eq!(top_of(cx, env.window, title), at - px(21.));
    press(cx, env.window, "up");
    assert_eq!(top_of(cx, env.window, title), at);

    press(cx, env.window, "pagedown");
    assert!(!shows(cx, env.window, title));
}

// AC 19
// GIVEN the fixture's !471, which is merged
// WHEN it is opened
// THEN "Drop legacy session store" and "Merged" show
#[gpui_kit::test]
async fn a_merged_mr_says_so(cx: &mut TestAppContext) {
    let mut env = start(cx, fixture_server, Core::state).await;

    open_loaded!(cx, env, "!471");

    wait_for_text(cx, env.window, "Drop legacy session store").await;
    assert!(shows(cx, env.window, "Merged"));
}

fn mr_target() -> Target {
    Target::Mr {
        forge: Forge::GitLab,
        project: "gitlab.test/acme/api".into(),
        number: 482,
    }
}

fn head_sha() -> Arc<str> {
    "3".repeat(40).into()
}

fn review_of(target: Target, files: Vec<Arc<FileDiff>>, threads: Vec<Arc<Thread>>) -> Review {
    Review {
        review_id: ReviewId(1),
        project_id: ProjectId(0),
        target,
        load: Load::Ready,
        loaded: true,
        offline: None,
        files: files.into(),
        commits: Arc::from([]),
        expanded: Arc::from([]),
        history: mr_target(),
        viewed: Arc::default(),
        listing: Listing::Idle,
        open_file: None,
        drafts: Arc::default(),
        stored: Stored::Loaded,
        staging: Arc::default(),
        part: Default::default(),
        shown: Default::default(),
        diff_refs: Some(DiffRefs {
            base_sha: "1".repeat(40).into(),
            start_sha: "2".repeat(40).into(),
            head_sha: head_sha(),
        }),
        mr: Some(Arc::new(MrInfo {
            title: "Fix token refresh race".into(),
            state: MrState::Open,
            author: "devbot".into(),
            description: "".into(),
            project_url: "http://gitlab.test/acme/api".into(),
        })),
        threads: Threads {
            load: Load::Ready,
            found: Some(ThreadList {
                me: Some(7),
                threads: threads.into(),
            }),
        },
        load_id: JobId(0),
        message: Default::default(),
        past: Default::default(),
    }
}

fn thread_of(thread_id: &str, spot: Spot, shown: &str) -> Arc<Thread> {
    Arc::new(Thread {
        thread_id: thread_id.into(),
        source: ThreadSource::Discussion,
        spot,
        resolved: Some(false),
        can_resolve: true,
        notes: vec![Note {
            note_id: 1,
            author_id: 9,
            author: "devbot".into(),
            internal: false,
            shown: shown.into(),
            body: shown.into(),
        }],
    })
}

fn lines_of(path: &str, side: LineSide, start: u32, end: u32) -> Anchor {
    Anchor::Line {
        path: path.into(),
        start: LineRef { side, line: start },
        end: LineRef { side, line: end },
    }
}

// AC 20
// GIVEN src/a.rs with 12 lines, line 6 changed
// AND threads on new 6, new 9, new 1, old 6, new 5 to 6, the file, src/gone.rs, a general
//     and an outdated one
// AND one that starts on old 6 and ends on new 6
// WHEN they are placed in the whole MR
// THEN they are on a line, a line, the file, a line, line 6, the file, gone, gone, gone, line 6
// WHEN the target is the commit of the MR's head, or a range that ends there
// THEN old 6 and old 6 to new 6 are on the file and the others are as before
// WHEN the target is another commit
// THEN every thread that had a line is on the file
#[test]
fn threads_find_their_place() {
    let body: String = (1..=12)
        .map(|line| match line {
            6 => "-line6\n+LINE6\n".to_string(),
            line => format!(" line{line}\n"),
        })
        .collect();
    let patch = format!(
        "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,12 +1,12 @@\n{body}"
    );
    let file = Arc::new(FileDiff {
        old_path: "src/a.rs".into(),
        new_path: "src/a.rs".into(),
        status: FileStatus::Modified,
        old_mode: 0o100644,
        new_mode: 0o100644,
        kind: FileKind::Text,
        added: 1,
        removed: 1,
        patch: patch.into(),
        generated: false,
        full_context: true,
        blob: "".into(),
    });

    let new = |start, end| Spot::Diff(lines_of("src/a.rs", LineSide::New, start, end));
    let spots = [
        ("new6", new(6, 6)),
        ("new9", new(9, 9)),
        ("new1", new(1, 1)),
        (
            "old6",
            Spot::Diff(lines_of("src/a.rs", LineSide::Old, 6, 6)),
        ),
        ("range", new(5, 6)),
        (
            "file",
            Spot::Diff(Anchor::File {
                path: "src/a.rs".into(),
            }),
        ),
        (
            "gone",
            Spot::Diff(lines_of("src/gone.rs", LineSide::New, 1, 1)),
        ),
        ("general", Spot::General),
        (
            "outdated",
            Spot::Outdated(lines_of("src/a.rs", LineSide::New, 6, 6)),
        ),
        (
            "mixed",
            Spot::Diff(Anchor::Line {
                path: "src/a.rs".into(),
                start: LineRef {
                    side: LineSide::Old,
                    line: 6,
                },
                end: LineRef {
                    side: LineSide::New,
                    line: 6,
                },
            }),
        ),
    ];
    let threads: Vec<_> = spots
        .iter()
        .map(|(thread_id, spot)| thread_of(thread_id, spot.clone(), "x"))
        .collect();
    let places = |target: Target| -> Vec<Place> {
        let placed = place_threads(&review_of(target, vec![file.clone()], threads.clone()));
        spots
            .iter()
            .map(|(thread_id, _)| {
                placed
                    .iter()
                    .find(|item| &*item.thread.thread_id == *thread_id)
                    .unwrap_or_else(|| panic!("{thread_id} is not placed"))
                    .place
                    .clone()
            })
            .collect()
    };

    let line = |side, line| Place::Line(DiffLinePosition::new("src/a.rs", side, line));
    let on_file = Place::File("src/a.rs".into());
    let mut expected = vec![
        line(DiffSide::Modified, 6),
        line(DiffSide::Modified, 9),
        on_file.clone(),
        line(DiffSide::Original, 6),
        line(DiffSide::Modified, 6),
        on_file.clone(),
        Place::Gone,
        Place::Gone,
        Place::Gone,
        line(DiffSide::Modified, 6),
    ];
    assert_eq!(places(mr_target()), expected);

    expected[3] = on_file.clone();
    expected[9] = on_file.clone();
    assert_eq!(places(Target::Commit { sha: head_sha() }), expected);
    let to_head = Target::Range {
        from: "4".repeat(40).into(),
        to: head_sha(),
    };
    assert_eq!(places(to_head), expected);

    for place in &mut expected {
        if matches!(place, Place::Line(_)) {
            *place = on_file.clone();
        }
    }
    let other = Target::Commit {
        sha: "4".repeat(40).into(),
    };
    assert_eq!(places(other), expected);
}

// AC 21
// GIVEN !482 on its Overview
// WHEN ] is pressed
// THEN the diff shows, with "You" and "Should this retry more than once?" under line 2 of
//      src/token.rs and "New module." under the header of src/log.rs
// AND Changes selects the file
// WHEN the row "Overview" is clicked
// THEN the Overview shows and Changes selects "Overview"
#[gpui_kit::test]
async fn threads_stand_in_the_diff(cx: &mut TestAppContext) {
    let mut env = start(cx, fixture_server, Core::state).await;
    open_loaded!(cx, env, "!482");
    assert!(on_overview(cx, &env));

    press(cx, env.window, "]");

    assert!(!on_overview(cx, &env));
    let line_two = label_bounds(cx, env.window, "Select Modified line 2");
    let line_three = label_bounds(cx, env.window, "Select Modified line 3");
    let you = top_of(cx, env.window, "You");
    let asked = top_of(cx, env.window, "Should this retry more than once?");
    assert!(you >= line_two.bottom() - TOLERANCE);
    assert!(you < asked && asked < line_three.top());

    let log_header = top_in_body(cx, env.window, "log.rs");
    let token_header = top_in_body(cx, env.window, "token.rs");
    let added = top_of(cx, env.window, "New module.");
    assert!(log_header < added && added < token_header);
    assert!(added < top_of(cx, env.window, "Log the tenant too?"));
    assert_eq!(selected(cx, env.window, "change-src/log.rs"), Some(true));
    assert_eq!(selected(cx, env.window, "change-/overview"), Some(false));

    click(cx, env.window, "change-/overview");

    assert!(on_overview(cx, &env));
    assert_eq!(selected(cx, env.window, "change-/overview"), Some(true));
}

// AC 21a
// GIVEN !482 on its Overview
// WHEN c, Ctrl+O and v are pressed
// THEN "No line to comment on", "No file to open" and "No file to mark as viewed" show
// AND the Overview stays
#[gpui_kit::test]
async fn keys_for_a_line_say_there_is_none(cx: &mut TestAppContext) {
    let mut env = start(cx, fixture_server, Core::state).await;
    open_loaded!(cx, env, "!482");

    for (key, said) in [
        ("c", "No line to comment on"),
        ("secondary-o", "No file to open"),
        ("v", "No file to mark as viewed"),
    ] {
        press(cx, env.window, key);
        assert_eq!(
            label(cx, env.window, "status-message").as_deref(),
            Some(said)
        );
        assert!(on_overview(cx, &env));
    }
}

// AC 21b
// GIVEN !482 with its base as its head, so without changes
// WHEN it is opened
// THEN the Overview shows
// WHEN Shift+N is pressed
// THEN "No comments in this diff" shows
// WHEN j is pressed
// THEN "No changed files" shows
#[gpui_kit::test]
async fn an_mr_without_changes_can_be_left(cx: &mut TestAppContext) {
    let serve = |origin: &MrOrigin| {
        let answer = origin.answer(TOKEN);
        let (base, head) = (origin.base.clone(), origin.head.clone());
        FakeGitLab::start(move |request| {
            let mut answer = answer(request);
            if request.path.ends_with("/merge_requests/482") {
                let body = String::from_utf8(answer.body).unwrap();
                answer.body = body.replace(&head, &base).into_bytes();
            }
            answer
        })
    };
    let mut env = start(cx, serve, Core::state).await;
    open_loaded!(cx, env, "!482");
    assert!(on_overview(cx, &env));

    press(cx, env.window, "shift-n");
    assert_eq!(
        label(cx, env.window, "status-message").as_deref(),
        Some("No comments in this diff")
    );

    press(cx, env.window, "j");
    assert!(!on_overview(cx, &env));
    assert!(shows(cx, env.window, "No changed files"));
}

// AC 21c
// GIVEN !482 on its Overview, its diff parsed and never drawn
// WHEN Shift+N is pressed and nothing else happens
// THEN the comments in the diff are 760 px wide, as in a diff drawn before
#[gpui_kit::test]
async fn the_first_diff_fills_the_pane(cx: &mut TestAppContext) {
    let mut env = start(cx, fixture_server, Core::state).await;
    open_loaded!(cx, env, "!482");
    assert!(on_overview(cx, &env));

    // `press` would draw the second frame this is about
    cx.simulate_keystrokes(env.window, "shift-n");

    let row = label_bounds(cx, env.window, "Resolved thread by Priya Raman");
    assert_eq!(row.size.width, COMMENT_WIDTH);
}

// AC 21d
// GIVEN !482 on its Overview, and a server that then answers 503 for it
// WHEN !482 is picked again and "Couldn't load !482" shows
// AND the command palette's key is pressed
// THEN the palette opens
#[gpui_kit::test]
async fn keys_work_after_a_failed_reload(cx: &mut TestAppContext) {
    let down = Arc::new(AtomicBool::new(false));
    let switch = down.clone();
    let serve = move |origin: &MrOrigin| {
        let answer = origin.answer(TOKEN);
        FakeGitLab::start(move |request| {
            if down.load(Ordering::SeqCst) && request.path.ends_with("/merge_requests/482") {
                return unavailable();
            }
            answer(request)
        })
    };
    let mut env = start(cx, serve, Core::state).await;
    open_loaded!(cx, env, "!482");
    assert!(on_overview(cx, &env));

    switch.store(true, Ordering::SeqCst);
    open_mr(cx, env.window, "!482");
    wait_state!(cx, env, |s| {
        active_review(s).is_some_and(|review| matches!(review.load, Load::Failed(_)))
    });
    wait_for_text(cx, env.window, "Couldn't load !482").await;

    cx.simulate_keystrokes(env.window, "secondary-shift-p");
    settle(cx, env.window);
    assert!(!palette_rows(cx, env.window).is_empty());
}

// AC 21e
// GIVEN !482 with both files viewed
// WHEN viewed files are hidden
// THEN "Every file is viewed" stands below the row "Overview"
#[gpui_kit::test]
async fn the_note_leaves_the_overview_row_free(cx: &mut TestAppContext) {
    let mut env = start(cx, fixture_server, Core::state).await;
    open_loaded!(cx, env, "!482");
    press(cx, env.window, "]");
    press(cx, env.window, "v");
    press(cx, env.window, "v");
    wait_state!(cx, env, |s| {
        active_review(s).is_some_and(|review| review.viewed.len() == 2)
    });

    run_command(cx, env.window, "Hide viewed files");

    wait_for_text(cx, env.window, "Every file is viewed").await;
    let row = cx
        .update_window(env.window, |_, window, _| {
            window.find("change-/overview").bounds()
        })
        .unwrap();
    assert!(top_of(cx, env.window, "Every file is viewed") >= row.bottom());
}

// AC 22
// GIVEN the resolved thread of Priya Raman in the diff
// THEN "Priya Raman", "Log the tenant too?" and "Resolved" show in one row of 28 px
// WHEN it is clicked
// THEN the note shows below the row
// WHEN it is clicked again
// THEN it is one row
// AND nothing but that row stands between the line and the next file
#[gpui_kit::test]
async fn resolved_threads_are_one_row(cx: &mut TestAppContext) {
    let mut env = start(cx, fixture_server, Core::state).await;
    open_loaded!(cx, env, "!482");
    press(cx, env.window, "]");

    let name = "Resolved thread by Priya Raman";
    let row = label_bounds(cx, env.window, name);
    assert_eq!(row.size.height, RESOLVED_ROW);
    for text in ["Priya Raman", "Log the tenant too?", "Resolved"] {
        let inside = found(cx, env.window, text)
            .iter()
            .any(|bounds| row.contains(&bounds.center()));
        assert!(inside, "{text} is not in the row");
    }
    let note_below = |cx: &mut TestAppContext| {
        let row = label_bounds(cx, env.window, name);
        found(cx, env.window, "Log the tenant too?")
            .iter()
            .any(|bounds| bounds.top() >= row.bottom() - TOLERANCE)
    };
    assert!(!note_below(cx));

    click_point(cx, env.window, row.center());
    assert!(note_below(cx));

    let row = label_bounds(cx, env.window, name);
    click_point(cx, env.window, row.center());
    assert!(!note_below(cx));
    let row = label_bounds(cx, env.window, name);
    assert_eq!(row.size.height, RESOLVED_ROW);
    let (line, next) = cx
        .update_window(env.window, |_, window, _| {
            let line = window
                .elements()
                .iter()
                .filter(|found| found.label() == Some("Select Modified line 1"))
                .map(|found| found.bounds().bottom())
                .find(|bottom| *bottom < row.bottom());
            (line, window.find("header-src/token.rs").bounds().top())
        })
        .unwrap();
    assert!(row.top() - line.unwrap() <= BORDERS, "{line:?} {row:?}");
    assert!(next - row.bottom() <= HEADER_PADDING, "{next:?} {row:?}");
}

// AC 22a
// GIVEN the resolved thread of Priya Raman in the diff
// WHEN Tab is pressed five times, which takes the focus to its row, then Enter
// THEN the note shows below the row
#[gpui_kit::test]
async fn a_resolved_thread_opens_by_key(cx: &mut TestAppContext) {
    let mut env = start(cx, fixture_server, Core::state).await;
    open_loaded!(cx, env, "!482");
    press(cx, env.window, "]");
    let name = "Resolved thread by Priya Raman";
    for _ in 0..TABS_TO_ROW {
        press(cx, env.window, "tab");
    }
    press(cx, env.window, "enter");

    let row = label_bounds(cx, env.window, name);
    let below = found(cx, env.window, "Log the tenant too?")
        .iter()
        .any(|bounds| bounds.top() >= row.bottom() - TOLERANCE);
    assert!(below);
}

// AC 23
// GIVEN !482 on its Overview, with a draft on line 1 of src/token.rs
// WHEN Shift+N is pressed four times
// THEN the cursor is on the file src/log.rs, the draft, line 2 of src/token.rs, src/log.rs again
// WHEN Shift+P is pressed
// THEN it is on line 2 of src/token.rs
#[gpui_kit::test]
async fn keys_visit_open_threads(cx: &mut TestAppContext) {
    let mut env = start(cx, fixture_server, Core::state).await;
    open_loaded!(cx, env, "!482");
    add_draft!(cx, env);
    assert!(on_overview(cx, &env));
    let log = Some(Cursor::File("src/log.rs".into()));
    let draft = on_new_line("src/token.rs", 1);
    let asked = on_new_line("src/token.rs", 2);

    for expected in [&log, &draft, &asked, &log] {
        press(cx, env.window, "shift-n");
        assert!(!on_overview(cx, &env));
        assert_eq!(&cursor(cx, &env), expected);
    }

    press(cx, env.window, "shift-p");
    assert_eq!(cursor(cx, &env), asked);
}

// AC 23a
// GIVEN !482 in a window 420 px high
// WHEN Shift+N is pressed twice
// THEN the thread on line 2 of src/token.rs is in view, not only its line
#[gpui_kit::test]
async fn a_jump_shows_the_thread(cx: &mut TestAppContext) {
    let mut env = start(cx, fixture_server, Core::state).await;
    open_loaded!(cx, env, "!482");
    cx.simulate_window_resize(env.window, FLAT_WINDOW);
    settle(cx, env.window);

    for _ in 0..2 {
        cx.simulate_keystrokes(env.window, "shift-n");
        settle(cx, env.window);
    }

    assert_eq!(cursor(cx, &env), on_new_line("src/token.rs", 2));
    let first = found(cx, env.window, "Should this retry more than once?")[0];
    assert!(
        first.bottom() <= FLAT_WINDOW.height - STATUS_BAR,
        "{first:?}"
    );
}

// AC 24
// GIVEN !482 with a draft on line 1 of src/token.rs
// WHEN "Go to thread…" is run
// THEN the rows are the four open threads with their places, then the draft
// WHEN the last thread is picked
// THEN the Overview shows it
// WHEN the second is picked
// THEN the diff shows
// WHEN the last thread is picked in a window 500 px high
// THEN the Overview shows it
#[gpui_kit::test]
async fn go_to_thread_lists_them(cx: &mut TestAppContext) {
    let mut env = start(cx, fixture_server, Core::state).await;
    open_loaded!(cx, env, "!482");
    add_draft!(cx, env);

    run_command(cx, env.window, "Go to thread");
    let rows = palette_rows(cx, env.window);
    let expected = [
        ("New module.", "log.rs"),
        ("Should this retry more than once?", "token.rs:2"),
        (
            "Does this also fix the 401 spikes we saw on Monday?",
            "Overview",
        ),
        ("This returns true one second early.", "token.rs:31"),
        ("Check this", "token.rs:1"),
    ];
    assert_eq!(rows.len(), expected.len(), "{rows:?}");
    for ((label, shown), (first_line, place)) in rows.iter().zip(expected) {
        assert_eq!(label, first_line);
        assert!(shown.iter().any(|text| text == place), "{place}: {shown:?}");
    }
    press(cx, env.window, "escape");

    press(cx, env.window, "]");
    assert!(!on_overview(cx, &env));
    pick_thread(cx, env.window, 3);
    assert!(on_overview(cx, &env));
    assert!(shows(cx, env.window, "This returns true one second early."));

    pick_thread(cx, env.window, 1);
    assert!(!on_overview(cx, &env));
    assert!(shows(cx, env.window, "Should this retry more than once?"));

    cx.simulate_window_resize(env.window, LOW_WINDOW);
    settle(cx, env.window);
    pick_thread(cx, env.window, 3);
    assert!(shows(cx, env.window, "This returns true one second early."));
}

// AC 24a
// GIVEN a thread whose first line has 500 letters
// THEN its row in "Go to thread…" has the first 200
#[test]
fn a_long_line_is_cut_in_the_list() {
    let thread = thread_of("long", Spot::General, &"a".repeat(500));
    let threads = place_threads(&review_of(mr_target(), Vec::new(), vec![thread]));

    let rows = thread_rows(&threads, &[]);

    assert_eq!(rows[0].label, "a".repeat(200));
}

// AC 25
// GIVEN !482 on its Overview
// WHEN the newest commit is unchecked in History
// THEN the diff shows, with the thread of src/token.rs on the file, "token.rs:2" in its head
// WHEN the Overview is opened
// THEN "Not in this diff" lists "Log the tenant too?" and "New module."
#[gpui_kit::test]
async fn a_commit_shows_its_diff(cx: &mut TestAppContext) {
    let mut env = start(cx, fixture_server, Core::state).await;
    open_loaded!(cx, env, "!482");
    assert!(on_overview(cx, &env));

    click(cx, env.window, "sidebar-tab-history");
    click(cx, env.window, format!("check-{}", env.origin.head));
    wait_state!(cx, env, |s| narrowed_to_token(s));
    wait_ready(cx, &env).await;

    assert!(!on_overview(cx, &env));
    let line_one = label_bounds(cx, env.window, "Select Modified line 1").top();
    assert!(top_of(cx, env.window, "token.rs:2") < line_one);
    assert!(top_of(cx, env.window, "Should this retry more than once?") < line_one);

    click(cx, env.window, "sidebar-tab-changes");
    click(cx, env.window, "change-/overview");

    let heading = top_of(cx, env.window, "Not in this diff");
    assert!(heading < top_of(cx, env.window, "Log the tenant too?"));
    assert!(heading < top_of(cx, env.window, "New module."));
    assert!(!shows(cx, env.window, "Should this retry more than once?"));
}

fn unavailable() -> Answer {
    Answer {
        status: 503,
        headers: Vec::new(),
        body: Vec::new(),
    }
}

// AC 26
// GIVEN the discussions of !482 answer 503 once
// WHEN !482 is opened
// THEN "Couldn't load the comments" and "HOST answered with error 503" show
// WHEN "Retry" is clicked
// THEN neither shows and the threads are there
#[gpui_kit::test]
async fn failed_threads_offer_retry(cx: &mut TestAppContext) {
    let serve = |origin: &MrOrigin| {
        let answer = origin.answer(TOKEN);
        let asked = AtomicUsize::new(0);
        FakeGitLab::start(move |request| {
            if request.path.contains("/discussions") && asked.fetch_add(1, Ordering::SeqCst) == 0 {
                return unavailable();
            }
            answer(request)
        })
    };
    let mut env = start(cx, serve, Core::state).await;
    let title = "Couldn't load the comments";
    let error = format!("{} answered with error 503", env.host);
    let note = "Does this also fix the 401 spikes we saw on Monday?";

    open_mr(cx, env.window, "!482");
    wait_state!(cx, env, |s| threads_failed(s));
    wait_for_text(cx, env.window, title).await;
    assert!(shows(cx, env.window, &error));

    let retry = label_bounds(cx, env.window, "Retry").center();
    click_point(cx, env.window, retry);
    wait_state!(cx, env, |s| threads_loaded(s));

    wait_for_text(cx, env.window, note).await;
    assert!(!shows(cx, env.window, title));
    assert!(!shows(cx, env.window, &error));
}

// AC 27
// GIVEN an HTTP client that records every URI
// AND a note, not prepared by core, with "![a](S2/p.png)", "<img src=\"S2/q.png\">",
//     "[bad](javascript:alert(1))" and "[good](/acme/web)"
// WHEN the Overview is drawn
// AND "bad" is clicked
// THEN the client saw no URI and no URL was opened
// WHEN "good" is clicked with the right button
// THEN no URL was opened
// WHEN "good" is clicked
// THEN "S/acme/web" is opened
#[gpui_kit::test]
async fn nothing_is_fetched_or_opened(cx: &mut TestAppContext) {
    init_app(cx);
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = asked.clone();
    cx.update(|cx| {
        cx.set_http_client(FakeHttpClient::create(move |request| {
            seen.lock().unwrap().push(request.uri().to_string());
            async {
                Ok(Response::builder()
                    .status(404)
                    .body(Default::default())
                    .unwrap())
            }
        }));
    });
    let (window, pane): (_, Entity<ReviewPane>) = cx
        .update(|cx| {
            gpui_kit::open_window(WindowOptions::default(), cx, |window, cx| {
                let focus = cx.focus_handle();
                cx.new(|cx| ReviewPane::new(focus, window, cx))
            })
        })
        .await
        .unwrap();
    cx.update_window(window, |_, window, _| window.activate_window())
        .unwrap();

    let note = "![a](http://images.test/p.png)\n\n<img src=\"http://images.test/q.png\">\n\n\
                [bad](javascript:alert(1))\n\n[good](/acme/web)";
    let review = Arc::new(review_of(
        mr_target(),
        Vec::new(),
        vec![thread_of("general", Spot::General, note)],
    ));
    cx.update_window(window, |_, window, cx| {
        pane.update(cx, |pane, cx| {
            pane.show(&review, &Settings::default(), false, false, window, cx);
            pane.show_threads(&review, place_threads(&review), cx);
            pane.open_overview(window, cx);
        })
    })
    .unwrap();
    settle(cx, window);
    wait_for_text(cx, window, "good").await;
    settle(cx, window);

    let link = |cx: &mut TestAppContext, text: &str| {
        let bounds = found(cx, window, text)[0];
        point(bounds.left() + px(LINK_X), bounds.center().y)
    };
    let bad = link(cx, "bad");
    click_point(cx, window, bad);
    assert_eq!(cx.opened_url(), None);

    let good = link(cx, "good");
    press_button(cx, window, good, MouseButton::Right);
    assert_eq!(cx.opened_url(), None);
    click_point(cx, window, good);
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("http://gitlab.test/acme/web")
    );
    assert_eq!(*asked.lock().unwrap(), Vec::<String>::new());
}

fn nested_notes() -> [(String, String); 7] {
    let lists = (0..13)
        .map(|depth| format!("{}- a", "  ".repeat(depth)))
        .collect::<Vec<_>>()
        .join("\n");
    let quotes = format!("{}a", ">".repeat(28));
    let as_it_is = |body: String| (body.clone(), body);
    let as_code = |body: String| {
        let shown = format!("```text\n{body}\n```");
        (body, shown)
    };
    let stars = format!("{0}a{0}", "*".repeat(2_000));
    [
        as_it_is(lists),
        as_it_is(quotes),
        as_code(format!("{}a", ">".repeat(5_000))),
        as_code(stars.clone()),
        as_code(format!("{}a", "1.\t".repeat(300))),
        as_code(format!("![x]({stars})")),
        as_code(format!("$`{stars}$`")),
    ]
}

fn discussion_of(bodies: &[(String, String)]) -> String {
    let notes: Vec<_> = bodies
        .iter()
        .enumerate()
        .map(|(index, (body, _))| {
            let body = body.replace('\n', "\\n").replace('\t', "\\t");
            format!(
                r#"{{"id":{},"type":null,"body":"{body}","author":{{"id":9,"username":"devbot","name":"devbot"}},"system":false,"resolvable":false,"internal":false,"position":null}}"#,
                index + 1
            )
        })
        .collect();
    format!(
        r#"[{{"id":"{}","individual_note":false,"notes":[{}]}}]"#,
        "a".repeat(40),
        notes.join(",")
    )
}

// run through on_a_small_stack, which gives it the stack it is about
#[gpui_kit::test]
#[ignore]
async fn draw_nested_notes(cx: &mut TestAppContext) {
    let notes = nested_notes();
    let discussions = discussion_of(&notes);
    let serve = move |origin: &MrOrigin| {
        let answer = origin.answer(TOKEN);
        FakeGitLab::start(move |request| {
            if request.path.contains("/merge_requests/482/discussions") {
                return Answer {
                    status: 200,
                    headers: vec![("Content-Type".into(), "application/json".into())],
                    body: discussions.clone().into_bytes(),
                };
            }
            answer(request)
        })
    };
    let mut env = start(cx, serve, Core::state).await;

    open_loaded!(cx, env, "!482");
    let drawn = |window: &Window, shown: &str| texts(window).iter().any(|t| t.text() == shown);
    cx.wait_for(env.window, TIMEOUT, |window, _| {
        notes.iter().all(|(_, shown)| drawn(window, shown))
    })
    .await;
    // texts over 4 KiB are parsed in the background and drawn a frame later
    settle(cx, env.window);
    settle(cx, env.window);
}

// a child process of nested_text_is_drawn: a stack overflow ends the whole process
#[test]
#[ignore]
fn on_a_small_stack() {
    thread::Builder::new()
        .stack_size(SMALL_STACK)
        .spawn(draw_nested_notes)
        .unwrap()
        .join()
        .unwrap();
}

// AC 28
// GIVEN notes prepared by core: 13 nested lists, 28 nested quotes, 5,000 ">",
//       2,000 "*", "a", 2,000 "*", and 300 times "1." with a tab
// AND the same stars as the URL of an image, and between two "$`"
// WHEN they are drawn on a thread with a 1 MiB stack
// THEN all are drawn
#[test]
fn nested_text_is_drawn() {
    let child = Command::new(env::current_exe().unwrap())
        .args(["--exact", "on_a_small_stack", "--ignored", "--nocapture"])
        .output()
        .unwrap();

    let out = String::from_utf8_lossy(&child.stdout);
    assert!(
        child.status.success() && out.contains("1 passed"),
        "{}\n{out}\n{}",
        child.status,
        String::from_utf8_lossy(&child.stderr)
    );
}

fn keystrokes(cx: &mut TestAppContext, window: AnyWindowHandle, keys: &str) {
    cx.simulate_keystrokes(window, keys);
    settle(cx, window);
}

fn thread_id(digit: char) -> String {
    digit.to_string().repeat(40)
}

fn held_writes(
    hold: std::sync::mpsc::Receiver<()>,
    refuse: bool,
    writes: Arc<AtomicUsize>,
) -> impl FnOnce(&MrOrigin) -> FakeGitLab {
    let hold = Mutex::new(hold);
    move |origin: &MrOrigin| {
        let answer = origin.answer(TOKEN);
        FakeGitLab::start(move |request| {
            if request.method == "POST" && request.path.contains("/merge_requests/482/discussions")
            {
                writes.fetch_add(1, Ordering::SeqCst);
                let _ = hold.lock().unwrap().recv();
                if refuse {
                    return unavailable();
                }
            }
            answer(request)
        })
    }
}

fn onto_line_two<R>(cx: &mut TestAppContext, env: &Env<R>) {
    press(cx, env.window, "shift-n");
    press(cx, env.window, "shift-n");
    assert_eq!(cursor(cx, env), on_new_line("src/token.rs", 2));
}

fn has_label(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str) -> bool {
    cx.update_window(window, |_, window, _| {
        window.try_find_by_label(label).is_some()
    })
    .unwrap()
}

fn buttons(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str) -> Vec<Bounds<Pixels>> {
    cx.update_window(window, |_, window, _| {
        window
            .find_all_by_label(label)
            .iter()
            .map(|button| button.bounds())
            .collect::<Vec<_>>()
    })
    .unwrap()
}

fn button_below(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    label: &str,
    top: Pixels,
) -> Point<Pixels> {
    buttons(cx, window, label)
        .iter()
        .find(|bounds| bounds.top() >= top - TOLERANCE)
        .unwrap_or_else(|| panic!("no {label:?} below {top:?}"))
        .center()
}

fn nearest_button(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    label: &str,
    y: Pixels,
) -> Point<Pixels> {
    let gap = |at: &Point<Pixels>| (f32::from(at.y) - f32::from(y)).abs();
    buttons(cx, window, label)
        .iter()
        .map(|bounds| bounds.center())
        .min_by(|a, b| gap(a).total_cmp(&gap(b)))
        .unwrap_or_else(|| panic!("no {label:?} on the screen"))
}

async fn wait_gone(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) {
    cx.wait_for(window, TIMEOUT, |window, _| {
        text_bounds(window, text).is_empty()
    })
    .await;
}

fn composer_says<R>(cx: &TestAppContext, env: &Env<R>) -> Option<String> {
    let pane = pane(cx, env);
    cx.read(|cx| {
        pane.read(cx)
            .composer_text()
            .map(|text| text.read(cx).value().to_string())
    })
}

async fn wait_for_composer<R>(cx: &mut TestAppContext, env: &Env<R>, text: &str) {
    let pane = pane(cx, env);
    cx.wait_for(env.window, TIMEOUT, move |_, cx| {
        pane.read(cx)
            .composer_text()
            .is_some_and(|composer| *composer.read(cx).value() == *text)
    })
    .await;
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

fn diff_focused<R>(cx: &mut TestAppContext, env: &Env<R>) -> bool {
    let pane = pane(cx, env);
    let diff = cx.read(|cx| pane.read(cx).diff().clone());
    cx.update_window(env.window, |_, window, cx| {
        diff.focus_handle(cx).is_focused(window)
    })
    .unwrap()
}

fn resolved_state(state: &State, thread_id: &str) -> Option<bool> {
    let list = active_review(state)?.threads.found.as_ref()?;
    list.threads
        .iter()
        .find(|thread| &*thread.thread_id == thread_id)?
        .resolved
}

fn thread_says(state: &State, thread_id: &str, text: &str) -> bool {
    active_review(state)
        .and_then(|review| review.threads.found.as_ref())
        .is_some_and(|list| {
            list.threads.iter().any(|thread| {
                &*thread.thread_id == thread_id
                    && thread.notes.iter().any(|note| &*note.body == text)
            })
        })
}

fn general_says(state: &State, text: &str) -> bool {
    active_review(state)
        .and_then(|review| review.threads.found.as_ref())
        .is_some_and(|list| {
            list.threads.iter().any(|thread| {
                matches!(thread.spot, Spot::General)
                    && thread.notes.iter().any(|note| &*note.body == text)
            })
        })
}

// AC 50
// GIVEN the composer on new 2 of src/token.rs with "Why?"
// WHEN Ctrl+Shift+Enter is pressed and the answer is held
// THEN "You" and "Posting…" show
// AND no "Edit" button shows
// WHEN the answer comes
// THEN the thread "Why?" shows
// AND no draft is left
// GIVEN the draft "Again?" on new 2, opened with "Edit"
// WHEN "Comment now" is clicked and the answer is held
// THEN "Posting…" shows
// WHEN the answer comes
// THEN the thread "Again?" shows
// AND no draft is left
// AND the server got exactly two writes
#[gpui_kit::test]
async fn comment_now_posts(cx: &mut TestAppContext) {
    let (release, hold) = std::sync::mpsc::channel();
    let writes = Arc::new(AtomicUsize::new(0));
    let mut env = start(cx, held_writes(hold, false, writes.clone()), Core::state).await;
    open_loaded!(cx, env, "!482");
    onto_line_two(cx, &env);

    press(cx, env.window, "c");
    input(cx, env.window, "Why?");
    keystrokes(cx, env.window, "secondary-shift-enter");
    wait_for_text(cx, env.window, "Posting…").await;
    assert!(shows(cx, env.window, "You"));
    let edit = edit_last_draft(&env.state.borrow());
    assert!(!has_element(cx, env.window, edit));

    release.send(()).unwrap();
    wait_state!(cx, env, |s| !has_draft(s));
    wait_for_text(cx, env.window, "Why?").await;

    press(cx, env.window, "c");
    input(cx, env.window, "Again?");
    keystrokes(cx, env.window, "secondary-enter");
    wait_state!(cx, env, |s| has_draft(s));
    click(cx, env.window, edit_last_draft(&env.state.borrow()));
    assert_eq!(composer_says(cx, &env).as_deref(), Some("Again?"));
    let at = label_bounds(cx, env.window, "Comment now").center();
    click_point(cx, env.window, at);
    wait_for_text(cx, env.window, "Posting…").await;

    release.send(()).unwrap();
    wait_state!(cx, env, |s| !has_draft(s));
    wait_for_text(cx, env.window, "Again?").await;
    assert_eq!(writes.load(Ordering::SeqCst), 2);
}

// AC 51
// GIVEN the composer on new 2 with "Why?", and the answer held
// AND the answer is 503 and nothing is stored
// WHEN the cursor moves to new 3 with the focus in the diff and the answer comes
// THEN the notice "HOST answered with error 503. The comment may have arrived: check !482
//      before you post it again" shows
// AND the composer is open with "Why?"
// AND the focus is still in the diff
// AND "k" moves the cursor to new 2
// GIVEN the composer open with "Why?" again
// WHEN "Comment now" is clicked, Ctrl+Shift+E moves the focus to the sidebar and the answer comes
// THEN the composer is open with "Why?"
// AND neither the diff nor the composer has the focus
// GIVEN the composer open with "Why?" again
// WHEN "Comment now" is clicked, then a composer on new 3 with "Other" is open and the answer
//      comes
// THEN the composer holds "Other"
// AND "Why?" shows as a draft that reads "Pending"
// AND the server got three writes
#[gpui_kit::test]
async fn a_failure_brings_the_text_back(cx: &mut TestAppContext) {
    let (release, hold) = std::sync::mpsc::channel();
    let writes = Arc::new(AtomicUsize::new(0));
    let mut env = start(cx, held_writes(hold, true, writes.clone()), Core::state).await;
    open_loaded!(cx, env, "!482");
    onto_line_two(cx, &env);
    let notice = format!(
        "{} answered with error 503. The comment may have arrived: check !482 before you post it again",
        env.host
    );

    press(cx, env.window, "c");
    input(cx, env.window, "Why?");
    keystrokes(cx, env.window, "secondary-shift-enter");
    wait_for_text(cx, env.window, "Posting…").await;
    let at = label_bounds(cx, env.window, "Select Modified line 3").center();
    click_point(cx, env.window, at);
    release.send(()).unwrap();
    wait_gone(cx, env.window, "Posting…").await;
    wait_for_composer(cx, &env, "Why?").await;
    assert!(has_label(cx, env.window, &notice));
    assert!(diff_focused(cx, &env));
    assert!(!composer_focused(cx, &env));
    assert_eq!(cursor(cx, &env), on_new_line("src/token.rs", 3));
    press(cx, env.window, "k");
    assert_eq!(cursor(cx, &env), on_new_line("src/token.rs", 2));

    let at = label_bounds(cx, env.window, "Comment now").center();
    click_point(cx, env.window, at);
    wait_for_text(cx, env.window, "Posting…").await;
    press(cx, env.window, "secondary-shift-e");
    assert!(!diff_focused(cx, &env));
    release.send(()).unwrap();
    wait_gone(cx, env.window, "Posting…").await;
    wait_for_composer(cx, &env, "Why?").await;
    assert!(!diff_focused(cx, &env));
    assert!(!composer_focused(cx, &env));

    let at = label_bounds(cx, env.window, "Comment now").center();
    click_point(cx, env.window, at);
    wait_for_text(cx, env.window, "Posting…").await;
    let at = label_bounds(cx, env.window, "Select Modified line 3").center();
    click_point(cx, env.window, at);
    press(cx, env.window, "c");
    input(cx, env.window, "Other");
    release.send(()).unwrap();
    wait_gone(cx, env.window, "Posting…").await;
    wait_for_text(cx, env.window, "Pending").await;
    assert_eq!(composer_says(cx, &env).as_deref(), Some("Other"));
    assert!(shows(cx, env.window, "Why?"));
    assert_eq!(writes.load(Ordering::SeqCst), 3);
}

// AC 52
// GIVEN !482 with the diff shown
// WHEN "Reply" is clicked in the thread on new 2 of src/token.rs, "a", Shift+Enter, "b" and Enter
// THEN the reply "a\nb" is in the thread
// WHEN "Reply" is clicked again, "a", Shift+Enter, "b" and Escape
// THEN "Comment discarded" shows
// AND "a\nb" is still in the thread once
#[gpui_kit::test]
async fn enter_replies_now(cx: &mut TestAppContext) {
    let mut env = start(cx, fixture_server, Core::state).await;
    open_loaded!(cx, env, "!482");
    press(cx, env.window, "]");
    let asked = top_of(cx, env.window, "Should this retry more than once?");

    let at = button_below(cx, env.window, "Reply", asked);
    click_point(cx, env.window, at);
    input(cx, env.window, "a");
    keystrokes(cx, env.window, "shift-enter");
    input(cx, env.window, "b");
    keystrokes(cx, env.window, "enter");
    settle(cx, env.window);
    wait_state!(cx, env, |s| thread_says(s, &thread_id('3'), "a\nb"));
    wait_for_text(cx, env.window, "a\nb").await;
    assert_eq!(found(cx, env.window, "a\nb").len(), 1);

    let at = button_below(cx, env.window, "Reply", asked);
    click_point(cx, env.window, at);
    input(cx, env.window, "a");
    keystrokes(cx, env.window, "shift-enter");
    input(cx, env.window, "b");
    keystrokes(cx, env.window, "escape");
    assert_eq!(
        label(cx, env.window, "undo-comment").as_deref(),
        Some("Comment discarded")
    );
    assert_eq!(found(cx, env.window, "a\nb").len(), 1);
}

// AC 53
// GIVEN !482 on its Overview in a window 500 px high, scrolled to its end
// WHEN the field "Comment on the merge request" is clicked, "Thanks" typed and Enter pressed
// THEN a general thread "Thanks" is in the threads
// AND the title does not show, so the list did not jump to the top
// GIVEN the field clicked again and scrolled out of view
// WHEN "Late" is typed and Enter pressed
// THEN a general thread "Late" is in the threads
// GIVEN the first thread cut off by the top edge
// WHEN its reply field is opened
// THEN the field stays where it was
#[gpui_kit::test]
async fn the_overview_takes_comments(cx: &mut TestAppContext) {
    let mut env = start(cx, fixture_server, Core::state).await;
    open_loaded!(cx, env, "!482");
    cx.simulate_window_resize(env.window, LOW_WINDOW);
    settle(cx, env.window);
    let title = "Fix token refresh race";
    press(cx, env.window, "end");
    assert!(!shows(cx, env.window, title));

    let at = label_bounds(cx, env.window, "Comment on the merge request").center();
    click_point(cx, env.window, at);
    input(cx, env.window, "Thanks");
    keystrokes(cx, env.window, "enter");
    wait_state!(cx, env, |s| general_says(s, "Thanks"));
    assert!(!shows(cx, env.window, title));

    press(cx, env.window, "end");
    let at = label_bounds(cx, env.window, "Comment on the merge request").center();
    click_point(cx, env.window, at);
    cx.update_window(env.window, |_, window, cx| {
        let up = ScrollDelta::Pixels(point(px(0.), px(SCROLL_TOP)));
        window.scroll("review-pane", up, cx);
    })
    .unwrap();
    settle(cx, env.window);
    assert!(shows(cx, env.window, title));

    input(cx, env.window, "Late");
    keystrokes(cx, env.window, "enter");
    wait_state!(cx, env, |s| general_says(s, "Late"));

    let pane = cx
        .update_window(env.window, |_, window, _| {
            window.find("review-pane").bounds()
        })
        .unwrap();
    let reply = buttons(cx, env.window, "Reply")[0];
    cx.update_window(env.window, |_, window, cx| {
        let down = pane.top() + CUT_OFF - reply.top();
        window.scroll("review-pane", ScrollDelta::Pixels(point(px(0.), down)), cx);
    })
    .unwrap();
    settle(cx, env.window);
    let reply = buttons(cx, env.window, "Reply")[0];
    assert!((reply.top() - pane.top() - CUT_OFF).abs() < TOLERANCE);
    click_point(cx, env.window, reply.center());
    assert_eq!(composer_says(cx, &env).as_deref(), Some(""));
    let field = cx
        .update_window(env.window, |_, window, _| {
            window.find_all_by_role(Role::MultilineTextInput)[0].bounds()
        })
        .unwrap();
    assert!((field.center().y - reply.center().y).abs() < TOLERANCE);
}

// AC 54a
// GIVEN !482 on its Overview, with the outdated thread on src/token.rs:31 resolved
// WHEN the window is 560 px wide
// THEN "Resolved" ends inside the thread's row
#[gpui_kit::test]
async fn a_narrow_resolved_row_keeps_its_state(cx: &mut TestAppContext) {
    let mut env = start(cx, fixture_server, Core::state).await;
    open_loaded!(cx, env, "!482");
    let text = top_of(cx, env.window, "This returns true one second early.");
    let at = nearest_button(cx, env.window, "Resolve", text);
    click_point(cx, env.window, at);
    let name = "Resolved thread by You";
    wait_state!(cx, env, |s| resolved_state(s, &thread_id('5'))
        == Some(true));
    wait_for_label(cx, env.window, name).await;

    cx.simulate_window_resize(env.window, NARROW_WINDOW);

    let row = label_bounds(cx, env.window, name);
    let state = found(cx, env.window, "Resolved")
        .into_iter()
        .find(|bounds| (bounds.center().y - row.center().y).abs() < TOLERANCE)
        .unwrap();
    assert!(state.right() <= row.right(), "{state:?} {row:?}");
}

// AC 54
// GIVEN !482 on its Overview
// THEN no "Resolve" button stands between "Internal note" and "Outdated threads"
// WHEN the diff is shown and "Resolve" is clicked on the thread on new 2 of src/token.rs
// THEN the thread is resolved
// AND "Resolved thread by You" is one row of 28 px with "Should this retry more than once?"
//      and "Resolved" in it
// WHEN the row is clicked
// THEN "Once is enough for now." shows
// WHEN "Unresolve" is clicked on that row
// THEN the thread is not resolved
// AND the row is gone
// WHEN the resolved thread of Priya Raman is opened, and "Later" is typed in its reply field
// AND the reply field of the thread on new 2 is opened
// THEN "Log the tenant too?" shows
// AND "Pending" shows
// WHEN the row is clicked again
// THEN "Later" still shows
#[gpui_kit::test]
async fn resolve_and_unresolve(cx: &mut TestAppContext) {
    let mut env = start(cx, fixture_server, Core::state).await;
    open_loaded!(cx, env, "!482");
    let internal = top_of(cx, env.window, "Internal note");
    let outdated = top_of(cx, env.window, "Outdated threads");
    let on_six = buttons(cx, env.window, "Resolve")
        .iter()
        .any(|bounds| bounds.center().y > internal && bounds.center().y < outdated);
    assert!(!on_six);

    press(cx, env.window, "]");
    let asked = top_of(cx, env.window, "Should this retry more than once?");
    let at = nearest_button(cx, env.window, "Resolve", asked);
    click_point(cx, env.window, at);
    wait_state!(cx, env, |s| resolved_state(s, &thread_id('3'))
        == Some(true));
    wait_for_label(cx, env.window, "Resolved thread by You").await;
    let row = label_bounds(cx, env.window, "Resolved thread by You");
    assert_eq!(row.size.height, RESOLVED_ROW);
    for text in ["Should this retry more than once?", "Resolved"] {
        let inside = found(cx, env.window, text)
            .iter()
            .any(|bounds| row.contains(&bounds.center()));
        assert!(inside, "{text} is not in the row");
    }
    click_point(cx, env.window, row.center());
    assert!(shows(cx, env.window, "Once is enough for now."));

    let row = label_bounds(cx, env.window, "Resolved thread by You");
    let at = nearest_button(cx, env.window, "Unresolve", row.center().y);
    click_point(cx, env.window, at);
    wait_state!(cx, env, |s| resolved_state(s, &thread_id('3'))
        == Some(false));
    assert!(!has_label(cx, env.window, "Resolved thread by You"));

    let priya = "Resolved thread by Priya Raman";
    let at = label_bounds(cx, env.window, priya).center();
    click_point(cx, env.window, at);
    let row = label_bounds(cx, env.window, priya);
    let at = button_below(cx, env.window, "Reply", row.bottom());
    click_point(cx, env.window, at);
    input(cx, env.window, "Later");
    let asked = top_of(cx, env.window, "Should this retry more than once?");
    let at = button_below(cx, env.window, "Reply", asked);
    click_point(cx, env.window, at);
    wait_for_text(cx, env.window, "Pending").await;
    assert!(shows(cx, env.window, "Log the tenant too?"));

    let at = label_bounds(cx, env.window, priya).center();
    click_point(cx, env.window, at);
    assert!(shows(cx, env.window, "Later"));
}

fn comment_now_is_blocked<R>(cx: &mut TestAppContext, env: &Env<R>, reason: &str) {
    let at = label_bounds(cx, env.window, "Comment now").center();
    let tooltip = cx
        .update_window(env.window, |_, window, _| {
            window
                .find_by_label("Comment now")
                .description()
                .map(str::to_string)
        })
        .unwrap();
    assert_eq!(tooltip.as_deref(), Some(reason));
    let disabled = cx
        .update_window(env.window, |_, window, _| {
            window.find_by_label("Comment now").disabled()
        })
        .unwrap();
    assert_eq!(disabled, Some(true));

    click_point(cx, env.window, at);
    keystrokes(cx, env.window, "secondary-shift-enter");
    assert_eq!(
        label(cx, env.window, "status-message"),
        Some(reason.to_string())
    );
}

// AC 55
// GIVEN !482 narrowed to the commit that changed src/token.rs, with the composer on new 2
//       and "Why?"
// WHEN "Comment now" is pointed at
// THEN "Check all commits to comment now" shows
// AND "Comment now" is disabled
// WHEN "Comment now" is clicked, then Ctrl+Shift+Enter pressed
// THEN the status bar says "Check all commits to comment now"
// AND the composer still holds "Why?"
// AND the server got no write
#[gpui_kit::test]
async fn fewer_commits_block_comment_now(cx: &mut TestAppContext) {
    let (_release, hold) = std::sync::mpsc::channel();
    let writes = Arc::new(AtomicUsize::new(0));
    let mut env = start(cx, held_writes(hold, false, writes.clone()), Core::state).await;
    open_loaded!(cx, env, "!482");

    click(cx, env.window, "sidebar-tab-history");
    click(cx, env.window, format!("check-{}", env.origin.head));
    wait_state!(cx, env, |s| narrowed_to_token(s));
    wait_ready(cx, &env).await;

    press(cx, env.window, "]");
    let at = label_bounds(cx, env.window, "Select Modified line 2").center();
    click_point(cx, env.window, at);
    assert_eq!(cursor(cx, &env), on_new_line("src/token.rs", 2));
    press(cx, env.window, "c");
    input(cx, env.window, "Why?");

    comment_now_is_blocked(cx, &env, "Check all commits to comment now");
    assert_eq!(composer_says(cx, &env).as_deref(), Some("Why?"));
    assert_eq!(writes.load(Ordering::SeqCst), 0);
}

// AC 55a
// GIVEN !482 with all commits checked and a draft "Why?" on new 2 of src/token.rs
//       that was written on "+    wait();", which isn't there
// WHEN its "Edit" is clicked
// THEN "Comment now" is disabled, with "This line isn't in the merge request"
// AND its click and Ctrl+Shift+Enter say so in the status bar
// AND the composer still holds "Why?"
// AND the server got no write
#[gpui_kit::test]
async fn a_lost_line_blocks_comment_now(cx: &mut TestAppContext) {
    let (_release, hold) = std::sync::mpsc::channel();
    let writes = Arc::new(AtomicUsize::new(0));
    let mut env = start(cx, held_writes(hold, false, writes.clone()), Core::state).await;
    open_loaded!(cx, env, "!482");
    press(cx, env.window, "]");

    let review_id = active_review(&env.state.borrow()).unwrap().review_id;
    let line = LineRef {
        side: LineSide::New,
        line: 2,
    };
    let anchor = Anchor::Line {
        path: "src/token.rs".into(),
        start: line,
        end: line,
    };
    let draft = DraftInput {
        quote: "+    wait();".into(),
        ..new_draft(anchor, "Why?")
    };
    send(cx, &env, UiMsg::SaveDraft(review_id, draft));
    wait_for_text(cx, env.window, "Pending").await;
    let edit = edit_last_draft(&env.state.borrow());
    click(cx, env.window, edit);

    comment_now_is_blocked(cx, &env, "This line isn't in the merge request");
    assert_eq!(composer_says(cx, &env).as_deref(), Some("Why?"));
    assert_eq!(writes.load(Ordering::SeqCst), 0);
}

// AC 56
// GIVEN the uncommitted changes with the composer on a line, "Why?" typed
// WHEN the composer is looked at
// THEN "Comment" and "Cancel" show, and "Comment now" does not
// WHEN Ctrl+Shift+Enter is pressed
// THEN the composer still holds "Why?"
// AND no "Posting…" shows
// AND the server got no write
#[gpui_kit::test]
async fn local_reviews_keep_their_composer(cx: &mut TestAppContext) {
    let (_release, hold) = std::sync::mpsc::channel();
    let writes = Arc::new(AtomicUsize::new(0));
    let env = start(cx, held_writes(hold, false, writes.clone()), Core::state).await;

    press(cx, env.window, "c");
    input(cx, env.window, "Why?");
    assert!(!buttons(cx, env.window, "Comment").is_empty());
    assert!(has_label(cx, env.window, "Cancel"));
    assert!(!has_label(cx, env.window, "Comment now"));

    keystrokes(cx, env.window, "secondary-shift-enter");
    assert_eq!(composer_says(cx, &env).as_deref(), Some("Why?"));
    assert!(!shows(cx, env.window, "Posting…"));
    assert_eq!(writes.load(Ordering::SeqCst), 0);
}

fn send<R>(cx: &mut TestAppContext, env: &Env<R>, message: UiMsg) {
    pane(cx, env).update(cx, |_, cx| cx.emit(message));
    settle(cx, env.window);
}

fn new_draft(anchor: Anchor, body: &str) -> DraftInput {
    DraftInput {
        draft_id: None,
        anchor,
        quote: "".into(),
        body: body.into(),
        at: None,
    }
}

fn drafts_of(state: &State) -> Vec<(Anchor, String)> {
    active_review(state)
        .map(|review| {
            review
                .drafts
                .iter()
                .map(|draft| (draft.anchor.clone(), draft.body.to_string()))
                .collect()
        })
        .unwrap_or_default()
}

// the discussions after a resolve come without 3…: it is there under another id
fn loses_t3_on_resolve(origin: &MrOrigin) -> FakeGitLab {
    let answer = origin.answer(TOKEN);
    let resolved = AtomicBool::new(false);
    FakeGitLab::start(move |request| {
        let mut answer = answer(request);
        if request.method == "PUT" {
            resolved.store(true, Ordering::SeqCst);
        } else if resolved.load(Ordering::SeqCst) && request.path.contains("/discussions") {
            let body = String::from_utf8(answer.body).unwrap();
            answer.body = body.replace(&thread_id('3'), &thread_id('8')).into_bytes();
        }
        answer
    })
}

// AC 56d
// GIVEN the resolved thread of Priya Raman, opened in the diff, and a server that holds the write
// WHEN "Unresolve" is clicked
// THEN "Log the tenant too?" still shows below the row and "Unresolve" is disabled
// WHEN the write is answered 403
// THEN "Unresolve" is enabled, the thread is still open and still resolved
#[gpui_kit::test]
async fn unresolve_keeps_the_thread_open(cx: &mut TestAppContext) {
    let (release, hold) = std::sync::mpsc::channel::<()>();
    let hold = Mutex::new(hold);
    let serve = move |origin: &MrOrigin| {
        let answer = origin.answer(TOKEN);
        FakeGitLab::start(move |request| {
            if request.method == "PUT" {
                let _ = hold.lock().unwrap().recv();
                return Answer {
                    status: 403,
                    headers: Vec::new(),
                    body: br#"{"error":"insufficient_granular_scope"}"#.to_vec(),
                };
            }
            answer(request)
        })
    };
    let mut env = start(cx, serve, Core::state).await;
    open_loaded!(cx, env, "!482");
    press(cx, env.window, "]");
    let priya = "Resolved thread by Priya Raman";
    let at = label_bounds(cx, env.window, priya).center();
    click_point(cx, env.window, at);
    let row = label_bounds(cx, env.window, priya);
    let at = nearest_button(cx, env.window, "Unresolve", row.center().y);

    click_point(cx, env.window, at);
    wait_state!(cx, env, |s| !s.posts.is_empty());
    assert!(note_below(cx, env.window, priya));
    assert_eq!(unresolve_disabled(cx, env.window), Some(true));

    release.send(()).unwrap();
    wait_state!(cx, env, |s| s.posts.is_empty());
    assert!(note_below(cx, env.window, priya));
    assert_ne!(unresolve_disabled(cx, env.window), Some(true));
    assert_eq!(
        resolved_state(&env.state.borrow(), &thread_id('4')),
        Some(true)
    );
}

fn note_below(cx: &mut TestAppContext, window: AnyWindowHandle, row: &str) -> bool {
    let row = label_bounds(cx, window, row);
    found(cx, window, "Log the tenant too?")
        .iter()
        .any(|bounds| bounds.top() >= row.bottom() - TOLERANCE)
}

fn unresolve_disabled(cx: &mut TestAppContext, window: AnyWindowHandle) -> Option<bool> {
    cx.update_window(window, |_, window, _| {
        window.find_by_label("Unresolve").disabled()
    })
    .unwrap()
}

// AC 56e
// GIVEN !482 with the reply field of the thread on new 2 open and "typed" in it
// WHEN another thread is resolved and the list read after it doesn't have that thread
// THEN no composer is open
// AND the status bar says "Comment kept as a draft"
// AND the Overview shows the draft "typed" as "Pending"
#[gpui_kit::test]
async fn a_reply_without_its_thread_is_kept(cx: &mut TestAppContext) {
    let mut env = start(cx, loses_t3_on_resolve, Core::state).await;
    open_loaded!(cx, env, "!482");
    press(cx, env.window, "]");
    let asked = top_of(cx, env.window, "Should this retry more than once?");
    let at = button_below(cx, env.window, "Reply", asked);
    click_point(cx, env.window, at);
    input(cx, env.window, "typed");
    assert_eq!(composer_says(cx, &env).as_deref(), Some("typed"));

    let review_id = active_review(&env.state.borrow()).unwrap().review_id;
    send(
        cx,
        &env,
        UiMsg::Resolve(review_id, thread_id('7').into(), true),
    );
    wait_state!(cx, env, |s| thread_says(
        s,
        &thread_id('8'),
        "Once is enough for now."
    ) && has_draft(s));

    assert_eq!(composer_says(cx, &env), None);
    assert_eq!(
        label(cx, env.window, "status-message").as_deref(),
        Some("Comment kept as a draft")
    );
    let reply = Anchor::Reply {
        thread_id: thread_id('3').into(),
    };
    assert_eq!(
        drafts_of(&env.state.borrow()),
        [(reply, "typed".to_string())]
    );

    click(cx, env.window, "change-/overview");
    wait_for_text(cx, env.window, "typed").await;
    assert!(shows(cx, env.window, "Pending"));
}

fn has_element(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<ElementId>) -> bool {
    cx.update_window(window, |_, window, _| window.try_find(id).is_some())
        .unwrap()
}

// "Later" is opened with "Edit"; `field` is the field that has to stay beside the composer
fn try_the_keys<R>(
    cx: &mut TestAppContext,
    env: &Env<R>,
    edit: (&'static str, u64),
    field: impl Into<ElementId>,
) {
    click(cx, env.window, edit);
    assert_eq!(composer_says(cx, env).as_deref(), Some("Later"));
    for button in ["Add to review", "Comment now", "Cancel"] {
        assert!(has_label(cx, env.window, button), "{button}");
    }
    assert!(has_element(cx, env.window, field));

    keystrokes(cx, env.window, "enter");
    assert_eq!(composer_says(cx, env).as_deref(), Some("Later\n"));

    keystrokes(cx, env.window, "secondary-enter");
    assert_eq!(composer_says(cx, env), None);
    assert!(shows(cx, env.window, "Pending"));
    assert!(!shows(cx, env.window, "Posting…"));
}

// AC 56f
// GIVEN !482 with a pending reply "Later" on the thread on new 2
// WHEN it is opened with "Edit"
// THEN "Add to review", "Comment now" and "Cancel" show, and the thread keeps its "Reply" field
// WHEN Enter is pressed
// THEN the composer holds "Later" and a line break
// WHEN Ctrl+Enter is pressed
// THEN the draft is "Later", still pending
// GIVEN a pending general comment "Later" on the Overview
// THEN the same goes for it, with the field "Comment on the merge request"
// AND the server got no write
#[gpui_kit::test]
async fn an_edited_reply_has_its_buttons(cx: &mut TestAppContext) {
    let (_release, hold) = std::sync::mpsc::channel();
    let writes = Arc::new(AtomicUsize::new(0));
    let mut env = start(cx, held_writes(hold, false, writes.clone()), Core::state).await;
    open_loaded!(cx, env, "!482");
    press(cx, env.window, "]");
    let review_id = active_review(&env.state.borrow()).unwrap().review_id;
    let reply = Anchor::Reply {
        thread_id: thread_id('3').into(),
    };

    let draft = new_draft(reply.clone(), "Later");
    send(cx, &env, UiMsg::SaveDraft(review_id, draft));
    wait_state!(cx, env, |s| has_draft(s));
    let edit = edit_last_draft(&env.state.borrow());
    try_the_keys(cx, &env, edit, ("reply", 1130u64));

    click(cx, env.window, "change-/overview");
    let draft = new_draft(Anchor::General, "Later");
    send(cx, &env, UiMsg::SaveDraft(review_id, draft));
    wait_state!(cx, env, |s| drafts_of(s).len() == 2);
    let edit = edit_last_draft(&env.state.borrow());
    try_the_keys(cx, &env, edit, "comment-field");

    // a later message has been through, so a post of the keys above would be in the state
    save_draft(cx, &env, review_id);
    wait_state!(cx, env, |s| drafts_of(s).len() == 3);
    let state = env.state.borrow().clone();
    assert_eq!(
        drafts_of(&state)[..2],
        [
            (reply, "Later".to_string()),
            (Anchor::General, "Later".to_string())
        ]
    );
    assert!(state.posts.is_empty());
    assert_eq!(writes.load(Ordering::SeqCst), 0);
}

// the numbers on the button, which are its count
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

// AC 56g
// GIVEN the composer on new 2 of src/token.rs with "Why?"
// WHEN Ctrl+Shift+Enter is pressed and the answer is held
// THEN "Export review" has no count
// WHEN the answer is 503 and nothing is stored
// THEN "Export review" shows "1"
// Superseded 2026-12-27 (E17, step 1): "Submit review" stands where "Export review" did
#[gpui_kit::test]
async fn the_count_leaves_out_what_is_on_its_way(cx: &mut TestAppContext) {
    let (release, hold) = std::sync::mpsc::channel();
    let writes = Arc::new(AtomicUsize::new(0));
    let mut env = start(cx, held_writes(hold, true, writes), Core::state).await;
    open_loaded!(cx, env, "!482");
    onto_line_two(cx, &env);

    press(cx, env.window, "c");
    input(cx, env.window, "Why?");
    keystrokes(cx, env.window, "secondary-shift-enter");
    wait_for_text(cx, env.window, "Posting…").await;
    assert_eq!(submit_count(cx, env.window), Vec::<String>::new());

    release.send(()).unwrap();
    wait_gone(cx, env.window, "Posting…").await;
    assert_eq!(submit_count(cx, env.window), ["1"]);
}

// the first two writes are stored, but their answer and the list after it are 503
fn loses_two_answers(writes: Arc<AtomicUsize>) -> impl FnOnce(&MrOrigin) -> FakeGitLab {
    move |origin: &MrOrigin| {
        let answer = origin.answer(TOKEN);
        let blind = AtomicBool::new(false);
        FakeGitLab::start(move |request| {
            if request.path.contains("/merge_requests/482/discussions") {
                if request.method == "POST" && writes.fetch_add(1, Ordering::SeqCst) < 2 {
                    answer(request);
                    blind.store(true, Ordering::SeqCst);
                    return unavailable();
                }
                if request.method == "GET" && blind.swap(false, Ordering::SeqCst) {
                    return unavailable();
                }
            }
            answer(request)
        })
    }
}

fn comment_on_the_mr<R>(cx: &mut TestAppContext, env: &Env<R>, text: &str) {
    let at = label_bounds(cx, env.window, "Comment on the merge request").center();
    click_point(cx, env.window, at);
    input(cx, env.window, text);
    keystrokes(cx, env.window, "enter");
}

// AC 56h
// GIVEN "Why?" on the merge request, stored by a server that answers 503 to it and to the list
//       after it, so "Why?" is back in the composer
// WHEN "Retry" is clicked and the list has it
// THEN no composer is open and no draft is left
// GIVEN the same with "Again?", and " more" typed before "Retry"
// THEN the composer holds "Again? more" and no draft is left
// WHEN "Comment now" is clicked
// THEN "Again? more" is a second comment beside "Again?"
// AND the server got three writes
#[gpui_kit::test]
async fn a_late_arrival_closes_the_composer(cx: &mut TestAppContext) {
    let writes = Arc::new(AtomicUsize::new(0));
    let mut env = start(cx, loses_two_answers(writes.clone()), Core::state).await;
    open_loaded!(cx, env, "!482");
    cx.simulate_window_resize(env.window, TALL_WINDOW);
    settle(cx, env.window);
    let failed = "Couldn't load the comments";

    comment_on_the_mr(cx, &env, "Why?");
    wait_for_text(cx, env.window, failed).await;
    wait_for_composer(cx, &env, "Why?").await;
    let at = label_bounds(cx, env.window, "Retry").center();
    click_point(cx, env.window, at);
    wait_state!(cx, env, |s| threads_loaded(s)
        && general_says(s, "Why?")
        && !has_draft(s));
    assert_eq!(composer_says(cx, &env), None);
    assert!(!shows(cx, env.window, "Pending"));

    comment_on_the_mr(cx, &env, "Again?");
    wait_for_text(cx, env.window, failed).await;
    wait_for_composer(cx, &env, "Again?").await;
    let pane = pane(cx, &env);
    let text = cx
        .read(|cx| pane.read(cx).composer_text().cloned())
        .expect("a composer");
    cx.update_window(env.window, |_, window, cx| {
        text.read(cx).focus_handle(cx).focus(window, cx)
    })
    .unwrap();
    settle(cx, env.window);
    input(cx, env.window, " more");
    let at = label_bounds(cx, env.window, "Retry").center();
    click_point(cx, env.window, at);
    wait_state!(cx, env, |s| threads_loaded(s)
        && general_says(s, "Again?")
        && !has_draft(s));
    assert_eq!(composer_says(cx, &env).as_deref(), Some("Again? more"));

    let at = label_bounds(cx, env.window, "Comment now").center();
    click_point(cx, env.window, at);
    wait_state!(cx, env, |s| general_says(s, "Again? more") && !has_draft(s));
    assert!(general_says(&env.state.borrow(), "Again?"));
    assert_eq!(composer_says(cx, &env), None);
    assert_eq!(writes.load(Ordering::SeqCst), 3);
}

fn edit_last_draft(state: &State) -> (&'static str, u64) {
    let draft = active_review(state).unwrap().drafts.last().unwrap();
    ("edit-draft", draft.draft_id.0)
}

fn note_button_shows(cx: &mut TestAppContext, window: AnyWindowHandle, note_id: u64) -> bool {
    cx.update_window(window, |_, window, _| {
        window.find(("edit-note", note_id)).visible()
    })
    .unwrap()
}

fn hover_at(cx: &mut TestAppContext, window: AnyWindowHandle, at: Point<Pixels>) {
    cx.update_window(window, |_, window, cx| window.pointer_move(at, None, cx))
        .unwrap();
    settle(cx, window);
}

fn hover_note(cx: &mut TestAppContext, window: AnyWindowHandle, note_id: u64) {
    let at = cx
        .update_window(window, |_, window, _| {
            window.find(("edit-note", note_id)).bounds().center()
        })
        .unwrap();
    hover_at(cx, window, at);
}

fn with_button(cx: &mut TestAppContext, window: AnyWindowHandle, button: &'static str) -> Vec<u64> {
    FIXTURE_NOTES
        .into_iter()
        .filter(|note_id| has_element(cx, window, (button, *note_id)))
        .collect()
}

fn menu_rows(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<String> {
    cx.update_window(window, |_, window, _| {
        window
            .find_all_by_role(Role::MenuItem)
            .iter()
            .map(|row| row.label().unwrap_or_default().to_string())
            .collect()
    })
    .unwrap()
}

fn has_note(state: &State, note_id: u64) -> bool {
    active_review(state)
        .and_then(|review| review.threads.found.as_ref())
        .is_some_and(|list| {
            list.threads
                .iter()
                .any(|thread| thread.notes.iter().any(|note| note.note_id == note_id))
        })
}

fn edit_of_1130() -> Anchor {
    Anchor::Edit {
        thread_id: thread_id('3').into(),
        note_id: 1130,
    }
}

fn write_to_1130(method: &str) -> String {
    format!(
        "{method} /api/v4/projects/acme%2Fapi/merge_requests/482/discussions/{}/notes/1130",
        thread_id('3')
    )
}

fn held_changes(
    hold: std::sync::mpsc::Receiver<()>,
    refuse: bool,
    sent: Arc<Mutex<Vec<String>>>,
) -> impl FnOnce(&MrOrigin) -> FakeGitLab {
    let hold = Mutex::new(hold);
    move |origin: &MrOrigin| {
        let answer = origin.answer(TOKEN);
        FakeGitLab::start(move |request| {
            if request.method != "GET" && request.path.contains("/discussions") {
                let write = format!("{} {}", request.method, request.path);
                sent.lock().unwrap().push(write);
                let _ = hold.lock().unwrap().recv();
                if refuse {
                    return unavailable();
                }
            }
            answer(request)
        })
    }
}

// AC 62
// GIVEN !482, where the notes 1130 and 1133 are yours
// WHEN its Overview is shown
// THEN one "Edit" and one "Delete" are there, on note 1133
// WHEN the diff is shown and the resolved thread of Priya Raman is opened
// THEN one "Edit" and one "Delete" are there, on note 1130
// AND no other note has either
// AND "Edit" can be seen only while the pointer is on the note, or once Tab has reached it
#[gpui_kit::test]
async fn only_own_comments_can_be_changed(cx: &mut TestAppContext) {
    let mut env = start(cx, fixture_server, Core::state).await;
    let asked = "Should this retry more than once?";
    let answered = "Once is enough for now.";
    open_loaded!(cx, env, "!482");
    cx.simulate_window_resize(env.window, TALL_WINDOW);
    settle(cx, env.window);
    wait_for_text(cx, env.window, "Fixed by comparing Instants.").await;

    assert_eq!(with_button(cx, env.window, "edit-note"), [1133]);
    assert_eq!(with_button(cx, env.window, "delete-note"), [1133]);
    assert_eq!(buttons(cx, env.window, "Edit").len(), 1);
    assert_eq!(buttons(cx, env.window, "Delete").len(), 1);

    press(cx, env.window, "]");
    let at = label_bounds(cx, env.window, "Resolved thread by Priya Raman").center();
    click_point(cx, env.window, at);
    for text in [asked, answered, "Log the tenant too?", "New module."] {
        assert!(shows(cx, env.window, text), "{text}");
    }

    assert_eq!(with_button(cx, env.window, "edit-note"), [1130]);
    assert_eq!(with_button(cx, env.window, "delete-note"), [1130]);
    assert_eq!(buttons(cx, env.window, "Edit").len(), 1);
    assert_eq!(buttons(cx, env.window, "Delete").len(), 1);

    let away = label_bounds(cx, env.window, "Resolved thread by Priya Raman").center();
    hover_at(cx, env.window, away);
    assert!(!note_button_shows(cx, env.window, 1130));
    hover_note(cx, env.window, 1130);
    assert!(note_button_shows(cx, env.window, 1130));

    hover_at(cx, env.window, away);
    assert!(!note_button_shows(cx, env.window, 1130));
    let by_tab = (0..MAX_TABS).any(|_| {
        keystrokes(cx, env.window, "tab");
        note_button_shows(cx, env.window, 1130)
    });
    assert!(by_tab);
}

// AC 62
// GIVEN a server that answers GET /user with 403
// WHEN the Overview of !482 is shown, then the diff with every thread open
// THEN no note has "Edit" or "Delete"
#[gpui_kit::test]
async fn without_a_user_no_comment_is_yours(cx: &mut TestAppContext) {
    let serve = |origin: &MrOrigin| {
        let answer = origin.answer(TOKEN);
        FakeGitLab::start(move |request| {
            if request.path == "/api/v4/user" {
                return Answer {
                    status: 403,
                    headers: Vec::new(),
                    body: br#"{"error":"insufficient_granular_scope"}"#.to_vec(),
                };
            }
            answer(request)
        })
    };
    let mut env = start(cx, serve, Core::state).await;
    let asked = "Should this retry more than once?";
    let answered = "Once is enough for now.";
    open_loaded!(cx, env, "!482");
    cx.simulate_window_resize(env.window, TALL_WINDOW);
    settle(cx, env.window);
    wait_for_text(cx, env.window, "Fixed by comparing Instants.").await;

    assert!(buttons(cx, env.window, "Edit").is_empty());
    assert!(buttons(cx, env.window, "Delete").is_empty());

    press(cx, env.window, "]");
    let at = label_bounds(cx, env.window, "Resolved thread by Priya Raman").center();
    click_point(cx, env.window, at);
    for text in [asked, answered, "Log the tenant too?", "New module."] {
        assert!(shows(cx, env.window, text), "{text}");
    }

    assert!(buttons(cx, env.window, "Edit").is_empty());
    assert!(buttons(cx, env.window, "Delete").is_empty());
}

// AC 63
// GIVEN !482 with the diff shown
// WHEN "Delete" is clicked on note 1130
// THEN a menu with the one row "Delete comment" opens
// WHEN Escape is pressed
// THEN the menu is closed and no "Deleting…" shows
// WHEN "Delete" and "Delete comment" are clicked and the answer is held
// THEN "Deleting…" shows with the note, which has no "Edit" and no "Delete"
// WHEN the answer comes
// THEN the note is gone and "Once is enough for now." stays
// AND the server got one write, the DELETE of note 1130
#[gpui_kit::test]
async fn delete_asks(cx: &mut TestAppContext) {
    let (release, hold) = std::sync::mpsc::channel();
    let sent = Arc::new(Mutex::new(Vec::new()));
    let mut env = start(cx, held_changes(hold, false, sent.clone()), Core::state).await;
    let asked = "Should this retry more than once?";
    let answered = "Once is enough for now.";
    open_loaded!(cx, env, "!482");
    press(cx, env.window, "]");

    hover_note(cx, env.window, 1130);
    click(cx, env.window, ("delete-note", 1130u64));
    assert_eq!(menu_rows(cx, env.window), ["Delete comment"]);
    keystrokes(cx, env.window, "escape");
    assert_eq!(menu_rows(cx, env.window), Vec::<String>::new());
    assert!(!shows(cx, env.window, "Deleting…"));

    hover_note(cx, env.window, 1130);
    click(cx, env.window, ("delete-note", 1130u64));
    let at = label_bounds(cx, env.window, "Delete comment").center();
    click_point(cx, env.window, at);
    wait_for_text(cx, env.window, "Deleting…").await;
    assert!(top_of(cx, env.window, "Deleting…") < top_of(cx, env.window, asked));
    assert!(!has_element(cx, env.window, ("edit-note", 1130u64)));
    assert!(!has_element(cx, env.window, ("delete-note", 1130u64)));

    release.send(()).unwrap();
    wait_state!(cx, env, |s| !has_note(s, 1130));
    wait_gone(cx, env.window, asked).await;
    assert!(shows(cx, env.window, answered));
    assert!(!shows(cx, env.window, "Deleting…"));
    assert!(!has_draft(&env.state.borrow()));
    assert_eq!(*sent.lock().unwrap(), [write_to_1130("DELETE")]);
}

// AC 64
// GIVEN !482 with the diff shown, and a server that holds the write
// WHEN "Edit" is clicked on note 1130, the text replaced by "Twice?" and Ctrl+Enter pressed
// THEN "Saving…" and "Twice?" show and the old text doesn't
// WHEN the write is answered 503 and nothing is stored
// THEN the composer "Edit comment" is open with "Twice?", "Save" and "Cancel"
// AND the server got one write, the PUT of note 1130
#[gpui_kit::test]
async fn an_edit_that_fails_comes_back(cx: &mut TestAppContext) {
    let (release, hold) = std::sync::mpsc::channel();
    let sent = Arc::new(Mutex::new(Vec::new()));
    let mut env = start(cx, held_changes(hold, true, sent.clone()), Core::state).await;
    let asked = "Should this retry more than once?";
    open_loaded!(cx, env, "!482");
    press(cx, env.window, "]");

    hover_note(cx, env.window, 1130);
    click(cx, env.window, ("edit-note", 1130u64));
    assert_eq!(composer_says(cx, &env).as_deref(), Some(asked));
    keystrokes(cx, env.window, "secondary-a");
    input(cx, env.window, "Twice?");
    assert_eq!(composer_says(cx, &env).as_deref(), Some("Twice?"));
    keystrokes(cx, env.window, "secondary-enter");
    wait_for_text(cx, env.window, "Saving…").await;
    assert!(shows(cx, env.window, "Twice?"));
    assert!(!shows(cx, env.window, asked));
    assert_eq!(composer_says(cx, &env), None);

    release.send(()).unwrap();
    wait_gone(cx, env.window, "Saving…").await;
    wait_for_composer(cx, &env, "Twice?").await;
    for name in ["Edit comment", "Save", "Cancel"] {
        assert!(has_label(cx, env.window, name), "{name}");
    }
    assert!(!shows(cx, env.window, asked));
    assert_eq!(*sent.lock().unwrap(), [write_to_1130("PUT")]);
}

// AC 64a
// GIVEN !482 with the diff shown
// WHEN "Edit" is clicked on note 1130
// THEN the composer has the note's text, under line 2 and above "Once is enough for now."
// WHEN Ctrl+Enter is pressed at once
// THEN the composer is closed and the note shows
// WHEN "Edit" is clicked, then Enter, "more" and Escape
// THEN "Comment discarded" shows
// WHEN it is clicked
// THEN a pending edit with the two lines stands in place of the note, without the note's buttons
// AND the server got no write
#[gpui_kit::test]
async fn an_edit_stays_in_place(cx: &mut TestAppContext) {
    let (_release, hold) = std::sync::mpsc::channel();
    let sent = Arc::new(Mutex::new(Vec::new()));
    let mut env = start(cx, held_changes(hold, false, sent.clone()), Core::state).await;
    let asked = "Should this retry more than once?";
    let answered = "Once is enough for now.";
    open_loaded!(cx, env, "!482");
    press(cx, env.window, "]");
    hover_note(cx, env.window, 1130);
    click(cx, env.window, ("edit-note", 1130u64));
    assert_eq!(composer_says(cx, &env).as_deref(), Some(asked));
    let line_two = label_bounds(cx, env.window, "Select Modified line 2");
    let field = label_bounds(cx, env.window, "Edit comment");
    assert!(field.top() >= line_two.bottom() - TOLERANCE);
    assert!(field.bottom() <= top_of(cx, env.window, answered));
    assert!(!shows(cx, env.window, asked));

    keystrokes(cx, env.window, "secondary-enter");
    assert_eq!(composer_says(cx, &env), None);
    assert!(shows(cx, env.window, asked));

    let longer = format!("{asked}\nmore");
    hover_note(cx, env.window, 1130);
    click(cx, env.window, ("edit-note", 1130u64));
    keystrokes(cx, env.window, "enter");
    input(cx, env.window, "more");
    assert_eq!(composer_says(cx, &env), Some(longer.clone()));
    keystrokes(cx, env.window, "escape");
    assert_eq!(
        label(cx, env.window, "undo-comment").as_deref(),
        Some("Comment discarded")
    );
    assert_eq!(composer_says(cx, &env), None);
    assert!(shows(cx, env.window, asked));

    click(cx, env.window, "undo-comment");
    wait_state!(cx, env, |s| has_draft(s));
    wait_for_text(cx, env.window, "Pending").await;
    assert!(top_of(cx, env.window, &longer) < top_of(cx, env.window, answered));
    assert!(!shows(cx, env.window, asked));
    assert!(!has_element(cx, env.window, ("edit-note", 1130u64)));
    assert!(!has_element(cx, env.window, ("delete-note", 1130u64)));
    let state = env.state.borrow().clone();
    assert_eq!(drafts_of(&state), [(edit_of_1130(), longer)]);
    assert!(state.posts.is_empty());
    assert_eq!(*sent.lock().unwrap(), Vec::<String>::new());
}

fn loses_1130_on_resolve(origin: &MrOrigin) -> FakeGitLab {
    let answer = origin.answer(TOKEN);
    let resolved = AtomicBool::new(false);
    FakeGitLab::start(move |request| {
        let mut answer = answer(request);
        if request.method == "PUT" {
            resolved.store(true, Ordering::SeqCst);
        } else if resolved.load(Ordering::SeqCst) && request.path.contains("/discussions") {
            let body = String::from_utf8(answer.body).unwrap();
            answer.body = body.replace(r#""id":1130"#, r#""id":9130"#).into_bytes();
        }
        answer
    })
}

// AC 64b
// GIVEN the composer of an edit of note 1130 with "Twice?"
// WHEN another thread is resolved and the list read after it doesn't have 1130
// THEN no composer is open
// AND the status bar says "Comment kept as a draft"
// AND the Overview shows the edit "Twice?" as "Pending"
// AND its location is "Edit comment"
#[gpui_kit::test]
async fn an_edit_without_its_note_is_kept(cx: &mut TestAppContext) {
    let mut env = start(cx, loses_1130_on_resolve, Core::state).await;
    open_loaded!(cx, env, "!482");
    press(cx, env.window, "]");
    hover_note(cx, env.window, 1130);
    click(cx, env.window, ("edit-note", 1130u64));
    keystrokes(cx, env.window, "secondary-a");
    input(cx, env.window, "Twice?");
    assert_eq!(composer_says(cx, &env).as_deref(), Some("Twice?"));

    let review_id = active_review(&env.state.borrow()).unwrap().review_id;
    send(
        cx,
        &env,
        UiMsg::Resolve(review_id, thread_id('7').into(), true),
    );
    wait_state!(cx, env, |s| !has_note(s, 1130) && has_draft(s));

    assert_eq!(composer_says(cx, &env), None);
    assert_eq!(
        label(cx, env.window, "status-message").as_deref(),
        Some("Comment kept as a draft")
    );
    assert_eq!(
        drafts_of(&env.state.borrow()),
        [(edit_of_1130(), "Twice?".to_string())]
    );
    assert_eq!(location(&edit_of_1130()), "Edit comment");

    click(cx, env.window, "change-/overview");
    wait_for_text(cx, env.window, "Twice?").await;
    assert!(shows(cx, env.window, "Pending"));
    let pending = found(cx, env.window, "Pending")[0];
    let at = found(cx, env.window, "Edit comment")[0].center().y;
    assert!(at > pending.top() && at < pending.bottom());
}

fn rewords_1130_on_resolve(origin: &MrOrigin) -> FakeGitLab {
    let answer = origin.answer(TOKEN);
    let resolved = AtomicBool::new(false);
    FakeGitLab::start(move |request| {
        let mut answer = answer(request);
        if request.method == "PUT" {
            resolved.store(true, Ordering::SeqCst);
        } else if resolved.load(Ordering::SeqCst) && request.path.contains("/discussions") {
            let body = String::from_utf8(answer.body).unwrap();
            let asked = "Should this retry more than once?";
            answer.body = body
                .replace(asked, "Should this retry at all?")
                .into_bytes();
        }
        answer
    })
}

// AC 64c
// GIVEN a pending edit "Twice?" of note 1130, typed in its composer
// THEN it shows alone
// WHEN the list read after another thread is resolved has "Should this retry at all?" on 1130
// THEN the note shows above the pending edit, without "Edit" and "Delete"
// WHEN the edit's "Edit" is clicked
// THEN the note still shows, above the composer with "Twice?"
#[gpui_kit::test]
async fn a_changed_note_shows_beside_its_edit(cx: &mut TestAppContext) {
    let mut env = start(cx, rewords_1130_on_resolve, Core::state).await;
    let asked = "Should this retry more than once?";
    let reworded = "Should this retry at all?";
    open_loaded!(cx, env, "!482");
    press(cx, env.window, "]");
    hover_note(cx, env.window, 1130);
    click(cx, env.window, ("edit-note", 1130u64));
    keystrokes(cx, env.window, "secondary-a");
    input(cx, env.window, "Twice?");
    keystrokes(cx, env.window, "escape");
    click(cx, env.window, "undo-comment");
    wait_state!(cx, env, |s| has_draft(s));
    wait_for_text(cx, env.window, "Pending").await;

    assert!(shows(cx, env.window, "Twice?"));
    assert!(!shows(cx, env.window, asked));
    assert!(!has_element(cx, env.window, ("edit-note", 1130u64)));
    let quote = active_review(&env.state.borrow()).unwrap().drafts[0]
        .quote
        .clone();
    assert_eq!(&*quote, asked);

    let review_id = active_review(&env.state.borrow()).unwrap().review_id;
    send(
        cx,
        &env,
        UiMsg::Resolve(review_id, thread_id('7').into(), true),
    );
    wait_state!(cx, env, |s| thread_says(s, &thread_id('3'), reworded));
    wait_for_text(cx, env.window, reworded).await;

    assert!(top_of(cx, env.window, reworded) < top_of(cx, env.window, "Twice?"));
    assert!(shows(cx, env.window, "Pending"));
    assert!(!has_element(cx, env.window, ("edit-note", 1130u64)));
    assert!(!has_element(cx, env.window, ("delete-note", 1130u64)));

    let edit = edit_last_draft(&env.state.borrow());
    click(cx, env.window, edit);

    assert_eq!(composer_says(cx, &env).as_deref(), Some("Twice?"));
    let field = label_bounds(cx, env.window, "Edit comment");
    assert!(top_of(cx, env.window, reworded) < field.top());
    assert!(!has_element(cx, env.window, ("edit-note", 1130u64)));
    assert!(!has_element(cx, env.window, ("delete-note", 1130u64)));
}

// AC 64c
// GIVEN the edit box of note 1130 open, nothing typed
// WHEN the list is read again and note 1130 says "Should this retry at all?" on the server
// THEN "Should this retry at all?" shows above the edit box
// AND the edit box still holds "Should this retry more than once?"
// AND note 1130 has no buttons
#[gpui_kit::test]
async fn a_changed_note_shows_above_an_open_edit(cx: &mut TestAppContext) {
    let mut env = start(cx, rewords_1130_on_resolve, Core::state).await;
    let reworded = "Should this retry at all?";
    open_loaded!(cx, env, "!482");
    press(cx, env.window, "]");
    hover_note(cx, env.window, 1130);
    click(cx, env.window, ("edit-note", 1130u64));

    let review_id = active_review(&env.state.borrow()).unwrap().review_id;
    send(
        cx,
        &env,
        UiMsg::Resolve(review_id, thread_id('7').into(), true),
    );
    wait_state!(cx, env, |s| thread_says(s, &thread_id('3'), reworded));
    wait_for_text(cx, env.window, reworded).await;

    let field = label_bounds(cx, env.window, "Edit comment");
    assert!(top_of(cx, env.window, reworded) < field.top());
    assert_eq!(
        composer_says(cx, &env).as_deref(),
        Some("Should this retry more than once?")
    );
    assert!(!has_element(cx, env.window, ("edit-note", 1130u64)));
    assert!(!has_element(cx, env.window, ("delete-note", 1130u64)));
}

// AC 64d
// GIVEN !482 with the diff shown
// WHEN "One" and "Two" are saved as two edits of note 1130
// THEN both show, "One" above "Two"
// AND the note doesn't
#[gpui_kit::test]
async fn two_edits_of_a_note_are_both_drawn(cx: &mut TestAppContext) {
    let mut env = start(cx, fixture_server, Core::state).await;
    let asked = "Should this retry more than once?";
    open_loaded!(cx, env, "!482");
    press(cx, env.window, "]");
    let review_id = active_review(&env.state.borrow()).unwrap().review_id;

    for body in ["One", "Two"] {
        let draft = DraftInput {
            quote: asked.into(),
            ..new_draft(edit_of_1130(), body)
        };
        send(cx, &env, UiMsg::SaveDraft(review_id, draft));
    }
    wait_state!(cx, env, |s| drafts_of(s).len() == 2);
    wait_for_text(cx, env.window, "Two").await;

    assert!(top_of(cx, env.window, "One") < top_of(cx, env.window, "Two"));
    assert!(!shows(cx, env.window, asked));
    assert!(!has_element(cx, env.window, ("edit-note", 1130u64)));
    assert!(!has_element(cx, env.window, ("delete-note", 1130u64)));
}

// AC 64f
// GIVEN !482, whose thread 4… on src/log.rs is resolved, and a pending edit of a note it doesn't have
// WHEN Shift+N is pressed three times
// THEN the cursor is never on new 1 of src/log.rs
// GIVEN a pending reply in 4…
// WHEN Shift+N is pressed three times
// THEN the cursor was there
#[gpui_kit::test]
async fn a_lost_edit_is_no_stop(cx: &mut TestAppContext) {
    let mut env = start(cx, fixture_server, Core::state).await;
    open_loaded!(cx, env, "!482");
    press(cx, env.window, "]");
    let review_id = active_review(&env.state.borrow()).unwrap().review_id;
    let lost = Anchor::Edit {
        thread_id: thread_id('4').into(),
        note_id: 1,
    };
    let reply = Anchor::Reply {
        thread_id: thread_id('4').into(),
    };

    for (count, anchor, stops) in [(1, lost, false), (2, reply, true)] {
        let draft = new_draft(anchor, "Later");
        send(cx, &env, UiMsg::SaveDraft(review_id, draft));
        wait_state!(cx, env, |s| drafts_of(s).len() == count);
        settle(cx, env.window);
        let been_there = [(); 3].map(|()| {
            press(cx, env.window, "shift-n");
            cursor(cx, &env) == on_new_line("src/log.rs", 1)
        });
        assert_eq!(been_there.contains(&true), stops, "{count}");
    }
}

async fn start_an_edit<R>(cx: &mut TestAppContext, env: &Env<R>, text: &str) {
    cx.wait_for(env.window, TIMEOUT, |window, _| {
        window.try_find(("edit-note", 1130u64)).is_some()
    })
    .await;
    hover_note(cx, env.window, 1130);
    click(cx, env.window, ("edit-note", 1130u64));
    keystrokes(cx, env.window, "secondary-a");
    input(cx, env.window, text);
    assert_eq!(composer_says(cx, env).as_deref(), Some(text));
}

// AC 64e
// GIVEN !482 narrowed to the commit that changed src/token.rs
// WHEN note 1130 is edited to "One" and "Save" is clicked
// THEN the server got one PUT
// WHEN it is edited to "Two" and Ctrl+Shift+Enter pressed
// THEN the server got a second one
// WHEN it is edited to "Three" and the shortcut sheet is opened
// THEN the sheet has "Save" and "Cancel", not "Add to review" or "Comment now"
// WHEN its "Save" is clicked
// THEN the server got a third one
#[gpui_kit::test]
async fn an_edit_is_saved_three_ways(cx: &mut TestAppContext) {
    let (release, hold) = std::sync::mpsc::channel();
    drop(release);
    let sent = Arc::new(Mutex::new(Vec::new()));
    let mut env = start(cx, held_changes(hold, false, sent.clone()), Core::state).await;
    let put = write_to_1130("PUT");
    open_loaded!(cx, env, "!482");
    click(cx, env.window, "sidebar-tab-history");
    click(cx, env.window, format!("check-{}", env.origin.head));
    wait_state!(cx, env, |s| narrowed_to_token(s));
    wait_ready(cx, &env).await;
    press(cx, env.window, "]");

    start_an_edit(cx, &env, "One").await;
    let at = label_bounds(cx, env.window, "Save").center();
    click_point(cx, env.window, at);
    wait_state!(cx, env, |s| thread_says(s, &thread_id('3'), "One")
        && !has_draft(s));
    wait_for_text(cx, env.window, "One").await;
    wait_gone(cx, env.window, "Saving…").await;
    assert_eq!(*sent.lock().unwrap(), slice::from_ref(&put));

    start_an_edit(cx, &env, "Two").await;
    keystrokes(cx, env.window, "secondary-shift-enter");
    wait_state!(cx, env, |s| thread_says(s, &thread_id('3'), "Two")
        && !has_draft(s));
    wait_for_text(cx, env.window, "Two").await;
    wait_gone(cx, env.window, "Saving…").await;
    assert_eq!(*sent.lock().unwrap(), vec![put.clone(); 2]);

    start_an_edit(cx, &env, "Three").await;
    run_command(cx, env.window, "Keyboard shortcuts");
    for (label, listed) in [
        ("Add to review", false),
        ("Comment now", false),
        ("Cancel", true),
        ("Save", true),
    ] {
        keystrokes(cx, env.window, "secondary-a");
        input(cx, env.window, label);
        let rows = palette_rows(cx, env.window);
        assert_eq!(rows.iter().any(|(row, _)| row == label), listed, "{label}");
    }
    let at = cx
        .update_window(env.window, |_, window, _| {
            window
                .within("palette")
                .find_all_by_role(Role::ListBoxOption)
                .iter()
                .find(|row| row.label() == Some("Save"))
                .map(|row| row.bounds().center())
        })
        .unwrap()
        .expect("the row in the shortcut sheet");
    click_point(cx, env.window, at);
    wait_state!(cx, env, |s| thread_says(s, &thread_id('3'), "Three")
        && !has_draft(s));
    assert_eq!(*sent.lock().unwrap(), vec![put; 3]);
}

// AC 62
// GIVEN !482 with the diff shown
// WHEN Tab is pressed until "Delete" of note 1130 can be seen, then Enter
// THEN the menu with the one row "Delete comment" opens
// WHEN Down and Enter are pressed
// THEN the note is gone
// AND the server got one write, the DELETE of note 1130
#[gpui_kit::test]
async fn delete_by_keyboard(cx: &mut TestAppContext) {
    let (release, hold) = std::sync::mpsc::channel();
    drop(release);
    let sent = Arc::new(Mutex::new(Vec::new()));
    let mut env = start(cx, held_changes(hold, false, sent.clone()), Core::state).await;
    open_loaded!(cx, env, "!482");
    press(cx, env.window, "]");
    let shown = |cx: &mut TestAppContext| {
        cx.update_window(env.window, |_, window, _| {
            window.find(("delete-note", 1130u64)).visible()
        })
        .unwrap()
    };
    assert!(!shown(cx));
    let by_tab = (0..MAX_TABS).any(|_| {
        keystrokes(cx, env.window, "tab");
        shown(cx)
    });
    assert!(by_tab);

    press(cx, env.window, "enter");
    assert_eq!(menu_rows(cx, env.window), ["Delete comment"]);
    // the kit opens a menu with no row chosen
    press(cx, env.window, "down");
    press(cx, env.window, "enter");

    wait_state!(cx, env, |s| !has_note(s, 1130));
    assert_eq!(*sent.lock().unwrap(), [write_to_1130("DELETE")]);
}

fn draft_at(state: &State, body: &str) -> Option<Option<DiffRefs>> {
    let review = active_review(state)?;
    let draft = review.drafts.iter().find(|draft| &*draft.body == body)?;
    Some(draft.at.clone())
}

// AC 16
// GIVEN the uncommitted changes and !482
// WHEN "Local" is written on the uncommitted changes
// THEN its draft has no version
// WHEN "Narrow" is written on new 2 of src/token.rs with the newest commit unchecked
// THEN its draft has no version
// WHEN "All" is written there with all commits checked
// THEN its draft has the version of the MR
// WHEN "File" is written on src/token.rs from the menu of its header
// THEN its draft has it too
#[gpui_kit::test]
async fn a_comment_on_the_mr_keeps_its_version(cx: &mut TestAppContext) {
    let mut env = start(cx, fixture_server, Core::state).await;

    press(cx, env.window, "c");
    input(cx, env.window, "Local");
    keystrokes(cx, env.window, "secondary-enter");
    wait_state!(cx, env, |s| draft_at(s, "Local").is_some());
    assert_eq!(draft_at(&env.state.borrow(), "Local"), Some(None));

    open_loaded!(cx, env, "!482");
    let version = active_review(&env.state.borrow())
        .unwrap()
        .diff_refs
        .clone();
    assert!(version.is_some());
    click(cx, env.window, "sidebar-tab-history");
    let newest = format!("check-{}", env.origin.head);

    click(cx, env.window, newest.clone());
    wait_state!(cx, env, |s| narrowed_to_token(s));
    wait_ready(cx, &env).await;
    press(cx, env.window, "]");
    let at = label_bounds(cx, env.window, "Select Modified line 2").center();
    click_point(cx, env.window, at);
    press(cx, env.window, "c");
    input(cx, env.window, "Narrow");
    keystrokes(cx, env.window, "secondary-enter");
    wait_state!(cx, env, |s| draft_at(s, "Narrow").is_some());
    assert_eq!(draft_at(&env.state.borrow(), "Narrow"), Some(None));

    click(cx, env.window, newest);
    wait_state!(cx, env, |s| active_review(s).is_some_and(|review| {
        review.target == review.history && review.load == Load::Ready
    }));
    wait_ready(cx, &env).await;
    if on_overview(cx, &env) {
        press(cx, env.window, "]");
    }
    let at = label_bounds(cx, env.window, "Select Modified line 2").center();
    click_point(cx, env.window, at);
    press(cx, env.window, "c");
    input(cx, env.window, "All");
    keystrokes(cx, env.window, "secondary-enter");
    wait_state!(cx, env, |s| draft_at(s, "All").is_some());
    assert_eq!(draft_at(&env.state.borrow(), "All"), Some(version.clone()));

    let header = found(cx, env.window, "token.rs")
        .into_iter()
        .max_by_key(|bounds| bounds.left())
        .unwrap();
    press_button(cx, env.window, header.center(), MouseButton::Right);
    let row = label_bounds(cx, env.window, "Comment on file").center();
    click_point(cx, env.window, row);
    input(cx, env.window, "File");
    keystrokes(cx, env.window, "secondary-enter");
    wait_state!(cx, env, |s| draft_at(s, "File").is_some());
    assert_eq!(draft_at(&env.state.borrow(), "File"), Some(version));
}

fn pushed(state: &State, head: &str, drafts: usize) -> bool {
    threads_loaded(state)
        && active_review(state).is_some_and(|review| {
            review
                .diff_refs
                .as_ref()
                .is_some_and(|refs| *refs.head_sha == *head)
                && review.drafts.len() == drafts
                && review.drafts.iter().all(|draft| {
                    draft.outdated || draft.at.as_ref().is_some_and(|at| *at.head_sha == *head)
                })
        })
}

fn under_the_push<'a>(on_log: &[&'a str]) -> Vec<(Anchor, &'static str, &'a str)> {
    let new_line = |path: &str, line| {
        let line = LineRef {
            side: LineSide::New,
            line,
        };
        Anchor::Line {
            path: path.into(),
            start: line,
            end: line,
        }
    };
    let file = Anchor::File {
        path: "src/log.rs".into(),
    };
    let mut written = vec![
        (new_line("src/token.rs", 2), "+    retry();", "Once?"),
        (file, "", "Split it"),
    ];
    for &body in on_log {
        written.push((new_line("src/log.rs", 1), "+pub fn refreshed() {}", body));
    }
    written
}

macro_rules! push_under_drafts {
    ($cx:expr, $env:expr, $on_log:expr) => {{
        open_loaded!($cx, $env, "!482");
        let review = active_review(&$env.state.borrow()).unwrap().clone();
        let version = review.diff_refs.clone().unwrap();
        let written = under_the_push($on_log);
        let count = written.len();
        for (anchor, quote, body) in written {
            let draft = DraftInput {
                quote: quote.into(),
                at: Some(version.clone()),
                ..new_draft(anchor, body)
            };
            send($cx, &$env, UiMsg::SaveDraft(review.review_id, draft));
        }
        wait_state!($cx, $env, |s| drafts_of(s).len() == count);

        $env.origin.push();
        let head = $env.origin.next_head.clone();
        open_mr($cx, $env.window, "!482");
        wait_state!($cx, $env, |s| pushed(s, &head, count));
        version
    }};
}

fn outdated_at(state: &State, body: &str) -> Option<Option<DiffRefs>> {
    let review = active_review(state)?;
    let draft = review
        .drafts
        .iter()
        .find(|draft| draft.outdated && &*draft.body == body)?;
    Some(draft.at.clone())
}

// AC 17
// GIVEN !482 with drafts on src/token.rs new 2, src/log.rs new 1 and the file src/log.rs
// WHEN the author pushes and the MR is opened again
// THEN "1 draft is outdated" shows
// AND "Outdated" and "log.rs:1" stand at the header of src/log.rs
// AND "Pending" stands under new 3 of src/token.rs
// WHEN the outdated draft is deleted and "Draft deleted" is clicked
// THEN it is back and outdated again
// WHEN the uncommitted changes and then !482 are opened, so the drafts come from disk
// THEN "Outdated" shows without a message
#[gpui_kit::test]
async fn a_push_shows_which_draft_is_outdated(cx: &mut TestAppContext) {
    let mut env = start(cx, fixture_server, Core::state).await;

    let version = push_under_drafts!(cx, env, &["Log what?"]);

    assert_eq!(
        label(cx, env.window, "status-message").as_deref(),
        Some("1 draft is outdated")
    );
    wait_ready(cx, &env).await;
    if on_overview(cx, &env) {
        press(cx, env.window, "]");
    }
    let log_header = top_in_body(cx, env.window, "log.rs");
    let token_header = top_in_body(cx, env.window, "token.rs");
    for text in ["Outdated", "log.rs:1"] {
        let top = top_of(cx, env.window, text);
        assert!(log_header < top && top < token_header, "{text}");
    }
    let line_three = label_bounds(cx, env.window, "Select Modified line 3");
    let line_four = label_bounds(cx, env.window, "Select Modified line 4");
    let under_three = found(cx, env.window, "Pending").iter().any(|bounds| {
        bounds.top() >= line_three.bottom() - TOLERANCE && bounds.top() < line_four.top()
    });
    assert!(under_three);

    let lost = active_review(&env.state.borrow())
        .unwrap()
        .drafts
        .iter()
        .find(|draft| &*draft.body == "Log what?")
        .unwrap()
        .draft_id
        .0;
    click(cx, env.window, ("delete-draft", lost));
    wait_state!(cx, env, |s| drafts_of(s).len() == 2);
    wait_gone(cx, env.window, "Outdated").await;
    assert_eq!(
        label(cx, env.window, "undo-comment").as_deref(),
        Some("Draft deleted")
    );

    click(cx, env.window, "undo-comment");

    wait_state!(cx, env, |s| outdated_at(s, "Log what?").is_some());
    assert_eq!(
        outdated_at(&env.state.borrow(), "Log what?"),
        Some(Some(version))
    );
    wait_for_text(cx, env.window, "Outdated").await;

    cx.executor().advance_clock(Duration::from_secs(5));
    settle(cx, env.window);
    assert_eq!(label(cx, env.window, "status-message"), None);
    let project_id = active_review(&env.state.borrow()).unwrap().project_id;
    send(cx, &env, UiMsg::OpenReview(project_id, Target::WorkingTree));
    wait_state!(cx, env, |s| active_review(s).is_some_and(|review| {
        review.target == Target::WorkingTree && review.load == Load::Ready
    }));
    open_loaded!(cx, env, "!482");
    let head = env.origin.next_head.clone();
    wait_state!(cx, env, |s| pushed(s, &head, 3)
        && outdated_at(s, "Log what?").is_some());

    assert_eq!(label(cx, env.window, "status-message"), None);
    if on_overview(cx, &env) {
        press(cx, env.window, "]");
    }
    wait_for_text(cx, env.window, "Outdated").await;
}

// AC 17
// GIVEN !482 with two drafts on src/log.rs new 1
// WHEN the author pushes and the MR is opened again
// THEN "2 drafts are outdated" shows
#[gpui_kit::test]
async fn two_outdated_drafts_are_counted(cx: &mut TestAppContext) {
    let mut env = start(cx, fixture_server, Core::state).await;

    push_under_drafts!(cx, env, &["Log what?", "And why?"]);

    assert_eq!(
        label(cx, env.window, "status-message").as_deref(),
        Some("2 drafts are outdated")
    );
}

fn listed_as_outdated(state: &State, body: &str) -> bool {
    active_review(state)
        .and_then(|review| review.threads.found.as_ref())
        .is_some_and(|found| {
            found.threads.iter().any(|thread| {
                matches!(thread.spot, Spot::Outdated(_)) && &*thread.notes[0].body == body
            })
        })
}

// AC 17a
// GIVEN the outdated draft "Log what?" of AC 17
// WHEN its "Edit" is clicked
// THEN "Comment now" is enabled
// WHEN "Comment now" is clicked
// THEN "Outdated comments go to the Overview" shows
// AND the draft is gone
// AND GitLab lists it as outdated
// WHEN the Overview is scrolled to its end
// THEN "src/log.rs:1" and "Log what?" show
#[gpui_kit::test]
async fn an_outdated_draft_can_be_posted(cx: &mut TestAppContext) {
    let mut env = start(cx, fixture_server, Core::state).await;
    push_under_drafts!(cx, env, &["Log what?"]);
    wait_ready(cx, &env).await;
    if on_overview(cx, &env) {
        press(cx, env.window, "]");
    }

    let lost = active_review(&env.state.borrow())
        .unwrap()
        .drafts
        .iter()
        .find(|draft| draft.outdated)
        .unwrap()
        .draft_id
        .0;
    click(cx, env.window, ("edit-draft", lost));
    let disabled = cx
        .update_window(env.window, |_, window, _| {
            window.find_by_label("Comment now").disabled()
        })
        .unwrap();
    assert_ne!(disabled, Some(true));
    let at = label_bounds(cx, env.window, "Comment now").center();
    click_point(cx, env.window, at);

    assert_eq!(
        label(cx, env.window, "status-message").as_deref(),
        Some("Outdated comments go to the Overview")
    );
    wait_state!(cx, env, |s| drafts_of(s).len() == 2);
    wait_state!(cx, env, |s| listed_as_outdated(s, "Log what?"));
    click(cx, env.window, "change-/overview");
    keystrokes(cx, env.window, "end");
    wait_for_text(cx, env.window, "Log what?").await;
    assert!(top_of(cx, env.window, "src/log.rs:1") < top_of(cx, env.window, "Log what?"));
}

// AC 17b
// GIVEN !482 with "Keep it?" on src/gone.rs new 1, written on a version git doesn't have
// WHEN the diff still loads and there are no files yet
// THEN the Overview doesn't list it
// WHEN the diff is there
// THEN the Overview shows "Outdated", "src/gone.rs:1" and "Keep it?" at its end
// AND the popover of "Export review" shows no "Not in this diff"
// WHEN its "Edit" is clicked and the text becomes "Keep it? Please."
// THEN it is saved, still outdated
// Superseded 2026-12-27 (E17, step 1): THEN the popover of "Submit review" shows "Outdated" and
// no "Not in this diff"
#[gpui_kit::test]
async fn an_outdated_draft_without_a_file_is_on_the_overview(cx: &mut TestAppContext) {
    let mut env = start(cx, fixture_server, Core::state).await;
    open_loaded!(cx, env, "!482");
    let review = active_review(&env.state.borrow()).unwrap().clone();
    let version = DiffRefs {
        head_sha: "f".repeat(40).into(),
        ..review.diff_refs.clone().unwrap()
    };
    let gone = DraftInput {
        quote: "+x".into(),
        at: Some(version.clone()),
        ..new_draft(lines_of("src/gone.rs", LineSide::New, 1, 1), "Keep it?")
    };

    send(cx, &env, UiMsg::SaveDraft(review.review_id, gone));
    wait_state!(cx, env, |s| outdated_at(s, "Keep it?").is_some());

    let mut loading = active_review(&env.state.borrow()).unwrap().as_ref().clone();
    let draft_id = loading.drafts[0].draft_id;
    let last = |review: &Review| overview_items(review, &place_threads(review)).pop();
    assert_eq!(last(&loading), Some(OverviewItem::Draft(draft_id)));
    loading.load = Load::Loading { job_id: JobId(1) };
    loading.files = Arc::from([]);
    assert_ne!(last(&loading), Some(OverviewItem::Draft(draft_id)));

    click(cx, env.window, "change-/overview");
    press(cx, env.window, "end");
    wait_for_text(cx, env.window, "Keep it?").await;
    for text in ["Outdated", "src/gone.rs:1"] {
        assert!(
            top_of(cx, env.window, text) < top_of(cx, env.window, "Keep it?"),
            "{text}"
        );
    }
    let behind = found(cx, env.window, "Outdated").len();
    click(cx, env.window, "submit-review");
    label_bounds(cx, env.window, "Summary");
    assert!(found(cx, env.window, "Outdated").len() > behind);
    assert!(!shows(cx, env.window, "Not in this diff"));
    keystrokes(cx, env.window, "escape");

    click(cx, env.window, ("edit-draft", draft_id.0));
    input(cx, env.window, " Please.");
    keystrokes(cx, env.window, "secondary-enter");
    wait_state!(cx, env, |s| outdated_at(s, "Keep it? Please.").is_some());
    assert_eq!(
        outdated_at(&env.state.borrow(), "Keep it? Please."),
        Some(Some(version))
    );
}

// AC 40e
// GIVEN !482 with "Keep it?" outdated on src/gone.rs
// AND the thread on src/token.rs "Not in this diff", since the files don't have src/token.rs
// WHEN the review loads and still has its files
// THEN overview_items lists the draft and the thread
// WHEN it loads and has no files
// THEN it lists neither
#[gpui_kit::test]
async fn a_reload_keeps_the_rows_that_are_not_in_the_diff(cx: &mut TestAppContext) {
    let mut env = start(cx, fixture_server, Core::state).await;
    open_loaded!(cx, env, "!482");
    let review = active_review(&env.state.borrow()).unwrap().clone();
    let gone = DraftInput {
        quote: "+x".into(),
        at: Some(DiffRefs {
            head_sha: "f".repeat(40).into(),
            ..review.diff_refs.clone().unwrap()
        }),
        ..new_draft(lines_of("src/gone.rs", LineSide::New, 1, 1), "Keep it?")
    };
    send(cx, &env, UiMsg::SaveDraft(review.review_id, gone));
    wait_state!(cx, env, |s| outdated_at(s, "Keep it?").is_some());

    let mut loading = active_review(&env.state.borrow()).unwrap().as_ref().clone();
    let draft = OverviewItem::Draft(loading.drafts[0].draft_id);
    let thread = OverviewItem::Thread("3".repeat(40).into());
    loading.files = loading
        .files
        .iter()
        .filter(|file| &*file.new_path != "src/token.rs")
        .cloned()
        .collect();
    loading.load = Load::Loading { job_id: JobId(1) };
    let items = overview_items(&loading, &place_threads(&loading));
    assert!(items.contains(&draft), "{items:?}");
    assert!(items.contains(&thread), "{items:?}");

    loading.files = Arc::from([]);
    let items = overview_items(&loading, &place_threads(&loading));
    assert!(!items.contains(&draft), "{items:?}");
    assert!(!items.contains(&thread), "{items:?}");
}

fn github_server(origin: &MrOrigin) -> FakeGitLab {
    FakeGitLab::start(origin.github_answer(GITHUB_TOKEN))
}

// the fixture, with `from` rewritten in its GraphQL answers
fn rewritten(from: &'static str, to: &'static str) -> impl FnOnce(&MrOrigin) -> FakeGitLab {
    move |origin: &MrOrigin| {
        let answer = origin.github_answer(GITHUB_TOKEN);
        FakeGitLab::start(move |request| {
            let mut response = answer(request);
            if request.path == "/api/graphql" {
                let body = String::from_utf8_lossy(&response.body).replace(from, to);
                response.body = body.into_bytes();
            }
            response
        })
    }
}

fn refuses_line_comments(origin: &MrOrigin) -> FakeGitLab {
    let answer = origin.github_answer(GITHUB_TOKEN);
    FakeGitLab::start(move |request| {
        if request.method == "POST" && request.path == "/api/v3/repos/acme/api/pulls/482/comments" {
            return Answer {
                status: 422,
                headers: Vec::new(),
                body: PENDING_REVIEW.into(),
            };
        }
        answer(request)
    })
}

fn github_notes_with(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    button: &'static str,
) -> Vec<u64> {
    GITHUB_NOTES
        .into_iter()
        .filter(|note_id| has_element(cx, window, (button, *note_id)))
        .collect()
}

fn block_of(cx: &mut TestAppContext, window: AnyWindowHandle, note_id: u64) -> Bounds<Pixels> {
    cx.update_window(window, |_, window, _| {
        window.find(("thread-block", note_id)).bounds()
    })
    .unwrap()
}

// E29 AC 101: the Overview of a pull request.
// GIVEN the fixture
// WHEN the Overview of #482 is shown
// THEN the two comments and the summary stand in the order of their time
// AND "Edit" and "Delete" are on the notes 3102 and 2104 only
// AND the only "Reply" and "Resolve" stand at the outdated thread
// AND the block of 3102 is as high as its note, without an empty row
#[gpui_kit::test]
async fn a_pull_request_shows_its_conversation(cx: &mut TestAppContext) {
    let mut env = start_github(cx, github_server, Core::state).await;
    open_loaded!(cx, env, "#482");
    cx.simulate_window_resize(env.window, TALL_WINDOW);
    settle(cx, env.window);
    let answer = "Yes. The new test reproduces it.";
    wait_for_text(cx, env.window, answer).await;

    let asked = top_of(
        cx,
        env.window,
        "Does this also fix the 401 spikes we saw on Monday?",
    );
    let summary = top_of(cx, env.window, "Two questions below.");
    let answered = top_of(cx, env.window, answer);
    assert!(asked < summary && summary < answered);

    assert_eq!(github_notes_with(cx, env.window, "edit-note"), [2104, 3102]);
    assert_eq!(
        github_notes_with(cx, env.window, "delete-note"),
        [2104, 3102]
    );
    assert_eq!(buttons(cx, env.window, "Edit").len(), 2);
    assert_eq!(buttons(cx, env.window, "Delete").len(), 2);

    let outdated = top_of(cx, env.window, "Outdated threads");
    for label in ["Reply", "Resolve"] {
        let stands = buttons(cx, env.window, label);
        assert_eq!(stands.len(), 1, "{label}");
        assert!(stands[0].top() > outdated, "{label}");
    }
    assert!(has_element(cx, env.window, ("reply", 2104_u64)));
    assert!(has_element(cx, env.window, ("resolve", 2104_u64)));

    let block = block_of(cx, env.window, 3102);
    let text = found(cx, env.window, answer)[0];
    assert!(
        block.bottom() - text.bottom() <= NOTE_PADDING + TOLERANCE,
        "{block:?} {text:?}"
    );
}

// E29 AC 102: the review threads in the diff.
// GIVEN the fixture
// WHEN the diff of #482 is shown
// THEN PRRT_1 has "Reply" and "Resolve"
// AND the file thread PRRT_4 has "Reply" and no "Resolve"
// AND PRRT_2 is one row that reads "Resolved"
// WHEN that row is opened
// THEN it has "Unresolve"
#[gpui_kit::test]
async fn review_threads_have_their_buttons(cx: &mut TestAppContext) {
    let mut env = start_github(cx, github_server, Core::state).await;
    open_loaded!(cx, env, "#482");
    cx.simulate_window_resize(env.window, TALL_WINDOW);
    settle(cx, env.window);
    press(cx, env.window, "]");
    wait_for_text(cx, env.window, "New module.").await;

    assert!(has_element(cx, env.window, ("reply", 2101_u64)));
    assert!(has_element(cx, env.window, ("resolve", 2101_u64)));
    assert!(has_element(cx, env.window, ("reply", 2106_u64)));
    assert!(!has_element(cx, env.window, ("resolve", 2106_u64)));
    let row = label_bounds(cx, env.window, "Resolved thread by priya");
    assert_eq!(row.size.height, RESOLVED_ROW);
    let reads_resolved = found(cx, env.window, "Resolved")
        .iter()
        .any(|bounds| row.contains(&bounds.center()));
    assert!(reads_resolved);
    assert!(!has_element(cx, env.window, ("reply", 2103_u64)));
    assert!(buttons(cx, env.window, "Unresolve").is_empty());

    click_point(cx, env.window, row.center());

    assert_eq!(buttons(cx, env.window, "Unresolve").len(), 1);
    assert!(has_element(cx, env.window, ("resolve", 2103_u64)));
}

// E29 AC 103: a resolved thread that you may not unresolve.
// GIVEN PRRT_2 with viewerCanResolve and viewerCanUnresolve false
// WHEN the diff of #482 is shown
// THEN PRRT_2 is one row that reads "Resolved"
// WHEN the row is opened
// THEN it has "Reply" and no "Unresolve"
#[gpui_kit::test]
async fn a_thread_you_may_not_unresolve_has_no_button(cx: &mut TestAppContext) {
    let serve = rewritten(
        r#""viewerCanUnresolve":true"#,
        r#""viewerCanUnresolve":false"#,
    );
    let mut env = start_github(cx, serve, Core::state).await;
    open_loaded!(cx, env, "#482");
    cx.simulate_window_resize(env.window, TALL_WINDOW);
    settle(cx, env.window);
    press(cx, env.window, "]");
    wait_for_text(cx, env.window, "New module.").await;
    let row = label_bounds(cx, env.window, "Resolved thread by priya");
    assert_eq!(row.size.height, RESOLVED_ROW);
    let reads_resolved = found(cx, env.window, "Resolved")
        .iter()
        .any(|bounds| row.contains(&bounds.center()));
    assert!(reads_resolved);

    click_point(cx, env.window, row.center());

    assert!(has_element(cx, env.window, ("reply", 2103_u64)));
    assert!(!has_element(cx, env.window, ("resolve", 2103_u64)));
    assert!(buttons(cx, env.window, "Unresolve").is_empty());
}

// E29 AC 104: rever can't change the summary of your review.
// GIVEN a summary by dan
// WHEN the Overview of #482 is shown
// THEN its author is "You"
// AND it has no "Edit" and no "Delete"
#[gpui_kit::test]
async fn your_summary_has_no_buttons(cx: &mut TestAppContext) {
    let serve = rewritten(r#""databaseId":11"#, r#""databaseId":7"#);
    let mut env = start_github(cx, serve, Core::state).await;
    open_loaded!(cx, env, "#482");
    cx.simulate_window_resize(env.window, TALL_WINDOW);
    settle(cx, env.window);
    wait_for_text(cx, env.window, "Two questions below.").await;

    let block = block_of(cx, env.window, 4101);
    let yours = found(cx, env.window, "You")
        .iter()
        .any(|bounds| block.contains(&bounds.center()));
    assert!(yours);
    assert!(!has_element(cx, env.window, ("edit-note", 4101_u64)));
    assert!(!has_element(cx, env.window, ("delete-note", 4101_u64)));
}

// E29 AC 105: a comment from the Overview, and one that GitHub refuses.
// GIVEN the fixture
// WHEN "Why?" is typed in "Comment on the pull request" and Enter is pressed
// THEN it stands last in the conversation
// WHEN GitHub answers a comment on a line with 422 for a pending review
// THEN the composer is back with its text
// AND the notice is shown
#[gpui_kit::test]
async fn a_pull_request_takes_comments(cx: &mut TestAppContext) {
    let mut env = start_github(cx, refuses_line_comments, Core::state).await;
    open_loaded!(cx, env, "#482");
    cx.simulate_window_resize(env.window, TALL_WINDOW);
    settle(cx, env.window);
    let field = "Comment on the pull request";
    wait_for_label(cx, env.window, field).await;

    let at = label_bounds(cx, env.window, field).center();
    click_point(cx, env.window, at);
    input(cx, env.window, "Why?");
    keystrokes(cx, env.window, "enter");
    wait_state!(cx, env, |s| general_says(s, "Why?")
        && s.posts.is_empty()
        && !has_draft(s));
    wait_for_text(cx, env.window, "Why?").await;

    // a row that is new in the list is drawn twice in its first frame, in the same place
    let mut shown = found(cx, env.window, "Why?");
    shown.dedup();
    assert_eq!(shown.len(), 1, "{shown:?}");
    let new = top_of(cx, env.window, "Why?");
    assert!(new > top_of(cx, env.window, "Yes. The new test reproduces it."));
    assert!(new < label_bounds(cx, env.window, field).top());

    onto_line_two(cx, &env);
    press(cx, env.window, "c");
    input(cx, env.window, "Twice?");
    keystrokes(cx, env.window, "secondary-shift-enter");

    let notice = format!(
        "{} has a pending review of yours: submit it there, or send this with your review",
        env.host
    );
    wait_for_label(cx, env.window, &notice).await;
    wait_for_composer(cx, &env, "Twice?").await;
}
