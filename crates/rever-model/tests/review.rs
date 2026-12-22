use std::path::{Path, PathBuf};
use std::sync::Arc;

use rever_model::{
    Branch, Commit, Effect, FileDiff, FileKind, FileStatus, GitCheck, GitJob, GitOutput, JobId,
    Listing, Load, Msg, Project, ProjectId, ProjectLoad, Repo, Review, ReviewId, Source, State,
    Target, UiMsg, default_target, target_choices, update,
};

fn sample_repo(dirty: bool, head: Option<&str>, base: Option<&str>) -> Repo {
    Repo {
        path: Path::new("/r").into(),
        name: "~/r".into(),
        head: head.map(Into::into),
        dirty,
        base: base.map(Into::into),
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

fn branch(base: &str, head: &str) -> Target {
    Target::Branch {
        base: base.into(),
        head: head.into(),
    }
}

fn file() -> Arc<[Arc<FileDiff>]> {
    Arc::from([Arc::new(FileDiff {
        old_path: "a.txt".into(),
        new_path: "a.txt".into(),
        status: FileStatus::Modified,
        old_mode: 0o100644,
        new_mode: 0o100644,
        kind: FileKind::Text,
        added: 1,
        removed: 0,
        patch: "diff --git a/a.txt b/a.txt\n".into(),
        generated: false,
        full_context: true,
        blob: "".into(),
    })])
}

fn commits() -> Arc<[Commit]> {
    Arc::from([Commit {
        sha: "abc123".into(),
        subject: "Add a".into(),
    }])
}

fn opened(path: &str) -> State {
    let mut state = State::default();
    update(
        &mut state,
        Msg::Ui(UiMsg::OpenProject(Source::Local {
            path: PathBuf::from(path),
        })),
    );
    state
}

fn project_loaded() -> State {
    let mut state = opened("/r");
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

fn review_loaded() -> State {
    let mut state = project_loaded();
    let output = GitOutput::Review {
        files: file(),
        commits: Some(commits()),
    };
    update(&mut state, Msg::Git(JobId(3), Ok(output)));
    state
}

// GIVEN a fresh state
// WHEN the user opens the local folder /r
// THEN git job 1 opens the repository at /r
// AND project 0 is loading with job 1
// AND project 0 is the active project
// AND no review exists
#[test]
fn open_project_starts_a_job() {
    let mut state = State::default();
    let path = PathBuf::from("/r");

    let effects = update(
        &mut state,
        Msg::Ui(UiMsg::OpenProject(Source::Local { path: path.clone() })),
    );

    assert_eq!(
        effects,
        vec![Effect::Git(
            JobId(1),
            GitJob::OpenRepo { path: path.clone() }
        )]
    );
    assert_eq!(
        state.projects[..],
        [Project {
            project_id: ProjectId(0),
            source: Source::Local { path },
            name: "/r".into(),
            load: ProjectLoad::Loading { job_id: JobId(1) },
        }]
    );
    assert_eq!(state.active_project_id, Some(ProjectId(0)));
    assert!(state.reviews.is_empty());
}

// GIVEN project 0 at /r, loading as job 1
// WHEN the repository arrives, dirty, on refs/heads/feature
// THEN project 0 is ready with that repository
// AND project 0 is named "~/r"
// AND only review 2 exists
// AND review 2 is uncommitted changes, loading as job 3
// AND git job 3 loads that review
// AND the last effect loads the state file of review 2's history, the working tree
#[test]
fn ready_project_opens_default_target() {
    let mut state = opened("/r");
    let repo = Arc::new(sample_repo(
        true,
        Some("refs/heads/feature"),
        Some("refs/remotes/origin/main"),
    ));

    let effects = update(
        &mut state,
        Msg::Git(JobId(1), Ok(GitOutput::Repo(Arc::clone(&repo)))),
    );

    assert_eq!(
        state.projects[0].load,
        ProjectLoad::Ready(Arc::clone(&repo))
    );
    assert_eq!(state.projects[0].name.as_ref(), "~/r");
    assert_eq!(
        state.reviews.keys().copied().collect::<Vec<_>>(),
        vec![ReviewId(2)]
    );
    assert_eq!(
        *state.reviews[&ReviewId(2)],
        Review {
            review_id: ReviewId(2),
            project_id: ProjectId(0),
            target: Target::WorkingTree,
            load: Load::Loading { job_id: JobId(3) },
            files: Arc::from([]),
            commits: Arc::from([]),
            expanded: [].into(),
            history: Target::WorkingTree,
            viewed: Arc::default(),
            listing: Listing::Idle,
            open_file: None,
        }
    );
    assert_eq!(
        effects,
        vec![
            Effect::Git(
                JobId(3),
                GitJob::LoadReview {
                    repo: Path::new("/r").into(),
                    target: Target::WorkingTree,
                    hide_whitespace: false,
                    collapse_generated: true,
                    expanded: [].into(),
                }
            ),
            Effect::LoadReviewState(ReviewId(2), Path::new("/r").into(), Target::WorkingTree)
        ]
    );
}

// GIVEN review 2 loading as job 3 for project 0
// WHEN job 3 returns one file and one commit
// THEN review 2 is ready
// AND review 2 holds that file
// AND review 2 holds that commit
// AND no effect is returned
#[test]
fn review_result_fills_review() {
    let mut state = project_loaded();
    let files = file();
    let commits = commits();

    let effects = update(
        &mut state,
        Msg::Git(
            JobId(3),
            Ok(GitOutput::Review {
                files: Arc::clone(&files),
                commits: Some(Arc::clone(&commits)),
            }),
        ),
    );

    let review = &state.reviews[&ReviewId(2)];
    assert_eq!(review.load, Load::Ready);
    assert_eq!(review.files, files);
    assert_eq!(review.commits, commits);
    assert!(effects.is_empty());
}

// GIVEN review 2 loading as job 3 for project 0
// WHEN the user opens the branch main against origin/main
// THEN job 3 is cancelled
// AND git job 5 loads review 4 for that branch
// AND review 4 is the only review, loading as job 5
// AND the last effect loads the state file of review 4's history, the new target
#[test]
fn new_target_cancels_running_job() {
    let mut state = project_loaded();
    let target = branch("refs/remotes/origin/main", "refs/heads/main");

    let effects = update(
        &mut state,
        Msg::Ui(UiMsg::OpenReview(ProjectId(0), target.clone())),
    );

    assert_eq!(
        effects,
        vec![
            Effect::Cancel(JobId(3)),
            Effect::Git(
                JobId(5),
                GitJob::LoadReview {
                    repo: Path::new("/r").into(),
                    target: target.clone(),
                    hide_whitespace: false,
                    collapse_generated: true,
                    expanded: [].into(),
                }
            ),
            Effect::LoadReviewState(ReviewId(4), Path::new("/r").into(), target),
        ]
    );
    assert_eq!(
        state.reviews.keys().copied().collect::<Vec<_>>(),
        vec![ReviewId(4)]
    );
    assert_eq!(
        state.reviews[&ReviewId(4)].load,
        Load::Loading { job_id: JobId(5) }
    );
}

// GIVEN review 4 loading as job 5, after review 2 was replaced
// WHEN the cancelled job 3 returns a file and a commit
// THEN review 4 is still loading as job 5
// AND review 4 holds no files
// AND no effect is returned
#[test]
fn late_result_is_dropped() {
    let mut state = project_loaded();
    update(
        &mut state,
        Msg::Ui(UiMsg::OpenReview(
            ProjectId(0),
            branch("refs/remotes/origin/main", "refs/heads/main"),
        )),
    );

    let effects = update(
        &mut state,
        Msg::Git(
            JobId(3),
            Ok(GitOutput::Review {
                files: file(),
                commits: Some(commits()),
            }),
        ),
    );

    let review = &state.reviews[&ReviewId(4)];
    assert_eq!(review.load, Load::Loading { job_id: JobId(5) });
    assert!(review.files.is_empty());
    assert!(effects.is_empty());
}

// GIVEN review 4 loading as job 5
// WHEN job 5 fails with "git: fatal: bad revision"
// THEN review 4 is failed with that text
#[test]
fn failed_review_keeps_error() {
    let mut state = project_loaded();
    update(
        &mut state,
        Msg::Ui(UiMsg::OpenReview(
            ProjectId(0),
            branch("refs/remotes/origin/main", "refs/heads/main"),
        )),
    );

    update(
        &mut state,
        Msg::Git(JobId(5), Err("git: fatal: bad revision".into())),
    );

    assert_eq!(
        state.reviews[&ReviewId(4)].load,
        Load::Failed("git: fatal: bad revision".into())
    );
}

// GIVEN project 0 at /r, loading as job 1
// WHEN job 1 fails with "git: fatal: not a git repository (or any of the parent directories): .git"
// THEN project 0 is failed with that text
// AND no review exists
// AND no effect is returned
#[test]
fn failed_project_keeps_error() {
    let mut state = opened("/r");
    let text = "git: fatal: not a git repository (or any of the parent directories): .git";

    let effects = update(&mut state, Msg::Git(JobId(1), Err(text.into())));

    assert_eq!(state.projects[0].load, ProjectLoad::Failed(text.into()));
    assert!(state.reviews.is_empty());
    assert!(effects.is_empty());
}

// GIVEN review 2 ready with one commit for project 0
// WHEN the user opens commit abc
// THEN the only effect is git job 5 loading that commit
// AND review 4 starts with the commit history of review 2
// WHEN job 5 returns one file and no commits
// THEN review 4 holds that file
// AND review 4 still holds the commit history
#[test]
fn commit_target_keeps_history() {
    let mut state = review_loaded();

    let effects = update(
        &mut state,
        Msg::Ui(UiMsg::OpenReview(
            ProjectId(0),
            Target::Commit { sha: "abc".into() },
        )),
    );

    assert_eq!(
        effects,
        vec![Effect::Git(
            JobId(5),
            GitJob::LoadReview {
                repo: Path::new("/r").into(),
                target: Target::Commit { sha: "abc".into() },
                hide_whitespace: false,
                collapse_generated: true,
                expanded: [].into(),
            }
        )]
    );
    assert_eq!(state.reviews[&ReviewId(4)].commits, commits());

    update(
        &mut state,
        Msg::Git(
            JobId(5),
            Ok(GitOutput::Review {
                files: file(),
                commits: None,
            }),
        ),
    );

    let review = &state.reviews[&ReviewId(4)];
    assert_eq!(review.files, file());
    assert_eq!(review.commits, commits());
}

// GIVEN review 2 ready with one commit for project 0
// WHEN the user opens the range abc..def
// THEN the only effect is git job 5 loading that range
// AND review 4 starts with the commit history of review 2
// WHEN job 5 returns one file and no commits
// THEN review 4 holds that file
// AND review 4 still holds the commit history
#[test]
fn range_target_keeps_history() {
    let mut state = review_loaded();

    let effects = update(
        &mut state,
        Msg::Ui(UiMsg::OpenReview(
            ProjectId(0),
            Target::Range {
                from: "abc".into(),
                to: "def".into(),
            },
        )),
    );

    assert_eq!(
        effects,
        vec![Effect::Git(
            JobId(5),
            GitJob::LoadReview {
                repo: Path::new("/r").into(),
                target: Target::Range {
                    from: "abc".into(),
                    to: "def".into(),
                },
                hide_whitespace: false,
                collapse_generated: true,
                expanded: [].into(),
            }
        )]
    );
    assert_eq!(state.reviews[&ReviewId(4)].commits, commits());

    update(
        &mut state,
        Msg::Git(
            JobId(5),
            Ok(GitOutput::Review {
                files: file(),
                commits: None,
            }),
        ),
    );

    let review = &state.reviews[&ReviewId(4)];
    assert_eq!(review.files, file());
    assert_eq!(review.commits, commits());
}

// GIVEN review 2 ready for project 0 at /r
// WHEN the user opens /r again
// THEN the project list still has one project, id 0
// AND project 0 is loading as job 4 under the name "~/r"
// AND no review exists
// AND git job 4 opens the repository at /r
#[test]
fn reopening_reuses_project() {
    let mut state = review_loaded();
    let path = PathBuf::from("/r");

    let effects = update(
        &mut state,
        Msg::Ui(UiMsg::OpenProject(Source::Local { path: path.clone() })),
    );

    assert_eq!(state.projects.len(), 1);
    assert_eq!(state.projects[0].project_id, ProjectId(0));
    assert_eq!(
        state.projects[0].load,
        ProjectLoad::Loading { job_id: JobId(4) }
    );
    assert_eq!(state.projects[0].name.as_ref(), "~/r");
    assert!(state.reviews.is_empty());
    assert_eq!(
        effects,
        vec![Effect::Git(JobId(4), GitJob::OpenRepo { path })]
    );
}

// GIVEN review 2 loading as job 3 for project 0
// WHEN the user opens /r again
// THEN job 3 is cancelled
// AND git job 4 opens the repository at /r
#[test]
fn reopening_cancels_review_job() {
    let mut state = project_loaded();
    let path = PathBuf::from("/r");

    let effects = update(
        &mut state,
        Msg::Ui(UiMsg::OpenProject(Source::Local { path: path.clone() })),
    );

    assert_eq!(
        effects,
        vec![
            Effect::Cancel(JobId(3)),
            Effect::Git(JobId(4), GitJob::OpenRepo { path }),
        ]
    );
}

// GIVEN folder /a opened as project 0, job 1
// AND folder /b opened as project 2, job 3, now active
// WHEN job 1 returns the repository of /a
// THEN project 0 is ready
// AND project 2 is still the active project
// AND no review exists
// AND no effect is returned
#[test]
fn inactive_project_opens_no_review() {
    let mut state = opened("/a");
    update(
        &mut state,
        Msg::Ui(UiMsg::OpenProject(Source::Local {
            path: PathBuf::from("/b"),
        })),
    );
    let repo_a = sample_repo(false, Some("refs/heads/main"), None);

    let effects = update(
        &mut state,
        Msg::Git(JobId(1), Ok(GitOutput::Repo(Arc::new(repo_a)))),
    );

    assert!(matches!(state.projects[0].load, ProjectLoad::Ready(_)));
    assert_eq!(state.active_project_id, Some(ProjectId(2)));
    assert!(state.reviews.is_empty());
    assert!(effects.is_empty());
}

// GIVEN project 0 at /r, still loading as job 1
// WHEN the user opens the working tree of project 0
// THEN the state does not change
// AND no effect is returned
#[test]
fn review_needs_ready_project() {
    let mut state = opened("/r");
    let projects = Arc::clone(&state.projects);

    let effects = update(
        &mut state,
        Msg::Ui(UiMsg::OpenReview(ProjectId(0), Target::WorkingTree)),
    );

    assert!(effects.is_empty());
    assert_eq!(state.projects, projects);
    assert!(state.reviews.is_empty());
    assert_eq!(state.active_project_id, Some(ProjectId(0)));
}

// GIVEN a fresh state, whose git check is ready
// WHEN the user checks git
// THEN the only effect is a git check
// WHEN the check reports git missing
// THEN the state holds the missing check
#[test]
fn check_git_round_trip() {
    let mut state = State::default();

    let effects = update(&mut state, Msg::Ui(UiMsg::CheckGit));
    assert_eq!(effects, vec![Effect::CheckGit]);

    update(&mut state, Msg::GitChecked(GitCheck::Missing));

    assert_eq!(state.git, GitCheck::Missing);
    assert_eq!(State::default().git, GitCheck::Ready);
}

// GIVEN a repository with the given dirty flag, head and base
// WHEN default_target reads it
// THEN the target is the table's value
#[test]
fn default_target_table() {
    let cases = [
        (
            sample_repo(
                true,
                Some("refs/heads/feature"),
                Some("refs/remotes/origin/main"),
            ),
            Target::WorkingTree,
        ),
        (
            sample_repo(
                false,
                Some("refs/heads/feature"),
                Some("refs/remotes/origin/main"),
            ),
            branch("refs/remotes/origin/main", "refs/heads/feature"),
        ),
        (
            sample_repo(false, Some("refs/heads/main"), Some("refs/heads/main")),
            Target::WorkingTree,
        ),
        (
            sample_repo(
                false,
                Some("refs/heads/main"),
                Some("refs/remotes/origin/main"),
            ),
            branch("refs/remotes/origin/main", "refs/heads/main"),
        ),
        (
            sample_repo(false, None, Some("refs/remotes/origin/main")),
            Target::WorkingTree,
        ),
        (
            sample_repo(false, Some("refs/heads/feature"), None),
            Target::WorkingTree,
        ),
    ];

    for (repo, expected) in cases {
        assert_eq!(default_target(&repo), expected);
    }
}

// GIVEN a repository, dirty or clean, with its base and the current target
// WHEN the picker lists the targets
// THEN the list is the table's value, in order
#[test]
fn target_choices_table() {
    let cases = [
        (
            sample_repo(
                true,
                Some("refs/heads/feature"),
                Some("refs/remotes/origin/main"),
            ),
            Target::WorkingTree,
            vec![
                Target::WorkingTree,
                branch("refs/remotes/origin/main", "refs/heads/main"),
                branch("refs/remotes/origin/main", "refs/heads/feature"),
            ],
        ),
        (
            sample_repo(
                false,
                Some("refs/heads/feature"),
                Some("refs/remotes/origin/main"),
            ),
            branch("refs/remotes/origin/main", "refs/heads/feature"),
            vec![
                branch("refs/remotes/origin/main", "refs/heads/main"),
                branch("refs/remotes/origin/main", "refs/heads/feature"),
            ],
        ),
        (
            sample_repo(
                false,
                Some("refs/heads/feature"),
                Some("refs/remotes/origin/main"),
            ),
            Target::WorkingTree,
            vec![
                Target::WorkingTree,
                branch("refs/remotes/origin/main", "refs/heads/main"),
                branch("refs/remotes/origin/main", "refs/heads/feature"),
            ],
        ),
        (
            sample_repo(true, Some("refs/heads/feature"), None),
            Target::WorkingTree,
            vec![Target::WorkingTree],
        ),
        (
            sample_repo(false, Some("refs/heads/feature"), Some("refs/heads/main")),
            branch("refs/heads/main", "refs/heads/feature"),
            vec![branch("refs/heads/main", "refs/heads/feature")],
        ),
        (
            sample_repo(false, Some("refs/heads/feature"), Some("refs/heads/main")),
            Target::WorkingTree,
            vec![
                Target::WorkingTree,
                branch("refs/heads/main", "refs/heads/feature"),
            ],
        ),
    ];

    for (repo, current, expected) in cases {
        assert_eq!(target_choices(&repo, &current), expected);
    }
}

// GIVEN git at /usr/bin/git printing the given version line
// WHEN the check reads its output
// THEN the check is the table's value
#[test]
fn git_version_table() {
    let path = Path::new("/usr/bin/git");
    let cases = [
        ("git version 2.40.0\n", GitCheck::Ready),
        ("git version 2.45.1.windows.1\n", GitCheck::Ready),
        ("git version 3.0.0\n", GitCheck::Ready),
        (
            "git version 2.34.1\n",
            GitCheck::TooOld {
                version: "2.34.1".into(),
                path: path.into(),
            },
        ),
        (
            "git version 2.39.5 (Apple Git-154)\n",
            GitCheck::TooOld {
                version: "2.39.5".into(),
                path: path.into(),
            },
        ),
        ("hello\n", GitCheck::Missing),
    ];

    for (output, expected) in cases {
        assert_eq!(GitCheck::from_version(path, output), expected);
    }
}
