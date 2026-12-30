use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rever_model::{
    Branch, Commit, Effect, FileDiff, FileKind, FileLoad, FileStatus, FileText, GitJob, GitOutput,
    JobId, Listing, Msg, OpenFile, ProjectId, Repo, Review, ReviewId, SavedReview, Source, State,
    Target, UiMsg, is_shown, is_viewed, update,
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

fn file_with(blob: &str) -> Arc<[Arc<FileDiff>]> {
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
        blob: blob.into(),
    })])
}

fn file() -> Arc<[Arc<FileDiff>]> {
    file_with("b1")
}

fn commits() -> Arc<[Commit]> {
    Arc::from([Commit {
        sha: "abc123".into(),
        subject: "Add a".into(),
    }])
}

fn m(pairs: &[(&str, &str)]) -> Arc<BTreeMap<Arc<str>, Arc<str>>> {
    Arc::new(
        pairs
            .iter()
            .map(|(path, blob)| (Arc::from(*path), Arc::from(*blob)))
            .collect(),
    )
}

fn review_of(state: &State, review_id: ReviewId) -> Arc<Review> {
    Arc::clone(&state.reviews[&review_id])
}

fn ui(state: &mut State, msg: UiMsg) -> Vec<Effect> {
    update(state, Msg::Ui(msg))
}

fn opened(path: &str) -> State {
    let mut state = State::default();
    ui(
        &mut state,
        UiMsg::OpenProject(Source::Local {
            path: PathBuf::from(path),
        }),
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
        staging: None,
    };
    update(&mut state, Msg::Git(JobId(3), Ok(output)));
    state
}

// GIVEN review 2 with a.txt at blob "b1"
// WHEN the saved marks are "{}", "a.txt at b1", "a.txt at b0", or "b.txt at b1"
// THEN a.txt is viewed only in the "a.txt at b1" case
// AND a.txt is shown whether or not viewed files are hidden, except that
//     hidden viewed files drop out
#[test]
fn a_file_is_viewed_only_at_its_blob() {
    let cases = [
        (m(&[]), false),
        (m(&[("a.txt", "b1")]), true),
        (m(&[("a.txt", "b0")]), false),
        (m(&[("b.txt", "b1")]), false),
    ];

    for (viewed, expected) in cases {
        let mut state = review_loaded();
        update(
            &mut state,
            Msg::ReviewState(
                ReviewId(2),
                SavedReview {
                    viewed,
                    ..Default::default()
                },
            ),
        );
        let review = review_of(&state, ReviewId(2));
        let file = &review.files[0];

        assert_eq!(is_viewed(&review, file), expected);
        assert!(is_shown(&review, file, false));
        assert_eq!(is_shown(&review, file, true), !expected);
    }
}

// GIVEN review 2 with a.txt at blob "b1" and no marks
// WHEN the user marks a.txt as viewed
// THEN a.txt is viewed at blob "b1"
// AND the state file of the working tree saves that mark
#[test]
fn marking_a_file_saves_its_blob() {
    let mut state = review_loaded();
    update(
        &mut state,
        Msg::ReviewState(ReviewId(2), SavedReview::default()),
    );

    let effects = ui(
        &mut state,
        UiMsg::MarkViewed(ReviewId(2), "a.txt".into(), true),
    );

    assert_eq!(review_of(&state, ReviewId(2)).viewed, m(&[("a.txt", "b1")]));
    assert_eq!(
        effects,
        vec![Effect::SaveReviewState(
            Path::new("/r").into(),
            Target::WorkingTree,
            m(&[("a.txt", "b1")]),
        )]
    );
}

// GIVEN a.txt marked as viewed
// WHEN the user marks it again
// THEN nothing is saved
// AND the marks stay as they were
#[test]
fn marking_a_viewed_file_again_changes_nothing() {
    let mut state = review_loaded();
    update(
        &mut state,
        Msg::ReviewState(ReviewId(2), SavedReview::default()),
    );
    ui(
        &mut state,
        UiMsg::MarkViewed(ReviewId(2), "a.txt".into(), true),
    );

    let effects = ui(
        &mut state,
        UiMsg::MarkViewed(ReviewId(2), "a.txt".into(), true),
    );

    assert!(effects.is_empty());
    assert_eq!(review_of(&state, ReviewId(2)).viewed, m(&[("a.txt", "b1")]));
}

// GIVEN a.txt marked as viewed
// WHEN the user unmarks it
// THEN no marks remain
// AND the state file saves an empty map
#[test]
fn unmarking_clears_the_mark_and_saves_an_empty_map() {
    let mut state = review_loaded();
    update(
        &mut state,
        Msg::ReviewState(ReviewId(2), SavedReview::default()),
    );
    ui(
        &mut state,
        UiMsg::MarkViewed(ReviewId(2), "a.txt".into(), true),
    );

    let effects = ui(
        &mut state,
        UiMsg::MarkViewed(ReviewId(2), "a.txt".into(), false),
    );

    assert!(review_of(&state, ReviewId(2)).viewed.is_empty());
    assert_eq!(
        effects,
        vec![Effect::SaveReviewState(
            Path::new("/r").into(),
            Target::WorkingTree,
            m(&[]),
        )]
    );
}

// GIVEN review 2 with a.txt and no marks
// WHEN the user unmarks a.txt, marks zzz.txt, which is not in the review,
//     and marks a.txt on review 9, which does not exist
// THEN each message returns no effect
// AND no mark is made
#[test]
fn marks_for_unknown_files_or_reviews_are_ignored() {
    let mut state = review_loaded();

    let unmark = ui(
        &mut state,
        UiMsg::MarkViewed(ReviewId(2), "a.txt".into(), false),
    );
    let unknown_file = ui(
        &mut state,
        UiMsg::MarkViewed(ReviewId(2), "zzz.txt".into(), true),
    );
    let unknown_review = ui(
        &mut state,
        UiMsg::MarkViewed(ReviewId(9), "a.txt".into(), true),
    );

    assert!(unmark.is_empty());
    assert!(unknown_file.is_empty());
    assert!(unknown_review.is_empty());
    assert!(review_of(&state, ReviewId(2)).viewed.is_empty());
}

// GIVEN a.txt marked as viewed at blob "b1"
// WHEN the whitespace setting reloads review 2 and a.txt now has blob "b2"
// THEN the mark stays at "b1"
// AND a.txt is not viewed at its new blob
// AND no save is sent
#[test]
fn a_mark_is_kept_when_the_blob_changes_on_reload() {
    let mut state = review_loaded();
    update(
        &mut state,
        Msg::ReviewState(ReviewId(2), SavedReview::default()),
    );
    ui(
        &mut state,
        UiMsg::MarkViewed(ReviewId(2), "a.txt".into(), true),
    );
    ui(&mut state, UiMsg::HideWhitespace(true));

    let effects = update(
        &mut state,
        Msg::Git(
            JobId(4),
            Ok(GitOutput::Review {
                files: file_with("b2"),
                commits: Some(commits()),
                staging: None,
            }),
        ),
    );

    let review = review_of(&state, ReviewId(2));
    assert_eq!(review.viewed, m(&[("a.txt", "b1")]));
    assert!(!is_viewed(&review, &review.files[0]));
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::SaveReviewState(..)))
    );
}

// GIVEN a fresh state
// WHEN the repository of /r loads with the working tree as its default target
// THEN the last effect loads the state file of review 2's working tree
// AND review 2 has no marks, no listing and no open file
#[test]
fn opening_a_review_asks_for_its_saved_marks() {
    let mut state = opened("/r");
    let repo = sample_repo(
        true,
        Some("refs/heads/feature"),
        Some("refs/remotes/origin/main"),
    );

    let effects = update(
        &mut state,
        Msg::Git(JobId(1), Ok(GitOutput::Repo(Arc::new(repo)))),
    );

    assert_eq!(
        effects.last(),
        Some(&Effect::LoadReviewState(
            ReviewId(2),
            Path::new("/r").into(),
            Target::WorkingTree,
        ))
    );
    let review = review_of(&state, ReviewId(2));
    assert_eq!(review.history, Target::WorkingTree);
    assert!(review.viewed.is_empty());
    assert_eq!(review.listing, Listing::Idle);
    assert_eq!(review.open_file, None);
}

// GIVEN review 2 loaded with no marks
// WHEN the state file holds a.txt at "b1" and old.txt at "b9"
// THEN both marks are shown
// AND no effect is returned
#[test]
fn saved_marks_fill_an_empty_review() {
    let mut state = review_loaded();

    let effects = update(
        &mut state,
        Msg::ReviewState(
            ReviewId(2),
            SavedReview {
                viewed: m(&[("a.txt", "b1"), ("old.txt", "b9")]),
                ..Default::default()
            },
        ),
    );

    assert_eq!(
        review_of(&state, ReviewId(2)).viewed,
        m(&[("a.txt", "b1"), ("old.txt", "b9")])
    );
    assert!(effects.is_empty());
}

// GIVEN review 2 loaded, and a.txt marked before the state file arrives
// WHEN the state file arrives with a.txt at "b0" and old.txt at "b9"
// THEN the mark made in memory wins: a.txt at "b1"
// AND old.txt at "b9" is kept
// AND the merged marks are saved
#[test]
fn a_mark_made_before_the_file_loads_survives() {
    let mut state = review_loaded();
    ui(
        &mut state,
        UiMsg::MarkViewed(ReviewId(2), "a.txt".into(), true),
    );

    let effects = update(
        &mut state,
        Msg::ReviewState(
            ReviewId(2),
            SavedReview {
                viewed: m(&[("a.txt", "b0"), ("old.txt", "b9")]),
                ..Default::default()
            },
        ),
    );

    assert_eq!(
        review_of(&state, ReviewId(2)).viewed,
        m(&[("a.txt", "b1"), ("old.txt", "b9")])
    );
    assert_eq!(
        effects,
        vec![Effect::SaveReviewState(
            Path::new("/r").into(),
            Target::WorkingTree,
            m(&[("a.txt", "b1"), ("old.txt", "b9")]),
        )]
    );
}

// GIVEN review 2 loaded
// WHEN the state file of review 9, which does not exist, arrives
// THEN no effect is returned
// AND review 2 has no marks
#[test]
fn marks_loaded_for_another_review_are_ignored() {
    let mut state = review_loaded();

    let effects = update(
        &mut state,
        Msg::ReviewState(
            ReviewId(9),
            SavedReview {
                viewed: m(&[("a.txt", "b1")]),
                ..Default::default()
            },
        ),
    );

    assert!(effects.is_empty());
    assert!(review_of(&state, ReviewId(2)).viewed.is_empty());
}

// GIVEN a fresh state
// WHEN the user hides viewed files, hides them again, then shows them
// THEN the flag is true, true, then false
// AND no effect is returned
#[test]
fn hide_viewed_is_a_session_flag() {
    let mut state = State::default();

    let first = ui(&mut state, UiMsg::HideViewed(true));
    let hidden_again = state.hide_viewed;
    let second = ui(&mut state, UiMsg::HideViewed(true));
    let hidden = state.hide_viewed;
    let third = ui(&mut state, UiMsg::HideViewed(false));

    assert!(first.is_empty() && second.is_empty() && third.is_empty());
    assert!(hidden_again);
    assert!(hidden);
    assert!(!state.hide_viewed);
}

// GIVEN review 2 loaded
// WHEN the user asks for the file list twice
// THEN the first request starts listing as job 4
// AND the second request starts nothing
#[test]
fn listing_files_starts_once() {
    let mut state = review_loaded();

    let first = ui(&mut state, UiMsg::ListFiles(ReviewId(2)));
    let listing = review_of(&state, ReviewId(2)).listing.clone();
    let second = ui(&mut state, UiMsg::ListFiles(ReviewId(2)));

    assert_eq!(listing, Listing::Loading { job_id: JobId(4) });
    assert_eq!(
        first,
        vec![Effect::Git(
            JobId(4),
            GitJob::ListFiles {
                repo: Path::new("/r").into(),
                target: Target::WorkingTree,
            },
        )]
    );
    assert!(second.is_empty());
}

// GIVEN the file list of review 2 loading as job 4
// WHEN git returns two paths
// THEN the listing is ready with those paths
// AND no effect is returned
#[test]
fn a_listing_holds_its_paths() {
    let mut state = review_loaded();
    ui(&mut state, UiMsg::ListFiles(ReviewId(2)));
    let paths: Arc<[Arc<str>]> = Arc::from([Arc::from("a.txt"), Arc::from("b/c.txt")]);

    let effects = update(
        &mut state,
        Msg::Git(JobId(4), Ok(GitOutput::Paths(paths.clone()))),
    );

    assert_eq!(
        review_of(&state, ReviewId(2)).listing,
        Listing::Ready(paths)
    );
    assert!(effects.is_empty());
}

// GIVEN the file list of review 2 loading as job 4
// WHEN git fails with "git: fatal: bad"
// THEN the listing failed with that error
#[test]
fn a_failed_listing_holds_its_error() {
    let mut state = review_loaded();
    ui(&mut state, UiMsg::ListFiles(ReviewId(2)));

    update(
        &mut state,
        Msg::Git(JobId(4), Err("git: fatal: bad".into())),
    );

    assert_eq!(
        review_of(&state, ReviewId(2)).listing,
        Listing::Failed("git: fatal: bad".into())
    );
}

// GIVEN the file list of review 2 failed
// WHEN the user asks for the file list again
// THEN the listing starts again as job 5
#[test]
fn a_failed_listing_is_retried_by_the_next_request() {
    let mut state = review_loaded();
    ui(&mut state, UiMsg::ListFiles(ReviewId(2)));
    update(
        &mut state,
        Msg::Git(JobId(4), Err("git: fatal: bad".into())),
    );

    let effects = ui(&mut state, UiMsg::ListFiles(ReviewId(2)));

    assert_eq!(
        review_of(&state, ReviewId(2)).listing,
        Listing::Loading { job_id: JobId(5) }
    );
    assert_eq!(
        effects,
        vec![Effect::Git(
            JobId(5),
            GitJob::ListFiles {
                repo: Path::new("/r").into(),
                target: Target::WorkingTree,
            },
        )]
    );
}

// GIVEN review 2 loaded
// WHEN the user opens b.txt
// THEN b.txt is open, loading as job 4
// AND git job 4 reads b.txt from the working tree
#[test]
fn opening_a_file_starts_reading_it() {
    let mut state = review_loaded();

    let effects = ui(&mut state, UiMsg::OpenFile(ReviewId(2), "b.txt".into()));

    assert_eq!(
        review_of(&state, ReviewId(2)).open_file,
        Some(OpenFile {
            path: "b.txt".into(),
            load: FileLoad::Loading { job_id: JobId(4) },
        })
    );
    assert_eq!(
        effects,
        vec![Effect::Git(
            JobId(4),
            GitJob::ReadFile {
                repo: Path::new("/r").into(),
                target: Target::WorkingTree,
                path: "b.txt".into(),
            },
        )]
    );
}

// GIVEN b.txt open, loading as job 4
// WHEN the user opens c.txt
// THEN job 4 is cancelled
// AND git job 5 reads c.txt
// AND the open file is c.txt
#[test]
fn opening_another_file_cancels_the_read() {
    let mut state = review_loaded();
    ui(&mut state, UiMsg::OpenFile(ReviewId(2), "b.txt".into()));

    let effects = ui(&mut state, UiMsg::OpenFile(ReviewId(2), "c.txt".into()));

    assert_eq!(
        effects,
        vec![
            Effect::Cancel(JobId(4)),
            Effect::Git(
                JobId(5),
                GitJob::ReadFile {
                    repo: Path::new("/r").into(),
                    target: Target::WorkingTree,
                    path: "c.txt".into(),
                },
            ),
        ]
    );
    assert_eq!(
        review_of(&state, ReviewId(2)).open_file,
        Some(OpenFile {
            path: "c.txt".into(),
            load: FileLoad::Loading { job_id: JobId(5) },
        })
    );
}

// GIVEN b.txt open, loading as job 4
// WHEN git returns the text "b\n"
// THEN the file is ready with that text
#[test]
fn a_file_read_holds_its_text() {
    let mut state = review_loaded();
    ui(&mut state, UiMsg::OpenFile(ReviewId(2), "b.txt".into()));

    update(
        &mut state,
        Msg::Git(JobId(4), Ok(GitOutput::File(FileText::Text("b\n".into())))),
    );

    assert_eq!(
        review_of(&state, ReviewId(2)).open_file,
        Some(OpenFile {
            path: "b.txt".into(),
            load: FileLoad::Ready(FileText::Text("b\n".into())),
        })
    );
}

// GIVEN b.txt open, loading as job 4
// WHEN git fails because b.txt is not in HEAD
// THEN the file failed with git's error
#[test]
fn a_failed_file_read_holds_git_error() {
    let mut state = review_loaded();
    ui(&mut state, UiMsg::OpenFile(ReviewId(2), "b.txt".into()));

    update(
        &mut state,
        Msg::Git(
            JobId(4),
            Err("git: fatal: path 'b.txt' does not exist in 'HEAD'".into()),
        ),
    );

    assert_eq!(
        review_of(&state, ReviewId(2)).open_file,
        Some(OpenFile {
            path: "b.txt".into(),
            load: FileLoad::Failed("git: fatal: path 'b.txt' does not exist in 'HEAD'".into()),
        })
    );
}

// GIVEN b.txt open, loading as job 4
// WHEN the user closes the file, then closes it again
// THEN no file is open
// AND the first close cancels job 4
// AND the second close does nothing
#[test]
fn closing_the_file_cancels_its_read_once() {
    let mut state = review_loaded();
    ui(&mut state, UiMsg::OpenFile(ReviewId(2), "b.txt".into()));

    let first = ui(&mut state, UiMsg::CloseFile(ReviewId(2)));
    let second = ui(&mut state, UiMsg::CloseFile(ReviewId(2)));

    assert_eq!(review_of(&state, ReviewId(2)).open_file, None);
    assert_eq!(first, vec![Effect::Cancel(JobId(4))]);
    assert!(second.is_empty());
}

// GIVEN review 2 with a file list loading as job 4 and b.txt open as job 5
// WHEN the user opens the branch feature against origin/main
// THEN the file list is cancelled first, then the file read
// AND the last effect loads the state file of the new branch review
#[test]
fn leaving_the_review_cancels_its_listing_and_read() {
    let mut state = review_loaded();
    ui(&mut state, UiMsg::ListFiles(ReviewId(2)));
    ui(&mut state, UiMsg::OpenFile(ReviewId(2), "b.txt".into()));
    let feature = Target::Branch {
        base: "refs/remotes/origin/main".into(),
        head: "refs/heads/feature".into(),
    };

    let effects = ui(&mut state, UiMsg::OpenReview(ProjectId(0), feature.clone()));

    assert_eq!(
        effects[..2],
        [Effect::Cancel(JobId(4)), Effect::Cancel(JobId(5))]
    );
    assert_eq!(
        effects.last(),
        Some(&Effect::LoadReviewState(
            ReviewId(6),
            Path::new("/r").into(),
            feature,
        ))
    );
}
