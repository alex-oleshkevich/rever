use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rever_model::{
    Branch, Commit, Effect, FileDiff, FileKind, FileStatus, GitJob, GitOutput, JobId, Msg, Part,
    ProjectId, Repo, Review, ReviewId, SavedReview, Source, State, Target, UiMsg, commit_span,
    update,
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
        blob: "b1".into(),
    })])
}

fn commits() -> Arc<[Commit]> {
    Arc::from([Commit {
        sha: "abc123".into(),
        subject: "Add a".into(),
    }])
}

fn history_commits() -> Arc<[Commit]> {
    Arc::from([
        Commit {
            sha: "c3".into(),
            subject: "Edit x".into(),
        },
        Commit {
            sha: "c2".into(),
            subject: "Edit b".into(),
        },
        Commit {
            sha: "c1".into(),
            subject: "Add c".into(),
        },
    ])
}

fn m(pairs: &[(&str, &str)]) -> Arc<BTreeMap<Arc<str>, Arc<str>>> {
    Arc::new(
        pairs
            .iter()
            .map(|(path, blob)| (Arc::from(*path), Arc::from(*blob)))
            .collect(),
    )
}

fn feature() -> Target {
    Target::Branch {
        base: "refs/remotes/origin/main".into(),
        head: "refs/heads/feature".into(),
    }
}

fn review_of(state: &State, review_id: ReviewId) -> Arc<Review> {
    Arc::clone(&state.reviews[&review_id])
}

fn ui(state: &mut State, msg: UiMsg) -> Vec<Effect> {
    update(state, Msg::Ui(msg))
}

fn load_at(job_id: JobId, target: Target) -> Effect {
    Effect::Git(
        job_id,
        GitJob::LoadReview {
            repo: Path::new("/r").into(),
            target,
            hide_whitespace: false,
            collapse_generated: true,
            expanded: [].into(),
            part: Part::All,
        },
    )
}

fn project_loaded() -> State {
    let mut state = State::default();
    ui(
        &mut state,
        UiMsg::OpenProject(Source::Local {
            path: PathBuf::from("/r"),
        }),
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

fn review_loaded() -> State {
    let mut state = project_loaded();
    let output = GitOutput::Review {
        files: file(),
        commits: Some(commits()),
        staging: None,
    };
    update(&mut state, Msg::Git(JobId(3), Ok(output)));
    update(
        &mut state,
        Msg::ReviewState(ReviewId(2), SavedReview::default()),
    );
    state
}

fn branch_ready() -> State {
    let mut state = project_loaded();
    ui(&mut state, UiMsg::OpenReview(ProjectId(0), feature()));
    update(
        &mut state,
        Msg::ReviewState(ReviewId(4), SavedReview::default()),
    );
    update(
        &mut state,
        Msg::Git(
            JobId(5),
            Ok(GitOutput::Review {
                files: file(),
                commits: Some(history_commits()),
                staging: None,
            }),
        ),
    );
    state
}

fn commit_c2_review() -> State {
    let mut state = branch_ready();
    ui(
        &mut state,
        UiMsg::CheckCommit(ReviewId(4), "c3".into(), false),
    );
    ui(
        &mut state,
        UiMsg::CheckCommit(ReviewId(6), "c1".into(), false),
    );
    state
}

fn answered(state: &mut State, job_id: JobId) {
    update(
        state,
        Msg::Git(
            job_id,
            Ok(GitOutput::Review {
                files: file(),
                commits: Some(history_commits()),
                staging: None,
            }),
        ),
    );
}

fn assert_branch_history(state: &State, review_id: ReviewId) {
    let review = review_of(state, review_id);
    assert_eq!(review.history, feature());
    assert_eq!(review.commits, history_commits());
}

// GIVEN a branch review with commits c3, c2 and c1, newest first
// WHEN the span is read for each target
// THEN the branch span covers every commit
// AND a commit span is that one row
// AND a range span runs from its older commit to its newer one
// AND a target outside the commits, or the working tree, has no span
#[test]
fn commit_span_is_the_rows_of_the_checked_commits() {
    let targets = [
        (feature(), Some((0, 2))),
        (Target::Commit { sha: "c2".into() }, Some((1, 1))),
        (
            Target::Range {
                from: "c1".into(),
                to: "c2".into(),
            },
            Some((1, 2)),
        ),
        (
            Target::Range {
                from: "x".into(),
                to: "c2".into(),
            },
            None,
        ),
        (Target::WorkingTree, None),
    ];

    for (target, expected) in targets {
        let mut state = branch_ready();
        ui(&mut state, UiMsg::OpenReview(ProjectId(0), target));
        update(
            &mut state,
            Msg::Git(
                JobId(7),
                Ok(GitOutput::Review {
                    files: file(),
                    commits: Some(history_commits()),
                    staging: None,
                }),
            ),
        );

        assert_eq!(commit_span(&review_of(&state, ReviewId(6))), expected);
    }
}

// GIVEN a branch review with every commit checked
// WHEN the user unchecks the newest commit, then the oldest, then the middle one
// THEN the review loads the range c1..c2, then c2..c3, then the commit c3
// AND each load is git job 7 with no state file load
#[test]
fn unchecking_a_commit_of_a_branch_narrows_the_target() {
    let rows = [
        (
            "c3",
            Target::Range {
                from: "c1".into(),
                to: "c2".into(),
            },
        ),
        (
            "c1",
            Target::Range {
                from: "c2".into(),
                to: "c3".into(),
            },
        ),
        ("c2", Target::Commit { sha: "c3".into() }),
    ];

    for (sha, target) in rows {
        let mut state = branch_ready();

        let effects = ui(
            &mut state,
            UiMsg::CheckCommit(ReviewId(4), sha.into(), false),
        );

        assert_eq!(effects, vec![load_at(JobId(7), target)]);
    }
}

// GIVEN a branch review with a mark on a.txt
// WHEN the user unchecks c3 and then marks a.txt as unviewed on the new review
// THEN the first mark is saved under the branch
// AND the new review inherits the mark
// AND the unmark is saved under the branch, not the range
// AND the new review's file list is answered before the unmark
#[test]
fn a_mark_on_a_span_is_saved_under_the_branch() {
    let mut state = branch_ready();

    let marked = ui(
        &mut state,
        UiMsg::MarkViewed(ReviewId(4), "a.txt".into(), true),
    );
    ui(
        &mut state,
        UiMsg::CheckCommit(ReviewId(4), "c3".into(), false),
    );
    answered(&mut state, JobId(7));
    let inherited = review_of(&state, ReviewId(6)).viewed.clone();
    let unmarked = ui(
        &mut state,
        UiMsg::MarkViewed(ReviewId(6), "a.txt".into(), false),
    );

    assert_eq!(
        marked,
        vec![Effect::SaveReviewState(
            Path::new("/r").into(),
            feature(),
            m(&[("a.txt", "b1")]),
        )]
    );
    assert_eq!(inherited, m(&[("a.txt", "b1")]));
    assert_eq!(
        unmarked,
        vec![Effect::SaveReviewState(
            Path::new("/r").into(),
            feature(),
            m(&[]),
        )]
    );
}

// GIVEN a branch review with the range c1..c2 (review 6, job 7)
// WHEN the user checks c3 again
// THEN the target returns to the branch
// AND git job 9 loads the branch with no state file load
// AND the range review's file list is answered before the check
#[test]
fn checking_every_commit_returns_to_the_branch() {
    let mut state = branch_ready();
    ui(
        &mut state,
        UiMsg::CheckCommit(ReviewId(4), "c3".into(), false),
    );
    answered(&mut state, JobId(7));

    let effects = ui(
        &mut state,
        UiMsg::CheckCommit(ReviewId(6), "c3".into(), true),
    );

    assert_eq!(effects, vec![load_at(JobId(9), feature())]);
}

// GIVEN review 8 on the commit c2
// WHEN the user checks c1
// THEN the target becomes the range c1..c2
// AND git job 11 loads that range
// AND review 8's file list is answered before the check
#[test]
fn checking_an_older_commit_extends_a_commit_to_a_range() {
    let mut state = commit_c2_review();
    answered(&mut state, JobId(9));
    assert_eq!(
        review_of(&state, ReviewId(8)).target,
        Target::Commit { sha: "c2".into() }
    );

    let effects = ui(
        &mut state,
        UiMsg::CheckCommit(ReviewId(8), "c1".into(), true),
    );

    assert_eq!(
        effects,
        vec![load_at(
            JobId(11),
            Target::Range {
                from: "c1".into(),
                to: "c2".into(),
            },
        )]
    );
}

// GIVEN review 8 on the commit c2, the only checked commit
// WHEN the user unchecks c2
// THEN nothing happens: the last checked commit stays checked
#[test]
fn the_last_checked_commit_stays_checked() {
    let mut state = commit_c2_review();

    let effects = ui(
        &mut state,
        UiMsg::CheckCommit(ReviewId(8), "c2".into(), false),
    );

    assert!(effects.is_empty());
}

// GIVEN review 8 on the commit c2
// WHEN the user checks "zz", which is not in the history
// THEN nothing happens
#[test]
fn an_unknown_commit_is_ignored() {
    let mut state = commit_c2_review();

    let effects = ui(
        &mut state,
        UiMsg::CheckCommit(ReviewId(8), "zz".into(), true),
    );

    assert!(effects.is_empty());
}

// GIVEN a branch review with every commit checked
// WHEN the user checks through c3 off, c1 off, c1 on, and c3 on
// THEN every review keeps the branch as its history and the three commits
#[test]
fn the_branch_history_survives_every_transition() {
    let mut state = branch_ready();

    ui(
        &mut state,
        UiMsg::CheckCommit(ReviewId(4), "c3".into(), false),
    );
    assert_branch_history(&state, ReviewId(6));

    ui(
        &mut state,
        UiMsg::CheckCommit(ReviewId(6), "c1".into(), false),
    );
    assert_branch_history(&state, ReviewId(8));

    ui(
        &mut state,
        UiMsg::CheckCommit(ReviewId(8), "c1".into(), true),
    );
    assert_branch_history(&state, ReviewId(10));

    ui(
        &mut state,
        UiMsg::CheckCommit(ReviewId(10), "c3".into(), true),
    );
    assert_branch_history(&state, ReviewId(12));
}

// GIVEN the working tree review with commit abc123 and no checks
// WHEN the user checks abc123
// THEN review 4 targets that commit
// AND its history stays the working tree, so no state file is loaded
// WHEN the user unchecks abc123 on review 4
// THEN nothing happens: the last checked commit stays checked
// Superseded 2026-12-22 (second live test): AC 148, unchecking abc123 opens Target::WorkingTree again
#[test]
fn a_commit_of_the_working_tree_keeps_the_working_tree_history() {
    let mut state = review_loaded();

    let effects = ui(
        &mut state,
        UiMsg::CheckCommit(ReviewId(2), "abc123".into(), true),
    );

    assert_eq!(
        effects,
        vec![load_at(
            JobId(5),
            Target::Commit {
                sha: "abc123".into(),
            },
        )]
    );
    let review = review_of(&state, ReviewId(4));
    assert_eq!(
        review.target,
        Target::Commit {
            sha: "abc123".into()
        }
    );
    assert_eq!(review.history, Target::WorkingTree);

    update(
        &mut state,
        Msg::Git(
            JobId(5),
            Ok(GitOutput::Review {
                files: file(),
                commits: Some(commits()),
                staging: None,
            }),
        ),
    );
    let unchecked = ui(
        &mut state,
        UiMsg::CheckCommit(ReviewId(4), "abc123".into(), false),
    );

    assert_eq!(unchecked, vec![load_at(JobId(7), Target::WorkingTree)]);
}
