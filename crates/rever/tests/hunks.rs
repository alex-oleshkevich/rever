#![allow(clippy::disallowed_methods, clippy::disallowed_types)]
#![cfg(unix)]

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::base::test_support::texts;
use gpui_kit::component::diff::{DiffLinePosition, DiffSide};
use gpui_kit::test::{TestAppContextExt, TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, ElementId, Entity, Focusable as _, MouseButton, Pixels,
    Point, Role, TestAppContext, Window, px, size,
};
use rever::review_pane::{Cursor, StageHunk};
use rever::targets::{active_project, active_review};
use rever::workspace::{ToggleWhitespace, Workspace, apply_settings, bind_keys};
use rever_core::{
    Core, CoreConfig, Load, Part, Settings, Source, State, Stored, Target, UiMsg, Work,
};
use rever_testkit::{clean_repo, own_git, staging_repo};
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

const UI_TIMEOUT: Duration = Duration::from_secs(5);
const FRAMES: usize = 2;
const LONG_LINES: usize = 45;

#[derive(Default)]
struct Setup {
    hide_whitespace: bool,
    target: Option<Target>,
}

struct Env {
    _root: TempDir,
    window: AnyWindowHandle,
    workspace: Entity<Workspace>,
    state: Box<dyn Fn() -> Arc<State>>,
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

fn config(root: &Path) -> CoreConfig {
    let config = CoreConfig {
        config_dir: root.join("config"),
        state_dir: root.join("state"),
        search_path: Some(own_git(&root.join("bin")).into()),
        home_dir: Some(root.join("home")),
        visual: None,
        editor: None,
        keyring: None,
        ssh: rever_core::SshConfig::default(),
    };
    fs::create_dir_all(&config.config_dir).unwrap();
    fs::create_dir_all(root.join("home")).unwrap();
    config
}

fn range_of(sha: &str) -> Target {
    Target::Range {
        from: sha.into(),
        to: sha.into(),
    }
}

async fn launch(cx: &mut TestAppContext, folder: &Path, setup: Setup) -> Env {
    init_app(cx);
    open(cx, folder, setup).await
}

async fn open(cx: &mut TestAppContext, folder: &Path, setup: Setup) -> Env {
    let root = TempDir::new().unwrap();
    let core = Core::start(config(root.path())).unwrap();
    core.send(UiMsg::OpenProject(Source::Local {
        path: folder.to_path_buf(),
    }));
    core.state()
        .wait_for(|s| {
            active_review(s)
                .is_some_and(|r| r.target == Target::WorkingTree && r.load == Load::Ready)
        })
        .await
        .unwrap();
    if setup.hide_whitespace {
        core.send(UiMsg::HideWhitespace(true));
        core.state()
            .wait_for(|s| {
                s.hide_whitespace && active_review(s).is_some_and(|r| r.load == Load::Ready)
            })
            .await
            .unwrap();
    }
    if let Some(target) = setup.target {
        let project_id = core.state().borrow().active_project_id.unwrap();
        core.send(UiMsg::OpenReview(project_id, target.clone()));
        core.state()
            .wait_for(move |s| {
                active_review(s).is_some_and(|r| {
                    r.target == target && r.load == Load::Ready && r.stored == Stored::Loaded
                })
            })
            .await
            .unwrap();
    }

    let receiver = core.state();
    let state: Box<dyn Fn() -> Arc<State>> = Box::new(move || receiver.borrow().clone());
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
    settle_frames(cx, window);
    let ready = workspace.clone();
    cx.wait_for(window, UI_TIMEOUT, move |_, cx| {
        ready.read(cx).review_pane().read(cx).is_ready()
    })
    .await;
    settle_frames(cx, window);
    Env {
        _root: root,
        window,
        workspace,
        state,
    }
}

fn files_of(env: &Env) -> Vec<String> {
    let state = (env.state)();
    active_review(&state)
        .map(|review| {
            review
                .files
                .iter()
                .map(|file| file.new_path.to_string())
                .collect()
        })
        .unwrap_or_default()
}

fn patch_of(env: &Env, path: &str) -> String {
    let state = (env.state)();
    active_review(&state)
        .and_then(|review| review.files.iter().find(|file| &*file.new_path == path))
        .map(|file| file.patch.to_string())
        .unwrap_or_default()
}

fn write(repo: &Path, name: &str, text: &str) {
    fs::write(repo.join(name), text).unwrap();
}

fn long(edits: &[usize]) -> String {
    (1..=LONG_LINES)
        .map(|n| {
            let lead = if edits.contains(&n) { "L" } else { "l" };
            format!("{lead}{n}\n")
        })
        .collect()
}

// a long file in the index, changed on disk at the lines `edits`
fn long_file(tool: &Path, repo: &Path, name: &str, edits: &[usize]) {
    write(repo, name, &long(&[]));
    git(tool, repo, &["add", name]);
    write(repo, name, &long(edits));
}

fn tools() -> (TempDir, PathBuf) {
    let dir = TempDir::new().unwrap();
    let tool = own_git(dir.path()).join("git");
    (dir, tool)
}

fn run(tool: &Path, repo: &Path, args: &[&str]) -> Output {
    let mut command = Command::new(tool);
    for (name, _) in env::vars_os() {
        if name.as_encoded_bytes().starts_with(b"GIT_") {
            command.env_remove(name);
        }
    }
    command.current_dir(repo).args(args).output().unwrap()
}

fn git(tool: &Path, repo: &Path, args: &[&str]) -> String {
    let output = run(tool, repo, args);
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn settle(cx: &mut TestAppContext, window: AnyWindowHandle) {
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| window.render_frame(cx))
        .unwrap();
}

fn settle_frames(cx: &mut TestAppContext, window: AnyWindowHandle) {
    for _ in 0..FRAMES {
        cx.update_window(window, |_, window, cx| {
            window.simulate_next_frame(cx);
            window.render_frame(cx);
        })
        .unwrap();
    }
    settle(cx, window);
}

fn press(cx: &mut TestAppContext, window: AnyWindowHandle, key: &str) {
    cx.update_window(window, |_, window, cx| window.press(key, cx))
        .unwrap();
    settle_frames(cx, window);
}

fn click(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) {
    cx.update_window(window, |_, window, cx| window.click(id, cx))
        .unwrap();
    settle_frames(cx, window);
}

fn pointer_click(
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
    settle_frames(cx, window);
}

fn right_click(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) {
    let at = cx
        .update_window(window, |_, window, _| window.find(id).bounds().center())
        .unwrap();
    pointer_click(cx, window, at, MouseButton::Right);
}

fn click_label(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str) {
    let at = cx
        .update_window(window, |_, window, _| {
            window.find_by_label(label).bounds().center()
        })
        .unwrap();
    pointer_click(cx, window, at, MouseButton::Left);
}

fn stage_hunk(cx: &mut TestAppContext, window: AnyWindowHandle) {
    cx.update_window(window, |_, window, cx| {
        window.dispatch_action(Box::new(StageHunk), cx)
    })
    .unwrap();
    settle_frames(cx, window);
}

fn has_label(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str) -> bool {
    cx.update_window(window, |_, window, _| {
        window.try_find_by_label(label).is_some()
    })
    .unwrap()
}

fn disabled(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str) -> bool {
    cx.update_window(window, |_, window, _| {
        window.find_by_label(label).disabled() == Some(true)
    })
    .unwrap()
}

fn offered(labels: &[String], label: &str) -> bool {
    labels.iter().any(|shown| shown == label)
}

fn palette_labels(cx: &mut TestAppContext, window: AnyWindowHandle, query: &str) -> Vec<String> {
    press(cx, window, "secondary-shift-p");
    cx.update_window(window, |_, window, cx| window.input(query, cx))
        .unwrap();
    settle_frames(cx, window);
    let labels = cx
        .update_window(window, |_, window, _| {
            window
                .within("palette")
                .find_all_by_role(Role::ListBoxOption)
                .into_iter()
                .filter_map(|row| row.label().map(str::to_string))
                .collect()
        })
        .unwrap();
    press(cx, window, "escape");
    labels
}

fn sheet_row_texts(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str) -> Vec<String> {
    press(cx, window, "?");
    cx.update_window(window, |_, window, cx| window.input(label, cx))
        .unwrap();
    settle_frames(cx, window);
    let shown = cx
        .update_window(window, |_, window, _| {
            let row = window.within("palette").find_by_label(label).bounds();
            texts(window)
                .iter()
                .filter(|shown| shown.visible() && row.contains(&shown.bounds().center()))
                .map(|shown| shown.text().to_string())
                .collect()
        })
        .unwrap();
    press(cx, window, "escape");
    shown
}

async fn open_unstaged(cx: &mut TestAppContext, env: &Env, row: &'static str, path: &str) {
    click(cx, env.window, row);
    until_label(cx, env.window, "Unstaged changes only").await;
    wait_active(cx, env, path).await;
}

async fn until(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    mut check: impl FnMut(&mut Window) -> bool,
) {
    cx.wait_for(window, UI_TIMEOUT, move |window, _| check(window))
        .await;
    settle_frames(cx, window);
}

async fn until_label(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str) {
    until(cx, window, |window| {
        window.try_find_by_label(label).is_some()
    })
    .await;
}

async fn until_status(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) {
    until(cx, window, |window| {
        window
            .try_find("status-message")
            .is_some_and(|message| message.label() == Some(text))
    })
    .await;
}

async fn wait_active(cx: &mut TestAppContext, env: &Env, path: &str) {
    let workspace = env.workspace.clone();
    let path = path.to_string();
    cx.wait_for(env.window, UI_TIMEOUT, move |_, cx| {
        workspace
            .read(cx)
            .review_pane()
            .read(cx)
            .active_file()
            .is_some_and(|active| &**active == path.as_str())
    })
    .await;
    settle_frames(cx, env.window);
}

async fn explorer_click(cx: &mut TestAppContext, env: &Env, entry: &'static str, path: &str) {
    click(cx, env.window, "sidebar-tab-explorer");
    until(cx, env.window, |window| window.try_find(entry).is_some()).await;
    click(cx, env.window, entry);
    wait_active(cx, env, path).await;
}

fn cursor_at(cx: &mut TestAppContext, env: &Env) -> Option<Cursor> {
    cx.read(|cx| {
        env.workspace
            .read(cx)
            .review_pane()
            .read(cx)
            .cursor()
            .cloned()
    })
}

fn cursor_on(path: &str, side: DiffSide, line: usize) -> Option<Cursor> {
    Some(Cursor::Line(DiffLinePosition::new(path, side, line)))
}

async fn until_cursor(cx: &mut TestAppContext, env: &Env, cursor: Option<Cursor>) {
    let workspace = env.workspace.clone();
    cx.wait_for(env.window, UI_TIMEOUT, move |_, cx| {
        workspace.read(cx).review_pane().read(cx).cursor() == cursor.as_ref()
    })
    .await;
    settle_frames(cx, env.window);
}

fn diff_focused(cx: &mut TestAppContext, env: &Env) -> bool {
    cx.update_window(env.window, |_, window, app| {
        let diff = env
            .workspace
            .read(app)
            .review_pane()
            .read(app)
            .diff()
            .clone();
        diff.focus_handle(app).is_focused(window)
    })
    .unwrap()
}

// the diff's rows of one file carry the id ("diff-file", index); a pinned header carries the same index
fn file_scope(window: &Window, path: &str, files: usize) -> ElementId {
    let header = window.find(format!("header-{path}"));
    let index = (0..files)
        .find(|&index| {
            header
                .path()
                .contains(&ElementId::from(("diff-file", index)))
                || header
                    .path()
                    .contains(&ElementId::from(("diff-pinned-header", index)))
        })
        .expect("the file's header carries its index");
    ElementId::from(("diff-file", index))
}

fn line_at(cx: &mut TestAppContext, env: &Env, path: &str, label: &str) -> Point<Pixels> {
    let files = files_of(env).len();
    cx.update_window(env.window, |_, window, _| {
        let scope = file_scope(window, path, files);
        window.within(scope).find_by_label(label).bounds().center()
    })
    .unwrap()
}

fn fold_at(cx: &mut TestAppContext, env: &Env, path: &str) -> Point<Pixels> {
    let files = files_of(env).len();
    cx.update_window(env.window, |_, window, _| {
        let scope = file_scope(window, path, files);
        window
            .within(scope)
            .elements()
            .into_iter()
            .find(|element| {
                element.label().is_some_and(|label| {
                    label.starts_with("Expand ") && label.ends_with(" unchanged lines")
                })
            })
            .expect("a fold of unchanged lines")
            .bounds()
            .center()
    })
    .unwrap()
}

fn click_line(cx: &mut TestAppContext, env: &Env, path: &str, label: &str) {
    let at = line_at(cx, env, path, label);
    pointer_click(cx, env.window, at, MouseButton::Left);
}

fn right_click_line(cx: &mut TestAppContext, env: &Env, path: &str, label: &str) {
    let at = line_at(cx, env, path, label);
    pointer_click(cx, env.window, at, MouseButton::Right);
}

fn expand_fold(cx: &mut TestAppContext, env: &Env, path: &str) {
    let at = fold_at(cx, env, path);
    pointer_click(cx, env.window, at, MouseButton::Left);
}

// AC 52
// GIVEN staging_repo() in All, f.txt opened from the Explorer
// WHEN the line "Select Modified line 22" of f.txt is right-clicked
// THEN the menu holds "Stage hunk" and not "Unstage hunk"
// WHEN the fold of f.txt is opened, "Select Modified line 10" is clicked, and StageHunk runs
// THEN the status bar says "No hunk here"
// WHEN the row change-staged:g.txt is clicked and "Select Modified line 22" of g.txt is right-clicked
// THEN the menu holds "Unstage hunk" and not "Stage hunk"
// WHEN "Unstage hunk" is clicked
// THEN the status bar says "Unstaged a hunk of g.txt"
#[gpui_kit::test]
async fn the_line_menu_and_stage_hunk_name_the_hunk_of_the_view(cx: &mut TestAppContext) {
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;
    explorer_click(cx, &env, "entry-f.txt", "f.txt").await;

    right_click_line(cx, &env, "f.txt", "Select Modified line 22");
    assert!(has_label(cx, env.window, "Stage hunk"));
    assert!(!has_label(cx, env.window, "Unstage hunk"));
    press(cx, env.window, "escape");

    expand_fold(cx, &env, "f.txt");
    click_line(cx, &env, "f.txt", "Select Modified line 10");
    stage_hunk(cx, env.window);
    until_status(cx, env.window, "No hunk here").await;

    click(cx, env.window, "sidebar-tab-changes");
    click(cx, env.window, "change-staged:g.txt");
    until_label(cx, env.window, "Staged changes only").await;
    wait_active(cx, &env, "g.txt").await;
    right_click_line(cx, &env, "g.txt", "Select Modified line 22");
    assert!(has_label(cx, env.window, "Unstage hunk"));
    assert!(!has_label(cx, env.window, "Stage hunk"));

    click_label(cx, env.window, "Unstage hunk");
    until_status(cx, env.window, "Unstaged a hunk of g.txt").await;
}

// AC 52a
// GIVEN staging_repo() in All
// WHEN the palette is searched for "hunk"
// THEN it offers "Stage hunk" and not "Unstage hunk"
// WHEN the row change-staged:g.txt is clicked and the palette is searched for "hunk"
// THEN it offers "Unstage hunk" and not "Stage hunk"
// WHEN the range of the topic commit of clean_repo() is shown and the palette is searched for "hunk"
// THEN it offers neither
#[gpui_kit::test]
async fn the_palette_offers_the_hunk_row_of_the_view_only(cx: &mut TestAppContext) {
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;
    let all = palette_labels(cx, env.window, "hunk");
    assert!(offered(&all, "Stage hunk") && !offered(&all, "Unstage hunk"));

    click(cx, env.window, "change-staged:g.txt");
    until_label(cx, env.window, "Staged changes only").await;
    let staged = palette_labels(cx, env.window, "hunk");
    assert!(offered(&staged, "Unstage hunk") && !offered(&staged, "Stage hunk"));

    let (_tools, tool) = tools();
    let clean = clean_repo();
    let topic = git(&tool, clean.path(), &["rev-parse", "topic"]);
    let range = open(
        cx,
        clean.path(),
        Setup {
            target: Some(range_of(topic.trim())),
            ..Default::default()
        },
    )
    .await;
    let commits = palette_labels(cx, range.window, "hunk");
    assert!(!offered(&commits, "Stage hunk") && !offered(&commits, "Unstage hunk"));
}

// AC 52b
// GIVEN the range of the topic commit of clean_repo(), and a.txt, which is not in it, opened from the Explorer
// WHEN the line "Select Modified line 1" of b.txt is right-clicked
// THEN the menu holds "Copy" and neither "Stage hunk" nor "Unstage hunk"
// WHEN the Explorer's entry a.txt is clicked and the file view is right-clicked
// THEN its menu holds "Open in editor" and neither "Stage hunk" nor "Unstage hunk"
#[gpui_kit::test]
async fn a_range_and_an_explorer_file_offer_no_hunk_row(cx: &mut TestAppContext) {
    let (_tools, tool) = tools();
    let repo = clean_repo();
    let topic = git(&tool, repo.path(), &["rev-parse", "topic"]);
    let env = launch(
        cx,
        repo.path(),
        Setup {
            target: Some(range_of(topic.trim())),
            ..Default::default()
        },
    )
    .await;

    right_click_line(cx, &env, "b.txt", "Select Modified line 1");
    assert!(has_label(cx, env.window, "Copy"));
    assert!(!has_label(cx, env.window, "Stage hunk"));
    assert!(!has_label(cx, env.window, "Unstage hunk"));
    press(cx, env.window, "escape");

    click(cx, env.window, "sidebar-tab-explorer");
    until(cx, env.window, |window| {
        window.try_find("entry-a.txt").is_some()
    })
    .await;
    click(cx, env.window, "entry-a.txt");
    until(cx, env.window, |window| {
        window.try_find("file-view").is_some()
    })
    .await;
    right_click(cx, env.window, "file-view");
    assert!(has_label(cx, env.window, "Open in editor"));
    assert!(!has_label(cx, env.window, "Stage hunk"));
    assert!(!has_label(cx, env.window, "Unstage hunk"));
}

// AC 52c
// GIVEN staging_repo() in All, f.txt opened from the Explorer and its fold of unchanged lines opened
// WHEN the line "Select Modified line 10" of f.txt, which is in no hunk, is right-clicked
// THEN the menu holds "Stage hunk", disabled
// AND "Comment" is disabled too
#[gpui_kit::test]
async fn a_line_in_no_hunk_offers_a_disabled_stage_hunk(cx: &mut TestAppContext) {
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;
    explorer_click(cx, &env, "entry-f.txt", "f.txt").await;
    expand_fold(cx, &env, "f.txt");

    right_click_line(cx, &env, "f.txt", "Select Modified line 10");
    assert!(disabled(cx, env.window, "Stage hunk"));
    assert!(disabled(cx, env.window, "Comment"));
}

// AC 61
// GIVEN staging_repo() with f.txt clicked under Unstaged, the cursor on new line 1 of f.txt
// WHEN StageHunk runs
// THEN the status bar says "Staged a hunk of f.txt"
// AND the cursor is on old line 22 of f.txt
// WHEN StageHunk runs again
// THEN f.txt is not in the view, its index is the blob 297e9d943c91ca46e6aa594b86df70f58566dcc7
// AND the cursor is on old line 1 of gone.txt
// AND the diff has the focus
#[gpui_kit::test]
async fn the_cursor_moves_to_the_next_change_after_each_hunk(cx: &mut TestAppContext) {
    let (_tools, tool) = tools();
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;

    click(cx, env.window, "change-unstaged:f.txt");
    until_label(cx, env.window, "Unstaged changes only").await;
    wait_active(cx, &env, "f.txt").await;
    click_line(cx, &env, "f.txt", "Select Modified line 1");

    stage_hunk(cx, env.window);
    until_status(cx, env.window, "Staged a hunk of f.txt").await;
    until_cursor(cx, &env, cursor_on("f.txt", DiffSide::Original, 22)).await;
    assert_eq!(
        cursor_at(cx, &env),
        cursor_on("f.txt", DiffSide::Original, 22)
    );

    stage_hunk(cx, env.window);
    until_cursor(cx, &env, cursor_on("gone.txt", DiffSide::Original, 1)).await;
    assert_eq!(
        cursor_at(cx, &env),
        cursor_on("gone.txt", DiffSide::Original, 1)
    );
    assert!(!files_of(&env).iter().any(|path| path == "f.txt"));
    assert_eq!(
        git(&tool, repo.path(), &["rev-parse", ":f.txt"]).trim(),
        "297e9d943c91ca46e6aa594b86df70f58566dcc7"
    );
    assert!(diff_focused(cx, &env));
}

// AC 61a
// GIVEN staging_repo() with f.txt clicked under Unstaged, the cursor on old line 18 of f.txt, its last hunk
// WHEN StageHunk runs
// THEN the status bar says "Staged a hunk of f.txt"
// AND the cursor is on old line 1 of gone.txt, the next file
// AND f.txt still has its first hunk
#[gpui_kit::test]
async fn the_cursor_goes_to_the_next_file_after_the_last_hunk_of_a_file(cx: &mut TestAppContext) {
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;

    click(cx, env.window, "change-unstaged:f.txt");
    until_label(cx, env.window, "Unstaged changes only").await;
    wait_active(cx, &env, "f.txt").await;
    click_line(cx, &env, "f.txt", "Select Original line 18");

    stage_hunk(cx, env.window);
    until_status(cx, env.window, "Staged a hunk of f.txt").await;
    until_cursor(cx, &env, cursor_on("gone.txt", DiffSide::Original, 1)).await;
    assert_eq!(
        cursor_at(cx, &env),
        cursor_on("gone.txt", DiffSide::Original, 1)
    );
    assert!(patch_of(&env, "f.txt").contains("+n1"));
}

// AC 61b
// GIVEN staging_repo() in All, the cursor in both.txt
// WHEN "Stage hunk" is clicked in the line menu of old line 18 of f.txt, its last hunk
// THEN the status bar says "Staged a hunk of f.txt" and "Unstaged changes only"
// AND the cursor is on old line 1 of gone.txt, the next file, although f.txt still has its first hunk
#[gpui_kit::test]
async fn a_hunk_staged_from_all_goes_on_in_the_unstaged_view(cx: &mut TestAppContext) {
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;
    wait_active(cx, &env, "both.txt").await;

    right_click_line(cx, &env, "f.txt", "Select Original line 18");
    click_label(cx, env.window, "Stage hunk");
    until_status(cx, env.window, "Staged a hunk of f.txt").await;
    until_label(cx, env.window, "Unstaged changes only").await;
    until_cursor(cx, &env, cursor_on("gone.txt", DiffSide::Original, 1)).await;
    assert!(patch_of(&env, "f.txt").contains("+n1"));
}

// AC 61c
// GIVEN staging_repo() in All with whitespace hidden, the cursor on new line 22 of f.txt, the second line of its last change
// WHEN StageHunk runs
// THEN the status bar says "Show whitespace changes to stage"
// WHEN note1.txt changes on disk and whitespace is shown again from the line menu of that line
// THEN the cursor is still on new line 22 of f.txt after the reload
#[gpui_kit::test]
async fn a_refused_hunk_leaves_no_pending_change(cx: &mut TestAppContext) {
    let repo = staging_repo();
    let env = launch(
        cx,
        repo.path(),
        Setup {
            hide_whitespace: true,
            ..Default::default()
        },
    )
    .await;
    explorer_click(cx, &env, "entry-f.txt", "f.txt").await;
    click_line(cx, &env, "f.txt", "Select Modified line 22");

    stage_hunk(cx, env.window);
    until_status(cx, env.window, "Show whitespace changes to stage").await;

    write(repo.path(), "note1.txt", "changed\n");
    right_click_line(cx, &env, "f.txt", "Select Modified line 22");
    click_label(cx, env.window, "Show whitespace changes");
    until(cx, env.window, |_| {
        let state = (env.state)();
        !state.hide_whitespace && active_review(&state).is_some_and(|r| r.load == Load::Ready)
    })
    .await;
    settle_frames(cx, env.window);
    assert!(patch_of(&env, "note1.txt").contains("+changed"));
    assert_eq!(
        cursor_at(cx, &env),
        cursor_on("f.txt", DiffSide::Modified, 22)
    );
}

// AC 61f
// GIVEN staging_repo() with f.txt clicked under Unstaged, the cursor on new line 22 of f.txt, the second line of its last change
// AND an empty .git/index.lock, so that StageHunk fails
// WHEN the lock is removed and note1.txt is staged from its row's menu
// THEN the cursor is still on new line 22 of f.txt
#[gpui_kit::test]
async fn a_failed_hunk_moves_no_cursor_later(cx: &mut TestAppContext) {
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;
    click(cx, env.window, "change-unstaged:f.txt");
    until_label(cx, env.window, "Unstaged changes only").await;
    wait_active(cx, &env, "f.txt").await;
    click_line(cx, &env, "f.txt", "Select Modified line 22");

    let lock = repo.path().join(".git/index.lock");
    fs::write(&lock, "").unwrap();
    stage_hunk(cx, env.window);
    until(cx, env.window, |_| {
        let state = (env.state)();
        !state.notices.is_empty()
            && active_project(&state).is_some_and(|project| project.work == Work::Idle)
    })
    .await;
    settle_frames(cx, env.window);
    fs::remove_file(&lock).unwrap();

    right_click(cx, env.window, "change-unstaged:note1.txt");
    click_label(cx, env.window, "Stage file");
    until_status(cx, env.window, "Staged note1.txt").await;
    until(cx, env.window, |_| {
        files_of(&env).iter().all(|path| path != "note1.txt")
    })
    .await;
    settle_frames(cx, env.window);
    assert_eq!(
        cursor_at(cx, &env),
        cursor_on("f.txt", DiffSide::Modified, 22)
    );
}

// AC 61d
// GIVEN staging_repo() with f.txt clicked under Unstaged and gone.txt, the next file, marked viewed
// WHEN StageHunk runs on old line 18 of f.txt, its last hunk
// THEN the cursor is on new line 1 of note1.txt, the next file that is open
#[gpui_kit::test]
async fn the_cursor_skips_a_collapsed_file(cx: &mut TestAppContext) {
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;
    click(cx, env.window, "change-unstaged:f.txt");
    until_label(cx, env.window, "Unstaged changes only").await;
    wait_active(cx, &env, "f.txt").await;
    right_click(cx, env.window, "change-unstaged:gone.txt");
    click_label(cx, env.window, "Mark as viewed");
    until(cx, env.window, |_| {
        active_review(&(env.state)()).is_some_and(|review| !review.viewed.is_empty())
    })
    .await;
    click_line(cx, &env, "f.txt", "Select Original line 18");

    stage_hunk(cx, env.window);
    until_status(cx, env.window, "Staged a hunk of f.txt").await;
    until_cursor(cx, &env, cursor_on("note1.txt", DiffSide::Modified, 1)).await;
}

// AC 61e
// GIVEN staging_repo() in All with the line menu open on old line 18 of f.txt
// AND then a line added at the top of f.txt on disk and the review loaded again
// WHEN "Stage hunk" is clicked in that menu
// THEN it says "The branch or the staged changes are no longer the ones on screen. Look again, then retry"
// AND f.txt isn't staged
#[gpui_kit::test]
async fn a_menu_from_before_a_reload_stages_nothing(cx: &mut TestAppContext) {
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;
    right_click_line(cx, &env, "f.txt", "Select Original line 18");

    let text = fs::read_to_string(repo.path().join("f.txt")).unwrap();
    write(repo.path(), "f.txt", &format!("top\n{text}"));
    for hidden in [true, false] {
        cx.update_window(env.window, |_, window, cx| {
            window.dispatch_action(Box::new(ToggleWhitespace), cx)
        })
        .unwrap();
        until(cx, env.window, |_| {
            let state = (env.state)();
            state.hide_whitespace == hidden
                && active_review(&state).is_some_and(|review| review.load == Load::Ready)
        })
        .await;
        settle_frames(cx, env.window);
    }
    assert!(patch_of(&env, "f.txt").contains("+top"));

    click_label(cx, env.window, "Stage hunk");
    until_label(
        cx,
        env.window,
        "The branch or the staged changes are no longer the ones on screen. Look again, then retry",
    )
    .await;
    let state = (env.state)();
    let staged = &active_review(&state).unwrap().staging.staged;
    assert!(staged.iter().all(|entry| &*entry.path != "f.txt"));
}

// AC 62
// GIVEN staging_repo() in All with f.txt opened from the Explorer, the cursor on new line 22 of f.txt, the second line of its last change
// AND a line added at the end of f.txt on disk after the diff was shown
// WHEN StageHunk runs
// THEN the status bar says "f.txt changed since you read it, so nothing was staged"
// AND the cursor is still on new line 22 of f.txt
#[gpui_kit::test]
async fn a_refused_hunk_keeps_the_cursor_on_its_line(cx: &mut TestAppContext) {
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;
    explorer_click(cx, &env, "entry-f.txt", "f.txt").await;
    click_line(cx, &env, "f.txt", "Select Modified line 22");

    let text = fs::read_to_string(repo.path().join("f.txt")).unwrap();
    write(repo.path(), "f.txt", &format!("{text}extra\n"));
    stage_hunk(cx, env.window);
    until_label(
        cx,
        env.window,
        "f.txt changed since you read it, so nothing was staged",
    )
    .await;
    until(cx, env.window, |_| {
        patch_of(&env, "f.txt").contains("+extra")
    })
    .await;
    until_cursor(cx, &env, cursor_on("f.txt", DiffSide::Modified, 22)).await;
    assert_eq!(
        cursor_at(cx, &env),
        cursor_on("f.txt", DiffSide::Modified, 22)
    );
}

// AC 73
// GIVEN staging_repo() in All, the cursor on new line 1 of f.txt, its line n1
// WHEN alt-y is pressed
// THEN the status bar says "Staged a hunk of f.txt"
// AND the cursor is on old line 22 of f.txt, the next change
// WHEN ? is pressed
// THEN the sheet's row "Stage hunk and go to next" has "Alt+Y"
// AND the row "Stage hunk and go back" has "Alt+Shift+Y"
#[gpui_kit::test]
async fn alt_y_stages_the_hunk_and_goes_to_the_next(cx: &mut TestAppContext) {
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;
    explorer_click(cx, &env, "entry-f.txt", "f.txt").await;
    click_line(cx, &env, "f.txt", "Select Modified line 1");

    press(cx, env.window, "alt-y");
    until_status(cx, env.window, "Staged a hunk of f.txt").await;
    until_cursor(cx, &env, cursor_on("f.txt", DiffSide::Original, 22)).await;

    if cfg!(target_os = "linux") {
        let next = sheet_row_texts(cx, env.window, "Stage hunk and go to next");
        assert!(next.iter().any(|text| text == "Alt+Y"), "{next:?}");
        let back = sheet_row_texts(cx, env.window, "Stage hunk and go back");
        assert!(back.iter().any(|text| text == "Alt+Shift+Y"), "{back:?}");
    }
}

// AC 73a
// GIVEN staging_repo() in All, a comment started on new line 1 of f.txt
// WHEN alt-y and then alt-shift-y are pressed in the comment
// THEN f.txt isn't staged and All is still shown
#[gpui_kit::test]
async fn alt_y_in_a_comment_stages_nothing(cx: &mut TestAppContext) {
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;
    explorer_click(cx, &env, "entry-f.txt", "f.txt").await;
    click_line(cx, &env, "f.txt", "Select Modified line 1");
    press(cx, env.window, "c");
    until(cx, env.window, |window| {
        window.try_find("add-comment").is_some()
    })
    .await;

    press(cx, env.window, "alt-y");
    press(cx, env.window, "alt-shift-y");
    settle_frames(cx, env.window);

    let state = (env.state)();
    assert!(matches!(active_project(&state).unwrap().work, Work::Idle));
    let review = active_review(&state).unwrap();
    assert_eq!(review.part, Part::All);
    assert!(
        review
            .staging
            .staged
            .iter()
            .all(|entry| &*entry.path != "f.txt")
    );
}

// AC 74
// GIVEN staging_repo() with back.txt under Unstaged holding three hunks: line 10, lines 22 and 24, lines 34 and 36
// AND the cursor on old line 36, the second change of the third hunk
// WHEN alt-shift-y is pressed
// THEN the status bar says "Staged a hunk of back.txt"
// AND the cursor is on old line 24, the last change of the second hunk
#[gpui_kit::test]
async fn alt_shift_y_goes_to_the_change_before_the_hunk(cx: &mut TestAppContext) {
    let (_tools, tool) = tools();
    let repo = staging_repo();
    long_file(&tool, repo.path(), "back.txt", &[10, 22, 24, 34, 36]);
    let env = launch(cx, repo.path(), Setup::default()).await;
    open_unstaged(cx, &env, "change-unstaged:back.txt", "back.txt").await;
    click_line(cx, &env, "back.txt", "Select Original line 36");

    press(cx, env.window, "alt-shift-y");
    until_status(cx, env.window, "Staged a hunk of back.txt").await;
    until(cx, env.window, |_| {
        !patch_of(&env, "back.txt").contains("+L36")
    })
    .await;
    until_cursor(cx, &env, cursor_on("back.txt", DiffSide::Original, 24)).await;
    let staged = git(&tool, repo.path(), &["show", ":back.txt"]);
    assert!(staged.contains("L34") && staged.contains("L36") && !staged.contains("L24"));
}

// AC 74a
// GIVEN staging_repo() under Unstaged, back.txt changed on lines 10 and 30
// AND the cursor on old line 18 of both.txt, its only hunk
// WHEN alt-shift-y is pressed
// THEN both.txt leaves the view
// AND the cursor is on old line 30 of back.txt, the last change of the earlier file
#[gpui_kit::test]
async fn alt_shift_y_goes_to_the_earlier_file(cx: &mut TestAppContext) {
    let (_tools, tool) = tools();
    let repo = staging_repo();
    long_file(&tool, repo.path(), "back.txt", &[10, 30]);
    let env = launch(cx, repo.path(), Setup::default()).await;
    open_unstaged(cx, &env, "change-unstaged:both.txt", "both.txt").await;
    click_line(cx, &env, "both.txt", "Select Original line 18");

    press(cx, env.window, "alt-shift-y");
    until_status(cx, env.window, "Staged a hunk of both.txt").await;
    until(cx, env.window, |_| {
        files_of(&env).iter().all(|path| path != "both.txt")
    })
    .await;
    until_cursor(cx, &env, cursor_on("back.txt", DiffSide::Original, 30)).await;
}

// AC 74b
// GIVEN staging_repo() under Unstaged, back.txt, the first file, changed on lines 10 and 30
// AND the cursor on old line 10, its first hunk
// WHEN alt-shift-y is pressed
// THEN the status bar says "Staged a hunk of back.txt"
// AND the cursor is on old line 30, the first change that is left
#[gpui_kit::test]
async fn alt_shift_y_with_nothing_before_goes_forward(cx: &mut TestAppContext) {
    let (_tools, tool) = tools();
    let repo = staging_repo();
    long_file(&tool, repo.path(), "back.txt", &[10, 30]);
    let env = launch(cx, repo.path(), Setup::default()).await;
    open_unstaged(cx, &env, "change-unstaged:back.txt", "back.txt").await;
    click_line(cx, &env, "back.txt", "Select Original line 10");

    press(cx, env.window, "alt-shift-y");
    until_status(cx, env.window, "Staged a hunk of back.txt").await;
    until(cx, env.window, |_| {
        !patch_of(&env, "back.txt").contains("+L10")
    })
    .await;
    until_cursor(cx, &env, cursor_on("back.txt", DiffSide::Original, 30)).await;
}

// AC 74c
// GIVEN staging_repo() under Staged, the cursor on new line 22 of g.txt, its second hunk
// WHEN alt-shift-y is pressed
// THEN the status bar says "Unstaged a hunk of g.txt"
// AND the cursor is on new line 1 of g.txt, the change before it
#[gpui_kit::test]
async fn alt_shift_y_unstages_in_staged_and_goes_back(cx: &mut TestAppContext) {
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;
    click(cx, env.window, "change-staged:g.txt");
    until_label(cx, env.window, "Staged changes only").await;
    wait_active(cx, &env, "g.txt").await;
    click_line(cx, &env, "g.txt", "Select Modified line 22");

    press(cx, env.window, "alt-shift-y");
    until_status(cx, env.window, "Unstaged a hunk of g.txt").await;
    until_cursor(cx, &env, cursor_on("g.txt", DiffSide::Modified, 1)).await;
}

// AC 74d
// GIVEN staging_repo() under Unstaged, back.txt changed on lines 10, 22 and 34
// AND alt-shift-y run on old line 34, which leaves the cursor on old line 22
// WHEN "Stage hunk" is chosen in the line menu of old line 22
// THEN the cursor goes forward, to old line 18 of both.txt
#[gpui_kit::test]
async fn a_menu_after_alt_shift_y_goes_forward(cx: &mut TestAppContext) {
    let (_tools, tool) = tools();
    let repo = staging_repo();
    long_file(&tool, repo.path(), "back.txt", &[10, 22, 34]);
    let env = launch(cx, repo.path(), Setup::default()).await;
    open_unstaged(cx, &env, "change-unstaged:back.txt", "back.txt").await;
    click_line(cx, &env, "back.txt", "Select Original line 34");
    press(cx, env.window, "alt-shift-y");
    until(cx, env.window, |_| {
        !patch_of(&env, "back.txt").contains("+L34")
    })
    .await;
    until_cursor(cx, &env, cursor_on("back.txt", DiffSide::Original, 22)).await;

    right_click_line(cx, &env, "back.txt", "Select Original line 22");
    click_label(cx, env.window, "Stage hunk");
    until(cx, env.window, |_| {
        !patch_of(&env, "back.txt").contains("+L22")
    })
    .await;
    until_cursor(cx, &env, cursor_on("both.txt", DiffSide::Original, 18)).await;
}

// AC 74e
// GIVEN staging_repo() in All with back.txt changed on lines 10 and 30, both.txt fully staged, and the cursor on new line 1 of f.txt
// WHEN alt-shift-y is pressed
// THEN the view is Unstaged, where both.txt is gone
// AND the cursor is on old line 30 of back.txt, the last change of the nearest earlier file that is left
#[gpui_kit::test]
async fn alt_shift_y_from_all_skips_a_file_that_leaves_with_the_view(cx: &mut TestAppContext) {
    let (_tools, tool) = tools();
    let repo = staging_repo();
    long_file(&tool, repo.path(), "back.txt", &[10, 30]);
    git(&tool, repo.path(), &["add", "both.txt"]);
    let env = launch(cx, repo.path(), Setup::default()).await;
    explorer_click(cx, &env, "entry-f.txt", "f.txt").await;
    click_line(cx, &env, "f.txt", "Select Modified line 1");
    assert!(files_of(&env).iter().any(|path| path == "both.txt"));

    press(cx, env.window, "alt-shift-y");
    until_status(cx, env.window, "Staged a hunk of f.txt").await;
    until_label(cx, env.window, "Unstaged changes only").await;
    assert!(files_of(&env).iter().all(|path| path != "both.txt"));
    until_cursor(cx, &env, cursor_on("back.txt", DiffSide::Original, 30)).await;
}

// AC 76
// GIVEN staging_repo() under Unstaged, back.txt with a hunk of two changes, lines 10 and 12, then hunks on lines 24 and 36
// AND the cursor on old line 12, the hunk's second change
// WHEN StageHunk runs
// THEN the cursor is on old line 24, the first change of the next hunk
#[gpui_kit::test]
async fn the_next_hunk_is_counted_from_the_hunk_not_the_cursor(cx: &mut TestAppContext) {
    let (_tools, tool) = tools();
    let repo = staging_repo();
    long_file(&tool, repo.path(), "back.txt", &[10, 12, 24, 36]);
    let env = launch(cx, repo.path(), Setup::default()).await;
    open_unstaged(cx, &env, "change-unstaged:back.txt", "back.txt").await;
    click_line(cx, &env, "back.txt", "Select Original line 12");

    stage_hunk(cx, env.window);
    until(cx, env.window, |_| {
        !patch_of(&env, "back.txt").contains("+L12")
    })
    .await;
    until_cursor(cx, &env, cursor_on("back.txt", DiffSide::Original, 24)).await;
}

// AC 77
// GIVEN staging_repo() under Unstaged, z.txt, the last file, with hunks on lines 10, 22 and 34
// AND the cursor on old line 34, the third hunk
// WHEN StageHunk runs
// THEN the cursor is on old line 22, the change of the second hunk and the file's last one
#[gpui_kit::test]
async fn the_last_hunk_of_the_view_leaves_the_cursor_on_the_one_before(cx: &mut TestAppContext) {
    let (_tools, tool) = tools();
    let repo = staging_repo();
    long_file(&tool, repo.path(), "z.txt", &[10, 22, 34]);
    let env = launch(cx, repo.path(), Setup::default()).await;
    open_unstaged(cx, &env, "change-unstaged:z.txt", "z.txt").await;
    click_line(cx, &env, "z.txt", "Select Original line 34");

    stage_hunk(cx, env.window);
    until(cx, env.window, |_| {
        !patch_of(&env, "z.txt").contains("+L34")
    })
    .await;
    until_cursor(cx, &env, cursor_on("z.txt", DiffSide::Original, 22)).await;
}

// AC 78, the hunk rows
// GIVEN staging_repo() with the Staged view shown and empty after "Unstage all"
// WHEN the palette is searched for "hunk"
// THEN it offers neither "Stage hunk" nor "Unstage hunk"
#[gpui_kit::test]
async fn an_empty_staged_view_offers_no_hunk_row(cx: &mut TestAppContext) {
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;
    click(cx, env.window, "change-staged:back.txt");
    until_label(cx, env.window, "Staged changes only").await;
    right_click(cx, env.window, "change-staged:");
    click_label(cx, env.window, "Unstage all");
    until(cx, env.window, |window| {
        window.try_find("show-all").is_some()
    })
    .await;
    assert!(files_of(&env).is_empty());

    let labels = palette_labels(cx, env.window, "hunk");

    assert!(!offered(&labels, "Stage hunk"), "{labels:?}");
    assert!(!offered(&labels, "Unstage hunk"), "{labels:?}");
}
