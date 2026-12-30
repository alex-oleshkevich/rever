#![allow(clippy::disallowed_methods, clippy::disallowed_types)]
#![cfg(unix)]

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::base::test_support::texts;
use gpui_kit::component::{Theme, scroll::ScrollbarMode};
use gpui_kit::test::{TestAppContextExt, TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Bounds, Entity, Focusable as _, MouseButton, Pixels, Point,
    Role, TestAppContext, Window, px, size,
};
use rever::review_pane::Cursor;
use rever::targets::active_review;
use rever::workspace::{StageFile, Workspace, apply_settings, bind_keys};
use rever_core::{
    Anchor, Core, CoreConfig, DraftInput, LineRef, LineSide, Load, Part, Settings, Source, State,
    Stored, Target, UiMsg,
};
use rever_testkit::{clean_repo, own_git, sidebar_repo, staging_repo};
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
const TOOLTIP_WAIT: Duration = Duration::from_millis(600);
const HEADER_OFFSET: f32 = 100.;
const ALL_FILES: usize = 8;
const SCROLLBAR_INSET: f32 = 8.;

#[derive(Default)]
struct Setup {
    branch: bool,
    hide_whitespace: bool,
    drafts: Vec<DraftInput>,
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

fn branch() -> Target {
    Target::Branch {
        base: "refs/heads/main".into(),
        head: "refs/heads/feature".into(),
    }
}

fn why(path: &str) -> DraftInput {
    let end = LineRef {
        side: LineSide::New,
        line: 2,
    };
    DraftInput {
        draft_id: None,
        anchor: Anchor::Line {
            path: path.into(),
            start: end,
            end,
        },
        quote: "+n2".into(),
        body: "Why?".into(),
        at: None,
    }
}

async fn launch(cx: &mut TestAppContext, folder: &Path, setup: Setup) -> Env {
    init_app(cx);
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
    if setup.branch {
        let project_id = core.state().borrow().active_project_id.unwrap();
        core.send(UiMsg::OpenReview(project_id, branch()));
        core.state()
            .wait_for(|s| {
                active_review(s).is_some_and(|r| {
                    r.target == branch() && r.load == Load::Ready && r.stored == Stored::Loaded
                })
            })
            .await
            .unwrap();
    }
    if setup.hide_whitespace {
        core.send(UiMsg::HideWhitespace(true));
        core.state()
            .wait_for(|s| {
                s.hide_whitespace && active_review(s).is_some_and(|r| r.load == Load::Ready)
            })
            .await
            .unwrap();
    }
    if !setup.drafts.is_empty() {
        let review_id = active_review(&core.state().borrow()).unwrap().review_id;
        for draft in &setup.drafts {
            core.send(UiMsg::SaveDraft(review_id, draft.clone()));
        }
        let count = setup.drafts.len();
        core.state()
            .wait_for(|s| active_review(s).is_some_and(|r| r.drafts.len() == count))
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

fn view(env: &Env) -> (Part, usize) {
    let state = (env.state)();
    let review = active_review(&state).unwrap();
    (review.part, review.files.len())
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

fn tools() -> (TempDir, PathBuf) {
    let dir = TempDir::new().unwrap();
    let tool = own_git(dir.path()).join("git");
    (dir, tool)
}

#[allow(clippy::disallowed_types)]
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

fn input(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) {
    cx.update_window(window, |_, window, cx| window.input(text, cx))
        .unwrap();
    settle(cx, window);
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

fn center_of(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> Point<Pixels> {
    cx.update_window(window, |_, window, _| window.find(id).bounds().center())
        .unwrap()
}

fn right_click(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) {
    let at = center_of(cx, window, id);
    pointer_click(cx, window, at, MouseButton::Right);
}

fn right_click_header(cx: &mut TestAppContext, window: AnyWindowHandle, path: &str) {
    let toggle = cx
        .update_window(window, |_, window, _| {
            window
                .find_all(format!("viewed-{path}"))
                .into_iter()
                .filter(|toggle| toggle.visible())
                .map(|toggle| toggle.bounds().center())
                .max_by(|a, b| f32::from(a.x).total_cmp(&f32::from(b.x)))
                .expect("a viewed toggle in the diff")
        })
        .unwrap();
    let at = Point::new(toggle.x - px(HEADER_OFFSET), toggle.y);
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

fn rest_on(cx: &mut TestAppContext, window: AnyWindowHandle, at: Point<Pixels>) {
    cx.update_window(window, |_, window, cx| window.pointer_move(at, None, cx))
        .unwrap();
    settle(cx, window);
    cx.executor().advance_clock(TOOLTIP_WAIT);
    settle_frames(cx, window);
}

fn stage_file(cx: &mut TestAppContext, window: AnyWindowHandle) {
    cx.update_window(window, |_, window, cx| {
        window.dispatch_action(Box::new(StageFile), cx)
    })
    .unwrap();
    settle_frames(cx, window);
}

fn shows(window: &Window, text: &str) -> bool {
    texts(window)
        .iter()
        .any(|shown| shown.visible() && shown.text() == text)
}

fn said(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) -> bool {
    cx.update_window(window, |_, window, _| {
        window
            .try_find("status-message")
            .is_some_and(|message| message.label() == Some(text))
    })
    .unwrap()
}

fn has_text(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) -> bool {
    cx.update_window(window, |_, window, _| shows(window, text))
        .unwrap()
}

fn has_id(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> bool {
    cx.update_window(window, |_, window, _| window.try_find(id).is_some())
        .unwrap()
}

fn has_label(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str) -> bool {
    cx.update_window(window, |_, window, _| {
        window.try_find_by_label(label).is_some()
    })
    .unwrap()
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

async fn until_text(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) {
    until(cx, window, |window| shows(window, text)).await;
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

// the active file and the cursor's file
fn current(cx: &mut TestAppContext, env: &Env) -> (Option<String>, Option<String>) {
    cx.read(|cx| {
        let pane = env.workspace.read(cx).review_pane().read(cx);
        let cursor = pane.cursor().map(|cursor| match cursor {
            Cursor::Line(position) => position.path().to_string(),
            Cursor::File(path) => path.to_string(),
        });
        (pane.active_file().map(ToString::to_string), cursor)
    })
}

// git stops in `command` until the returned file is written
fn hold(env: &Env, command: &str) -> PathBuf {
    let bin = env._root.path().join("bin");
    let release = bin.join("release");
    let script = bin.join(format!("before-{command}"));
    // a child writes it, or a fork of another test can hold it open and exec fails as busy
    let written = Command::new("sh")
        .arg("-c")
        .arg(r#"printf '#!/bin/sh\nn=0\nwhile [ ! -e "%s" ] && [ $n -lt 400 ]; do n=$((n+1)); sleep 0.05; done\n' "$2" > "$1" && chmod 755 "$1""#)
        .arg("sh")
        .arg(&script)
        .arg(&release)
        .status()
        .unwrap();
    assert!(written.success());
    release
}

fn status_calls(env: &Env) -> usize {
    fs::read_to_string(env._root.path().join("bin/log"))
        .unwrap()
        .lines()
        .filter(|line| line.split(' ').any(|word| word == "status"))
        .count()
}

fn name_left(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> Pixels {
    cx.update_window(window, |_, window, _| {
        let row = window.find(id).bounds();
        texts(window)
            .iter()
            .find(|text| text.visible() && row.contains(&text.bounds().origin))
            .expect("a name in the row")
            .bounds()
            .left()
    })
    .unwrap()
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
                .into_iter()
                .filter_map(|row| row.label().map(str::to_string))
                .collect()
        })
        .unwrap();
    press(cx, window, "escape");
    labels
}

fn offered(labels: &[String], label: &str) -> bool {
    labels.iter().any(|shown| shown == label)
}

fn focus_diff(cx: &mut TestAppContext, env: &Env) {
    let diff = cx.read(|cx| env.workspace.read(cx).review_pane().read(cx).diff().clone());
    cx.update_window(env.window, |_, window, cx| {
        diff.focus_handle(cx).focus(window, cx)
    })
    .unwrap();
    settle_frames(cx, env.window);
}

async fn show_in_all(cx: &mut TestAppContext, env: &Env, entry: &'static str, path: &str) {
    click(cx, env.window, "sidebar-tab-explorer");
    until(cx, env.window, |window| window.try_find(entry).is_some()).await;
    click(cx, env.window, entry);
    wait_active(cx, env, path).await;
    focus_diff(cx, env);
}

// the write is done and the review is loaded again
async fn until_staged(cx: &mut TestAppContext, env: &Env, path: &str) {
    until(cx, env.window, |_| {
        active_review(&(env.state)()).is_some_and(|review| {
            review.load == Load::Ready
                && review
                    .staging
                    .unstaged
                    .iter()
                    .all(|entry| &*entry.path != path)
        })
    })
    .await;
}

fn texts_on(window: &Window, row: Bounds<Pixels>) -> Vec<String> {
    texts(window)
        .iter()
        .filter(|shown| shown.visible() && row.contains(&shown.bounds().center()))
        .map(|shown| shown.text().to_string())
        .collect()
}

fn menu_item_texts(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str) -> Vec<String> {
    cx.update_window(window, |_, window, _| {
        let row = window.find_by_label(label).bounds();
        texts_on(window, row)
    })
    .unwrap()
}

fn sheet_row_texts(cx: &mut TestAppContext, window: AnyWindowHandle, label: &str) -> Vec<String> {
    press(cx, window, "?");
    input(cx, window, label);
    let shown = cx
        .update_window(window, |_, window, _| {
            let row = window.within("palette").find_by_label(label).bounds();
            texts_on(window, row)
        })
        .unwrap();
    press(cx, window, "escape");
    shown
}

fn rows(cx: &mut TestAppContext, window: AnyWindowHandle, prefix: &str) -> Vec<(String, String)> {
    cx.update_window(window, |_, window, _| {
        let shown = texts(window);
        let mut seen: Vec<String> = Vec::new();
        let mut rows = Vec::new();
        for element in window.elements() {
            let Some(id) = element.path().last().map(ToString::to_string) else {
                continue;
            };
            if !element.visible() || !id.starts_with(prefix) || seen.contains(&id) {
                continue;
            }
            seen.push(id.clone());
            let bounds = element.bounds();
            let label = shown
                .iter()
                .find(|text| text.visible() && bounds.contains(&text.bounds().origin))
                .map(|text| text.text().to_string())
                .unwrap_or_default();
            rows.push((id, label));
        }
        rows
    })
    .unwrap()
}

fn group(cx: &mut TestAppContext, window: AnyWindowHandle, part: &str) -> Vec<String> {
    let prefix = format!("change-{part}:");
    rows(cx, window, &prefix)
        .into_iter()
        .filter(|(id, _)| id.len() > prefix.len())
        .map(|(_, label)| label)
        .collect()
}

fn marks_in(window: &Window, row: &'static str) -> usize {
    let area = window.find(row).bounds();
    window
        .elements()
        .iter()
        .filter(|element| {
            element.visible()
                && element
                    .path()
                    .last()
                    .is_some_and(|id| id.to_string().starts_with("viewed-mark"))
                && area.contains(&element.bounds().center())
        })
        .count()
}

// AC 30
// GIVEN clean_repo() with a.txt edited
// WHEN the Changes tab is shown
// THEN no "Staged" or "Unstaged" text is drawn, and neither "commit-box" nor "push" exists
// WHEN the row change-a.txt is right-clicked
// THEN its menu holds "Stage file" and "Stage all"
#[gpui_kit::test]
async fn without_staged_files_changes_looks_as_before(cx: &mut TestAppContext) {
    let repo = clean_repo();
    write(repo.path(), "a.txt", "a changed\n");
    let env = launch(cx, repo.path(), Setup::default()).await;

    assert!(!has_text(cx, env.window, "Staged"));
    assert!(!has_text(cx, env.window, "Unstaged"));
    assert!(!has_id(cx, env.window, "commit-box"));
    assert!(!has_id(cx, env.window, "push"));

    right_click(cx, env.window, "change-a.txt");
    assert!(has_label(cx, env.window, "Stage file"));
    assert!(has_label(cx, env.window, "Stage all"));
}

// AC 31
// GIVEN staging_repo()
// WHEN the menu of the head "Staged" is opened
// THEN it holds "Unstage all"
// WHEN "Stage all" is chosen in the menu of the head "Unstaged" while f.txt is not in view
// THEN the status bar says "Click back.txt under Unstaged first, to see what you stage"
// AND Staged holds back.txt, both.txt, g.txt, name.txt, new.txt, and Unstaged holds back.txt, both.txt, f.txt, gone.txt, note1.txt, note[1].txt
// WHEN f.txt is clicked under Unstaged and "Stage all" is chosen from the head "Unstaged" again
// THEN Staged holds both.txt, f.txt, g.txt, gone.txt, name.txt, new.txt, note1.txt, note[1].txt
// AND there is no "change-unstaged:" row
#[gpui_kit::test]
async fn the_groups_hold_what_git_has_staged_and_unstaged(cx: &mut TestAppContext) {
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;
    let staged_before = ["back.txt", "both.txt", "g.txt", "name.txt", "new.txt"];
    let unstaged_before = [
        "back.txt",
        "both.txt",
        "f.txt",
        "gone.txt",
        "note1.txt",
        "note[1].txt",
    ];
    assert_eq!(group(cx, env.window, "staged"), staged_before);
    assert_eq!(group(cx, env.window, "unstaged"), unstaged_before);

    right_click(cx, env.window, "change-staged:");
    assert!(has_label(cx, env.window, "Unstage all"));
    press(cx, env.window, "escape");

    right_click(cx, env.window, "change-unstaged:");
    click_label(cx, env.window, "Stage all");
    until_status(
        cx,
        env.window,
        "Click back.txt under Unstaged first, to see what you stage",
    )
    .await;
    assert_eq!(group(cx, env.window, "staged"), staged_before);
    assert_eq!(group(cx, env.window, "unstaged"), unstaged_before);

    click(cx, env.window, "change-unstaged:f.txt");
    right_click(cx, env.window, "change-unstaged:");
    click_label(cx, env.window, "Stage all");
    until(cx, env.window, |window| {
        window.try_find("change-unstaged:").is_none()
    })
    .await;
    assert_eq!(
        group(cx, env.window, "staged"),
        [
            "both.txt",
            "f.txt",
            "g.txt",
            "gone.txt",
            "name.txt",
            "new.txt",
            "note1.txt",
            "note[1].txt",
        ]
    );
    assert!(!has_id(cx, env.window, "change-unstaged:"));
}

// AC 31a
// GIVEN clean_repo() with a.txt edited and an untracked c.txt
// WHEN "Stage all" is chosen in the menu of the row change-a.txt
// THEN the status bar says "Staged all files", the Staged group holds a.txt and c.txt, and "commit-box" is shown
#[gpui_kit::test]
async fn stage_all_from_a_row_menu_stages_everything(cx: &mut TestAppContext) {
    let repo = clean_repo();
    write(repo.path(), "a.txt", "a changed\n");
    write(repo.path(), "c.txt", "c\n");
    let env = launch(cx, repo.path(), Setup::default()).await;

    right_click(cx, env.window, "change-a.txt");
    click_label(cx, env.window, "Stage all");
    until_status(cx, env.window, "Staged all files").await;

    assert_eq!(group(cx, env.window, "staged"), ["a.txt", "c.txt"]);
    assert!(has_id(cx, env.window, "commit-box"));
}

// AC 31a
// GIVEN clean_repo() with a.txt edited and an untracked c.txt
// WHEN "Stage all" is run from the palette
// THEN the status bar says "Staged all files", the Staged group holds a.txt and c.txt, and "commit-box" is shown
#[gpui_kit::test]
async fn stage_all_from_the_palette_stages_everything(cx: &mut TestAppContext) {
    let repo = clean_repo();
    write(repo.path(), "a.txt", "a changed\n");
    write(repo.path(), "c.txt", "c\n");
    let env = launch(cx, repo.path(), Setup::default()).await;

    run_command(cx, env.window, "Stage all");
    until_status(cx, env.window, "Staged all files").await;

    assert_eq!(group(cx, env.window, "staged"), ["a.txt", "c.txt"]);
    assert!(has_id(cx, env.window, "commit-box"));
}

// AC 31b
// GIVEN staging_repo() with f.txt clicked under Unstaged
// WHEN "Stage all" is chosen in the menu of the head "Unstaged"
// THEN the pane says "Everything is staged" and offers the button "show-all"
// WHEN "show-all" is clicked
// THEN the review is All and holds 8 files
#[gpui_kit::test]
async fn everything_staged_offers_the_whole_review(cx: &mut TestAppContext) {
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;

    click(cx, env.window, "change-unstaged:f.txt");
    right_click(cx, env.window, "change-unstaged:");
    click_label(cx, env.window, "Stage all");
    until_text(cx, env.window, "Everything is staged").await;
    assert!(has_id(cx, env.window, "show-all"));

    click(cx, env.window, "show-all");
    until(cx, env.window, |_| view(&env) == (Part::All, ALL_FILES)).await;
}

// AC 31c
// GIVEN staging_repo() with back.txt clicked under Staged
// WHEN "Unstage all" is run from the palette
// THEN the pane says "Nothing is staged" and the tree still has the Unstaged head with f.txt
// WHEN f.txt is clicked under Unstaged
// THEN the status bar says "Unstaged changes only" and f.txt is active
#[gpui_kit::test]
async fn unstage_all_in_the_staged_view_says_nothing_is_staged(cx: &mut TestAppContext) {
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;

    click(cx, env.window, "change-staged:back.txt");
    until_label(cx, env.window, "Staged changes only").await;
    run_command(cx, env.window, "Unstage all");
    until_text(cx, env.window, "Nothing is staged").await;
    assert!(has_id(cx, env.window, "change-unstaged:"));
    assert!(
        group(cx, env.window, "unstaged")
            .iter()
            .any(|label| label == "f.txt")
    );

    click(cx, env.window, "change-unstaged:f.txt");
    until_label(cx, env.window, "Unstaged changes only").await;
    wait_active(cx, &env, "f.txt").await;
}

// AC 32
// GIVEN staging_repo()
// WHEN the row change-staged:back.txt is clicked
// THEN the staged diff of back.txt has "+staged" and the status bar says "Staged changes only"
// WHEN the row change-unstaged:f.txt is clicked
// THEN f.txt is active and the status bar says "Unstaged changes only"
// WHEN the note is hovered
// THEN the note's tooltip, its description, is "Show all changes"
// WHEN the note is clicked
// THEN the review is All with 8 files and the note is gone
#[gpui_kit::test]
async fn a_row_click_shows_its_group_and_the_note_undoes_it(cx: &mut TestAppContext) {
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;

    click(cx, env.window, "change-staged:back.txt");
    until(cx, env.window, |_| {
        patch_of(&env, "back.txt").contains("+staged")
    })
    .await;
    assert!(has_label(cx, env.window, "Staged changes only"));

    click(cx, env.window, "change-unstaged:f.txt");
    wait_active(cx, &env, "f.txt").await;
    assert!(has_label(cx, env.window, "Unstaged changes only"));
    until(cx, env.window, |_| {
        !patch_of(&env, "back.txt").contains("+staged")
    })
    .await;

    let at = center_of(cx, env.window, "part-hidden");
    rest_on(cx, env.window, at);
    let tip = cx
        .update_window(env.window, |_, window, _| {
            window.find("part-hidden").description().map(str::to_string)
        })
        .unwrap();
    assert_eq!(tip.as_deref(), Some("Show all changes"));

    click(cx, env.window, "part-hidden");
    until(cx, env.window, |_| view(&env) == (Part::All, ALL_FILES)).await;
    assert!(!has_id(cx, env.window, "part-hidden"));
}

// AC 32a
// GIVEN clean_repo() with a.txt and b.txt both staged and nothing else
// WHEN the row change-staged:b.txt is clicked
// THEN b.txt is active and the status bar says "Staged changes only"
#[gpui_kit::test]
async fn a_staged_row_shows_its_own_file(cx: &mut TestAppContext) {
    let (_tools, tool) = tools();
    let repo = clean_repo();
    write(repo.path(), "a.txt", "a changed\n");
    write(repo.path(), "b.txt", "b\n");
    git(&tool, repo.path(), &["add", "a.txt", "b.txt"]);
    let env = launch(cx, repo.path(), Setup::default()).await;

    click(cx, env.window, "change-staged:b.txt");
    wait_active(cx, &env, "b.txt").await;
    assert!(has_label(cx, env.window, "Staged changes only"));
}

// AC 32b
// GIVEN clean_repo() with a.txt staged with a change, and then put back on disk
// WHEN the Changes tab is shown
// THEN the pane says "The staged changes are undone on disk"
// WHEN the row change-staged:a.txt is clicked and "Unstage file" is chosen in its menu
// THEN the pane says "Nothing is staged", git has nothing staged, and a.txt on disk is "a\n"
#[gpui_kit::test]
async fn a_staged_change_put_back_on_disk_is_named(cx: &mut TestAppContext) {
    let (_tools, tool) = tools();
    let repo = clean_repo();
    write(repo.path(), "a.txt", "a changed\n");
    git(&tool, repo.path(), &["add", "a.txt"]);
    write(repo.path(), "a.txt", "a\n");
    let env = launch(cx, repo.path(), Setup::default()).await;

    until_text(cx, env.window, "The staged changes are undone on disk").await;
    click(cx, env.window, "change-staged:a.txt");
    until(cx, env.window, |_| {
        patch_of(&env, "a.txt").contains("+a changed")
    })
    .await;
    right_click(cx, env.window, "change-staged:a.txt");
    click_label(cx, env.window, "Unstage file");
    until_text(cx, env.window, "Nothing is staged").await;

    assert_eq!(
        git(&tool, repo.path(), &["diff", "--cached", "--name-only"]),
        ""
    );
    assert_eq!(
        fs::read_to_string(repo.path().join("a.txt")).unwrap(),
        "a\n"
    );
}

// AC 32c
// GIVEN staging_repo() with the row change-staged:back.txt clicked
// WHEN the Explorer tab is opened and "entry-f.txt" is clicked
// THEN the review is All, f.txt is active, and no file view is open
#[gpui_kit::test]
async fn an_explorer_click_on_an_unstaged_file_shows_its_change(cx: &mut TestAppContext) {
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;

    click(cx, env.window, "change-staged:back.txt");
    until_label(cx, env.window, "Staged changes only").await;
    click(cx, env.window, "sidebar-tab-explorer");
    until(cx, env.window, |window| {
        window.try_find("entry-f.txt").is_some()
    })
    .await;

    click(cx, env.window, "entry-f.txt");
    wait_active(cx, &env, "f.txt").await;
    assert_eq!(view(&env).0, Part::All);
    let state = (env.state)();
    assert!(active_review(&state).is_some_and(|review| review.open_file.is_none()));
}

// AC 32d
// GIVEN staging_repo() with a comment "Why?" on f.txt line 2
// WHEN the row change-staged:back.txt is clicked and the export popover is opened
// THEN the popover does not show "Not in this diff"
// WHEN "Copy" is clicked
// THEN the clipboard holds "Why?" and the file name f.txt
// WHEN "Go to thread" is run and its row is chosen
// THEN the review is All and f.txt is active
#[gpui_kit::test]
async fn a_comment_outside_the_part_view_goes_to_the_thread(cx: &mut TestAppContext) {
    let repo = staging_repo();
    let env = launch(
        cx,
        repo.path(),
        Setup {
            drafts: vec![why("f.txt")],
            ..Default::default()
        },
    )
    .await;

    click(cx, env.window, "change-staged:back.txt");
    until_label(cx, env.window, "Staged changes only").await;
    click(cx, env.window, "export-review");
    until(cx, env.window, |window| {
        window.try_find("export-copy").is_some()
    })
    .await;
    assert!(!has_text(cx, env.window, "Not in this diff"));

    click(cx, env.window, "export-copy");
    let clipboard = cx
        .read_from_clipboard()
        .and_then(|item| item.text())
        .unwrap_or_default();
    assert!(clipboard.contains("Why?") && clipboard.contains("f.txt"));

    run_command(cx, env.window, "Go to thread");
    press(cx, env.window, "enter");
    wait_active(cx, &env, "f.txt").await;
    assert_eq!(view(&env).0, Part::All);
}

// AC 32e
// GIVEN clean_repo() with a.txt changed to "a " and staged, and whitespace hidden
// WHEN the row change-staged:a.txt is clicked
// THEN the status bar says "Show whitespace changes to see this file"
#[gpui_kit::test]
async fn a_whitespace_only_row_says_so_when_clicked(cx: &mut TestAppContext) {
    let (_tools, tool) = tools();
    let repo = clean_repo();
    write(repo.path(), "a.txt", "a \n");
    git(&tool, repo.path(), &["add", "a.txt"]);
    let env = launch(
        cx,
        repo.path(),
        Setup {
            hide_whitespace: true,
            ..Default::default()
        },
    )
    .await;

    click(cx, env.window, "change-staged:a.txt");
    until_status(cx, env.window, "Show whitespace changes to see this file").await;
}

// AC 33
// GIVEN a repository with a merge conflict in a.txt
// WHEN the row change-a.txt is clicked and "Stage file" is run
// THEN the tree has no "change-staged:" head, there is no "commit-box", and the status bar says "Resolve the conflicts first"
// AND the palette offers no "Stage file"
#[gpui_kit::test]
async fn conflicts_keep_the_changes_view_as_before(cx: &mut TestAppContext) {
    let (_tools, tool) = tools();
    let repo = clean_repo();
    git(&tool, repo.path(), &["checkout", "-q", "topic"]);
    write(repo.path(), "a.txt", "topic\n");
    git(&tool, repo.path(), &["commit", "-q", "-am", "Topic edit"]);
    git(&tool, repo.path(), &["checkout", "-q", "main"]);
    write(repo.path(), "a.txt", "main\n");
    git(&tool, repo.path(), &["commit", "-q", "-am", "Main edit"]);
    assert!(
        !run(&tool, repo.path(), &["merge", "-q", "topic"])
            .status
            .success()
    );
    let env = launch(cx, repo.path(), Setup::default()).await;

    click(cx, env.window, "change-a.txt");
    stage_file(cx, env.window);
    until_status(cx, env.window, "Resolve the conflicts first").await;
    assert!(!has_id(cx, env.window, "change-staged:"));
    assert!(!has_id(cx, env.window, "commit-box"));
    assert!(!offered(
        &palette_labels(cx, env.window, "Stage file"),
        "Stage file"
    ));
}

// AC 38
// GIVEN staging_repo() with both.txt in both groups
// WHEN the menu of the row change-staged:both.txt is opened, then the menu of change-unstaged:both.txt
// THEN the first holds "Unstage file" and neither "Stage file" nor "Stage all"
// AND the second holds "Stage file" and neither "Unstage file" nor "Stage all"
#[gpui_kit::test]
async fn row_menus_offer_the_action_of_their_group(cx: &mut TestAppContext) {
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;

    right_click(cx, env.window, "change-staged:both.txt");
    assert!(has_label(cx, env.window, "Unstage file"));
    assert!(!has_label(cx, env.window, "Stage file"));
    assert!(!has_label(cx, env.window, "Stage all"));
    press(cx, env.window, "escape");

    right_click(cx, env.window, "change-unstaged:both.txt");
    assert!(has_label(cx, env.window, "Stage file"));
    assert!(!has_label(cx, env.window, "Unstage file"));
    assert!(!has_label(cx, env.window, "Stage all"));
}

// AC 38a
// GIVEN staging_repo() with f.txt active in All
// WHEN "Stage file" is run twice
// THEN the status bar says "Staged f.txt", then "f.txt is already staged", and the index of f.txt is F1
// WHEN g.txt is active in Staged and "Stage file" is run
// THEN the index of g.txt is G0 and name.txt is active
// Superseded 2026-12-24 (E25b): the first "Stage file" goes on to g.txt, so f.txt is made active again before the second
#[gpui_kit::test]
async fn stage_file_follows_the_view(cx: &mut TestAppContext) {
    let (_tools, tool) = tools();
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;

    click(cx, env.window, "sidebar-tab-explorer");
    until(cx, env.window, |window| {
        window.try_find("entry-f.txt").is_some()
    })
    .await;
    click(cx, env.window, "entry-f.txt");
    wait_active(cx, &env, "f.txt").await;

    stage_file(cx, env.window);
    until_status(cx, env.window, "Staged f.txt").await;
    wait_active(cx, &env, "g.txt").await;
    until_staged(cx, &env, "f.txt").await;
    click(cx, env.window, "entry-f.txt");
    wait_active(cx, &env, "f.txt").await;
    stage_file(cx, env.window);
    until_status(cx, env.window, "f.txt is already staged").await;
    assert_eq!(
        git(&tool, repo.path(), &["rev-parse", ":f.txt"]).trim(),
        "297e9d943c91ca46e6aa594b86df70f58566dcc7"
    );

    click(cx, env.window, "sidebar-tab-changes");
    click(cx, env.window, "change-staged:g.txt");
    wait_active(cx, &env, "g.txt").await;
    stage_file(cx, env.window);
    until_status(cx, env.window, "Unstaged g.txt").await;
    assert_eq!(
        git(&tool, repo.path(), &["rev-parse", ":g.txt"]).trim(),
        "c424b66f434d070e482fef5c5f32317a41fe39be"
    );
    wait_active(cx, &env, "name.txt").await;
}

// AC 38a
// GIVEN staging_repo() with f.txt clicked under Unstaged
// WHEN "Stage file" is run
// THEN the status bar says "Staged f.txt" and gone.txt is active
// Added 2026-12-23 (E25): WHEN "Stage file" is run again, THEN note1.txt is active, f.txt and gone.txt are staged and back.txt keeps its staged text
#[gpui_kit::test]
async fn stage_file_in_unstaged_moves_to_the_next_file(cx: &mut TestAppContext) {
    let (_tools, tool) = tools();
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;

    click(cx, env.window, "change-unstaged:f.txt");
    wait_active(cx, &env, "f.txt").await;
    stage_file(cx, env.window);
    until_status(cx, env.window, "Staged f.txt").await;
    wait_active(cx, &env, "gone.txt").await;
    assert_eq!(
        current(cx, &env),
        (Some("gone.txt".into()), Some("gone.txt".into()))
    );
    stage_file(cx, env.window);
    until_status(cx, env.window, "Staged gone.txt").await;
    wait_active(cx, &env, "note1.txt").await;
    assert_eq!(
        current(cx, &env),
        (Some("note1.txt".into()), Some("note1.txt".into()))
    );

    assert_eq!(
        git(&tool, repo.path(), &["rev-parse", ":f.txt"]).trim(),
        "297e9d943c91ca46e6aa594b86df70f58566dcc7"
    );
    assert_eq!(git(&tool, repo.path(), &["ls-files", "gone.txt"]), "");
    assert_eq!(
        git(&tool, repo.path(), &["rev-parse", ":back.txt"]).trim(),
        "11592585ded88bdf672e77d6b8b21929a7763625"
    );
}

// AC 38b
// GIVEN staging_repo() with both.txt marked viewed in All
// THEN the row change-unstaged:both.txt shows the viewed mark and the row change-staged:both.txt does not
#[gpui_kit::test]
async fn the_viewed_mark_follows_the_text_of_its_group(cx: &mut TestAppContext) {
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;

    right_click(cx, env.window, "change-unstaged:both.txt");
    click_label(cx, env.window, "Mark as viewed");
    until(cx, env.window, |window| {
        marks_in(window, "change-unstaged:both.txt") == 1
    })
    .await;

    let staged = cx
        .update_window(env.window, |_, window, _| {
            marks_in(window, "change-staged:both.txt")
        })
        .unwrap();
    assert_eq!(staged, 0);
}

// AC 38b
// GIVEN staging_repo() in the Staged view
// WHEN both.txt is marked viewed from its row under Staged
// THEN its row under Staged has the mark, and its row under Unstaged doesn't
#[gpui_kit::test]
async fn a_mark_in_the_staged_view_stays_on_the_staged_row(cx: &mut TestAppContext) {
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;
    click(cx, env.window, "change-staged:both.txt");
    until_label(cx, env.window, "Staged changes only").await;

    right_click(cx, env.window, "change-staged:both.txt");
    click_label(cx, env.window, "Mark as viewed");
    until(cx, env.window, |window| {
        marks_in(window, "change-staged:both.txt") == 1
    })
    .await;

    let unstaged = cx
        .update_window(env.window, |_, window, _| {
            marks_in(window, "change-unstaged:both.txt")
        })
        .unwrap();
    assert_eq!(unstaged, 0);
}

// AC 38c
// GIVEN staging_repo() in All
// THEN the palette offers "Stage file", "Stage all", "Unstage all", "Write commit message" and "Commit", and not "Push"
// AND "Commit" is the first row for "Commit", so Enter commits
// WHEN the row change-staged:back.txt is clicked
// THEN the palette offers "Unstage file" and not "Stage file", and still "Stage all" and "Unstage all"
#[gpui_kit::test]
async fn the_palette_offers_the_stage_rows_of_the_view(cx: &mut TestAppContext) {
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;

    let stage = palette_labels(cx, env.window, "Stage");
    assert!(offered(&stage, "Stage file") && offered(&stage, "Stage all"));
    assert!(offered(&stage, "Unstage all"));
    let commit = palette_labels(cx, env.window, "Commit");
    assert!(offered(&commit, "Write commit message"));
    assert!(
        commit
            .first()
            .is_some_and(|label| label.starts_with("Commit"))
    );
    assert!(!offered(&palette_labels(cx, env.window, "Push"), "Push"));

    click(cx, env.window, "change-staged:back.txt");
    until_label(cx, env.window, "Staged changes only").await;
    let staged_view = palette_labels(cx, env.window, "Stage");
    assert!(offered(&staged_view, "Unstage file"));
    assert!(!offered(&staged_view, "Stage file"));
    assert!(offered(&staged_view, "Stage all") && offered(&staged_view, "Unstage all"));
}

// AC 38c
// GIVEN clean_repo() with a.txt edited
// THEN the palette offers "Stage file" and "Stage all", and none of "Unstage file", "Unstage all", "Write commit message", "Commit"
#[gpui_kit::test]
async fn the_palette_offers_stage_rows_on_a_clean_edit(cx: &mut TestAppContext) {
    let repo = clean_repo();
    write(repo.path(), "a.txt", "a changed\n");
    let env = launch(cx, repo.path(), Setup::default()).await;

    let stage = palette_labels(cx, env.window, "Stage");
    assert!(offered(&stage, "Stage file") && offered(&stage, "Stage all"));
    assert!(!offered(&stage, "Unstage file") && !offered(&stage, "Unstage all"));
    let commit = palette_labels(cx, env.window, "Commit");
    assert!(!offered(&commit, "Commit") && !offered(&commit, "Write commit message"));
}

// AC 38d
// GIVEN staging_repo() with both.txt in All
// WHEN the header of both.txt is right-clicked
// THEN its menu holds "Stage file" and not "Unstage file"
// WHEN the row change-staged:both.txt is clicked and the header is right-clicked again
// THEN the menu holds "Unstage file" and not "Stage file"
#[gpui_kit::test]
async fn the_header_menu_stages_by_view(cx: &mut TestAppContext) {
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;

    right_click_header(cx, env.window, "both.txt");
    assert!(has_label(cx, env.window, "Stage file"));
    assert!(!has_label(cx, env.window, "Unstage file"));
    press(cx, env.window, "escape");

    click(cx, env.window, "change-staged:both.txt");
    wait_active(cx, &env, "both.txt").await;
    right_click_header(cx, env.window, "both.txt");
    assert!(has_label(cx, env.window, "Unstage file"));
    assert!(!has_label(cx, env.window, "Stage file"));
    press(cx, env.window, "escape");
}

// AC 38d
// GIVEN the branch review of sidebar_repo()
// WHEN the header of src/b.rs is right-clicked
// THEN the menu holds "Mark as viewed" and neither "Stage file" nor "Unstage file"
#[gpui_kit::test]
async fn the_header_menu_of_a_branch_review_offers_no_stage_rows(cx: &mut TestAppContext) {
    let repo = sidebar_repo();
    let env = launch(
        cx,
        repo.path(),
        Setup {
            branch: true,
            ..Default::default()
        },
    )
    .await;

    right_click_header(cx, env.window, "src/b.rs");
    assert!(has_label(cx, env.window, "Mark as viewed"));
    assert!(!has_label(cx, env.window, "Stage file"));
    assert!(!has_label(cx, env.window, "Unstage file"));
}

// AC 32f
// GIVEN staging_repo() in the Staged view, and the next load held
// WHEN f.txt is clicked under Unstaged, and before that load ends note1.txt
// THEN the status bar never says "This file has no changes"
// WHEN the load ends
// THEN note1.txt is active and git read the status once
#[gpui_kit::test]
async fn a_second_click_during_a_part_load_goes_to_its_file(cx: &mut TestAppContext) {
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;
    click(cx, env.window, "change-staged:back.txt");
    until_label(cx, env.window, "Staged changes only").await;
    let loads = status_calls(&env);
    let release = hold(&env, "status");

    click(cx, env.window, "change-unstaged:f.txt");
    until(cx, env.window, |_| view(&env).0 == Part::Unstaged).await;
    click(cx, env.window, "change-unstaged:note1.txt");
    assert!(!said(cx, env.window, "This file has no changes"));

    fs::write(release, "").unwrap();
    wait_active(cx, &env, "note1.txt").await;
    assert!(!said(cx, env.window, "This file has no changes"));
    assert_eq!(status_calls(&env) - loads, 1);
}

// AC 32f
// GIVEN staging_repo() in the Staged view, and the next load held
// WHEN f.txt is clicked under Unstaged twice before that load ends
// THEN the status bar never says "This file has no changes", and f.txt is active when the load ends
#[gpui_kit::test]
async fn a_double_click_during_a_part_load_stays_on_its_file(cx: &mut TestAppContext) {
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;
    click(cx, env.window, "change-staged:back.txt");
    until_label(cx, env.window, "Staged changes only").await;
    let loads = status_calls(&env);
    let release = hold(&env, "status");

    click(cx, env.window, "change-unstaged:f.txt");
    until(cx, env.window, |_| view(&env).0 == Part::Unstaged).await;
    click(cx, env.window, "change-unstaged:f.txt");
    assert!(!said(cx, env.window, "This file has no changes"));

    fs::write(release, "").unwrap();
    wait_active(cx, &env, "f.txt").await;
    assert!(!said(cx, env.window, "This file has no changes"));
    assert_eq!(status_calls(&env) - loads, 1);
}

// AC 38e
// GIVEN staging_repo() in the Staged view with every staged file marked viewed, then "Hide viewed" on, then All
// THEN the row "Staged" is still there
// WHEN it is clicked, and Right and Enter are pressed on it
// THEN nothing is said, the view and the active file stay, and git's index is unchanged
// WHEN it is right-clicked
// THEN its menu has "Unstage all" and nothing of a file
#[gpui_kit::test]
async fn a_group_with_every_file_hidden_is_still_a_group(cx: &mut TestAppContext) {
    let (_tools, tool) = tools();
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;
    click(cx, env.window, "change-staged:back.txt");
    until_label(cx, env.window, "Staged changes only").await;
    for row in [
        "change-staged:back.txt",
        "change-staged:both.txt",
        "change-staged:g.txt",
        "change-staged:name.txt",
        "change-staged:new.txt",
    ] {
        right_click(cx, env.window, row);
        click_label(cx, env.window, "Mark as viewed");
        until(cx, env.window, |window| marks_in(window, row) == 1).await;
    }
    run_command(cx, env.window, "Hide viewed files");
    until(cx, env.window, |window| {
        window.try_find("change-staged:new.txt").is_none()
    })
    .await;
    click(cx, env.window, "part-hidden");
    until(cx, env.window, |_| view(&env).0 == Part::All).await;
    settle_frames(cx, env.window);
    assert!(group(cx, env.window, "staged").is_empty());
    assert!(has_id(cx, env.window, "change-staged:"));
    let index = git(&tool, repo.path(), &["ls-files", "-s"]);
    let before = current(cx, &env);

    click(cx, env.window, "change-staged:");
    press(cx, env.window, "right");
    press(cx, env.window, "enter");

    assert!(!said(cx, env.window, "This file has no changes"));
    assert_eq!(view(&env).0, Part::All);
    assert_eq!(current(cx, &env), before);
    stage_file(cx, env.window);
    assert!(!said(cx, env.window, "This file has no changes"));

    right_click(cx, env.window, "change-staged:");
    assert!(has_label(cx, env.window, "Unstage all"));
    for label in [
        "Mark as viewed",
        "Unstage file",
        "Stage file",
        "Open in editor",
    ] {
        assert!(!has_label(cx, env.window, label), "{label}");
    }
    press(cx, env.window, "escape");
    assert_eq!(
        git(&tool, repo.path(), &["ls-files", "-s"]).lines().count(),
        index.lines().count()
    );
}

// AC 32h
// GIVEN staging_repo() in All, with both.txt in both groups
// WHEN both.txt is the active file
// THEN its row under Unstaged is selected, the one a press would stage, and the one under Staged isn't
#[gpui_kit::test]
async fn the_active_file_selects_its_unstaged_row(cx: &mut TestAppContext) {
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;
    wait_active(cx, &env, "both.txt").await;

    let selected = cx
        .update_window(env.window, |_, window, _| {
            ["change-unstaged:both.txt", "change-staged:both.txt"]
                .map(|row| window.find(row).selected())
        })
        .unwrap();
    assert_eq!(selected, [Some(true), Some(false)]);
}

// AC 38f
// GIVEN staging_repo()
// THEN in All the menu of back.txt under Staged and under Unstaged, and of both.txt under Staged, has no "Mark as viewed"
// AND the menu of both.txt under Unstaged and of g.txt under Staged has it
// WHEN the Staged view is shown
// THEN the menu of both.txt under Staged has it and the menu of f.txt under Unstaged does not
#[gpui_kit::test]
async fn a_row_offers_the_viewed_mark_only_where_it_would_show(cx: &mut TestAppContext) {
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;
    let offers = |cx: &mut TestAppContext, row: &'static str| {
        right_click(cx, env.window, row);
        assert!(has_label(cx, env.window, "Open in editor"), "{row}");
        let offered = has_label(cx, env.window, "Mark as viewed");
        press(cx, env.window, "escape");
        offered
    };

    assert!(!offers(cx, "change-staged:back.txt"));
    assert!(!offers(cx, "change-unstaged:back.txt"));
    assert!(!offers(cx, "change-staged:both.txt"));
    assert!(offers(cx, "change-unstaged:both.txt"));
    assert!(offers(cx, "change-staged:g.txt"));

    click(cx, env.window, "change-staged:new.txt");
    until_label(cx, env.window, "Staged changes only").await;
    assert!(offers(cx, "change-staged:both.txt"));
    assert!(!offers(cx, "change-unstaged:f.txt"));
    assert!(!offers(cx, "change-unstaged:both.txt"));
}

// AC 38g
// GIVEN staging_repo() as a tree
// WHEN "Show as list" is chosen
// THEN f.txt under Unstaged stays where the tree had it, one step right of where an ungrouped list has a.txt
#[gpui_kit::test]
async fn a_list_indents_the_files_of_a_group(cx: &mut TestAppContext) {
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;
    let tree = name_left(cx, env.window, "change-unstaged:f.txt");

    right_click(cx, env.window, "change-unstaged:f.txt");
    click_label(cx, env.window, "Show as list");
    let grouped = name_left(cx, env.window, "change-unstaged:f.txt");
    let head = name_left(cx, env.window, "change-unstaged:");

    assert_eq!(grouped, tree);
    assert!(grouped > head, "{grouped:?} {head:?}");
}

// AC 38g
// GIVEN clean_repo() with a.txt edited, as a tree
// WHEN "Show as list" is chosen
// THEN a.txt stays where the tree had it, not indented
#[gpui_kit::test]
async fn a_list_without_groups_is_not_indented(cx: &mut TestAppContext) {
    let repo = clean_repo();
    write(repo.path(), "a.txt", "a changed\n");
    let env = launch(cx, repo.path(), Setup::default()).await;
    let tree = name_left(cx, env.window, "change-a.txt");

    right_click(cx, env.window, "change-a.txt");
    click_label(cx, env.window, "Show as list");

    assert_eq!(name_left(cx, env.window, "change-a.txt"), tree);
}

fn diff_focused(cx: &mut TestAppContext, env: &Env) -> bool {
    let diff = cx.read(|cx| env.workspace.read(cx).review_pane().read(cx).diff().clone());
    cx.update_window(env.window, |_, window, cx| {
        diff.focus_handle(cx).is_focused(window)
    })
    .unwrap()
}

// AC 38h
// GIVEN staging_repo() with back.txt clicked under Staged, then "Unstage all" from the menu of the
// Staged row, so no key was pressed
// WHEN "Show all changes" is clicked in the empty pane
// THEN both.txt, the first file, is active and has the cursor, and the diff has the focus
// WHEN StageFile runs
// THEN the status bar says "Staged both.txt"
#[gpui_kit::test]
async fn a_view_that_was_empty_starts_at_its_first_file(cx: &mut TestAppContext) {
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;
    click(cx, env.window, "change-staged:back.txt");
    until_label(cx, env.window, "Staged changes only").await;
    right_click(cx, env.window, "change-staged:");
    click_label(cx, env.window, "Unstage all");
    until_text(cx, env.window, "Nothing is staged").await;

    click(cx, env.window, "show-all");
    wait_active(cx, &env, "both.txt").await;
    assert_eq!(
        current(cx, &env),
        (Some("both.txt".into()), Some("both.txt".into()))
    );
    assert!(diff_focused(cx, &env));

    stage_file(cx, env.window);
    until_status(cx, env.window, "Staged both.txt").await;
}

// AC 38k
// GIVEN staging_repo() with the Staged view empty after "Unstage all", which draws no diff
// WHEN the row change-unstaged:f.txt is clicked
// THEN f.txt is active and the diff has the focus
#[gpui_kit::test]
async fn a_row_clicked_beside_an_empty_view_focuses_the_diff(cx: &mut TestAppContext) {
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;
    click(cx, env.window, "change-staged:back.txt");
    until_label(cx, env.window, "Staged changes only").await;
    right_click(cx, env.window, "change-staged:");
    click_label(cx, env.window, "Unstage all");
    until_text(cx, env.window, "Nothing is staged").await;

    click(cx, env.window, "change-unstaged:f.txt");
    until_label(cx, env.window, "Unstaged changes only").await;
    wait_active(cx, &env, "f.txt").await;
    assert!(diff_focused(cx, &env));
}

// AC 32g
// GIVEN staging_repo() in the Unstaged view, back.txt just staged and the reload after it held
// WHEN f.txt is clicked under Unstaged
// THEN f.txt is active before the reload ends
#[gpui_kit::test]
async fn a_row_click_jumps_at_once_during_a_reload_of_the_same_view(cx: &mut TestAppContext) {
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;
    click(cx, env.window, "change-unstaged:back.txt");
    until_label(cx, env.window, "Unstaged changes only").await;
    wait_active(cx, &env, "back.txt").await;
    let release = hold(&env, "diff");
    stage_file(cx, env.window);
    until(cx, env.window, |_| {
        active_review(&(env.state)())
            .is_some_and(|review| matches!(review.load, Load::Loading { .. }))
    })
    .await;

    click(cx, env.window, "change-unstaged:f.txt");
    settle_frames(cx, env.window);
    assert_eq!(current(cx, &env).0.as_deref(), Some("f.txt"));

    fs::write(release, "").unwrap();
    until(cx, env.window, |_| {
        active_review(&(env.state)()).is_some_and(|review| review.load == Load::Ready)
    })
    .await;
    settle_frames(cx, env.window);
    assert_eq!(current(cx, &env).0.as_deref(), Some("f.txt"));
}

// AC 38a
// GIVEN staging_repo() with note[1].txt clicked under Unstaged, the diff scrolled to its end
// WHEN the diff's scrollbar is dragged to the top
// THEN back.txt is active
// AND the cursor is still in note[1].txt, though a line lay under the scrollbar
#[gpui_kit::test]
async fn a_scrollbar_drag_after_a_jump_moves_the_active_file(cx: &mut TestAppContext) {
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;
    click(cx, env.window, "change-unstaged:note[1].txt");
    wait_active(cx, &env, "note[1].txt").await;
    // the kit takes a press only on a bar it draws
    cx.update(|cx| Theme::set_scrollbar_mode(ScrollbarMode::Always, cx));
    settle_frames(cx, env.window);

    let body = cx
        .update_window(env.window, |_, window, _| {
            window.find("review-body").bounds()
        })
        .unwrap();
    let x = body.right() - px(SCROLLBAR_INSET);
    let from = Point::new(x, body.bottom() - px(SCROLLBAR_INSET));
    cx.update_window(env.window, |_, window, cx| {
        window.drag(from, Point::new(x, body.top()), cx)
    })
    .unwrap();
    settle_frames(cx, env.window);

    assert_eq!(
        current(cx, &env),
        (Some("back.txt".into()), Some("note[1].txt".into()))
    );
}

// AC 70
// GIVEN staging_repo() in All with f.txt active and the diff focused
// WHEN shift-a is pressed
// THEN the status bar says "Staged f.txt"
// AND g.txt, the file after f.txt, is active and has the cursor
// WHEN the commit box is clicked and shift-a is pressed
// THEN its text is "A", g.txt is still active and git's index is as it was
// WHEN escape and then ? are pressed
// THEN the sheet's row "Stage file and go to next" has "Shift+A"
#[gpui_kit::test]
async fn shift_a_stages_the_file_and_goes_to_the_next(cx: &mut TestAppContext) {
    let (_tools, tool) = tools();
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;
    show_in_all(cx, &env, "entry-f.txt", "f.txt").await;
    assert_eq!(
        current(cx, &env),
        (Some("f.txt".into()), Some("f.txt".into()))
    );

    press(cx, env.window, "shift-a");
    until_status(cx, env.window, "Staged f.txt").await;
    until_staged(cx, &env, "f.txt").await;
    assert_eq!(
        current(cx, &env),
        (Some("g.txt".into()), Some("g.txt".into()))
    );
    assert_eq!(
        git(&tool, repo.path(), &["rev-parse", ":f.txt"]).trim(),
        "297e9d943c91ca46e6aa594b86df70f58566dcc7"
    );

    let index = git(&tool, repo.path(), &["ls-files", "-s"]);
    click(cx, env.window, "sidebar-tab-changes");
    click_label(cx, env.window, "Commit message");
    press(cx, env.window, "shift-a");
    let text = cx
        .update_window(env.window, |_, window, _| {
            window
                .find_by_label("Commit message")
                .value()
                .map(ToString::to_string)
        })
        .unwrap();
    assert_eq!(text.as_deref(), Some("A"));
    assert_eq!(
        current(cx, &env),
        (Some("g.txt".into()), Some("g.txt".into()))
    );
    assert_eq!(git(&tool, repo.path(), &["ls-files", "-s"]), index);

    press(cx, env.window, "escape");
    if cfg!(target_os = "linux") {
        let row = sheet_row_texts(cx, env.window, "Stage file and go to next");
        assert!(row.iter().any(|text| text == "Shift+A"), "{row:?}");
    }
}

// AC 70a
// GIVEN staging_repo() in All with f.txt active
// AND a line added at the end of f.txt on disk after the diff was shown
// WHEN shift-a is pressed
// THEN the write was sent, so g.txt is active and has the cursor
// AND the notice says "f.txt changed since you read it, so nothing was staged"
// AND the index of f.txt is as it was
#[gpui_kit::test]
async fn shift_a_goes_on_when_the_write_is_refused_by_git(cx: &mut TestAppContext) {
    let (_tools, tool) = tools();
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;
    show_in_all(cx, &env, "entry-f.txt", "f.txt").await;
    let index = git(&tool, repo.path(), &["rev-parse", ":f.txt"]);

    let text = fs::read_to_string(repo.path().join("f.txt")).unwrap();
    write(repo.path(), "f.txt", &format!("{text}extra\n"));
    press(cx, env.window, "shift-a");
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

    assert_eq!(
        current(cx, &env),
        (Some("g.txt".into()), Some("g.txt".into()))
    );
    assert_eq!(git(&tool, repo.path(), &["rev-parse", ":f.txt"]), index);
}

// AC 70e
// GIVEN staging_repo() in Unstaged with f.txt active
// AND a line added at the end of f.txt on disk after the diff was shown
// WHEN shift-a is pressed
// THEN the notice says "f.txt changed since you read it, so nothing was staged"
// AND f.txt, which is still in the view, is still active
#[gpui_kit::test]
async fn shift_a_refused_in_unstaged_stays_on_the_file(cx: &mut TestAppContext) {
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;
    click(cx, env.window, "change-unstaged:f.txt");
    wait_active(cx, &env, "f.txt").await;
    focus_diff(cx, &env);

    let text = fs::read_to_string(repo.path().join("f.txt")).unwrap();
    write(repo.path(), "f.txt", &format!("{text}extra\n"));
    press(cx, env.window, "shift-a");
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

    assert_eq!(current(cx, &env).0.as_deref(), Some("f.txt"));
}

// AC 70b
// GIVEN staging_repo() in All with f.txt staged by shift-a and made active again
// WHEN shift-a is pressed
// THEN the status bar says "f.txt is already staged"
// AND f.txt stays active
#[gpui_kit::test]
async fn shift_a_on_a_staged_file_stays_on_it(cx: &mut TestAppContext) {
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;
    show_in_all(cx, &env, "entry-f.txt", "f.txt").await;
    press(cx, env.window, "shift-a");
    until_status(cx, env.window, "Staged f.txt").await;
    until_staged(cx, &env, "f.txt").await;
    click(cx, env.window, "entry-f.txt");
    wait_active(cx, &env, "f.txt").await;
    focus_diff(cx, &env);

    press(cx, env.window, "shift-a");
    until_status(cx, env.window, "f.txt is already staged").await;

    assert_eq!(
        current(cx, &env),
        (Some("f.txt".into()), Some("f.txt".into()))
    );
}

// AC 70d
// GIVEN staging_repo() in All with f.txt active and collapsed
// WHEN shift-a is pressed
// THEN the status bar says "Staged f.txt" and g.txt is active
// AND f.txt is still collapsed
#[gpui_kit::test]
async fn shift_a_leaves_a_collapsed_file_collapsed(cx: &mut TestAppContext) {
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;
    show_in_all(cx, &env, "entry-f.txt", "f.txt").await;
    click_label(cx, env.window, "Collapse f.txt");
    focus_diff(cx, &env);

    press(cx, env.window, "shift-a");
    until_status(cx, env.window, "Staged f.txt").await;
    wait_active(cx, &env, "g.txt").await;

    let diff = cx.read(|cx| env.workspace.read(cx).review_pane().read(cx).diff().clone());
    assert!(cx.read(|cx| diff.read(cx).is_file_collapsed("f.txt")));
}

// AC 70f
// GIVEN staging_repo() in All with both.txt active, clicked in the Explorer
// AND f.txt highlighted there with ctrl-shift-e and the down key
// WHEN shift-a is pressed
// THEN the status bar says "Staged f.txt"
// AND g.txt, the file after f.txt, is active
#[gpui_kit::test]
async fn shift_a_in_the_tree_takes_the_highlighted_file(cx: &mut TestAppContext) {
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;
    click(cx, env.window, "sidebar-tab-explorer");
    until(cx, env.window, |window| {
        window.try_find("entry-both.txt").is_some()
    })
    .await;
    click(cx, env.window, "entry-both.txt");
    wait_active(cx, &env, "both.txt").await;

    press(cx, env.window, "secondary-shift-e");
    press(cx, env.window, "down");
    press(cx, env.window, "shift-a");
    until_status(cx, env.window, "Staged f.txt").await;

    wait_active(cx, &env, "g.txt").await;
}

// AC 70c
// GIVEN staging_repo() in All with both.txt active
// WHEN "Stage file" is chosen in the menu of the row change-unstaged:f.txt
// THEN the status bar says "Staged f.txt"
// AND both.txt stays active
#[gpui_kit::test]
async fn stage_file_from_a_row_menu_stays_on_the_active_file(cx: &mut TestAppContext) {
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;
    wait_active(cx, &env, "both.txt").await;

    right_click(cx, env.window, "change-unstaged:f.txt");
    click_label(cx, env.window, "Stage file");
    until_status(cx, env.window, "Staged f.txt").await;
    until_staged(cx, &env, "f.txt").await;

    assert_eq!(current(cx, &env).0.as_deref(), Some("both.txt"));
}

// AC 75
// GIVEN staging_repo() in All
// WHEN the menus of the rows change-staged:both.txt and change-unstaged:both.txt are opened
// THEN "Unstage file" shows no key and "Stage file" shows "Shift+A"
// WHEN the row change-staged:both.txt is clicked and both menus are opened again
// THEN "Unstage file" shows "Shift+A" and "Stage file" shows no key
#[cfg(not(target_os = "macos"))]
#[gpui_kit::test]
async fn a_row_menu_shows_the_key_only_where_it_does_the_same(cx: &mut TestAppContext) {
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;
    let item = |cx: &mut TestAppContext, row: &'static str, label: &str| {
        right_click(cx, env.window, row);
        let shown = menu_item_texts(cx, env.window, label);
        press(cx, env.window, "escape");
        shown
    };

    assert_eq!(
        item(cx, "change-staged:both.txt", "Unstage file"),
        Vec::<String>::new()
    );
    assert_eq!(
        item(cx, "change-unstaged:both.txt", "Stage file"),
        ["Shift+A"]
    );

    click(cx, env.window, "change-staged:both.txt");
    until_label(cx, env.window, "Staged changes only").await;
    wait_active(cx, &env, "both.txt").await;
    assert_eq!(
        item(cx, "change-staged:both.txt", "Unstage file"),
        ["Shift+A"]
    );
    assert_eq!(
        item(cx, "change-unstaged:both.txt", "Stage file"),
        Vec::<String>::new()
    );
}

// AC 78, the file rows
// GIVEN staging_repo() with the Staged view shown and empty after "Unstage all"
// WHEN the palette is searched for "file"
// THEN it offers neither "Stage file" nor "Unstage file"
#[gpui_kit::test]
async fn an_empty_staged_view_offers_no_file_row(cx: &mut TestAppContext) {
    let repo = staging_repo();
    let env = launch(cx, repo.path(), Setup::default()).await;
    click(cx, env.window, "change-staged:back.txt");
    until_label(cx, env.window, "Staged changes only").await;
    run_command(cx, env.window, "Unstage all");
    until_text(cx, env.window, "Nothing is staged").await;
    assert_eq!(view(&env), (Part::Staged, 0));

    let labels = palette_labels(cx, env.window, "file");

    assert!(offered(&labels, "Toggle files panel"), "{labels:?}");
    assert!(!offered(&labels, "Stage file"));
    assert!(!offered(&labels, "Unstage file"));
}
