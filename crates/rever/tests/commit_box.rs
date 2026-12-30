#![cfg(unix)]
#![allow(clippy::disallowed_methods, clippy::disallowed_types)]

use std::{
    cell::RefCell,
    env, fs,
    io::Write as _,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    rc::Rc,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use gpui_kit::base::test_support::{TextSnapshot, texts};
use gpui_kit::component::v_flex;
use gpui_kit::test::{TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::{
    Action, AnyWindowHandle, App, AppContext as _, Bounds, Context, ElementId, Entity, FocusHandle,
    Focusable as _, InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render,
    ScrollDelta, Styled as _, TestAppContext, TestSupportExt as _, VisualTestContext, Window,
    WindowBounds, WindowOptions, div, point, px, size,
};
use rever::commit_box::CommitBox;
use rever::review_pane::ReviewPane;
use rever::sidebar::SidebarEvent;
use rever::targets::active_review;
use rever::workspace::{
    Commit, OpenFolder, StageAll, UnstageAll, Workspace, WriteCommit, apply_settings, bind_keys,
};
use rever_core::{
    Change, Core, CoreConfig, Entry, FileStatus, JobId, Listing, Load, Part, Project, ProjectId,
    ProjectLoad, PushTo, Repo, Review, ReviewId, SavedMessage, Settings, Source, Staging, State,
    Stored, Target, UiMsg, Work,
};
use rever_testkit::{clean_repo, own_git, remote_pair, staging_repo};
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
const WAIT: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(10);
const FRAMES: usize = 3;
const BOX_WINDOW_WIDTH: f32 = 800.;
const BOX_WINDOW_HEIGHT: f32 = 700.;
const BOX_WIDTH: f32 = 320.;
const NARROW_WIDTH: f32 = 180.;
const DIFF_HEIGHT: f32 = 100.;
const BRANCH_LETTERS: usize = 60;
const NINE_SECONDS: Duration = Duration::from_secs(9);
const FIVE_SECONDS: Duration = Duration::from_secs(5);
const TWO_SECONDS: Duration = Duration::from_secs(2);
const SIX_SECONDS: Duration = Duration::from_secs(6);
const TOOLTIP_WAIT: Duration = Duration::from_millis(600);
const OUTPUT_LINES: usize = 60;
const OUTPUT_HIGH: f32 = 8.;
const SCROLL_UP: f32 = 5000.;
const STATUS_BAR: f32 = 30.;
// 8 lines of 1.5 × 13 px code
const OUTPUT_AT_800: f32 = 156.;
const TOLERANCE: f32 = 1.;

fn init_app(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        rever_ui::init(METRICS, cx);
        apply_settings(&Settings::default(), cx);
        bind_keys(cx);
    });
}

fn script(path: &Path, body: &str) {
    // a child writes it, or a fork of another test can hold it open and exec fails as busy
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

// bin/git is the one rever runs; tools/git is the test's own, so it trips no script.
fn sandbox() -> TempDir {
    let dir = TempDir::new().unwrap();
    own_git(&dir.path().join("bin"));
    own_git(&dir.path().join("tools"));
    dir
}

fn git(sandbox: &TempDir, repo: &Path, args: &[&str]) -> String {
    let mut command = Command::new(sandbox.path().join("tools/git"));
    for (name, _) in env::vars_os() {
        if name.as_encoded_bytes().starts_with(b"GIT_") {
            command.env_remove(name);
        }
    }
    let output = command.current_dir(repo).args(args).output().unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout)
        .trim_end()
        .to_string()
}

fn stage_a_change(sandbox: &TempDir, repo: &Path) {
    fs::write(repo.join("a.txt"), "changed\n").unwrap();
    git(sandbox, repo, &["add", "a.txt"]);
}

fn unpushed_commit(sandbox: &TempDir, repo: &Path) {
    git(
        sandbox,
        repo,
        &["commit", "-q", "--allow-empty", "-m", "Unpushed"],
    );
}

// The script gives up after 20 s, so a failed test leaves no process behind.
fn hold(sandbox: &TempDir, sub: &str) -> PathBuf {
    let bin = sandbox.path().join("bin");
    let release = bin.join(format!("release-{sub}"));
    script(
        &bin.join(format!("before-{sub}")),
        &format!(
            "n=0\nwhile [ ! -e '{}' ]; do\n  n=$((n+1))\n  [ $n -gt 400 ] && break\n  sleep 0.05\ndone\nexit 1",
            release.display()
        ),
    );
    release
}

fn click(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) {
    cx.update_window(window, |_, window, cx| window.click(id, cx))
        .unwrap();
    settle(cx, window);
}

fn settle(cx: &mut TestAppContext, window: AnyWindowHandle) {
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| window.render_frame(cx))
        .unwrap();
    cx.run_until_parked();
}

fn keys(cx: &mut TestAppContext, window: AnyWindowHandle, keys: &str) {
    cx.simulate_keystrokes(window, keys);
    cx.run_until_parked();
}

fn input(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) {
    cx.update_window(window, |_, window, cx| window.input(text, cx))
        .unwrap();
    cx.run_until_parked();
}

// real time, so the status message and the 10 s line don't run out while git works
fn until(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    what: &str,
    mut ready: impl FnMut(&mut Window, &mut App) -> bool,
) {
    let started = Instant::now();
    loop {
        cx.run_until_parked();
        let done = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                ready(window, cx)
            })
            .unwrap();
        if done {
            break;
        }
        assert!(started.elapsed() < WAIT, "never saw {what}");
        thread::sleep(POLL);
    }
    settle(cx, window);
}

fn field(window: &Window) -> Option<String> {
    window
        .try_find_by_label("Commit message")
        .map(|field| field.value().unwrap_or_default().to_string())
}

fn status(window: &Window) -> Option<String> {
    window
        .try_find("status-message")
        .and_then(|message| message.label().map(str::to_string))
}

fn button_label(window: &Window, id: &'static str) -> Option<String> {
    window
        .try_find(id)
        .and_then(|button| button.label().map(str::to_string))
}

fn text_shown(window: &Window, text: &str) -> Option<Bounds<Pixels>> {
    texts(window)
        .iter()
        .find(|shown| shown.visible() && shown.text() == text)
        .map(|shown| shown.bounds())
}

fn texts_in(window: &Window, id: &'static str) -> Vec<TextSnapshot> {
    let id = ElementId::from(id);
    texts(window)
        .iter()
        .filter(|shown| shown.path().contains(&id))
        .cloned()
        .collect()
}

struct Shell {
    window: AnyWindowHandle,
    workspace: Entity<Workspace>,
    state: Rc<dyn Fn() -> Arc<State>>,
}

impl Shell {
    async fn open(cx: &mut TestAppContext, sandbox: &TempDir, repo: &Path) -> Self {
        init_app(cx);
        let config = CoreConfig {
            config_dir: sandbox.path().join("config"),
            state_dir: sandbox.path().join("state"),
            search_path: Some(sandbox.path().join("bin").into()),
            home_dir: None,
            visual: None,
            editor: None,
            keyring: None,
            ssh: rever_core::SshConfig::default(),
        };
        fs::create_dir_all(&config.config_dir).unwrap();
        let core = Core::start(config).unwrap();
        core.send(UiMsg::OpenProject(Source::Local {
            path: repo.to_path_buf(),
        }));
        let receiver = core.state();
        let state: Rc<dyn Fn() -> Arc<State>> = Rc::new(move || receiver.borrow().clone());
        let (window, workspace) = cx
            .update(|cx| {
                let options = rever_ui::window_options("rever", "rever", cx);
                gpui_kit::open_window(options, cx, move |window, cx| {
                    cx.new(|cx| Workspace::new(core, window, cx))
                })
            })
            .await
            .unwrap();
        // an inactive window gives focus listeners empty paths
        cx.update_window(window, |_, window, _| window.activate_window())
            .unwrap();
        let shell = Shell {
            window,
            workspace,
            state,
        };
        shell.loaded(cx, repo);
        shell
    }

    fn loaded(&self, cx: &mut TestAppContext, repo: &Path) {
        let state = self.state.clone();
        let workspace = self.workspace.clone();
        let source = Source::Local {
            path: repo.to_path_buf(),
        };
        until(cx, self.window, "a loaded review", move |_, cx| {
            let state = state();
            let project = state
                .projects
                .iter()
                .find(|project| Some(project.project_id) == state.active_project_id);
            let Some((project, review)) = project.zip(active_review(&state)) else {
                return false;
            };
            project.source == source
                && !matches!(project.work, Work::Running { .. })
                && review.load == Load::Ready
                && review.stored == Stored::Loaded
                && workspace.read(cx).review_pane().read(cx).shown() == Some(review.load_id)
        });
    }

    fn until(
        &self,
        cx: &mut TestAppContext,
        what: &str,
        ready: impl FnMut(&mut Window, &mut App) -> bool,
    ) {
        until(cx, self.window, what, ready);
    }

    fn until_field(&self, cx: &mut TestAppContext) {
        self.until(cx, "the commit message field", |window, _| {
            field(window).is_some()
        });
    }

    fn until_status(&self, cx: &mut TestAppContext, text: &str) {
        self.until(cx, text, |window, _| {
            status(window).as_deref() == Some(text)
        });
    }

    fn read<R>(&self, cx: &mut TestAppContext, read: impl FnOnce(&Window) -> R) -> R {
        cx.update_window(self.window, |_, window, _| read(window))
            .unwrap()
    }

    fn field(&self, cx: &mut TestAppContext) -> Option<String> {
        self.read(cx, field)
    }

    fn field_focused(&self, cx: &mut TestAppContext) -> bool {
        self.read(cx, |window| {
            window.find_by_label("Commit message").focused() == Some(true)
        })
    }

    fn click_field(&self, cx: &mut TestAppContext) {
        cx.update_window(self.window, |_, window, cx| {
            let at = window.find_by_label("Commit message").bounds().center();
            window.pointer_move(at, None, cx);
            window.pointer_down(at, gpui_kit::MouseButton::Left, cx);
            window.pointer_up(at, gpui_kit::MouseButton::Left, cx);
        })
        .unwrap();
        settle(cx, self.window);
    }

    fn write_message(&self, cx: &mut TestAppContext, text: &str) {
        self.until_field(cx);
        self.click_field(cx);
        input(cx, self.window, text);
        settle(cx, self.window);
        assert_eq!(self.field(cx).as_deref(), Some(text));
    }

    fn dispatch(&self, cx: &mut TestAppContext, action: impl Action) {
        cx.update_window(self.window, |_, window, cx| {
            window.dispatch_action(Box::new(action), cx)
        })
        .unwrap();
        cx.run_until_parked();
    }

    fn open_folder(&self, cx: &mut TestAppContext, repo: &Path) {
        keys(cx, self.window, "secondary-shift-p");
        input(cx, self.window, "open folder");
        keys(cx, self.window, "enter");
        cx.simulate_path_prompt_response(|_| Some(vec![repo.to_path_buf()]));
        self.loaded(cx, repo);
    }

    fn pick_project(&self, cx: &mut TestAppContext, repo: &Path) {
        click(cx, self.window, "project-picker");
        // every fixture is a folder "repo" in its own scratch folder
        let scratch = repo.parent().and_then(Path::file_name).unwrap();
        input(cx, self.window, scratch.to_str().unwrap());
        keys(cx, self.window, "enter");
        self.loaded(cx, repo);
    }

    fn pane(&self, cx: &mut TestAppContext) -> Entity<ReviewPane> {
        cx.read(|cx| self.workspace.read(cx).review_pane().clone())
    }

    fn open_comment(&self, cx: &mut TestAppContext, path: &str, text: &str) {
        let pane = self.pane(cx);
        pane.update(cx, |pane, cx| pane.jump(path, cx));
        settle(cx, self.window);
        cx.update_window(self.window, |_, window, cx| {
            pane.update(cx, |pane, cx| pane.comment(false, window, cx));
        })
        .unwrap();
        settle(cx, self.window);
        input(cx, self.window, text);
        assert_eq!(self.composer(cx).0, text);
    }

    fn composer(&self, cx: &mut TestAppContext) -> (String, bool) {
        let pane = self.pane(cx);
        cx.update_window(self.window, |_, window, cx| {
            let text = pane
                .read(cx)
                .composer_text()
                .expect("a comment box")
                .clone();
            let text = text.read(cx);
            (
                text.value().to_string(),
                text.focus_handle(cx).is_focused(window),
            )
        })
        .unwrap()
    }

    fn diff_focused(&self, cx: &mut TestAppContext) -> bool {
        let pane = self.pane(cx);
        cx.update_window(self.window, |_, window, cx| {
            let diff = pane.read(cx).diff().clone();
            diff.focus_handle(cx).is_focused(window)
        })
        .unwrap()
    }

    fn focus_diff(&self, cx: &mut TestAppContext) {
        let pane = self.pane(cx);
        cx.update_window(self.window, |_, window, cx| {
            let diff = pane.read(cx).diff().clone();
            diff.focus_handle(cx).focus(window, cx);
        })
        .unwrap();
        settle(cx, self.window);
    }

    fn sheet_row_texts(&self, cx: &mut TestAppContext, label: &str) -> Vec<String> {
        keys(cx, self.window, "?");
        input(cx, self.window, label);
        settle(cx, self.window);
        let shown = cx
            .update_window(self.window, |_, window, _| {
                let row = window.within("palette").find_by_label(label).bounds();
                texts(window)
                    .iter()
                    .filter(|shown| shown.visible() && row.contains(&shown.bounds().center()))
                    .map(|shown| shown.text().to_string())
                    .collect()
            })
            .unwrap();
        keys(cx, self.window, "escape");
        shown
    }

    fn message_and_part(&self) -> (Arc<str>, Part) {
        let state = (self.state)();
        let review = active_review(&state).unwrap();
        (review.message.text.clone(), review.part)
    }

    fn close(self, cx: &mut TestAppContext, sandbox: &TempDir) {
        let Shell {
            window, workspace, ..
        } = self;
        drop(workspace);
        cx.update_window(window, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        // the next core refuses the state folder until this one has let go of its lock
        let lock = fs::OpenOptions::new()
            .write(true)
            .open(sandbox.path().join("state/rever.lock"))
            .unwrap();
        lock.lock().unwrap();
    }
}

struct Host {
    commit_box: Entity<CommitBox>,
    diff: FocusHandle,
    width: Pixels,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .w(self.width)
            .h_full()
            .child(
                div()
                    .id("diff")
                    .w_full()
                    .h(px(DIFF_HEIGHT))
                    .track_focus(&self.diff)
                    .test_support(),
            )
            .child(self.commit_box.clone())
    }
}

struct Alone {
    window: AnyWindowHandle,
    commit_box: Entity<CommitBox>,
    saved: Rc<RefCell<Vec<String>>>,
}

impl Alone {
    async fn open(cx: &mut TestAppContext, width: f32) -> Self {
        init_app(cx);
        let (window, host) = cx
            .update(|cx| {
                let options = WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        Default::default(),
                        size(px(BOX_WINDOW_WIDTH), px(BOX_WINDOW_HEIGHT)),
                    ))),
                    ..Default::default()
                };
                gpui_kit::open_window(options, cx, move |window, cx| {
                    let commit_box = cx.new(|cx| CommitBox::new(window, cx));
                    cx.new(|cx| Host {
                        commit_box,
                        diff: cx.focus_handle(),
                        width: px(width),
                    })
                })
            })
            .await
            .unwrap();
        cx.update_window(window, |_, window, _| window.activate_window())
            .unwrap();
        let commit_box = cx.read(|cx| host.read(cx).commit_box.clone());
        let saved = Rc::new(RefCell::new(Vec::new()));
        cx.update(|cx| {
            let saved = saved.clone();
            cx.subscribe(&commit_box, move |_, event: &SidebarEvent, _| {
                if let SidebarEvent::Send(UiMsg::SetMessage(_, text)) = event {
                    saved.borrow_mut().push(text.to_string());
                }
            })
            .detach();
        });
        Alone {
            window,
            commit_box,
            saved,
        }
    }

    fn show(&self, cx: &mut TestAppContext, project: &Project, review: &Review) {
        cx.update_window(self.window, |_, window, cx| {
            self.commit_box.update(cx, |commit_box, cx| {
                commit_box.show(project, review, window, cx)
            });
        })
        .unwrap();
        settle(cx, self.window);
    }

    fn frames(&self, cx: &mut TestAppContext) {
        for _ in 0..FRAMES {
            cx.update_window(self.window, |_, window, cx| {
                window.simulate_next_frame(cx);
                window.render_frame(cx);
            })
            .unwrap();
            cx.run_until_parked();
        }
    }

    fn pass(&self, cx: &mut TestAppContext, time: Duration) {
        cx.executor().advance_clock(time);
        settle(cx, self.window);
    }

    fn read<R>(&self, cx: &mut TestAppContext, read: impl FnOnce(&Window) -> R) -> R {
        cx.update_window(self.window, |_, window, _| read(window))
            .unwrap()
    }

    fn bounds(&self, cx: &mut TestAppContext, id: &'static str) -> Bounds<Pixels> {
        self.read(cx, |window| window.find(id).bounds())
    }

    fn waiting(&self, cx: &mut TestAppContext) -> bool {
        self.read(cx, |window| window.try_find("commit-waiting").is_some())
    }

    fn text(&self, cx: &mut TestAppContext) -> String {
        cx.read(|cx| {
            let message = self.commit_box.read(cx).message();
            message.read(cx).value().to_string()
        })
    }

    fn click_field(&self, cx: &mut TestAppContext) {
        click(cx, self.window, "commit-message");
        let focused = cx
            .update_window(self.window, |_, window, cx| {
                let message = self.commit_box.read(cx).message();
                message.focus_handle(cx).is_focused(window)
            })
            .unwrap();
        assert!(focused);
    }
}

fn project(work: Work) -> Project {
    let path: Arc<Path> = Path::new("/no/such/repo").into();
    Project {
        project_id: ProjectId(0),
        source: Source::Local {
            path: path.to_path_buf(),
        },
        name: "repo".into(),
        load: ProjectLoad::Ready(Arc::new(Repo {
            path,
            name: "repo".into(),
            head: Some("main".into()),
            dirty: true,
            base: None,
            remotes: Default::default(),
            branches: Arc::from([]),
        })),
        opened: true,
        work,
    }
}

fn staging(branch: &str, upstream: Option<&str>) -> Staging {
    Staging {
        head: "aa".into(),
        branch: Some(branch.into()),
        staged: Arc::from([Entry {
            path: "a.txt".into(),
            old_path: None,
            status: FileStatus::Modified,
            mode: 0o100644,
            blob: "b1".into(),
            blocked: None,
        }]),
        unstaged: Arc::from([]),
        conflicts: false,
        unfinished: None,
        push: Some(PushTo {
            remote: "origin".into(),
            upstream: upstream.map(Into::into),
        }),
    }
}

fn review(staging: Staging, message: &str) -> Review {
    Review {
        review_id: ReviewId(1),
        project_id: ProjectId(0),
        target: Target::WorkingTree,
        load: Load::Ready,
        loaded: true,
        offline: None,
        files: Arc::from([]),
        commits: Arc::from([]),
        expanded: Arc::from([]),
        history: Target::WorkingTree,
        viewed: Arc::default(),
        drafts: Arc::default(),
        stored: Stored::Loaded,
        listing: Listing::Idle,
        open_file: None,
        staging: Arc::new(staging),
        part: Part::All,
        shown: Default::default(),
        diff_refs: None,
        mr: None,
        threads: Default::default(),
        load_id: JobId(1),
        message: SavedMessage {
            text: message.into(),
            parent: None,
        },
        past: Default::default(),
    }
}

fn main_review() -> Review {
    review(staging("main", Some("refs/remotes/origin/main")), "")
}

fn running(job: u64, change: Change) -> Work {
    Work::Running {
        job_id: JobId(job),
        change,
    }
}

fn failed(job: u64, text: &str, output: &str) -> Work {
    Work::Failed {
        job_id: JobId(job),
        text: text.into(),
        output: output.into(),
    }
}

// AC 34: the box names the branch a commit goes to.
// GIVEN S on main
// WHEN it is opened
// THEN the placeholder of "Commit message" is "Commit to main"
#[gpui_kit::test]
async fn the_field_names_the_branch(cx: &mut TestAppContext) {
    let sandbox = sandbox();
    let fixture = staging_repo();
    let shell = Shell::open(cx, &sandbox, fixture.path()).await;

    shell.until_field(cx);
    let placeholder = shell.read(cx, |window| {
        let field = window.find_by_label("Commit message");
        field.placeholder().map(str::to_string)
    });

    assert_eq!(placeholder.as_deref(), Some("Commit to main"));
}

// AC 34: a detached HEAD commits without a branch and pushes nothing.
// GIVEN a clone with an unpushed commit, a detached HEAD and a.txt staged
// WHEN it is opened
// THEN the placeholder is "Commit without a branch" and there is no Push
// WHEN "Detached" is typed and Commit is clicked
// THEN the status bar says "Committed without a branch"
// AND HEAD is the commit "Detached", still on no branch
#[gpui_kit::test]
async fn a_detached_head_commits_without_a_branch(cx: &mut TestAppContext) {
    let sandbox = sandbox();
    let (fixture, _origin) = remote_pair();
    let repo = fixture.path();
    unpushed_commit(&sandbox, repo);
    git(&sandbox, repo, &["checkout", "-q", "--detach"]);
    stage_a_change(&sandbox, repo);
    let shell = Shell::open(cx, &sandbox, repo).await;

    shell.until_field(cx);
    let (placeholder, push) = shell.read(cx, |window| {
        let field = window.find_by_label("Commit message");
        (
            field.placeholder().map(str::to_string),
            window.try_find("push").is_some(),
        )
    });
    assert_eq!(placeholder.as_deref(), Some("Commit without a branch"));
    assert!(!push);

    shell.write_message(cx, "Detached");
    click(cx, shell.window, "commit");
    shell.until_status(cx, "Committed without a branch");

    assert_eq!(
        git(&sandbox, repo, &["log", "-1", "--format=%s"]),
        "Detached"
    );
    assert_eq!(git(&sandbox, repo, &["branch", "--show-current"]), "");
}

// AC 34: with nothing staged there is only Push, and it says where to.
// GIVEN a clone on a new branch "topic2" with a.txt staged
// WHEN it is committed, which leaves a clean tree
// THEN the button is "Push to origin/topic2"
// AND there is no message field and no Commit
#[gpui_kit::test]
async fn a_new_branch_says_where_push_goes(cx: &mut TestAppContext) {
    let sandbox = sandbox();
    let (fixture, _origin) = remote_pair();
    let repo = fixture.path();
    git(&sandbox, repo, &["switch", "-q", "-c", "topic2"]);
    stage_a_change(&sandbox, repo);
    let shell = Shell::open(cx, &sandbox, repo).await;
    shell.write_message(cx, "On topic2");

    shell.dispatch(cx, Commit);
    shell.until(cx, "Push alone", |window, _| {
        field(window).is_none() && window.try_find("push").is_some()
    });

    let label = shell.read(cx, |window| button_label(window, "push"));
    assert_eq!(label.as_deref(), Some("Push to origin/topic2"));
    assert!(shell.read(cx, |window| window.try_find("commit").is_none()));
}

// AC 34: a branch that pushes to its own upstream needs no name on the button.
// GIVEN a clone on main, tracking origin/main, with a commit and an untracked file
// WHEN it is opened
// THEN the button is "Push", and there is no message field
#[gpui_kit::test]
async fn a_tracked_branch_has_a_plain_push(cx: &mut TestAppContext) {
    let sandbox = sandbox();
    let (fixture, _origin) = remote_pair();
    let repo = fixture.path();
    // the testkit pushes main without -u
    git(
        &sandbox,
        repo,
        &["branch", "-q", "--set-upstream-to=origin/main", "main"],
    );
    unpushed_commit(&sandbox, repo);
    // a clean repository opens on its branch review, which has no box
    fs::write(repo.join("c.txt"), "c\n").unwrap();
    let shell = Shell::open(cx, &sandbox, repo).await;

    shell.until(cx, "Push", |window, _| window.try_find("push").is_some());

    let label = shell.read(cx, |window| button_label(window, "push"));
    assert_eq!(label.as_deref(), Some("Push"));
    assert_eq!(shell.field(cx), None);
}

// AC 35: a typed message stays with its project.
// GIVEN S with "wip" typed, and a second repository with something staged
// WHEN the second is opened
// THEN its message field is empty
// WHEN the first is opened again
// THEN the field has "wip"
#[gpui_kit::test]
async fn the_message_survives_another_project(cx: &mut TestAppContext) {
    let sandbox = sandbox();
    let first = staging_repo();
    let second = staging_repo();
    let shell = Shell::open(cx, &sandbox, first.path()).await;
    shell.write_message(cx, "wip");

    shell.open_folder(cx, second.path());
    shell.until_field(cx);
    assert_eq!(shell.field(cx).as_deref(), Some(""));

    shell.open_folder(cx, first.path());
    shell.until_field(cx);
    assert_eq!(shell.field(cx).as_deref(), Some("wip"));
}

// AC 35: a typed message stays with its project when the field keeps the focus.
// GIVEN S with "wip" typed and the field still focused
// WHEN OpenFolder runs, as from its key, and a second repository is chosen
// AND the first is opened again
// THEN the field has "wip"
#[gpui_kit::test]
async fn the_message_survives_a_folder_opened_while_typing(cx: &mut TestAppContext) {
    let sandbox = sandbox();
    let first = staging_repo();
    let second = staging_repo();
    let shell = Shell::open(cx, &sandbox, first.path()).await;
    shell.write_message(cx, "wip");
    assert!(shell.field_focused(cx));

    shell.dispatch(cx, OpenFolder);
    cx.simulate_path_prompt_response(|_| Some(vec![second.path().to_path_buf()]));
    shell.loaded(cx, second.path());
    shell.until_field(cx);
    assert_eq!(shell.field(cx).as_deref(), Some(""));

    shell.open_folder(cx, first.path());
    shell.until_field(cx);
    assert_eq!(shell.field(cx).as_deref(), Some("wip"));
}

// AC 35: a typed message survives closing the window with the field focused.
// GIVEN S with "wip" typed and the field still focused
// WHEN the window is closed and a new core opens S
// THEN the field has "wip"
#[gpui_kit::test]
async fn the_message_survives_closing_the_window(cx: &mut TestAppContext) {
    let sandbox = sandbox();
    let fixture = staging_repo();
    let shell = Shell::open(cx, &sandbox, fixture.path()).await;
    shell.write_message(cx, "wip");
    assert!(shell.field_focused(cx));

    shell.close(cx, &sandbox);
    let shell = Shell::open(cx, &sandbox, fixture.path()).await;
    shell.until_field(cx);

    assert_eq!(shell.field(cx).as_deref(), Some("wip"));
}

// AC 35a: a late echo of the saved message doesn't replace newer typing.
// GIVEN a commit box with "ab" typed, saved when the diff is clicked
// WHEN the field is clicked again and "c" is typed
// AND then the state with "ab" arrives
// THEN the field has "abc"
#[gpui_kit::test]
async fn a_late_echo_keeps_newer_typing(cx: &mut TestAppContext) {
    let alone = Alone::open(cx, BOX_WIDTH).await;
    let project = project(Work::Idle);
    alone.show(cx, &project, &main_review());
    alone.click_field(cx);
    input(cx, alone.window, "ab");
    click(cx, alone.window, "diff");
    assert_eq!(*alone.saved.borrow(), ["ab"]);

    alone.click_field(cx);
    input(cx, alone.window, "c");
    let echo = review(staging("main", Some("refs/remotes/origin/main")), "ab");
    alone.show(cx, &project, &echo);

    assert_eq!(alone.text(cx), "abc");
}

// AC 35b: the message outlives the box.
// GIVEN S with "wip" typed
// WHEN everything is unstaged and the box is gone
// AND everything is staged again
// THEN the field has "wip"
#[gpui_kit::test]
async fn the_message_survives_unstaging_everything(cx: &mut TestAppContext) {
    let sandbox = sandbox();
    let fixture = staging_repo();
    let shell = Shell::open(cx, &sandbox, fixture.path()).await;
    shell.write_message(cx, "wip");

    shell.dispatch(cx, UnstageAll);
    shell.until(cx, "no field", |window, _| field(window).is_none());
    shell.loaded(cx, fixture.path());
    assert_eq!(
        git(
            &sandbox,
            fixture.path(),
            &["diff", "--cached", "--name-only"]
        ),
        ""
    );
    shell.dispatch(cx, StageAll);
    shell.until_field(cx);

    assert_eq!(shell.field(cx).as_deref(), Some("wip"));
}

// AC 36: the key action reaches the message from a closed sidebar on another tab.
// GIVEN a repository with a.txt edited and staged, the Explorer tab open and the sidebar closed
// WHEN WriteCommit is run
// THEN the message field has the focus, and typing "Fix" goes into it
#[gpui_kit::test]
async fn write_commit_opens_the_sidebar_at_the_message(cx: &mut TestAppContext) {
    let sandbox = sandbox();
    let fixture = clean_repo();
    stage_a_change(&sandbox, fixture.path());
    let shell = Shell::open(cx, &sandbox, fixture.path()).await;
    shell.until_field(cx);
    click(cx, shell.window, "sidebar-tab-explorer");
    keys(cx, shell.window, "secondary-b");
    settle(cx, shell.window);
    assert_eq!(shell.field(cx), None);

    shell.dispatch(cx, WriteCommit);

    assert!(shell.field_focused(cx));
    input(cx, shell.window, "Fix");
    settle(cx, shell.window);
    assert_eq!(shell.field(cx).as_deref(), Some("Fix"));
}

// AC 36: a commit from the palette and the field, and what is left after it.
// GIVEN a repository with a.txt edited and staged, c.txt untracked, the Staged view of a.txt
// WHEN "Write commit message" is chosen in the palette
// THEN the message field has the focus
// WHEN "Fix" is typed and Commit is run
// THEN the commit "Fix" exists, the status bar says "Committed to main"
// AND the message is "" and the part is All
// AND secondary-shift-p opens the palette
// AND once c.txt is staged, the field is empty
#[gpui_kit::test]
async fn a_commit_from_the_palette_and_the_box(cx: &mut TestAppContext) {
    let sandbox = sandbox();
    let fixture = clean_repo();
    let repo = fixture.path();
    stage_a_change(&sandbox, repo);
    fs::write(repo.join("c.txt"), "c\n").unwrap();
    let shell = Shell::open(cx, &sandbox, repo).await;
    shell.until_field(cx);
    click(cx, shell.window, "change-staged:a.txt");
    shell.loaded(cx, repo);
    assert_eq!(shell.message_and_part().1, Part::Staged);

    keys(cx, shell.window, "secondary-shift-p");
    input(cx, shell.window, "Write commit message");
    keys(cx, shell.window, "enter");

    assert!(shell.field_focused(cx));
    input(cx, shell.window, "Fix");
    shell.dispatch(cx, Commit);
    shell.until_status(cx, "Committed to main");
    shell.until(cx, "no field", |window, _| field(window).is_none());
    shell.loaded(cx, repo);

    assert_eq!(git(&sandbox, repo, &["log", "-1", "--format=%s"]), "Fix");
    assert_eq!(git(&sandbox, repo, &["status", "--porcelain"]), "?? c.txt");
    assert_eq!(shell.message_and_part(), ("".into(), Part::All));
    keys(cx, shell.window, "secondary-shift-p");
    assert!(shell.read(cx, |window| window.try_find("palette").is_some()));

    keys(cx, shell.window, "escape");
    shell.dispatch(cx, StageAll);
    shell.until_field(cx);
    assert_eq!(shell.field(cx).as_deref(), Some(""));
}

// AC 36a: after the box leaves the screen, keys don't end up in an open comment.
// GIVEN S with a comment open on f.txt holding "Why?"
// WHEN "Fix" is typed in the commit box and Commit is run
// AND then "n" is pressed
// THEN the comment still reads "Why?" and the cursor moved
#[gpui_kit::test]
async fn keys_after_a_commit_skip_the_open_comment(cx: &mut TestAppContext) {
    let sandbox = sandbox();
    let fixture = staging_repo();
    let repo = fixture.path();
    let shell = Shell::open(cx, &sandbox, repo).await;
    shell.open_comment(cx, "f.txt", "Why?");
    shell.write_message(cx, "Fix");

    shell.dispatch(cx, Commit);
    shell.until_status(cx, "Committed to main");
    shell.until(cx, "no field", |window, _| field(window).is_none());
    shell.loaded(cx, repo);
    assert_eq!(git(&sandbox, repo, &["log", "-1", "--format=%s"]), "Fix");
    let pane = shell.pane(cx);
    let before = cx.read(|cx| pane.read(cx).cursor().cloned());
    keys(cx, shell.window, "n");
    settle(cx, shell.window);

    assert_eq!(shell.composer(cx).0, "Why?");
    assert!(cx.read(|cx| pane.read(cx).cursor().cloned()) != before);
}

// AC 37: Esc leaves the box for the diff.
// GIVEN S with "wip" typed in the commit box
// WHEN escape is pressed
// THEN the diff has the focus and the text stays
#[gpui_kit::test]
async fn escape_in_the_box_goes_back_to_the_diff(cx: &mut TestAppContext) {
    let sandbox = sandbox();
    let fixture = staging_repo();
    let shell = Shell::open(cx, &sandbox, fixture.path()).await;
    shell.write_message(cx, "wip");

    keys(cx, shell.window, "escape");

    assert!(shell.diff_focused(cx));
    assert_eq!(shell.field(cx).as_deref(), Some("wip"));
}

// AC 37: single keys are text in the box.
// GIVEN S with "wip" typed in the commit box
// WHEN v and ? are typed
// THEN the field has "wipv?" and keeps the focus
// AND no palette or shortcut sheet opens
#[gpui_kit::test]
async fn single_keys_are_text_in_the_box(cx: &mut TestAppContext) {
    let sandbox = sandbox();
    let fixture = staging_repo();
    let shell = Shell::open(cx, &sandbox, fixture.path()).await;
    shell.write_message(cx, "wip");

    keys(cx, shell.window, "v ?");
    settle(cx, shell.window);

    assert_eq!(shell.field(cx).as_deref(), Some("wipv?"));
    assert!(shell.field_focused(cx));
    assert!(shell.read(cx, |window| window.try_find("palette").is_none()));
}

// AC 37: Esc in the box goes to the diff, not to the open comment.
// GIVEN S with a comment open on f.txt holding "Why?", and the focus in the commit box
// WHEN escape is pressed
// THEN the diff has the focus
// AND the comment is still open with "Why?"
#[gpui_kit::test]
async fn escape_in_the_box_passes_by_an_open_comment(cx: &mut TestAppContext) {
    let sandbox = sandbox();
    let fixture = staging_repo();
    let shell = Shell::open(cx, &sandbox, fixture.path()).await;
    shell.open_comment(cx, "f.txt", "Why?");
    shell.write_message(cx, "wip");

    keys(cx, shell.window, "escape");

    assert!(shell.diff_focused(cx));
    assert_eq!(shell.composer(cx), ("Why?".to_string(), false));
}

// AC 39: a slow write says what it may wait for, after 10 s.
// GIVEN a commit box with a commit running
// WHEN 9 s pass, the state arriving again on the way
// THEN there is no waiting line
// WHEN 2 s more pass
// THEN it says "Waiting for a hook or your signing key", tooltip "To stop it, end it outside rever"
// WHEN the commit ends and a push starts
// THEN the line is gone, and 9 s later still gone
// AND 2 s more later it says "Waiting for a hook or origin"
#[gpui_kit::test]
async fn a_slow_write_says_what_it_waits_for(cx: &mut TestAppContext) {
    let alone = Alone::open(cx, BOX_WIDTH).await;
    let committing = project(running(1, Change::Commit("x".into())));
    alone.show(cx, &committing, &main_review());

    alone.pass(cx, FIVE_SECONDS);
    alone.show(cx, &committing, &main_review());
    alone.pass(cx, NINE_SECONDS - FIVE_SECONDS);
    assert!(!alone.waiting(cx));
    alone.pass(cx, TWO_SECONDS);

    assert!(alone.read(cx, |window| {
        text_shown(window, "Waiting for a hook or your signing key").is_some()
    }));
    cx.update_window(alone.window, |_, window, cx| {
        window.hover("commit-waiting", cx)
    })
    .unwrap();
    alone.pass(cx, TOOLTIP_WAIT);
    assert!(alone.read(cx, |window| {
        text_shown(window, "To stop it, end it outside rever").is_some()
    }));

    let done = Work::Done {
        job_id: JobId(1),
        text: "Committed to main".into(),
    };
    alone.show(cx, &project(done), &main_review());
    assert!(!alone.waiting(cx));
    alone.show(cx, &project(running(2, Change::Push)), &main_review());
    alone.pass(cx, NINE_SECONDS);
    assert!(!alone.waiting(cx));
    alone.pass(cx, TWO_SECONDS);

    assert!(alone.read(cx, |window| {
        text_shown(window, "Waiting for a hook or origin").is_some()
    }));
}

// AC 39: a write that ends in time never gets the line.
// GIVEN a commit box with a commit running for 5 s
// WHEN it is done and 6 s more pass
// THEN there is no waiting line
#[gpui_kit::test]
async fn a_quick_write_gets_no_waiting_line(cx: &mut TestAppContext) {
    let alone = Alone::open(cx, BOX_WIDTH).await;
    alone.show(
        cx,
        &project(running(1, Change::Commit("x".into()))),
        &main_review(),
    );
    alone.pass(cx, FIVE_SECONDS);

    let done = Work::Done {
        job_id: JobId(1),
        text: "Committed to main".into(),
    };
    alone.show(cx, &project(done), &main_review());
    alone.pass(cx, SIX_SECONDS);

    assert!(!alone.waiting(cx));
}

// AC 39a: a failure shows its text and the end of the output, at most 8 lines of it.
// GIVEN a commit box, and "Commit failed" with 1 line, then 2 lines of output, to measure a line
// WHEN "Commit failed" has 60 lines of output
// THEN the text is in the box, above Commit
// AND "commit-output" is at most 8 lines high and shows line 60, with line 1 scrolled away
// AND scrolling up brings line 1 into it
#[gpui_kit::test]
async fn a_failure_shows_the_end_of_its_output(cx: &mut TestAppContext) {
    let alone = Alone::open(cx, BOX_WIDTH).await;
    let height = |job, output: &str, cx: &mut TestAppContext| {
        alone.show(
            cx,
            &project(failed(job, "Commit failed", output)),
            &main_review(),
        );
        alone.frames(cx);
        f32::from(alone.bounds(cx, "commit-output").size.height)
    };
    let one = height(1, "line 1", cx);
    let two = height(2, "line 1\nline 2", cx);
    let output: Vec<String> = (1..=OUTPUT_LINES).map(|n| format!("line {n}")).collect();

    let all = height(3, &output.join("\n"), cx);

    let line = two - one;
    assert!(line > 0.);
    assert!(all > two, "{all} px for 60 lines");
    assert!(
        all <= one - line + OUTPUT_HIGH * line + TOLERANCE,
        "{all} px, a line is {line} px"
    );
    let commit = alone.bounds(cx, "commit");
    let text = alone.read(cx, |window| {
        texts_in(window, "commit-box")
            .into_iter()
            .find(|shown| shown.visible() && shown.text() == "Commit failed")
    });
    assert!(text.expect("the text in the box").bounds().bottom() <= commit.top());

    let area = alone.bounds(cx, "commit-output");
    let line_of = |wanted: &str, window: &Window| {
        texts_in(window, "commit-output")
            .into_iter()
            .find(|shown| shown.text().lines().any(|line| line == wanted))
            .unwrap_or_else(|| panic!("{wanted} is not in the output"))
    };
    let (first, last) = alone.read(cx, |window| {
        (line_of("line 1", window), line_of("line 60", window))
    });
    assert!(last.visible());
    assert!(last.bounds().bottom() <= area.bottom() + px(TOLERANCE));
    assert!(first.bounds().top() < area.top() - px(line));

    cx.update_window(alone.window, |_, window, cx| {
        let up = ScrollDelta::Pixels(point(px(0.), px(SCROLL_UP)));
        window.scroll("commit-output", up, cx);
    })
    .unwrap();
    alone.frames(cx);
    let first = alone.read(cx, |window| line_of("line 1", window));
    assert!(first.visible());
    assert!(first.bounds().top() >= area.top() - px(TOLERANCE));
}

// AC 39a: a bidi character in a failure isn't drawn.
// GIVEN a commit box
// WHEN the failure's text and its 60 lines of output hold U+202E
// THEN the text and the last line are drawn without it
// AND no text on screen has it
#[gpui_kit::test]
async fn a_failure_draws_no_bidi_character(cx: &mut TestAppContext) {
    let alone = Alone::open(cx, BOX_WIDTH).await;
    let mut output: Vec<String> = (1..OUTPUT_LINES).map(|n| format!("line {n}")).collect();
    output.push("ab\u{202E}cd".into());
    let work = failed(1, "Commit fai\u{202E}led", &output.join("\n"));

    alone.show(cx, &project(work), &main_review());
    alone.frames(cx);

    alone.read(cx, |window| {
        let shown = texts(window);
        assert!(shown.iter().any(|text| text.text() == "Commit failed"));
        assert!(
            texts_in(window, "commit-output")
                .iter()
                .any(|text| text.text().lines().any(|line| line == "abcd"))
        );
        assert!(!shown.iter().any(|text| text.text().contains('\u{202E}')));
    });
}

// AC 39b: a running write shows in the status bar on every tab, and then how it failed.
// GIVEN a clone with an unpushed commit and a.txt staged, "wip" typed, the History tab open
// WHEN a commit waits
// THEN the status bar says "Committing…"
// WHEN it fails
// THEN the status bar says "Commit failed"
// WHEN a push waits
// THEN the status bar says "Pushing…"
#[gpui_kit::test]
async fn the_status_bar_follows_a_write(cx: &mut TestAppContext) {
    let sandbox = sandbox();
    let (fixture, _origin) = remote_pair();
    let repo = fixture.path();
    unpushed_commit(&sandbox, repo);
    stage_a_change(&sandbox, repo);
    let commit = hold(&sandbox, "commit");
    let push = hold(&sandbox, "push");
    let shell = Shell::open(cx, &sandbox, repo).await;
    shell.write_message(cx, "wip");
    click(cx, shell.window, "sidebar-tab-history");
    let in_status_bar = |text: &str, window: &Window| {
        text_shown(window, text).is_some_and(|bounds| {
            bounds.center().y > window.viewport_size().height - px(STATUS_BAR)
        })
    };

    shell.dispatch(cx, Commit);
    shell.until(cx, "Committing…", |window, _| {
        in_status_bar("Committing…", window)
    });
    fs::write(commit, "").unwrap();
    shell.until_status(cx, "Commit failed");
    shell.loaded(cx, repo);
    assert!(shell.read(cx, |window| text_shown(window, "Committing…").is_none()));

    shell.dispatch(cx, rever::workspace::Push);
    shell.until(cx, "Pushing…", |window, _| {
        in_status_bar("Pushing…", window)
    });
    fs::write(push, "").unwrap();
    shell.until_status(cx, "Push failed");
}

// AC 39c: the two buttons fit the narrowest sidebar.
// GIVEN a commit box 180 px wide, something staged, a branch of 60 "b" without an upstream
// THEN Commit and Push don't overlap and end inside "commit-box"
#[gpui_kit::test]
async fn a_long_branch_fits_the_narrow_box(cx: &mut TestAppContext) {
    let alone = Alone::open(cx, NARROW_WIDTH).await;
    let branch = "b".repeat(BRANCH_LETTERS);

    alone.show(
        cx,
        &project(Work::Idle),
        &review(staging(&branch, None), ""),
    );

    let area = alone.bounds(cx, "commit-box");
    let commit = alone.bounds(cx, "commit");
    let push = alone.bounds(cx, "push");
    assert_eq!(
        alone.read(cx, |window| button_label(window, "push")),
        Some(format!("Push to origin/{branch}"))
    );
    assert!(area.size.width <= px(NARROW_WIDTH));
    assert!(commit.size.width > px(0.) && push.size.width > px(0.));
    assert!(commit.left() >= area.left());
    assert!(commit.right() <= push.left(), "{commit:?} {push:?}");
    assert!(push.right() <= area.right(), "{push:?} {area:?}");
}

// AC 36b
// GIVEN two repositories with something staged, the second opened last, and the first picked again
// WHEN the message field has the focus and the second is picked in the project picker
// THEN the diff has the focus
// AND the same from the second back to the first, and "v" is not typed into the message
#[gpui_kit::test]
async fn a_picked_project_takes_the_focus_from_the_message(cx: &mut TestAppContext) {
    let sandbox = sandbox();
    let first = staging_repo();
    let second = staging_repo();
    let shell = Shell::open(cx, &sandbox, first.path()).await;
    shell.open_folder(cx, second.path());
    shell.pick_project(cx, first.path());

    for repo in [second.path(), first.path()] {
        shell.until_field(cx);
        shell.click_field(cx);
        assert!(shell.field_focused(cx));

        shell.pick_project(cx, repo);

        assert!(shell.diff_focused(cx));
    }
    shell.until_field(cx);
    keys(cx, shell.window, "v");
    settle(cx, shell.window);
    assert_eq!(shell.field(cx).as_deref(), Some(""));
}

// AC 39d
// GIVEN a commit box
// WHEN a failure has 60 lines of output
// THEN a scrollbar covers "commit-output"
// WHEN the output is "a" and then "a" with a line break
// THEN both are as high
#[gpui_kit::test]
async fn the_output_has_a_scrollbar_and_no_empty_last_line(cx: &mut TestAppContext) {
    let alone = Alone::open(cx, BOX_WIDTH).await;
    let height = |job, output: &str, cx: &mut TestAppContext| {
        alone.show(
            cx,
            &project(failed(job, "Commit failed", output)),
            &main_review(),
        );
        alone.frames(cx);
        alone.bounds(cx, "commit-output").size.height
    };
    let output: Vec<String> = (1..=OUTPUT_LINES).map(|n| format!("line {n}")).collect();

    height(1, &output.join("\n"), cx);
    let area = alone.bounds(cx, "commit-output");
    let scrollbar =
        VisualTestContext::from_window(alone.window, cx).debug_bounds("scrollbar-overlay");
    assert_eq!(scrollbar, Some(area));

    let one = height(2, "a", cx);
    assert_eq!(height(3, "a\n", cx), one);
}

// AC 39e
// GIVEN the smallest window, a message of 10 lines, and a push that another clone's commit refuses
// after a pre-push hook printed 60 lines
// THEN "Commit" and "Push" lie in the window above the status bar
// AND "commit-output" is lower than its 8 lines
#[gpui_kit::test]
async fn the_buttons_stay_on_screen_in_the_smallest_window(cx: &mut TestAppContext) {
    let sandbox = sandbox();
    let (fixture, origin) = remote_pair();
    let repo = fixture.path();
    let other = sandbox.path().join("other");
    let url = origin.to_str().unwrap();
    git(
        &sandbox,
        repo,
        &["clone", "-q", url, other.to_str().unwrap()],
    );
    git(&sandbox, &other, &["config", "user.name", "Other"]);
    git(
        &sandbox,
        &other,
        &["config", "user.email", "other@example.com"],
    );
    unpushed_commit(&sandbox, &other);
    git(&sandbox, &other, &["push", "-q", "origin", "main"]);
    unpushed_commit(&sandbox, repo);
    stage_a_change(&sandbox, repo);
    fs::create_dir_all(repo.join(".git/hooks")).unwrap();
    script(
        &repo.join(".git/hooks/pre-push"),
        "n=0\nwhile [ $n -lt 60 ]; do n=$((n+1)); echo line $n; done",
    );
    let shell = Shell::open(cx, &sandbox, repo).await;
    cx.simulate_window_resize(shell.window, size(px(800.), px(500.)));
    settle(cx, shell.window);
    let message: Vec<String> = (1..=10).map(|n| format!("line {n}")).collect();
    shell.write_message(cx, &message.join("\n"));

    shell.dispatch(cx, rever::workspace::Push);
    shell.until(cx, "the output", |window, _| {
        window.try_find("commit-output").is_some()
    });
    cx.update_window(shell.window, |_, window, cx| {
        for _ in 0..FRAMES {
            window.simulate_next_frame(cx);
            window.render_frame(cx);
        }
    })
    .unwrap();

    shell.read(cx, |window| {
        let floor = window.viewport_size().height - px(STATUS_BAR);
        for id in ["commit", "push"] {
            let button = window.find(id).bounds();
            assert!(button.size.height > px(0.), "{id} {button:?}");
            assert!(button.bottom() <= floor, "{id} {button:?} {floor:?}");
        }
        let output = window.find("commit-output").bounds();
        assert!(output.bottom() <= window.find("commit").bounds().top());
        assert!(output.size.height < px(OUTPUT_AT_800), "{output:?}");
    });
}

// AC 71
// GIVEN S with the focus in the diff
// WHEN ctrl-k c is pressed
// THEN the commit message has the focus
// WHEN escape and then ? are pressed
// THEN the sheet's row "Write commit message" has "Ctrl+K C"
#[gpui_kit::test]
async fn ctrl_k_c_reaches_the_message(cx: &mut TestAppContext) {
    let sandbox = sandbox();
    let fixture = staging_repo();
    let shell = Shell::open(cx, &sandbox, fixture.path()).await;
    shell.until_field(cx);
    shell.focus_diff(cx);
    assert!(!shell.field_focused(cx));

    keys(cx, shell.window, "secondary-k c");
    settle(cx, shell.window);

    assert!(shell.field_focused(cx));
    keys(cx, shell.window, "escape");
    if cfg!(target_os = "linux") {
        let row = shell.sheet_row_texts(cx, "Write commit message");
        assert!(row.iter().any(|text| text == "Ctrl+K C"), "{row:?}");
    }
}

// AC 71a
// GIVEN a clean repository with a.txt edited, nothing staged, the Explorer shown
// WHEN ctrl-k c is pressed
// THEN the status bar says "Nothing is staged"
// AND the Explorer is still shown
#[gpui_kit::test]
async fn ctrl_k_c_with_nothing_staged_says_so(cx: &mut TestAppContext) {
    let sandbox = sandbox();
    let fixture = clean_repo();
    fs::write(fixture.path().join("a.txt"), "edited\n").unwrap();
    let shell = Shell::open(cx, &sandbox, fixture.path()).await;
    click(cx, shell.window, "sidebar-tab-explorer");
    shell.focus_diff(cx);

    keys(cx, shell.window, "secondary-k c");

    shell.until_status(cx, "Nothing is staged");
    assert!(shell.read(cx, |window| window.try_find("entry-a.txt").is_some()));
}

// AC 72
// GIVEN a repository with a.txt edited and staged
// WHEN ? is pressed
// THEN the sheet's row "Commit" has "Ctrl+Enter"
// WHEN "Fix" is typed in the commit box
// THEN Commit's tooltip ends "(Ctrl+Enter)"
// WHEN ctrl-enter is pressed
// THEN the commit "Fix" exists
#[gpui_kit::test]
async fn ctrl_enter_in_the_box_commits(cx: &mut TestAppContext) {
    let sandbox = sandbox();
    let fixture = clean_repo();
    let repo = fixture.path();
    stage_a_change(&sandbox, repo);
    let shell = Shell::open(cx, &sandbox, repo).await;
    shell.until_field(cx);
    shell.focus_diff(cx);
    if cfg!(target_os = "linux") {
        let row = shell.sheet_row_texts(cx, "Commit");
        assert!(row.iter().any(|text| text == "Ctrl+Enter"), "{row:?}");
    }

    shell.write_message(cx, "Fix");
    let tip = shell.read(cx, |window| {
        window.find("commit").description().map(str::to_string)
    });
    if cfg!(target_os = "linux") {
        let tip = tip.unwrap_or_default();
        assert!(tip.ends_with("(Ctrl+Enter)"), "{tip:?}");
    }

    keys(cx, shell.window, "secondary-enter");
    shell.until_status(cx, "Committed to main");

    assert_eq!(git(&sandbox, repo, &["log", "-1", "--format=%B"]), "Fix");
}
