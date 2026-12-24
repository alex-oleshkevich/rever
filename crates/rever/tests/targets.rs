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
