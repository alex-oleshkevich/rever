#![allow(clippy::disallowed_methods)]

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rever::targets::{
    folder_argument, option_answer, project_sections, split_name, start_source, target_items,
    target_label,
};
use rever_core::{
    Branch, Project, ProjectId, ProjectLoad, Repo, Source, State, Target, target_choices,
};
use rever_ui::PickerItem;

const FULL_SHA_HEAD: &str = "f02df8afc71b4dd4e9fad676cb0f75abf11ee7b7";
const FULL_SHA_FROM: &str = "22bd04fe6376001700c65dd5756d9df8bc2f8e6e";

fn repo() -> Arc<Repo> {
    Arc::new(Repo {
        path: Path::new("/r").into(),
        name: "~/r".into(),
        head: Some("refs/heads/feature".into()),
        dirty: true,
        base: Some("refs/remotes/origin/main".into()),
        remotes: Default::default(),
        branches: [
            Branch {
                refname: "refs/heads/main".into(),
                name: "main".into(),
            },
            Branch {
                refname: "refs/heads/feature".into(),
                name: "feature".into(),
            },
        ]
        .into(),
    })
}

fn action(label: &'static str) -> PickerItem {
    PickerItem {
        label: label.into(),
        detail: None,
        current: false,
    }
}

// GIVEN the five target kinds
// WHEN target_label is called on each
// THEN WorkingTree is "Uncommitted changes"
// AND Branch with head "refs/heads/feature" is "feature"
// AND Branch with head "refs/remotes/origin/only-remote" is "origin/only-remote"
// AND Commit f02df8afc71b4dd4e9fad676cb0f75abf11ee7b7 is "f02df8a"
// AND Range 22bd04fe6376001700c65dd5756d9df8bc2f8e6e to f02df8afc71b4dd4e9fad676cb0f75abf11ee7b7 is "22bd04f..f02df8a"
#[test]
fn target_label_table() {
    let base: Arc<str> = "refs/remotes/origin/main".into();

    assert_eq!(target_label(&Target::WorkingTree), "Uncommitted changes");
    assert_eq!(
        target_label(&Target::Branch {
            base: base.clone(),
            head: "refs/heads/feature".into(),
        }),
        "feature"
    );
    assert_eq!(
        target_label(&Target::Branch {
            base,
            head: "refs/remotes/origin/only-remote".into(),
        }),
        "origin/only-remote"
    );
    assert_eq!(
        target_label(&Target::Commit {
            sha: FULL_SHA_HEAD.into(),
        }),
        "f02df8a"
    );
    assert_eq!(
        target_label(&Target::Range {
            from: FULL_SHA_FROM.into(),
            to: FULL_SHA_HEAD.into(),
        }),
        "22bd04f..f02df8a"
    );
}

// GIVEN a state with one Ready project named "~/r" that is the active project
// WHEN project_sections is called
// THEN the first section holds the item "~/r" with detail "local", current
// AND the second section holds "Open folder…" and "Add ssh remote…", each without detail and not current
// WHEN the state has no projects
// THEN the first section is empty
// Superseded 2026-12-23 (E27, Changed): the item is "r" with detail "~", current
#[test]
fn project_sections_list_projects_then_actions() {
    let mut state = State::default();
    state.projects = vec![Project {
        project_id: ProjectId(0),
        source: Source::Local {
            path: PathBuf::from("/r"),
        },
        name: "~/r".into(),
        load: ProjectLoad::Ready(repo()),
        opened: true,
        work: Default::default(),
    }]
    .into();
    state.active_project_id = Some(ProjectId(0));
    let actions = vec![action("Open folder…"), action("Add ssh remote…")];

    assert_eq!(
        project_sections(&state),
        vec![
            vec![PickerItem {
                label: "r".into(),
                detail: Some("~".into()),
                current: true,
            }],
            actions.clone(),
        ]
    );
    assert_eq!(
        project_sections(&State::default()),
        vec![Vec::new(), actions]
    );
}

// GIVEN a dirty repo on feature with base origin/main and branches main and feature
// AND the current target is WorkingTree
// WHEN target_items is called on its target_choices
// THEN the labels are "Uncommitted changes", "main", "feature"
// AND current is true, false, false
// AND no item has a detail
#[test]
fn target_items_mark_current() {
    let items = target_items(&target_choices(&repo()), &Target::WorkingTree);

    let labels: Vec<&str> = items.iter().map(|item| item.label.as_ref()).collect();
    assert_eq!(labels, ["Uncommitted changes", "main", "feature"]);
    let current: Vec<bool> = items.iter().map(|item| item.current).collect();
    assert_eq!(current, [true, false, false]);
    assert!(items.iter().all(|item| item.detail.is_none()));
}

// GIVEN no argument
// WHEN folder_argument is called
// THEN it is None
// GIVEN the relative argument "var/fx"
// THEN it is the current directory joined with "var/fx"
// GIVEN on unix the absolute argument "/tmp/x"
// THEN it is "/tmp/x"
#[test]
fn folder_argument_is_absolute() {
    assert_eq!(folder_argument(None), None);
    assert_eq!(
        folder_argument(Some("var/fx".into())),
        Some(std::env::current_dir().unwrap().join("var/fx"))
    );
    #[cfg(unix)]
    assert_eq!(
        folder_argument(Some("/tmp/x".into())),
        Some(PathBuf::from("/tmp/x"))
    );
}

// GIVEN a branch target whose head is "refs/heads/a", U+202E, "b", ESC, "c"
// WHEN target_label is called
// THEN it is "abc"
// GIVEN a branch target whose head is "refs/heads/", U+2066, "x", U+2069, U+0007, "y"
// THEN its label is "xy"
// GIVEN an active project named "p", U+202A, "q", U+0000, "r"
// WHEN project_sections is called
// THEN the project item's label is "pqr"
#[test]
fn labels_drop_control_and_bidi_characters() {
    let branch = |head: String| Target::Branch {
        base: "refs/remotes/origin/main".into(),
        head: head.into(),
    };

    assert_eq!(
        target_label(&branch(format!("refs/heads/a{}b{}c", '\u{202E}', '\u{1b}'))),
        "abc"
    );
    assert_eq!(
        target_label(&branch(format!(
            "refs/heads/{}x{}{}y",
            '\u{2066}', '\u{2069}', '\u{7}'
        ))),
        "xy"
    );

    let mut state = State::default();
    state.projects = vec![Project {
        project_id: ProjectId(0),
        source: Source::Local {
            path: PathBuf::from("/r"),
        },
        name: format!("p{}q{}r", '\u{202A}', '\u{0}').into(),
        load: ProjectLoad::Ready(repo()),
        opened: true,
        work: Default::default(),
    }]
    .into();
    state.active_project_id = Some(ProjectId(0));

    assert_eq!(project_sections(&state)[0][0].label, "pqr");
}

fn remembered(path: &str) -> Project {
    Project {
        project_id: ProjectId(0),
        source: Source::Local {
            path: PathBuf::from(path),
        },
        name: format!("~{path}").into(),
        load: ProjectLoad::NotOpened,
        opened: true,
        work: Default::default(),
    }
}

// AC 15
// GIVEN the projects /a and /b, latest first
// WHEN start_source is called with no argument
// THEN the source is /a
// GIVEN the argument /tmp/x on unix
// WHEN start_source is called with it
// THEN the source is /tmp/x
// GIVEN no argument and no projects
// WHEN start_source is called
// THEN there is no source
#[test]
fn start_source_opens_the_latest_project() {
    let mut state = State::default();
    state.projects = vec![remembered("/a"), remembered("/b")].into();

    assert_eq!(
        start_source(None, &state),
        Some(Source::Local {
            path: PathBuf::from("/a"),
        })
    );
    #[cfg(unix)]
    assert_eq!(
        start_source(Some("/tmp/x".into()), &state),
        Some(Source::Local {
            path: PathBuf::from("/tmp/x"),
        })
    );
    assert_eq!(start_source(None, &State::default()), None);
}

// AC 18
// GIVEN the names "~/src/api", "~", "/" and "devbox:~/work/api"
// WHEN split_name is called on each
// THEN the results are ("api", "~/src"), ("~", ""), ("/", "") and ("api", "devbox:~/work")
#[test]
fn split_name_puts_the_last_folder_first() {
    assert_eq!(split_name("~/src/api"), ("api", "~/src"));
    assert_eq!(split_name("~"), ("~", ""));
    assert_eq!(split_name("/"), ("/", ""));
    assert_eq!(split_name("devbox:~/work/api"), ("api", "devbox:~/work"));
    #[cfg(windows)]
    assert_eq!(split_name(r"~\src\api"), ("api", r"~\src"));
}

// AC 45
// GIVEN the arguments none, "/tmp", "--help", "-h", "--version" and "--nope"
// WHEN option_answer is called on each
// THEN the answers are None, None, (0, "Usage: rever [folder]"), (0, "Usage: rever [folder]"), (0, "rever 0.0.0") and (2, "rever: unknown option --nope\nUsage: rever [folder]")
#[test]
fn option_answer_handles_help_version_and_unknown_options() {
    assert_eq!(option_answer(None), None);
    assert_eq!(option_answer(Some(OsStr::new("/tmp"))), None);
    assert_eq!(
        option_answer(Some(OsStr::new("--help"))),
        Some((0, "Usage: rever [folder]".to_string()))
    );
    assert_eq!(
        option_answer(Some(OsStr::new("-h"))),
        Some((0, "Usage: rever [folder]".to_string()))
    );
    assert_eq!(
        option_answer(Some(OsStr::new("--version"))),
        Some((0, "rever 0.0.0".to_string()))
    );
    assert_eq!(
        option_answer(Some(OsStr::new("--nope"))),
        Some((
            2,
            "rever: unknown option --nope\nUsage: rever [folder]".to_string()
        ))
    );
}

// the picker and the buttons of a project on a server, in a real window over the fake ssh
#[cfg(unix)]
#[allow(clippy::disallowed_methods, clippy::disallowed_types)]
mod server {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::rc::Rc;
    use std::sync::Arc;
    use std::time::Duration;

    use gpui_kit::test::{TestAppContextExt, TestEventExt, TestQueryExt, TestWindowExt};
    use gpui_kit::{
        AnyWindowHandle, AppContext as _, ElementId, Entity, MouseButton, Pixels, Point, Role,
        TestAppContext, px, size,
    };
    use rever::targets::{project_sections, split_name};
    use rever::workspace::{StageAll, UnstageAll, Workspace, apply_settings, bind_keys};
    use rever_core::{
        Core, CoreConfig, FileLoad, Load, Part, ProjectLoad, Review, Settings, Source, SshConfig,
        State, Target, UiMsg,
    };
    use rever_testkit::{
        FakeGitLab, FakeSsh, build_clean_repo, build_mr_origin, build_staging_repo, fake_editor,
        fake_ssh, own_git,
    };
    use rever_ui::{Metrics, PickerItem};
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
    const WAIT: Duration = Duration::from_secs(60);
    const HEADER_OFFSET: f32 = 100.;
    const TOKEN: &str = "glpat-e19secret";
    struct Sandbox {
        _dir: TempDir,
        ssh: FakeSsh,
        root: PathBuf,
        config: Option<CoreConfig>,
    }

    fn sandbox(cx: &mut TestAppContext, local_git: bool) -> Sandbox {
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            rever_ui::init(METRICS, cx);
            apply_settings(&Settings::default(), cx);
            bind_keys(cx);
        });

        let dir = TempDir::new().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let ssh = fake_ssh(&root.join("bin"), &root.join("server"));
        if local_git {
            own_git(&root.join("bin"));
        }
        let config = CoreConfig {
            config_dir: root.join("config"),
            state_dir: root.join("state"),
            search_path: Some(root.join("bin").into()),
            home_dir: None,
            visual: None,
            editor: None,
            keyring: None,
            ssh: SshConfig {
                gather: Duration::from_millis(50),
                ..SshConfig::default()
            },
        };
        std::fs::create_dir_all(&config.config_dir).unwrap();
        Sandbox {
            _dir: dir,
            ssh,
            root,
            config: Some(config),
        }
    }

    async fn window(cx: &mut TestAppContext, core: Core) -> (AnyWindowHandle, Entity<Workspace>) {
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
        (window, workspace)
    }

    fn settle(cx: &mut TestAppContext, window: AnyWindowHandle) {
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            window.simulate_next_frame(cx);
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();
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

    fn right_click(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) {
        let at = center(cx, window, id);
        pointer_click(cx, window, at, MouseButton::Right);
    }

    fn click(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) {
        let at = center(cx, window, id);
        pointer_click(cx, window, at, MouseButton::Left);
    }

    fn center(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) -> Point<Pixels> {
        cx.update_window(window, |_, window, _| window.find(id).bounds().center())
            .unwrap()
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
        settle(cx, window);
    }

    fn keys(cx: &mut TestAppContext, window: AnyWindowHandle, keys: &str) {
        cx.simulate_keystrokes(window, keys);
        settle(cx, window);
    }

    async fn until_id(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) {
        cx.wait_for(window, WAIT, move |window, _| window.try_find(id).is_some())
            .await;
        settle(cx, window);
    }

    async fn until_diff(
        cx: &mut TestAppContext,
        window: AnyWindowHandle,
        workspace: &Entity<Workspace>,
        path: &'static str,
    ) {
        let workspace = workspace.clone();
        cx.wait_for(window, WAIT, move |_, cx| {
            let pane = workspace.read(cx).review_pane().read(cx);
            pane.is_ready() && pane.active_file().is_some_and(|active| &**active == path)
        })
        .await;
        settle(cx, window);
    }

    // a line of the diff's file at `path`, which is one of `files`
    fn line_at(
        cx: &mut TestAppContext,
        window: AnyWindowHandle,
        files: usize,
        path: &str,
        label: &str,
    ) -> Point<Pixels> {
        cx.update_window(window, |_, window, _| {
            let header = window.find(format!("header-{path}"));
            let index = (0..files)
                .find(|&index| {
                    ["diff-file", "diff-pinned-header"]
                        .into_iter()
                        .any(|part| header.path().contains(&ElementId::from((part, index))))
                })
                .expect("the file's header carries its index");
            window
                .within(ElementId::from(("diff-file", index)))
                .find_by_label(label)
                .bounds()
                .center()
        })
        .unwrap()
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

    fn palette_labels(
        cx: &mut TestAppContext,
        window: AnyWindowHandle,
        query: &str,
    ) -> Vec<String> {
        keys(cx, window, "secondary-shift-p");
        cx.update_window(window, |_, window, cx| window.input(query, cx))
            .unwrap();
        settle(cx, window);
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
        keys(cx, window, "escape");
        labels
    }

    // the menu holds every one of `entries`; it closes again
    fn assert_menu_holds(cx: &mut TestAppContext, window: AnyWindowHandle, entries: &[&str]) {
        for entry in entries {
            assert!(has_label(cx, window, entry), "no {entry:?} in the menu");
        }
        keys(cx, window, "escape");
    }

    // `kept` proves that the menu is open; it closes again
    fn assert_editor_in_menu(cx: &mut TestAppContext, window: AnyWindowHandle, kept: &str) {
        assert!(has_label(cx, window, kept), "no menu with {kept:?}");
        assert!(has_label(cx, window, "Open in editor"), "next to {kept:?}");
        keys(cx, window, "escape");
    }

    // the editor's key starts zed with the ssh address of `file`, at some line
    async fn assert_key_opens(
        cx: &mut TestAppContext,
        window: AnyWindowHandle,
        sandbox: &Sandbox,
        file: &Path,
    ) {
        let written = sandbox.root.join("editor.txt");
        std::fs::remove_file(&written).ok();
        keys(cx, window, "secondary-o");
        let start = format!("zed\nssh://devbox{}:", file.display());
        cx.wait_for(window, WAIT, move |_, _| {
            std::fs::read_to_string(&written)
                .is_ok_and(|text| text.starts_with(&start) && text.ends_with('\n'))
        })
        .await;
    }

    // git on the server's repository, past what rever and the fake server log
    fn tool_git(root: &Path, repo: &Path, args: &[&str]) -> String {
        let output = Command::new(root.join("tools/git"))
            .current_dir(repo)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim_end().into()
    }

    type Read = Rc<dyn Fn() -> Arc<State>>;

    async fn until_review(
        cx: &mut TestAppContext,
        window: AnyWindowHandle,
        state: &Read,
        holds: impl Fn(&Review) -> bool + 'static,
    ) {
        let state = state.clone();
        cx.wait_for(window, WAIT, move |_, _| {
            state()
                .reviews
                .values()
                .any(|review| review.load == Load::Ready && holds(review))
        })
        .await;
        settle(cx, window);
    }

    fn staged(review: &Review, path: &str) -> bool {
        review
            .staging
            .staged
            .iter()
            .any(|entry| &*entry.path == path)
    }

    fn unstaged(review: &Review, path: &str) -> bool {
        review
            .staging
            .unstaged
            .iter()
            .any(|entry| &*entry.path == path)
    }

    // an ssh project on a repository with staged and unstaged files and a remote
    async fn server_project(
        cx: &mut TestAppContext,
    ) -> (Sandbox, PathBuf, AnyWindowHandle, Entity<Workspace>, Read) {
        let mut sandbox = sandbox(cx, true);
        own_git(&sandbox.root.join("tools"));
        let repo = sandbox.ssh.home().join("work/api");
        build_staging_repo(&repo);
        let editor = sandbox.root.join("editor.txt");
        fake_editor(&sandbox.root.join("bin"), "zed", &editor, 0);
        let origin = sandbox.root.join("origin.git");
        let origin = origin.to_str().unwrap();
        tool_git(&sandbox.root, &repo, &["init", "-q", "--bare", origin]);
        tool_git(&sandbox.root, &repo, &["remote", "add", "origin", origin]);

        let core = Core::start(sandbox.config.take().unwrap()).unwrap();
        core.send(UiMsg::OpenProject(Source::Ssh {
            host: "devbox".into(),
            path: repo.to_str().unwrap().into(),
        }));
        let receiver = core.state();
        let state: Read = Rc::new(move || receiver.borrow().clone());
        let (window, workspace) = window(cx, core).await;
        let ready = workspace.clone();
        cx.wait_for(window, WAIT, move |_, cx| {
            ready.read(cx).review_pane().read(cx).is_ready()
        })
        .await;
        settle(cx, window);
        (sandbox, repo, window, workspace, state)
    }

    // the Unstaged view with f.txt, and how many files it has
    async fn show_unstaged_f(
        cx: &mut TestAppContext,
        window: AnyWindowHandle,
        workspace: &Entity<Workspace>,
        state: &Read,
    ) -> usize {
        click(cx, window, "change-unstaged:f.txt");
        until_review(cx, window, state, |review| review.part == Part::Unstaged).await;
        until_diff(cx, window, workspace, "f.txt").await;
        state().reviews.values().next().unwrap().files.len()
    }

    // E19 AC 20: a remote typed in the project picker.
    // GIVEN a repository at ~/work/api on devbox
    // WHEN devbox:~/work/api is typed in the project picker and Enter is pressed
    // THEN the project opens
    // AND its row has the label api and the detail devbox:~/work
    #[gpui_kit::test]
    async fn a_typed_remote_opens_from_the_project_picker(cx: &mut TestAppContext) {
        let mut sandbox = sandbox(cx, true);
        build_clean_repo(&sandbox.ssh.home().join("work/api"));
        let core = Core::start(sandbox.config.take().unwrap()).unwrap();
        let state = core.state();
        let (window, _) = window(cx, core).await;

        cx.update_window(window, |_, window, cx| window.click("project-picker", cx))
            .unwrap();
        settle(cx, window);
        cx.update_window(window, |_, window, cx| {
            window.input("devbox:~/work/api", cx)
        })
        .unwrap();
        settle(cx, window);
        let offered = cx
            .update_window(window, |_, window, _| {
                window
                    .find_all_by_role(Role::ListBoxOption)
                    .iter()
                    .any(|row| row.label() == Some("Open devbox:~/work/api"))
            })
            .unwrap();
        assert!(offered);
        cx.update_window(window, |_, window, cx| window.press("enter", cx))
            .unwrap();
        settle(cx, window);

        let seen = state.clone();
        cx.wait_for(window, WAIT, move |_, _| {
            seen.borrow()
                .projects
                .iter()
                .any(|project| matches!(project.load, ProjectLoad::Ready(_)))
        })
        .await;
        let opened = state.borrow().clone();
        assert!(
            matches!(&opened.projects[0].source, Source::Ssh { host, .. } if &**host == "devbox")
        );
        assert_eq!(
            split_name(&opened.projects[0].name),
            ("api", "devbox:~/work")
        );
        assert_eq!(
            project_sections(&opened)[0],
            [PickerItem {
                label: "api".into(),
                detail: Some("devbox:~/work".into()),
                current: true,
            }]
        );
    }

    // E19 AC 17: no git on this computer does not stand in the way of a server.
    // GIVEN no git in the search path, the fake ssh in it, and no project
    // WHEN devbox:<path> is typed in the title bar's project picker and Enter is pressed
    // THEN the project opens and its diff is on screen
    // AND the page about the missing git is gone
    #[gpui_kit::test]
    async fn a_server_opens_from_the_picker_without_a_local_git(cx: &mut TestAppContext) {
        let mut sandbox = sandbox(cx, false);
        let repo = sandbox.ssh.home().join("work/api");
        build_staging_repo(&repo);
        let core = Core::start(sandbox.config.take().unwrap()).unwrap();
        let state = core.state();
        let (window, workspace) = window(cx, core).await;
        until_id(cx, window, "retry-git").await;
        assert!(state.borrow().projects.is_empty());

        click(cx, window, "project-picker");
        let typed = format!("devbox:{}", repo.display());
        cx.update_window(window, |_, window, cx| window.input(&typed, cx))
            .unwrap();
        settle(cx, window);
        keys(cx, window, "enter");

        cx.wait_for(window, WAIT, move |_, cx| {
            workspace.read(cx).review_pane().read(cx).is_ready()
        })
        .await;
        settle(cx, window);

        assert!(matches!(
            state.borrow().projects[0].load,
            ProjectLoad::Ready(_)
        ));
        assert!(has_id(cx, window, "header-f.txt"));
        assert!(!has_id(cx, window, "retry-git"));
    }

    // E19 AC 74: staging, commit and push work on a server as for a folder.
    // GIVEN an ssh project with staged and unstaged files and a remote
    // WHEN the menus are opened, a hunk, a file and all are staged and unstaged by their keys and
    //      actions, a message is committed from the commit box and Push is clicked
    // THEN the menus and the palette offer the writes, the server's repository has each of them
    // AND no git but --version ran here
    #[gpui_kit::test]
    async fn a_server_project_stages_commits_and_pushes(cx: &mut TestAppContext) {
        let (sandbox, repo, window, workspace, state) = server_project(cx).await;

        right_click(cx, window, "change-unstaged:f.txt");
        assert_menu_holds(cx, window, &["Stage file"]);
        right_click(cx, window, "change-staged:g.txt");
        assert_menu_holds(cx, window, &["Unstage file"]);
        right_click(cx, window, "change-unstaged:");
        assert_menu_holds(cx, window, &["Stage all"]);
        right_click(cx, window, "change-staged:");
        assert_menu_holds(cx, window, &["Unstage all"]);
        for command in ["Stage all", "Unstage all", "Commit", "Write commit message"] {
            let labels = palette_labels(cx, window, command);
            assert!(labels.iter().any(|label| label == command), "{command:?}");
        }

        let files = show_unstaged_f(cx, window, &workspace, &state).await;
        right_click_header(cx, window, "f.txt");
        assert_menu_holds(cx, window, &["Stage file"]);
        let line = line_at(cx, window, files, "f.txt", "Select Modified line 1");
        pointer_click(cx, window, line, MouseButton::Right);
        assert_menu_holds(cx, window, &["Stage hunk"]);

        let line = line_at(cx, window, files, "f.txt", "Select Modified line 1");
        pointer_click(cx, window, line, MouseButton::Left);
        keys(cx, window, "alt-y");
        until_review(cx, window, &state, |review| {
            staged(review, "f.txt") && unstaged(review, "f.txt")
        })
        .await;

        click(cx, window, "change-unstaged:f.txt");
        until_diff(cx, window, &workspace, "f.txt").await;
        keys(cx, window, "shift-a");
        until_review(cx, window, &state, |review| !unstaged(review, "f.txt")).await;

        cx.dispatch_action(window, StageAll);
        until_review(cx, window, &state, |review| {
            review.staging.unstaged.is_empty()
        })
        .await;
        cx.dispatch_action(window, UnstageAll);
        until_review(cx, window, &state, |review| {
            review.staging.staged.is_empty()
        })
        .await;
        cx.dispatch_action(window, StageAll);
        until_review(cx, window, &state, |review| {
            review.staging.unstaged.is_empty() && !review.staging.staged.is_empty()
        })
        .await;

        assert!(has_id(cx, window, "commit-box"));
        keys(cx, window, "secondary-k c");
        cx.update_window(window, |_, window, cx| window.input("From the window", cx))
            .unwrap();
        settle(cx, window);
        keys(cx, window, "secondary-enter");
        until_review(cx, window, &state, |review| {
            review.staging.staged.is_empty() && review.staging.push.is_some()
        })
        .await;
        assert_eq!(
            tool_git(&sandbox.root, &repo, &["log", "-1", "--format=%s"]),
            "From the window"
        );

        until_id(cx, window, "push").await;
        click(cx, window, "push");
        until_review(cx, window, &state, |review| review.staging.push.is_none()).await;
        let origin = sandbox.root.join("origin.git");
        assert_eq!(
            tool_git(&sandbox.root, &origin, &["rev-parse", "main"]),
            tool_git(&sandbox.root, &repo, &["rev-parse", "HEAD"])
        );

        let here = fs::read_to_string(sandbox.root.join("bin/log")).unwrap_or_default();
        assert!(
            here.lines().all(|line| line.contains("--version")),
            "git ran here: {here}"
        );
    }

    // E19 AC 74: the editor is still refused for a server.
    // GIVEN an ssh project
    // WHEN the menus of the file view, the Explorer, Changes and the diff are opened, the palette
    //      is searched and the editor's key is pressed
    // THEN none holds "Open in editor"
    // AND the key says "Not available for a project on a server yet"
    // Superseded 2026-12-30 (E19, step 6): AC 96, the entries and the key are there
    // GIVEN the same, and zed on this computer
    // THEN each menu holds "Open in editor"
    // AND the key starts zed with the file's ssh address
    #[gpui_kit::test]
    async fn a_server_project_opens_the_editor(cx: &mut TestAppContext) {
        let (sandbox, repo, window, workspace, state) = server_project(cx).await;

        // back.txt is staged and then taken back: unchanged in All, so it opens as a file
        click(cx, window, "sidebar-tab-explorer");
        until_id(cx, window, "entry-back.txt").await;
        click(cx, window, "entry-back.txt");
        until_review(cx, window, &state, |review| {
            review
                .open_file
                .as_ref()
                .is_some_and(|file| matches!(file.load, FileLoad::Ready(_)))
        })
        .await;
        until_id(cx, window, "file-view").await;
        right_click(cx, window, "file-view");
        assert_editor_in_menu(cx, window, "Copy");
        assert_key_opens(cx, window, &sandbox, &repo.join("back.txt")).await;

        right_click(cx, window, "entry-f.txt");
        assert_editor_in_menu(cx, window, "Copy path");

        click(cx, window, "sidebar-tab-changes");
        until_id(cx, window, "change-unstaged:f.txt").await;
        right_click(cx, window, "change-unstaged:f.txt");
        assert_editor_in_menu(cx, window, "Mark as viewed");

        let files = show_unstaged_f(cx, window, &workspace, &state).await;
        let line = line_at(cx, window, files, "f.txt", "Select Modified line 1");
        pointer_click(cx, window, line, MouseButton::Right);
        assert_editor_in_menu(cx, window, "Copy");
        right_click_header(cx, window, "f.txt");
        assert_editor_in_menu(cx, window, "Copy path");

        let line = line_at(cx, window, files, "f.txt", "Select Modified line 1");
        pointer_click(cx, window, line, MouseButton::Left);
        assert_key_opens(cx, window, &sandbox, &repo.join("f.txt")).await;
    }

    // E19 AC 89: a merge request of a server's repository opens, without the editor.
    // GIVEN an ssh project whose remote is on GitLab, and an account here
    // WHEN !482 is picked in the target picker
    // THEN it opens with its diff
    // AND no menu, key or palette row offers "Open in editor"
    // Superseded 2026-12-30 (E19, step 6): AC 96, the menus offer it
    #[gpui_kit::test]
    async fn a_merge_request_of_a_server_opens_with_the_editor(cx: &mut TestAppContext) {
        let mut sandbox = sandbox(cx, true);
        let origin = build_mr_origin(&sandbox.root.join("forge"));
        let server = FakeGitLab::start(origin.answer(TOKEN));
        origin.use_ssh();
        let config = sandbox.config.take().unwrap();
        let url = &server.url;
        fs::write(
            config.config_dir.join("settings.toml"),
            format!("[[accounts]]\nurl = \"{url}\"\n"),
        )
        .unwrap();
        fs::create_dir_all(&config.state_dir).unwrap();
        fs::write(
            config.state_dir.join("tokens.json"),
            format!("{{\"{url}\":\"{TOKEN}\"}}"),
        )
        .unwrap();
        let core = Core::start(config).unwrap();
        core.send(UiMsg::OpenProject(Source::Ssh {
            host: "devbox".into(),
            path: origin.repo.to_str().unwrap().into(),
        }));
        let receiver = core.state();
        let state: Read = Rc::new(move || receiver.borrow().clone());
        let (window, workspace) = window(cx, core).await;
        until_review(cx, window, &state, |_| true).await;

        click(cx, window, "target-picker");
        cx.update_window(window, |_, window, cx| window.input("!482", cx))
            .unwrap();
        settle(cx, window);
        keys(cx, window, "enter");
        until_review(cx, window, &state, |review| {
            matches!(review.target, Target::Mr { number: 482, .. })
        })
        .await;
        // the MR may open on its overview: the file's row leads to the diff
        until_id(cx, window, "change-src/log.rs").await;
        click(cx, window, "change-src/log.rs");
        until_diff(cx, window, &workspace, "src/log.rs").await;

        assert!(has_id(cx, window, "header-src/token.rs"));
        let files = state().reviews.values().next().unwrap().files.len();
        let line = line_at(cx, window, files, "src/log.rs", "Select Modified line 1");
        pointer_click(cx, window, line, MouseButton::Right);
        assert_editor_in_menu(cx, window, "Copy");
        right_click_header(cx, window, "src/log.rs");
        assert_editor_in_menu(cx, window, "Copy path");
        right_click(cx, window, "change-src/log.rs");
        assert_editor_in_menu(cx, window, "Copy path");
    }
}
