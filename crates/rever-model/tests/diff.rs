use std::path::{Path, PathBuf};
use std::sync::Arc;

use rever_model::{
    Branch, Effect, FileDiff, FileKind, FileStatus, GitJob, GitOutput, JobId, Load, Msg, Part,
    ProjectId, Repo, ReviewId, SavedReview, Setting, Settings, Source, State, Target, UiMsg,
    active_settings, starts_collapsed, update,
};

fn sample_repo(dirty: bool, head: Option<&str>, base: Option<&str>) -> Repo {
    Repo {
        path: Path::new("/r").into(),
        name: "~/r".into(),
        head: head.map(Into::into),
        dirty,
        base: base.map(Into::into),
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
    }
}

fn file(path: &str, added: u32, removed: u32) -> FileDiff {
    FileDiff {
        old_path: path.into(),
        new_path: path.into(),
        status: FileStatus::Modified,
        old_mode: 0o100644,
        new_mode: 0o100644,
        kind: FileKind::Text,
        added,
        removed,
        patch: "".into(),
        generated: false,
        full_context: true,
        blob: "".into(),
    }
}

fn files() -> Arc<[Arc<FileDiff>]> {
    Arc::from([Arc::new(file("src/a.rs", 1, 1))])
}

fn other_files() -> Arc<[Arc<FileDiff>]> {
    Arc::from([Arc::new(file("src/b.rs", 2, 0))])
}

fn load(
    target: Target,
    hide_whitespace: bool,
    collapse_generated: bool,
    expanded: &[&str],
) -> GitJob {
    GitJob::LoadReview {
        repo: Path::new("/r").into(),
        target,
        hide_whitespace,
        collapse_generated,
        expanded: expanded.iter().map(|path| Arc::from(*path)).collect(),
        part: Part::All,
    }
}

fn project_loaded() -> State {
    let mut state = State::default();
    update(
        &mut state,
        Msg::Ui(UiMsg::OpenProject(Source::Local {
            path: PathBuf::from("/r"),
        })),
    );
    let repo = sample_repo(
        true,
        Some("refs/heads/feature"),
        Some("refs/remotes/origin/main"),
    );
    update(
        &mut state,
        Msg::Git(JobId(1), Ok(GitOutput::Repo(Arc::new(repo)))),
    );
    state
}

fn ready() -> State {
    let mut state = project_loaded();
    update(
        &mut state,
        Msg::Git(
            JobId(3),
            Ok(GitOutput::Review {
                files: files(),
                commits: Some(Arc::from([])),
                staging: None,
            }),
        ),
    );
    state
}

// GIVEN a lockfile, a generated file and a large file
// WHEN each is checked for starting collapsed
// THEN src/a.rs starts expanded
// AND Cargo.lock starts collapsed
// AND web/package-lock.json starts collapsed
// AND Cargo.lock.bak starts expanded
// AND a file of 5000 changed lines starts expanded
// AND a file of 5001 changed lines starts collapsed
// AND a generated file starts collapsed while collapse_generated is on
// AND a generated file starts expanded while collapse_generated is off
// AND Cargo.lock starts collapsed while collapse_generated is off
#[test]
fn starts_collapsed_table() {
    assert!(!starts_collapsed(&file("src/a.rs", 1, 1), true));
    assert!(starts_collapsed(&file("Cargo.lock", 1, 1), true));
    assert!(starts_collapsed(&file("web/package-lock.json", 1, 1), true));
    assert!(!starts_collapsed(&file("Cargo.lock.bak", 1, 1), true));
    assert!(!starts_collapsed(&file("big.txt", 2600, 2400), true));
    assert!(starts_collapsed(&file("big.txt", 2600, 2401), true));
    let generated = FileDiff {
        generated: true,
        ..file("gen.js", 1, 1)
    };
    assert!(starts_collapsed(&generated, true));
    assert!(!starts_collapsed(&generated, false));
    assert!(starts_collapsed(&file("Cargo.lock", 1, 1), false));
}

// GIVEN a fresh state
// WHEN nothing has happened
// THEN whitespace is shown
#[test]
fn whitespace_shown_by_default() {
    assert!(!State::default().hide_whitespace);
}

// GIVEN review 2 ready with one file for project 0
// WHEN the user hides whitespace
// THEN the only effect is git job 4 loading the working tree with whitespace hidden
// AND review 2 is loading as job 4 and still holds its file
// WHEN job 4 returns another file
// THEN review 2 is ready
// AND review 2 holds that file
#[test]
fn hide_whitespace_reloads_the_review() {
    let mut state = ready();

    let effects = update(&mut state, Msg::Ui(UiMsg::HideWhitespace(true)));

    assert_eq!(
        effects,
        vec![Effect::Git(
            JobId(4),
            load(Target::WorkingTree, true, true, &[])
        )]
    );
    assert_eq!(
        state.reviews.keys().copied().collect::<Vec<_>>(),
        vec![ReviewId(2)]
    );
    let review = &state.reviews[&ReviewId(2)];
    assert_eq!(review.load, Load::Loading { job_id: JobId(4) });
    assert_eq!(review.files, files());

    update(
        &mut state,
        Msg::Git(
            JobId(4),
            Ok(GitOutput::Review {
                files: other_files(),
                commits: Some(Arc::from([])),
                staging: None,
            }),
        ),
    );

    let review = &state.reviews[&ReviewId(2)];
    assert_eq!(review.load, Load::Ready);
    assert_eq!(review.files, other_files());
}

// GIVEN project 0 loading review 2 as job 3
// WHEN the user hides whitespace
// THEN git job 3 is cancelled
// AND git job 4 loads the working tree with whitespace hidden
// WHEN the cancelled job 3 returns a file
// THEN review 2 is still loading as job 4
// AND review 2 holds no files
#[test]
fn hide_whitespace_cancels_a_running_load() {
    let mut state = project_loaded();

    let effects = update(&mut state, Msg::Ui(UiMsg::HideWhitespace(true)));

    assert_eq!(
        effects,
        vec![
            Effect::Cancel(JobId(3)),
            Effect::Git(JobId(4), load(Target::WorkingTree, true, true, &[])),
        ]
    );

    update(
        &mut state,
        Msg::Git(
            JobId(3),
            Ok(GitOutput::Review {
                files: files(),
                commits: Some(Arc::from([])),
                staging: None,
            }),
        ),
    );

    let review = &state.reviews[&ReviewId(2)];
    assert_eq!(review.load, Load::Loading { job_id: JobId(4) });
    assert!(review.files.is_empty());
}

// GIVEN project 0 ready with whitespace shown
// WHEN the user shows whitespace again
// THEN no effect is returned
// AND whitespace is still shown
// AND review 2 is still ready with its file
#[test]
fn same_whitespace_does_nothing() {
    let mut state = ready();

    let effects = update(&mut state, Msg::Ui(UiMsg::HideWhitespace(false)));

    assert!(effects.is_empty());
    assert!(!state.hide_whitespace);
    let review = &state.reviews[&ReviewId(2)];
    assert_eq!(review.load, Load::Ready);
    assert_eq!(review.files, files());
}

// GIVEN a fresh state with no review
// WHEN the user hides whitespace
// THEN no effect is returned
// AND whitespace is hidden
#[test]
fn whitespace_without_a_review_only_sets_the_flag() {
    let mut state = State::default();

    let effects = update(&mut state, Msg::Ui(UiMsg::HideWhitespace(true)));

    assert!(effects.is_empty());
    assert!(state.hide_whitespace);
}

// GIVEN project 0 ready with review 2 ready
// WHEN the setting hide_whitespace is set to true
// THEN whitespace is hidden
// AND the last effect is git job 4 loading the working tree with whitespace hidden
// AND review 2 is loading as job 4
#[test]
fn whitespace_setting_applies_at_once() {
    let mut state = ready();

    let effects = update(
        &mut state,
        Msg::Ui(UiMsg::SetSetting(Setting::HideWhitespace(true))),
    );

    assert!(state.hide_whitespace);
    assert_eq!(
        effects.last(),
        Some(&Effect::Git(
            JobId(4),
            load(Target::WorkingTree, true, true, &[])
        ))
    );
    assert_eq!(
        state.reviews[&ReviewId(2)].load,
        Load::Loading { job_id: JobId(4) }
    );
}

// GIVEN project 0 ready with review 2 ready
// WHEN the project setting hide_whitespace is set to true for /r
// THEN whitespace is hidden
// AND the last effect is git job 4 loading the working tree with whitespace hidden
// AND review 2 is loading as job 4
#[test]
fn project_whitespace_setting_applies_at_once() {
    let mut state = ready();

    let effects = update(
        &mut state,
        Msg::Ui(UiMsg::SetProjectSetting(
            "/r".into(),
            Setting::HideWhitespace(true),
        )),
    );

    assert!(state.hide_whitespace);
    assert_eq!(
        effects.last(),
        Some(&Effect::Git(
            JobId(4),
            load(Target::WorkingTree, true, true, &[])
        ))
    );
    assert_eq!(
        state.reviews[&ReviewId(2)].load,
        Load::Loading { job_id: JobId(4) }
    );
}

// GIVEN project 0 ready with whitespace hidden for this session
// WHEN the setting context_lines is set to 5
// THEN whitespace is still hidden
// AND no effect loads git
#[test]
fn unrelated_setting_keeps_the_session_flag() {
    let mut state = ready();
    update(&mut state, Msg::Ui(UiMsg::HideWhitespace(true)));

    let effects = update(
        &mut state,
        Msg::Ui(UiMsg::SetSetting(Setting::ContextLines(5))),
    );

    assert!(state.hide_whitespace);
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::Git(..)))
    );
}

// GIVEN project 0 ready
// WHEN the setting collapse_generated is set to false
// THEN no effect loads git
// WHEN the user hides whitespace
// THEN git job 4 loads the working tree with generated files expanded
#[test]
fn load_carries_collapse_generated() {
    let mut state = ready();

    let effects = update(
        &mut state,
        Msg::Ui(UiMsg::SetSetting(Setting::CollapseGenerated(false))),
    );

    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::Git(..)))
    );

    let effects = update(&mut state, Msg::Ui(UiMsg::HideWhitespace(true)));

    assert_eq!(
        effects,
        vec![Effect::Git(
            JobId(4),
            load(Target::WorkingTree, true, false, &[])
        )]
    );
}

// GIVEN project 0 ready with review 2 ready
// WHEN the user expands Cargo.lock in review 2
// THEN review 2 expands Cargo.lock
// AND review 2 is loading as job 4 and still holds its file
// AND git job 4 loads the working tree with full context for Cargo.lock
#[test]
fn expand_file_reloads_with_full_context() {
    let mut state = ready();

    let effects = update(
        &mut state,
        Msg::Ui(UiMsg::ExpandFile(ReviewId(2), "Cargo.lock".into())),
    );

    let review = &state.reviews[&ReviewId(2)];
    assert_eq!(review.expanded[..], [Arc::<str>::from("Cargo.lock")]);
    assert_eq!(review.load, Load::Loading { job_id: JobId(4) });
    assert_eq!(review.files, files());
    assert_eq!(
        effects,
        vec![Effect::Git(
            JobId(4),
            load(Target::WorkingTree, false, true, &["Cargo.lock"])
        )]
    );
}

// GIVEN review 2 loading as job 4 with Cargo.lock expanded
// WHEN the user expands Cargo.lock again
// THEN no effect is returned
// AND review 2 is still loading as job 4
#[test]
fn expanding_twice_loads_once() {
    let mut state = ready();
    update(
        &mut state,
        Msg::Ui(UiMsg::ExpandFile(ReviewId(2), "Cargo.lock".into())),
    );

    let effects = update(
        &mut state,
        Msg::Ui(UiMsg::ExpandFile(ReviewId(2), "Cargo.lock".into())),
    );

    assert!(effects.is_empty());
    assert_eq!(
        state.reviews[&ReviewId(2)].load,
        Load::Loading { job_id: JobId(4) }
    );
}

// GIVEN review 2 loading as job 4 with Cargo.lock expanded
// WHEN the user expands gen.js in review 2
// THEN git job 4 is cancelled
// AND git job 5 loads the working tree with Cargo.lock and gen.js expanded
#[test]
fn second_expand_restarts_the_load() {
    let mut state = ready();
    update(
        &mut state,
        Msg::Ui(UiMsg::ExpandFile(ReviewId(2), "Cargo.lock".into())),
    );

    let effects = update(
        &mut state,
        Msg::Ui(UiMsg::ExpandFile(ReviewId(2), "gen.js".into())),
    );

    assert_eq!(
        effects,
        vec![
            Effect::Cancel(JobId(4)),
            Effect::Git(
                JobId(5),
                load(Target::WorkingTree, false, true, &["Cargo.lock", "gen.js"])
            ),
        ]
    );
}

// GIVEN project 0 ready with review 2 ready
// WHEN the user expands a file in review 9, which does not exist
// THEN no effect is returned
// AND review 2 is still ready
// AND review 2 expands no file
#[test]
fn expand_of_an_unknown_review_does_nothing() {
    let mut state = ready();

    let effects = update(
        &mut state,
        Msg::Ui(UiMsg::ExpandFile(ReviewId(9), "x".into())),
    );

    assert!(effects.is_empty());
    let review = &state.reviews[&ReviewId(2)];
    assert_eq!(review.load, Load::Ready);
    assert!(review.expanded.is_empty());
}

// GIVEN review 2 expanding Cargo.lock, reloaded as job 4 with another file
// WHEN the user opens branch main against origin/main
// THEN the only effect is git job 6 loading that branch with no file expanded
// AND review 5 is the only review
// AND review 5 expands no file
// AND the last effect loads the state file of the branch history
#[test]
fn a_new_target_starts_unexpanded() {
    let base = "refs/remotes/origin/main";
    let mut state = ready();
    update(
        &mut state,
        Msg::Ui(UiMsg::ExpandFile(ReviewId(2), "Cargo.lock".into())),
    );
    update(
        &mut state,
        Msg::Git(
            JobId(4),
            Ok(GitOutput::Review {
                files: other_files(),
                commits: Some(Arc::from([])),
                staging: None,
            }),
        ),
    );

    let effects = update(
        &mut state,
        Msg::Ui(UiMsg::OpenReview(
            ProjectId(0),
            Target::Branch {
                base: base.into(),
                head: "refs/heads/main".into(),
            },
        )),
    );

    assert_eq!(
        effects,
        vec![
            Effect::Git(
                JobId(6),
                load(
                    Target::Branch {
                        base: base.into(),
                        head: "refs/heads/main".into(),
                    },
                    false,
                    true,
                    &[],
                )
            ),
            Effect::LoadReviewState(
                ReviewId(5),
                Path::new("/r").into(),
                Target::Branch {
                    base: base.into(),
                    head: "refs/heads/main".into(),
                },
            ),
        ]
    );
    assert_eq!(
        state.reviews.keys().copied().collect::<Vec<_>>(),
        vec![ReviewId(5)]
    );
    assert!(state.reviews[&ReviewId(5)].expanded.is_empty());
}

// GIVEN a fresh state
// WHEN the active settings are read
// THEN they are the defaults
// GIVEN project 0 loading, with a context_lines override of 5 for /r
// WHEN the active settings are read
// THEN context_lines is 3
// GIVEN project 0 ready with the same override
// WHEN the active settings are read
// THEN context_lines is 5
#[test]
fn active_settings_follow_the_ready_project() {
    assert_eq!(active_settings(&State::default()), Settings::default());

    let mut state = State::default();
    update(
        &mut state,
        Msg::Ui(UiMsg::OpenProject(Source::Local {
            path: PathBuf::from("/r"),
        })),
    );
    update(
        &mut state,
        Msg::Ui(UiMsg::SetProjectSetting(
            "/r".into(),
            Setting::ContextLines(5),
        )),
    );
    assert_eq!(active_settings(&state).context_lines, 3);

    let mut state = ready();
    update(
        &mut state,
        Msg::Ui(UiMsg::SetProjectSetting(
            "/r".into(),
            Setting::ContextLines(5),
        )),
    );
    assert_eq!(active_settings(&state).context_lines, 5);
}

// GIVEN review 2 ready with whitespace hidden
// WHEN its reload, job 4, fails with "git: fatal: x"
// THEN review 2 is failed with that text
// WHEN the user opens the working tree again
// THEN git job 6 loads the working tree with whitespace still hidden
#[test]
fn retry_keeps_hidden_whitespace() {
    let mut state = ready();
    update(
        &mut state,
        Msg::ReviewState(ReviewId(2), SavedReview::default()),
    );
    update(&mut state, Msg::Ui(UiMsg::HideWhitespace(true)));
    update(&mut state, Msg::Git(JobId(4), Err("git: fatal: x".into())));
    assert_eq!(
        state.reviews[&ReviewId(2)].load,
        Load::Failed("git: fatal: x".into())
    );

    let effects = update(
        &mut state,
        Msg::Ui(UiMsg::OpenReview(ProjectId(0), Target::WorkingTree)),
    );

    assert_eq!(
        effects,
        vec![Effect::Git(
            JobId(6),
            load(Target::WorkingTree, true, true, &[])
        )]
    );
}

// Opening a line resolves the file under the review's repository.
// GIVEN ready() with review 2 on the repository /r
// WHEN the user opens src/a.rs at line 12 in an editor
// THEN the effects are Effect::OpenInEditor for /r/src/a.rs at line 12
#[test]
fn open_in_editor_resolves_the_repository_path() {
    let mut state = ready();

    let effects = update(
        &mut state,
        Msg::Ui(UiMsg::OpenInEditor(ReviewId(2), "src/a.rs".into(), 12)),
    );

    assert_eq!(
        effects,
        vec![Effect::OpenInEditor(
            Path::new("/r").into(),
            "src/a.rs".into(),
            12
        )]
    );
}

// An editor request for an unknown review does nothing.
// GIVEN ready() with review 2 as the only review
// WHEN the user opens src/a.rs at line 12 for review 9
// THEN no effect is returned
#[test]
fn open_in_editor_ignores_an_unknown_review() {
    let mut state = ready();

    let effects = update(
        &mut state,
        Msg::Ui(UiMsg::OpenInEditor(ReviewId(9), "src/a.rs".into(), 12)),
    );

    assert!(effects.is_empty());
}
