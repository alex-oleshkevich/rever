use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rever_model::{
    Anchor, Branch, Commit, Draft, DraftId, DraftInput, Effect, FileDiff, FileKind, FileStatus,
    GitOutput, JobId, LineRef, LineSide, Msg, NoticeSource, ProjectId, Repo, Review, ReviewId,
    SavedReview, Source, State, Stored, Target, UiMsg, update,
};

fn sample_repo() -> Repo {
    Repo {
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

fn anchor() -> Anchor {
    Anchor::Line {
        path: "a.txt".into(),
        start: LineRef {
            side: LineSide::New,
            line: 1,
        },
        end: LineRef {
            side: LineSide::New,
            line: 1,
        },
    }
}

fn input(draft_id: Option<DraftId>, body: &str) -> DraftInput {
    DraftInput {
        draft_id,
        anchor: anchor(),
        quote: "+a".into(),
        body: body.into(),
        at: None,
    }
}

fn stored_draft(body: &str) -> Draft {
    Draft {
        draft_id: DraftId::default(),
        anchor: anchor(),
        quote: "+a".into(),
        body: body.into(),
        sent: None,
        at: None,
        outdated: false,
    }
}

fn draft(id: u64, body: &str) -> Draft {
    Draft {
        draft_id: DraftId(id),
        ..stored_draft(body)
    }
}

fn review_of(state: &State, review_id: ReviewId) -> Arc<Review> {
    Arc::clone(&state.reviews[&review_id])
}

fn ui(state: &mut State, msg: UiMsg) -> Vec<Effect> {
    update(state, Msg::Ui(msg))
}

fn project_loaded() -> State {
    let mut state = State::default();
    ui(
        &mut state,
        UiMsg::OpenProject(Source::Local {
            path: PathBuf::from("/r"),
        }),
    );
    update(
        &mut state,
        Msg::Git(JobId(1), Ok(GitOutput::Repo(Arc::new(sample_repo())))),
    );
    state
}

fn review_files_loaded() -> State {
    let mut state = project_loaded();
    update(
        &mut state,
        Msg::Git(
            JobId(3),
            Ok(GitOutput::Review {
                files: file(),
                commits: Some(commits()),
                staging: None,
            }),
        ),
    );
    state
}

fn review_ready() -> State {
    let mut state = review_files_loaded();
    update(
        &mut state,
        Msg::ReviewState(ReviewId(2), SavedReview::default()),
    );
    state
}

fn branch_files_loaded() -> State {
    let mut state = project_loaded();
    ui(&mut state, UiMsg::OpenReview(ProjectId(0), feature()));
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

fn branch_ready() -> State {
    let mut state = branch_files_loaded();
    update(
        &mut state,
        Msg::ReviewState(ReviewId(4), SavedReview::default()),
    );
    state
}

// AC 1: a new draft gets the next id and is saved.
// GIVEN review 2 loaded, its state read, and no drafts
// WHEN a draft without an id is saved
// THEN the review holds that draft as DraftId(4)
// AND one SaveDrafts effect holds that list
#[test]
fn a_new_draft_gets_the_next_id_and_is_saved() {
    let mut state = review_ready();

    let effects = ui(
        &mut state,
        UiMsg::SaveDraft(ReviewId(2), input(None, "Why?")),
    );

    let drafts: Arc<[Draft]> = Arc::from([draft(4, "Why?")]);
    assert_eq!(review_of(&state, ReviewId(2)).drafts, drafts);
    assert_eq!(
        effects,
        vec![Effect::SaveDrafts(
            Path::new("/r").into(),
            Target::WorkingTree,
            drafts,
        )]
    );
}

// AC 2: saving with the id of a draft replaces that draft.
// GIVEN review 2 with draft 4 saved as "Why?"
// WHEN draft 4 is saved with the body "Why now?"
// THEN the review holds one draft, id 4, with the body "Why now?"
// AND one SaveDrafts effect holds that draft
#[test]
fn a_draft_saved_with_its_id_replaces_it() {
    let mut state = review_ready();
    ui(
        &mut state,
        UiMsg::SaveDraft(ReviewId(2), input(None, "Why?")),
    );

    let effects = ui(
        &mut state,
        UiMsg::SaveDraft(ReviewId(2), input(Some(DraftId(4)), "Why now?")),
    );

    let drafts: Arc<[Draft]> = Arc::from([draft(4, "Why now?")]);
    assert_eq!(review_of(&state, ReviewId(2)).drafts, drafts);
    assert_eq!(
        effects,
        vec![Effect::SaveDrafts(
            Path::new("/r").into(),
            Target::WorkingTree,
            drafts,
        )]
    );
}

// AC 3: a draft with an id that is gone is saved as a new draft.
// GIVEN review 2 with no drafts
// WHEN a draft with id 99 is saved
// THEN the review holds it as DraftId(4)
#[test]
fn a_draft_with_an_unknown_id_is_saved_as_new() {
    let mut state = review_ready();

    ui(
        &mut state,
        UiMsg::SaveDraft(ReviewId(2), input(Some(DraftId(99)), "Why?")),
    );

    let drafts: Arc<[Draft]> = Arc::from([draft(4, "Why?")]);
    assert_eq!(review_of(&state, ReviewId(2)).drafts, drafts);
}

// AC 4: a blank draft is not saved.
// GIVEN review 2 with no drafts
// WHEN a draft whose body is " \n" is saved
// THEN the review holds no draft
// AND no effect is returned
#[test]
fn a_blank_draft_is_not_saved() {
    let mut state = review_ready();

    let effects = ui(
        &mut state,
        UiMsg::SaveDraft(ReviewId(2), input(None, " \n")),
    );

    assert!(review_of(&state, ReviewId(2)).drafts.is_empty());
    assert!(effects.is_empty());
}

// AC 5: deleting a draft saves the rest, and a second delete does nothing.
// GIVEN review 2 with draft 4
// WHEN draft 4 is deleted, then deleted again
// THEN the review holds no drafts
// AND the first delete returns one SaveDrafts effect with an empty list
// AND the second delete returns no effect
#[test]
fn deleting_a_draft_saves_the_rest_once() {
    let mut state = review_ready();
    ui(
        &mut state,
        UiMsg::SaveDraft(ReviewId(2), input(None, "Why?")),
    );

    let first = ui(&mut state, UiMsg::DeleteDraft(ReviewId(2), DraftId(4)));
    let second = ui(&mut state, UiMsg::DeleteDraft(ReviewId(2), DraftId(4)));

    assert!(review_of(&state, ReviewId(2)).drafts.is_empty());
    assert_eq!(
        first,
        vec![Effect::SaveDrafts(
            Path::new("/r").into(),
            Target::WorkingTree,
            Arc::from([]),
        )]
    );
    assert!(second.is_empty());
}

// AC 6: drafts read from the state file get new ids in file order.
// GIVEN review 2 loaded, its state not read yet
// WHEN the state arrives with two drafts, "one" and "two"
// THEN the review holds draft 4 "one" and draft 5 "two"
// AND the review is loaded
// AND no effect is returned
#[test]
fn drafts_from_the_state_file_get_new_ids_in_order() {
    let mut state = review_files_loaded();

    let effects = update(
        &mut state,
        Msg::ReviewState(
            ReviewId(2),
            SavedReview {
                drafts: Arc::from([stored_draft("one"), stored_draft("two")]),
                ..Default::default()
            },
        ),
    );

    let review = review_of(&state, ReviewId(2));
    let drafts: Arc<[Draft]> = Arc::from([draft(4, "one"), draft(5, "two")]);
    assert_eq!(review.drafts, drafts);
    assert_eq!(review.stored, Stored::Loaded);
    assert!(effects.is_empty());
}

// AC 7: a draft made before the state is read is saved with the loaded drafts.
// GIVEN review 2 loaded, its state not read yet
// WHEN a draft "Why?" is saved
// THEN no effect is returned
// WHEN the state arrives with the draft "one"
// THEN the review holds "one" and then "Why?"
// AND exactly one SaveDrafts effect holds both
#[test]
fn a_draft_made_before_the_read_is_saved_with_the_loaded_ones() {
    let mut state = review_files_loaded();

    let first = ui(
        &mut state,
        UiMsg::SaveDraft(ReviewId(2), input(None, "Why?")),
    );
    let effects = update(
        &mut state,
        Msg::ReviewState(
            ReviewId(2),
            SavedReview {
                drafts: Arc::from([stored_draft("one")]),
                ..Default::default()
            },
        ),
    );

    assert!(first.is_empty());
    let review = review_of(&state, ReviewId(2));
    let bodies: Vec<&str> = review.drafts.iter().map(|draft| &*draft.body).collect();
    assert_eq!(bodies, ["one", "Why?"]);
    let [Effect::SaveDrafts(_, _, saved)] = effects.as_slice() else {
        panic!("expected exactly one SaveDrafts effect, got {effects:?}");
    };
    let saved_bodies: Vec<&str> = saved.iter().map(|draft| &*draft.body).collect();
    assert_eq!(saved_bodies, ["one", "Why?"]);
}

// AC 8: a problem in the state file is a notice, and the review is loaded.
// GIVEN review 2 loaded, its state not read yet
// WHEN the state arrives with the problem "p"
// THEN one notice from the action source reads "p"
// AND the review is loaded
#[test]
fn a_problem_with_the_state_file_is_a_notice() {
    let mut state = review_files_loaded();

    update(
        &mut state,
        Msg::ReviewState(
            ReviewId(2),
            SavedReview {
                problem: Some("p".into()),
                ..Default::default()
            },
        ),
    );

    assert_eq!(state.notices.len(), 1);
    assert_eq!(state.notices[0].source, NoticeSource::Action);
    assert_eq!(&*state.notices[0].text, "p");
    assert_eq!(review_of(&state, ReviewId(2)).stored, Stored::Loaded);
}

// AC 9: a draft is carried to the review of a commit check, unchanged.
// GIVEN branch review 4 loaded, its state read, and one draft saved on it
// WHEN the user unchecks c3 on review 4
// THEN the new review holds the same drafts, with the same ids
// AND no effect loads a state file
#[test]
fn a_draft_is_carried_to_the_review_of_a_commit_check() {
    let mut state = branch_ready();
    ui(
        &mut state,
        UiMsg::SaveDraft(ReviewId(4), input(None, "Why?")),
    );
    let before = review_of(&state, ReviewId(4)).drafts.clone();

    let effects = ui(
        &mut state,
        UiMsg::CheckCommit(ReviewId(4), "c3".into(), false),
    );

    let checked = state
        .reviews
        .values()
        .find(|review| review.review_id != ReviewId(4) && review.history == feature())
        .unwrap();
    assert_eq!(checked.drafts, before);
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::LoadReviewState(..)))
    );
}

// AC 10: a commit check before the branch review's state arrives loads that state.
// GIVEN branch review 4 loaded, its state not read yet
// WHEN the user unchecks c3 on review 4
// THEN the last effect loads the state file of review 6 on the branch
#[test]
fn a_commit_check_before_the_state_arrives_loads_the_state() {
    let mut state = branch_files_loaded();

    let effects = ui(
        &mut state,
        UiMsg::CheckCommit(ReviewId(4), "c3".into(), false),
    );

    assert_eq!(
        effects.last(),
        Some(&Effect::LoadReviewState(
            ReviewId(6),
            Path::new("/r").into(),
            feature(),
        ))
    );
}

// AC 11: a mark made before the state arrives is kept, and saved once with the loaded marks.
// GIVEN review 2 loaded, its state not read yet
// WHEN a.txt is marked viewed
// THEN a.txt is viewed
// AND no effect is returned
// WHEN the state arrives with old.txt at "b9"
// THEN one SaveReviewState holds a.txt at "b1" and old.txt at "b9"
#[test]
fn a_mark_made_before_the_read_is_saved_once_with_the_loaded_marks() {
    let mut state = review_files_loaded();

    let marked = ui(
        &mut state,
        UiMsg::MarkViewed(ReviewId(2), "a.txt".into(), true),
    );
    assert!(marked.is_empty());
    assert_eq!(review_of(&state, ReviewId(2)).viewed, m(&[("a.txt", "b1")]));

    let effects = update(
        &mut state,
        Msg::ReviewState(
            ReviewId(2),
            SavedReview {
                viewed: m(&[("old.txt", "b9")]),
                ..Default::default()
            },
        ),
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

// AC 11a: a mark made before a commit check is saved when the new review's state arrives.
// GIVEN branch review 4 loaded, its state not read yet, and a.txt marked viewed
// WHEN the user unchecks c3 on review 4
// THEN no SaveReviewState is returned
// WHEN the state of review 6 arrives with old.txt at "b9"
// THEN one SaveReviewState holds a.txt at "b1" and old.txt at "b9", under the branch
#[test]
fn a_mark_made_before_a_commit_check_is_saved_with_the_new_review_state() {
    let mut state = branch_files_loaded();
    let marked = ui(
        &mut state,
        UiMsg::MarkViewed(ReviewId(4), "a.txt".into(), true),
    );

    let checked = ui(
        &mut state,
        UiMsg::CheckCommit(ReviewId(4), "c3".into(), false),
    );
    let effects = update(
        &mut state,
        Msg::ReviewState(
            ReviewId(6),
            SavedReview {
                viewed: m(&[("old.txt", "b9")]),
                ..Default::default()
            },
        ),
    );

    assert!(marked.is_empty());
    assert!(
        !checked
            .iter()
            .any(|effect| matches!(effect, Effect::SaveReviewState(..)))
    );
    assert_eq!(
        effects,
        vec![Effect::SaveReviewState(
            Path::new("/r").into(),
            feature(),
            m(&[("a.txt", "b1"), ("old.txt", "b9")]),
        )]
    );
}

// AC 12: Export asks for the text to be written to the chosen path.
// GIVEN review 2 loaded and its state read
// WHEN Export is sent with "/x/review.md" and the text "t"
// THEN the only effect is WriteExport("/x/review.md", "t")
#[test]
fn export_asks_for_the_text_to_be_written() {
    let mut state = review_ready();

    let effects = ui(
        &mut state,
        UiMsg::Export(PathBuf::from("/x/review.md"), "t".into()),
    );

    assert_eq!(
        effects,
        vec![Effect::WriteExport(
            PathBuf::from("/x/review.md"),
            "t".into()
        )]
    );
}
