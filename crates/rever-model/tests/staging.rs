use std::path::{Path, PathBuf};
use std::sync::Arc;

use rever_model::{
    Anchor, Branch, Change, Commit, DraftInput, Effect, Entry, FileDiff, FileKind, FileStatus,
    Files, GitAction, GitJob, GitOutput, GitWrite, JobId, LineRef, LineSide, Msg, NoticeSource,
    Part, ProjectId, Repo, ReviewId, SavedMessage, SavedReview, Source, Staging, State, Target,
    UiMsg, Work, WriteError, batch_ssh, blocked, plain_output, read_status, update,
};

const PLAIN_LINES: usize = 50;
const KEPT_LINES: usize = 40;
const LONG_LINE_CHARS: usize = 5_000;
const KEPT_CHARS: usize = 4_000;

fn ui(state: &mut State, msg: UiMsg) -> Vec<Effect> {
    update(state, Msg::Ui(msg))
}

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

fn feature() -> Target {
    Target::Branch {
        base: "refs/remotes/origin/main".into(),
        head: "refs/heads/feature".into(),
    }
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

fn entry(path: &str, status: FileStatus, blob: &str) -> Entry {
    Entry {
        path: path.into(),
        old_path: None,
        status,
        mode: 0o100644,
        blob: blob.into(),
        blocked: None,
    }
}

fn modified(path: &str) -> Entry {
    entry(path, FileStatus::Modified, "b1")
}

fn blocked_entry(path: &str, text: &'static str) -> Entry {
    Entry {
        blocked: Some(text),
        ..modified(path)
    }
}

fn staging(staged: &[Entry], unstaged: &[Entry]) -> Staging {
    Staging {
        head: "aa".into(),
        branch: Some("main".into()),
        staged: staged.into(),
        unstaged: unstaged.into(),
        ..Default::default()
    }
}

fn base_staging() -> Staging {
    staging(
        &[entry("new.txt", FileStatus::Added, "n1")],
        &[modified("a.txt")],
    )
}

fn diff(old_path: &str, new_path: &str, status: FileStatus) -> Arc<FileDiff> {
    Arc::new(FileDiff {
        old_path: old_path.into(),
        new_path: new_path.into(),
        status,
        old_mode: 0o100644,
        new_mode: 0o100644,
        kind: FileKind::Text,
        added: 1,
        removed: 0,
        patch: "".into(),
        generated: false,
        full_context: true,
        blob: "b1".into(),
    })
}

fn screen(paths: &[&str]) -> Arc<[Arc<FileDiff>]> {
    paths
        .iter()
        .map(|path| diff(path, path, FileStatus::Modified))
        .collect()
}

fn opened(hide_whitespace: bool) -> State {
    let mut state = State::default();
    if hide_whitespace {
        ui(&mut state, UiMsg::HideWhitespace(true));
    }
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

fn loaded_unread(staging: Staging, files: Arc<[Arc<FileDiff>]>) -> State {
    let mut state = opened(false);
    update(
        &mut state,
        Msg::Git(
            JobId(3),
            Ok(GitOutput::Review {
                files,
                commits: Some(commits()),
                staging: Some(Arc::new(staging)),
            }),
        ),
    );
    state
}

fn ready(hide_whitespace: bool, staging: Staging, files: Arc<[Arc<FileDiff>]>) -> State {
    let mut state = opened(hide_whitespace);
    update(
        &mut state,
        Msg::Git(
            JobId(3),
            Ok(GitOutput::Review {
                files,
                commits: Some(commits()),
                staging: Some(Arc::new(staging)),
            }),
        ),
    );
    update(
        &mut state,
        Msg::ReviewState(ReviewId(2), SavedReview::default()),
    );
    state
}

fn branch_loading() -> State {
    let mut state = opened(false);
    ui(&mut state, UiMsg::OpenReview(ProjectId(0), feature()));
    state
}

fn branch_ready() -> State {
    let mut state = branch_loading();
    update(
        &mut state,
        Msg::Git(
            JobId(5),
            Ok(GitOutput::Review {
                files: screen(&["a.txt"]),
                commits: Some(history_commits()),
                staging: None,
            }),
        ),
    );
    update(
        &mut state,
        Msg::ReviewState(ReviewId(4), SavedReview::default()),
    );
    state
}

fn job_of(effects: &[Effect]) -> JobId {
    effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Git(job_id, _) | Effect::Write(job_id, _) => Some(*job_id),
            _ => None,
        })
        .expect("an effect that starts a job")
}

fn reload_fails(mut state: State) -> State {
    let effects = ui(&mut state, UiMsg::ShowPart(ReviewId(2), Part::Staged));
    update(&mut state, Msg::Git(job_of(&effects), Err("boom".into())));
    state
}

fn shown_staged(mut state: State) -> State {
    let effects = ui(&mut state, UiMsg::ShowPart(ReviewId(2), Part::Staged));
    let review = Arc::clone(&state.reviews[&ReviewId(2)]);
    update(
        &mut state,
        Msg::Git(
            job_of(&effects),
            Ok(GitOutput::Review {
                files: Arc::clone(&review.files),
                commits: Some(commits()),
                staging: Some(Arc::clone(&review.staging)),
            }),
        ),
    );
    state
}

fn running(mut state: State) -> State {
    ui(
        &mut state,
        UiMsg::Write(ReviewId(2), JobId(3), stage("a.txt")),
    );
    state
}

fn stage(path: &str) -> Change {
    Change::Stage(Files::One(path.into()))
}

fn unstage(path: &str) -> Change {
    Change::Unstage(Files::One(path.into()))
}

fn commit(text: &str) -> Change {
    Change::Commit(text.into())
}

fn status(records: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::new();
    for record in records {
        out.extend_from_slice(record);
        out.push(b'\0');
    }
    out
}

fn listed(entries: &[Entry]) -> Vec<(&str, FileStatus)> {
    entries
        .iter()
        .map(|entry| (&*entry.path, entry.status))
        .collect()
}

fn draft_input(body: &str) -> DraftInput {
    DraftInput {
        draft_id: None,
        anchor: Anchor::Line {
            path: "a.txt".into(),
            start: LineRef {
                side: LineSide::New,
                line: 1,
            },
            end: LineRef {
                side: LineSide::New,
                line: 1,
            },
        },
        quote: "+a".into(),
        body: body.into(),
        at: None,
    }
}

// AC 1: the status splits into the staged and unstaged lists.
// GIVEN a status with a staged and an unstaged file, a deleted file, a rename and two untracked paths
// WHEN the status is read
// THEN head is "aa" and branch is "main"
// AND the staged list is both.txt Modified and name.txt Renamed from old.txt, blob "i3"
// AND the unstaged list is both.txt, gone.txt Deleted, n.txt Added with no blob, and name.txt Modified without an old path
#[test]
fn status_splits_into_staged_and_unstaged_lists() {
    let staging = read_status(&status(&[
        b"# branch.oid aa",
        b"# branch.head main",
        b"1 MM N... 100644 100644 100644 h1 i1 both.txt",
        b"1 .D N... 100644 100644 000000 h2 h2 gone.txt",
        b"2 RM N... 100644 100644 100644 h3 i3 R90 name.txt",
        b"old.txt",
        b"? n.txt",
        b"? nested/",
    ]));

    assert_eq!(&*staging.head, "aa");
    assert_eq!(staging.branch.as_deref(), Some("main"));
    assert_eq!(
        listed(&staging.staged),
        [
            ("both.txt", FileStatus::Modified),
            ("name.txt", FileStatus::Renamed)
        ]
    );
    assert_eq!(&*staging.staged[0].blob, "i1");
    assert_eq!(staging.staged[1].old_path.as_deref(), Some("old.txt"));
    assert_eq!(&*staging.staged[1].blob, "i3");
    assert_eq!(
        listed(&staging.unstaged),
        [
            ("both.txt", FileStatus::Modified),
            ("gone.txt", FileStatus::Deleted),
            ("n.txt", FileStatus::Added),
            ("name.txt", FileStatus::Modified)
        ]
    );
    assert_eq!(&*staging.unstaged[2].blob, "");
    assert_eq!(staging.unstaged[3].old_path, None);
}

// AC 2: added, deleted and renamed files take the right status in each list.
// GIVEN an added file that is deleted on disk, an intent-to-add file, a file deleted in the index but on disk, an untracked file, and a file renamed on disk
// WHEN the status is read
// THEN staged has ad Added and kept Deleted
// AND unstaged has ad Deleted, ita Added, kept Added, and new.txt Renamed from old.txt
#[test]
fn status_pairs_added_deleted_and_renamed_files() {
    let staging = read_status(&status(&[
        b"# branch.oid aa",
        b"# branch.head main",
        b"1 AD N... 000000 100644 000000 h0 i0 ad",
        b"1 .A N... 000000 000000 100644 h0 i0 ita",
        b"1 D. N... 100644 000000 000000 h0 i0 kept",
        b"? kept",
        b"2 .R N... 100644 100644 100644 h0 i0 R90 new.txt",
        b"old.txt",
    ]));

    assert_eq!(
        listed(&staging.staged),
        [("ad", FileStatus::Added), ("kept", FileStatus::Deleted)]
    );
    assert_eq!(
        listed(&staging.unstaged),
        [
            ("ad", FileStatus::Deleted),
            ("ita", FileStatus::Added),
            ("kept", FileStatus::Added),
            ("new.txt", FileStatus::Renamed)
        ]
    );
    assert_eq!(staging.unstaged[3].old_path.as_deref(), Some("old.txt"));
}

// AC 1a: a status with no commit and a detached head has no head or branch, and staged files follow the tree order.
// GIVEN a status with no commit and a detached head, and two added files, a.txt then dir/x, in git's order
// WHEN the status is read
// THEN head is "" and branch is None
// AND the staged list is dir/x, then a.txt
#[test]
fn a_status_with_no_commit_lists_the_tree_in_order() {
    let staging = read_status(&status(&[
        b"# branch.oid (initial)",
        b"# branch.head (detached)",
        b"1 A. N... 000000 100644 100644 0000000 i1 a.txt",
        b"1 A. N... 000000 100644 100644 0000000 i2 dir/x",
    ]));

    assert_eq!(&*staging.head, "");
    assert_eq!(staging.branch, None);
    assert_eq!(
        listed(&staging.staged),
        [("dir/x", FileStatus::Added), ("a.txt", FileStatus::Added)]
    );
}

// AC 1b: a rename whose old name isn't UTF-8 is blocked, staged and unstaged.
// GIVEN a staged rename and an unstaged rename, each from a name that is "lat" and then the byte 0xE9
// WHEN the status is read
// THEN both entries are blocked with "Its name isn't UTF-8. Use a terminal"
#[test]
fn a_rename_from_a_name_that_is_not_utf_8_is_blocked_both_ways() {
    let staging = read_status(&status(&[
        b"# branch.oid aa",
        b"# branch.head main",
        b"2 R. N... 100644 100644 100644 h0 i0 R100 new.txt",
        b"lat\xe9",
        b"2 .R N... 100644 100644 100644 h0 i0 R90 new2.txt",
        b"lat\xe9",
    ]));

    let text = Some("Its name isn't UTF-8. Use a terminal");
    assert_eq!(staging.staged[0].blocked, text);
    assert_eq!(staging.unstaged[0].blocked, text);
}

// AC 1c: a staged deletion and a staged copy have no old path, and an unstaged rename keeps its old path.
// GIVEN a staged deletion of b.txt with an unstaged rename of b.txt from a.txt, and a staged copy of f.txt to copy.txt
// WHEN the status is read
// THEN staged is b.txt Deleted and copy.txt Added, neither with an old path
// AND unstaged is b.txt Renamed from a.txt
#[test]
fn a_staged_deletion_and_a_copy_have_no_old_path() {
    let staging = read_status(&status(&[
        b"# branch.oid aa",
        b"# branch.head main",
        b"2 DR N... 100644 000000 100644 h1 i1 R100 b.txt",
        b"a.txt",
        b"2 C. N... 100644 100644 100644 h2 i2 C100 copy.txt",
        b"f.txt",
    ]));

    assert_eq!(
        listed(&staging.staged),
        [
            ("b.txt", FileStatus::Deleted),
            ("copy.txt", FileStatus::Added)
        ]
    );
    assert_eq!(staging.staged[0].old_path, None);
    assert_eq!(staging.staged[1].old_path, None);
    assert_eq!(listed(&staging.unstaged), [("b.txt", FileStatus::Renamed)]);
    assert_eq!(staging.unstaged[0].old_path.as_deref(), Some("a.txt"));
}

// AC 3: a submodule with changes inside is blocked until it is committed.
// GIVEN an unstaged submodule whose field reads S.M.
// WHEN the status is read
// THEN that entry is blocked with "Commit inside the submodule first"
#[test]
fn a_submodule_with_changes_inside_is_blocked() {
    let staging = read_status(&status(&[
        b"# branch.oid aa",
        b"# branch.head main",
        b"1 .M S.M. 160000 160000 160000 c c sub",
    ]));

    assert_eq!(
        staging.unstaged[0].blocked,
        Some("Commit inside the submodule first")
    );
}

// AC 3: a submodule with only a new commit is not blocked.
// GIVEN an unstaged submodule whose field reads SC..
// WHEN the status is read
// THEN that entry is not blocked
#[test]
fn a_submodule_with_a_new_commit_is_not_blocked() {
    let staging = read_status(&status(&[
        b"# branch.oid aa",
        b"# branch.head main",
        b"1 .M SC.. 160000 160000 160000 c c sub",
    ]));

    assert_eq!(staging.unstaged[0].blocked, None);
}

// AC 3: a name that isn't UTF-8 is blocked.
// GIVEN an untracked path whose bytes are "lat" and then 0xE9
// WHEN the status is read
// THEN that entry is blocked with "Its name isn't UTF-8. Use a terminal"
#[test]
fn a_name_that_is_not_utf_8_is_blocked() {
    let staging = read_status(&status(&[
        b"# branch.oid aa",
        b"# branch.head main",
        b"? lat\xe9",
    ]));

    assert_eq!(
        staging.unstaged[0].blocked,
        Some("Its name isn't UTF-8. Use a terminal")
    );
}

// AC 4: a conflicted status shows All when the staged part was asked for.
// GIVEN working tree review 2 read, with a.txt unstaged
// WHEN the staged part is shown
// AND the load answers with a status that has a conflict
// THEN review 2 shows the All part
// AND review 2 holds the conflicts
#[test]
fn a_conflicted_status_shows_all_instead_of_the_staged_part() {
    let mut state = ready(
        false,
        staging(&[], &[modified("a.txt")]),
        screen(&["a.txt"]),
    );
    let effects = ui(&mut state, UiMsg::ShowPart(ReviewId(2), Part::Staged));
    let conflicted = read_status(&status(&[
        b"# branch.oid aa",
        b"# branch.head main",
        b"u UU N... 100644 100644 100644 100644 a b c x.rs",
    ]));

    update(
        &mut state,
        Msg::Git(
            job_of(&effects),
            Ok(GitOutput::Review {
                files: screen(&["a.txt"]),
                commits: Some(commits()),
                staging: Some(Arc::new(conflicted)),
            }),
        ),
    );

    let review = &state.reviews[&ReviewId(2)];
    assert!(review.staging.conflicts);
    assert_eq!(review.part, Part::All);
}

fn check(mut state: State, review_id: ReviewId, change: Change, text: Option<&str>) {
    let found = blocked(
        &state.projects[0],
        &state.reviews[&review_id],
        state.hide_whitespace,
        &change,
    );
    assert_eq!(found.as_deref(), text, "{change:?}");

    let effects = ui(
        &mut state,
        UiMsg::Write(review_id, JobId(3), change.clone()),
    );
    assert_eq!(effects.is_empty(), text.is_some(), "{change:?}");
}

fn f() -> Entry {
    modified("f.txt")
}

fn back() -> Entry {
    modified("back.txt")
}

fn a_b() -> [Entry; 2] {
    [modified("a.txt"), modified("b.txt")]
}

fn sub() -> Entry {
    blocked_entry("sub", "Commit inside the submodule first")
}

fn lat() -> Entry {
    blocked_entry("lat", "Its name isn't UTF-8. Use a terminal")
}

fn merge(staging: Staging) -> Staging {
    Staging {
        unfinished: Some("merge"),
        ..staging
    }
}

fn conflicted(unstaged: &[Entry]) -> Staging {
    Staging {
        conflicts: true,
        ..staging(&[], unstaged)
    }
}

fn screen_ab() -> Arc<[Arc<FileDiff>]> {
    screen(&["a.txt", "b.txt"])
}

fn no_files() -> Arc<[Arc<FileDiff>]> {
    screen(&[])
}

// AC 5: a change that can't run says why, and the first row that fits gives the text.
// GIVEN each row of the table, built as its own state
// WHEN the change is checked with blocked
// THEN the text is the row's text, and a Write of that change gives no effect
// AND where a row's next row can hold too, the text is still the row's own
// Added 2026-12-23 (E25): Unstage(All) with one staged entry that is blocked gives that entry's text
#[test]
fn a_blocked_change_names_the_first_row_that_fits() {
    let wt = ReviewId(2);
    let branch = ReviewId(4);
    let all = || Change::Stage(Files::All);

    check(
        branch_ready(),
        branch,
        all(),
        Some("Open the uncommitted changes first"),
    );
    check(
        branch_loading(),
        branch,
        all(),
        Some("Open the uncommitted changes first"),
    );
    check(opened(false), wt, all(), Some("Wait for git to finish"));
    check(
        running(ready(false, staging(&[f()], &a_b()), screen_ab())),
        wt,
        all(),
        Some("Wait for git to finish"),
    );
    check(
        reload_fails(running(ready(false, staging(&[f()], &a_b()), screen_ab()))),
        wt,
        all(),
        Some("Wait for git to finish"),
    );
    let mut failed = opened(false);
    update(&mut failed, Msg::Git(JobId(3), Err("boom".into())));
    check(
        failed,
        wt,
        all(),
        Some("Load the uncommitted changes first"),
    );
    check(
        reload_fails(ready(false, conflicted(&a_b()), screen_ab())),
        wt,
        all(),
        Some("Load the uncommitted changes first"),
    );
    check(
        ready(false, conflicted(&a_b()), screen_ab()),
        wt,
        all(),
        Some("Resolve the conflicts first"),
    );
    check(
        ready(true, conflicted(&a_b()), screen_ab()),
        wt,
        all(),
        Some("Resolve the conflicts first"),
    );
    check(
        ready(true, staging(&[f()], &a_b()), screen_ab()),
        wt,
        all(),
        Some("Show whitespace changes to stage"),
    );
    check(
        ready(true, staging(&[f()], &[]), no_files()),
        wt,
        all(),
        Some("Show whitespace changes to stage"),
    );
    check(
        ready(false, staging(&[f()], &[]), no_files()),
        wt,
        all(),
        Some("Everything is staged"),
    );
    check(
        ready(false, staging(&[f()], &[sub(), lat()]), no_files()),
        wt,
        all(),
        Some("Commit inside the submodule first"),
    );
    check(
        ready(false, staging(&[f()], &a_b()), screen_ab()),
        wt,
        stage("f.txt"),
        Some("f.txt is already staged"),
    );
    check(
        ready(false, staging(&[f()], &a_b()), screen_ab()),
        wt,
        stage("z.txt"),
        Some("This file has no changes"),
    );
    check(
        ready(
            false,
            staging(&[f()], &[sub(), modified("a.txt"), modified("b.txt")]),
            screen(&["a.txt", "b.txt", "sub"]),
        ),
        wt,
        stage("sub"),
        Some("Commit inside the submodule first"),
    );
    check(
        ready(
            false,
            staging(&[f()], &[sub(), modified("a.txt"), modified("b.txt")]),
            screen_ab(),
        ),
        wt,
        stage("sub"),
        Some("Commit inside the submodule first"),
    );
    check(
        shown_staged(ready(false, staging(&[f()], &a_b()), screen_ab())),
        wt,
        all(),
        Some("Show all changes first, to see what you stage"),
    );
    check(
        ready(false, staging(&[back()], &[back()]), screen(&["a.txt"])),
        wt,
        stage("back.txt"),
        Some("Click back.txt under Unstaged first, to see what you stage"),
    );
    check(
        ready(
            false,
            staging(&[back()], &[modified("a.txt"), back()]),
            screen(&["a.txt"]),
        ),
        wt,
        all(),
        Some("Click back.txt under Unstaged first, to see what you stage"),
    );
    check(
        ready(false, staging(&[], &a_b()), screen_ab()),
        wt,
        commit("x"),
        Some("Nothing is staged"),
    );
    check(
        ready(false, merge(staging(&[], &a_b())), screen_ab()),
        wt,
        commit("x"),
        Some("Nothing is staged"),
    );
    check(
        ready(false, staging(&[f()], &a_b()), screen_ab()),
        wt,
        unstage("a.txt"),
        Some("a.txt isn't staged"),
    );
    check(
        ready(false, staging(&[lat()], &a_b()), screen_ab()),
        wt,
        unstage("lat"),
        Some("Its name isn't UTF-8. Use a terminal"),
    );
    check(
        ready(false, merge(staging(&[f()], &a_b())), screen_ab()),
        wt,
        commit("x"),
        Some("Finish the merge in a terminal first"),
    );
    check(
        ready(false, merge(staging(&[f()], &a_b())), screen_ab()),
        wt,
        commit(" \n"),
        Some("Finish the merge in a terminal first"),
    );
    check(
        ready(false, staging(&[f()], &a_b()), screen_ab()),
        wt,
        commit(" \n"),
        Some("Write a commit message first"),
    );
    check(
        ready(false, staging(&[f()], &a_b()), screen_ab()),
        wt,
        Change::Push,
        Some("There is nothing rever can push here"),
    );
    check(
        ready(
            false,
            staging(&[], &[entry("old.txt", FileStatus::Deleted, "o1")]),
            Arc::from(vec![diff("old.txt", "new.txt", FileStatus::Renamed)]),
        ),
        wt,
        stage("old.txt"),
        None,
    );
    check(
        ready(false, staging(&[], &a_b()), screen_ab()),
        wt,
        Change::Unstage(Files::All),
        Some("Nothing is staged"),
    );
    check(
        shown_staged(ready(
            false,
            staging(&[f()], &[f()]),
            Arc::from(vec![diff("f.txt", "f.txt", FileStatus::Modified)]),
        )),
        wt,
        stage("f.txt"),
        Some("Click f.txt under Unstaged first, to see what you stage"),
    );
    check(
        ready(
            false,
            staging(
                &[blocked_entry("sub", "Commit this submodule first")],
                &a_b(),
            ),
            screen_ab(),
        ),
        wt,
        Change::Unstage(Files::All),
        Some("Commit this submodule first"),
    );
}

// AC 6: a stage carries the file as it was read, and a write from another load is refused.
// GIVEN working tree review 2 with a.txt unstaged, blob "b1" and mode 0o100644, on screen
// WHEN a.txt is staged from load job 3
// THEN one write effect is job 4, and the work is running
// AND the write holds a.txt with blob "b1" and mode 0o100644
// WHEN the same stage comes from load job 1
// THEN no effect is returned
// AND one action notice reads the text of W
#[test]
fn a_stage_carries_the_file_as_it_was_read() {
    let mut state = ready(
        false,
        staging(&[], &[modified("a.txt")]),
        screen(&["a.txt"]),
    );

    let effects = ui(
        &mut state,
        UiMsg::Write(ReviewId(2), JobId(3), stage("a.txt")),
    );

    let [Effect::Write(job_id, write)] = effects.as_slice() else {
        panic!("{effects:?}")
    };
    assert_eq!(*job_id, JobId(4));
    assert_eq!(
        state.projects[0].work,
        Work::Running {
            job_id: JobId(4),
            change: stage("a.txt"),
        }
    );
    let GitAction::Stage(files, seen) = &write.action else {
        panic!("{:?}", write.action)
    };
    assert_eq!(*files, Files::One("a.txt".into()));
    assert_eq!(seen.len(), 1);
    assert_eq!(&*seen[0].blob, "b1");
    assert_eq!(seen[0].mode, 0o100644);

    let mut all = ready(
        false,
        staging(&[], &[modified("a.txt")]),
        screen(&["a.txt"]),
    );
    let effects = ui(
        &mut all,
        UiMsg::Write(ReviewId(2), JobId(3), Change::Stage(Files::All)),
    );
    let [Effect::Write(_, all_write)] = effects.as_slice() else {
        panic!("{effects:?}")
    };
    assert!(matches!(&all_write.action, GitAction::Stage(Files::All, _)));

    let mut stale = ready(
        false,
        staging(&[], &[modified("a.txt")]),
        screen(&["a.txt"]),
    );
    let effects = ui(
        &mut stale,
        UiMsg::Write(ReviewId(2), JobId(1), stage("a.txt")),
    );
    assert!(effects.is_empty());
    assert_eq!(stale.notices.len(), 1);
    assert_eq!(stale.notices[0].source, NoticeSource::Action);
    assert_eq!(
        &*stale.notices[0].text,
        "The branch or the staged changes are no longer the ones on screen. Look again, then retry"
    );
}

// AC 7: a finished write reloads, and a load keeps every part that did not change.
// GIVEN working tree review 2 with a.txt and b.txt unstaged and on screen
// WHEN a.txt is staged and the write works
// THEN one load is started, and the work is done
// AND a load with equal files and a new staging takes that staging and its job id
// WHEN a stage of b.txt fails and the load comes back with everything equal
// THEN the files and the staging are the ones kept before
// AND the load id is still the first load's
#[test]
fn a_load_keeps_every_part_that_did_not_change() {
    let mut state = ready(
        false,
        staging(&[], &[modified("a.txt"), modified("b.txt")]),
        screen(&["a.txt", "b.txt"]),
    );
    let files_before = Arc::clone(&state.reviews[&ReviewId(2)].files);

    let effects = ui(
        &mut state,
        UiMsg::Write(ReviewId(2), JobId(3), stage("a.txt")),
    );
    let write_job = job_of(&effects);
    let effects = update(
        &mut state,
        Msg::Written(write_job, Ok("Staged a.txt".into())),
    );
    let [Effect::Git(load_job, GitJob::LoadReview { .. })] = effects.as_slice() else {
        panic!("{effects:?}")
    };
    let load_job = *load_job;
    assert_eq!(
        state.projects[0].work,
        Work::Done {
            job_id: write_job,
            text: "Staged a.txt".into(),
        }
    );

    let staged_a = Arc::new(staging(&[modified("a.txt")], &[modified("b.txt")]));
    update(
        &mut state,
        Msg::Git(
            load_job,
            Ok(GitOutput::Review {
                files: screen(&["a.txt", "b.txt"]),
                commits: Some(commits()),
                staging: Some(Arc::clone(&staged_a)),
            }),
        ),
    );
    let review = &state.reviews[&ReviewId(2)];
    assert!(Arc::ptr_eq(&review.files, &files_before));
    assert!(Arc::ptr_eq(&review.staging, &staged_a));
    assert_eq!(review.load_id, load_job);

    let effects = ui(
        &mut state,
        UiMsg::Write(ReviewId(2), load_job, stage("b.txt")),
    );
    let write_job = job_of(&effects);
    let effects = update(
        &mut state,
        Msg::Written(
            write_job,
            Err(WriteError {
                text: "Couldn't stage: b.txt".into(),
                output: "".into(),
            }),
        ),
    );
    let [Effect::Git(again, GitJob::LoadReview { .. })] = effects.as_slice() else {
        panic!("{effects:?}")
    };
    update(
        &mut state,
        Msg::Git(
            *again,
            Ok(GitOutput::Review {
                files: screen(&["a.txt", "b.txt"]),
                commits: Some(commits()),
                staging: Some(Arc::new(staging(
                    &[modified("a.txt")],
                    &[modified("b.txt")],
                ))),
            }),
        ),
    );
    let review = &state.reviews[&ReviewId(2)];
    assert!(Arc::ptr_eq(&review.files, &files_before));
    assert!(Arc::ptr_eq(&review.staging, &staged_a));
    assert_eq!(review.load_id, load_job);
}

// AC 8: a failed stage is a notice, and a failed commit keeps its text with no parent.
// GIVEN working tree review 2 with a.txt unstaged and new.txt staged
// WHEN staging a.txt fails with "Couldn't stage: git: boom"
// THEN one action notice reads "Couldn't stage: git: boom"
// AND the work is idle
// AND a load is started
// WHEN a commit "x" fails with "Commit failed" and the output "no"
// THEN the work is failed with that text and output
// AND the message is "x" with no parent
// AND one SaveMessage holds it
// AND a load is started
#[test]
fn a_failed_stage_is_a_notice_and_a_failed_commit_keeps_the_message() {
    let mut state = ready(false, base_staging(), screen(&["a.txt"]));

    let effects = ui(
        &mut state,
        UiMsg::Write(ReviewId(2), JobId(3), stage("a.txt")),
    );
    let effects = update(
        &mut state,
        Msg::Written(
            job_of(&effects),
            Err(WriteError {
                text: "Couldn't stage: git: boom".into(),
                output: "".into(),
            }),
        ),
    );
    assert_eq!(state.notices.len(), 1);
    assert_eq!(state.notices[0].source, NoticeSource::Action);
    assert_eq!(&*state.notices[0].text, "Couldn't stage: git: boom");
    assert_eq!(state.projects[0].work, Work::Idle);
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, Effect::Git(_, GitJob::LoadReview { .. })))
    );

    let reloaded = job_of(&effects);
    update(
        &mut state,
        Msg::Git(
            reloaded,
            Ok(GitOutput::Review {
                files: screen(&["a.txt"]),
                commits: Some(commits()),
                staging: Some(Arc::new(base_staging())),
            }),
        ),
    );

    let effects = ui(&mut state, UiMsg::Write(ReviewId(2), JobId(3), commit("x")));
    let write_job = job_of(&effects);
    let effects = update(
        &mut state,
        Msg::Written(
            write_job,
            Err(WriteError {
                text: "Commit failed".into(),
                output: "no".into(),
            }),
        ),
    );
    assert_eq!(
        state.projects[0].work,
        Work::Failed {
            job_id: write_job,
            text: "Commit failed".into(),
            output: "no".into(),
        }
    );
    assert_eq!(
        state.reviews[&ReviewId(2)].message,
        SavedMessage {
            text: "x".into(),
            parent: None,
        }
    );
    assert!(effects.contains(&Effect::SaveMessage(
        Path::new("/r").into(),
        Target::WorkingTree,
        SavedMessage {
            text: "x".into(),
            parent: None,
        },
    )));
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, Effect::Git(_, GitJob::LoadReview { .. })))
    );
}

// E19 AC 113: a commit whose answer was lost, and that went through, takes its message along.
// GIVEN a commit "x" that fails with "Couldn't reach devbox: the connection was lost. …"
// WHEN the next load shows "x" on top of the old head
// THEN the message is empty, in the file too, and the failure gives way to "Committed"
#[test]
fn a_lost_commit_that_landed_leaves_no_message() {
    let mut state = ready(false, base_staging(), screen(&["a.txt"]));
    let effects = ui(&mut state, UiMsg::Write(ReviewId(2), JobId(3), commit("x")));
    let text = "Couldn't reach devbox: the connection was lost. Look whether it went through before you try again";
    let effects = update(
        &mut state,
        Msg::Written(
            job_of(&effects),
            Err(WriteError {
                text: text.into(),
                output: "".into(),
            }),
        ),
    );
    assert!(matches!(state.projects[0].work, Work::Failed { .. }));
    assert_eq!(&*state.reviews[&ReviewId(2)].message.text, "x");

    let head = base_staging().head;
    let landed = [("new", "x"), (&*head, "old")].map(|(sha, subject)| Commit {
        sha: sha.into(),
        subject: subject.into(),
    });
    let effects = update(
        &mut state,
        Msg::Git(
            job_of(&effects),
            Ok(GitOutput::Review {
                files: screen(&["a.txt"]),
                commits: Some(landed.into()),
                staging: Some(Arc::new(base_staging())),
            }),
        ),
    );

    assert_eq!(&*state.reviews[&ReviewId(2)].message.text, "");
    assert!(matches!(&state.projects[0].work, Work::Done { text, .. } if &**text == "Committed"));
    assert!(effects.contains(&Effect::SaveMessage(
        Path::new("/r").into(),
        Target::WorkingTree,
        SavedMessage::default(),
    )));
}

// AC 8a: a write that starts clears the notice of the action before it.
// GIVEN working tree review 2 with a.txt unstaged, a settings notice and the notice of a failed stage
// WHEN a.txt is staged again
// THEN the work is running and only the settings notice is there
#[test]
fn a_write_that_starts_clears_the_notice_of_the_last_one() {
    let mut state = ready(false, base_staging(), screen(&["a.txt"]));
    update(&mut state, Msg::SettingsWriteFailed("disk".into()));
    let effects = ui(
        &mut state,
        UiMsg::Write(ReviewId(2), JobId(3), stage("a.txt")),
    );
    let effects = update(
        &mut state,
        Msg::Written(
            job_of(&effects),
            Err(WriteError {
                text: "Couldn't stage: git: boom".into(),
                output: "".into(),
            }),
        ),
    );
    update(
        &mut state,
        Msg::Git(
            job_of(&effects),
            Ok(GitOutput::Review {
                files: screen(&["a.txt"]),
                commits: Some(commits()),
                staging: Some(Arc::new(base_staging())),
            }),
        ),
    );
    assert_eq!(state.notices.len(), 2);

    ui(
        &mut state,
        UiMsg::Write(ReviewId(2), JobId(3), stage("a.txt")),
    );

    assert!(matches!(state.projects[0].work, Work::Running { .. }));
    let sources: Vec<NoticeSource> = state.notices.iter().map(|notice| notice.source).collect();
    assert_eq!(sources, [NoticeSource::Settings]);
}

// AC 9: a commit keeps running when the user opens another review.
// GIVEN working tree review 2 with new.txt staged and head "aa"
// WHEN the commit "x" is made
// THEN the effects are the message with parent "aa", then the write as job 4
// WHEN a branch review is opened
// THEN no effect cancels job 4
// WHEN job 4 ends with "Committed to main"
// THEN the work is done
// AND no effect is returned
#[test]
fn a_commit_keeps_running_when_another_review_opens() {
    let mut state = ready(false, base_staging(), screen(&["a.txt"]));

    let effects = ui(&mut state, UiMsg::Write(ReviewId(2), JobId(3), commit("x")));
    assert_eq!(
        effects,
        vec![
            Effect::SaveMessage(
                Path::new("/r").into(),
                Target::WorkingTree,
                SavedMessage {
                    text: "x".into(),
                    parent: Some("aa".into()),
                },
            ),
            Effect::Write(
                JobId(4),
                GitWrite {
                    repo: Path::new("/r").into(),
                    seen: Arc::new(base_staging()),
                    action: GitAction::Commit("x".into()),
                },
            ),
        ]
    );

    let effects = ui(&mut state, UiMsg::OpenReview(ProjectId(0), feature()));
    assert!(!effects.contains(&Effect::Cancel(JobId(4))));

    let effects = update(
        &mut state,
        Msg::Written(JobId(4), Ok("Committed to main".into())),
    );
    assert_eq!(
        state.projects[0].work,
        Work::Done {
            job_id: JobId(4),
            text: "Committed to main".into(),
        }
    );
    assert!(effects.is_empty());
}

fn message_after_load(
    load_first: bool,
    text: &str,
    parent: Option<&str>,
    commits: &[(&str, &str)],
) -> (String, Vec<Effect>) {
    let mut state = opened(false);
    let load = Msg::Git(
        JobId(3),
        Ok(GitOutput::Review {
            files: screen(&["a.txt"]),
            commits: Some(
                commits
                    .iter()
                    .map(|(sha, subject)| Commit {
                        sha: (*sha).into(),
                        subject: (*subject).into(),
                    })
                    .collect(),
            ),
            staging: Some(Arc::new(staging(&[], &[]))),
        }),
    );
    let read = Msg::ReviewState(
        ReviewId(2),
        SavedReview {
            message: SavedMessage {
                text: text.into(),
                parent: parent.map(Into::into),
            },
            ..Default::default()
        },
    );
    let (first, second) = if load_first {
        (load, read)
    } else {
        (read, load)
    };
    let mut effects = update(&mut state, first);
    effects.extend(update(&mut state, second));
    (
        state.reviews[&ReviewId(2)].message.text.to_string(),
        effects,
    )
}

type Row<'a> = (&'a str, Option<&'a str>, &'a [(&'a str, &'a str)], &'a str);

// AC 9a: a saved message is dropped once its commit is in the history.
// GIVEN a saved message with parent "aa", and a load whose commits are listed per row
// WHEN the state file and the load have both arrived, in either order
// THEN the message is "" when the new head's subject holds its first line and the second commit is the parent,
// or when the parent is "" and there is no second commit
// AND one SaveMessage with the empty message is returned then
// AND the message is kept in every other row, with no effect
// Superseded 2026-12-23 (E25): the subject ends with the first paragraph, its lines joined with one space.
#[test]
fn a_saved_message_is_dropped_once_its_commit_is_in_the_history() {
    let rows: [Row<'_>; 9] = [
        (
            "Fix\n\nbody",
            Some("aa"),
            &[("bb", "Fix"), ("aa", "Earlier")],
            "",
        ),
        (
            "Fix\n\nbody",
            Some("aa"),
            &[("bb", "JIRA-1 Fix"), ("aa", "Earlier")],
            "",
        ),
        (
            "Fix\n\nbody",
            Some("aa"),
            &[("bb", "Other"), ("aa", "Earlier")],
            "Fix\n\nbody",
        ),
        (
            "Fix\n\nbody",
            Some("aa"),
            &[("aa", "Earlier")],
            "Fix\n\nbody",
        ),
        (
            "Fix\n\nbody",
            None,
            &[("bb", "Fix"), ("aa", "Earlier")],
            "Fix\n\nbody",
        ),
        (
            "\n\n  Fix\nmore",
            Some("aa"),
            &[("bb", "Fix more"), ("aa", "Earlier")],
            "",
        ),
        (
            "Fix\n\nbody",
            Some("aa"),
            &[("bb", "Fix"), ("cc", "Earlier")],
            "Fix\n\nbody",
        ),
        ("Fix\n\nbody", Some(""), &[("bb", "Fix")], ""),
        (
            "Fix\n\nbody",
            Some("aa"),
            &[("bb", "Fix lint"), ("aa", "Earlier")],
            "Fix\n\nbody",
        ),
    ];

    for (text, parent, commits, expected) in rows {
        for load_first in [true, false] {
            let (message, effects) = message_after_load(load_first, text, parent, commits);
            let saved = if expected.is_empty() {
                vec![Effect::SaveMessage(
                    Path::new("/r").into(),
                    Target::WorkingTree,
                    SavedMessage::default(),
                )]
            } else {
                vec![]
            };
            assert_eq!(message, expected, "{text:?}, load first: {load_first}");
            assert_eq!(effects, saved, "{text:?}, load first: {load_first}");
        }
    }
}

// AC 9b: a message typed before the state is read wins over the loaded one.
// GIVEN working tree review 2 loaded, its state not read yet
// WHEN the message is set to "new"
// THEN no effect is returned
// WHEN the state arrives with the message "old"
// THEN the message is "new"
// AND one SaveMessage holds "new"
#[test]
fn a_message_typed_before_the_read_wins_over_the_loaded_one() {
    let mut state = loaded_unread(base_staging(), screen(&["a.txt"]));

    let effects = ui(&mut state, UiMsg::SetMessage(ReviewId(2), "new".into()));
    assert!(effects.is_empty());

    let effects = update(
        &mut state,
        Msg::ReviewState(
            ReviewId(2),
            SavedReview {
                message: SavedMessage {
                    text: "old".into(),
                    parent: None,
                },
                ..Default::default()
            },
        ),
    );
    assert_eq!(&*state.reviews[&ReviewId(2)].message.text, "new");
    assert_eq!(
        effects,
        vec![Effect::SaveMessage(
            Path::new("/r").into(),
            Target::WorkingTree,
            SavedMessage {
                text: "new".into(),
                parent: None,
            },
        )]
    );
}

// AC 9c: showing another part keeps the review, and a commit check carries the message.
// GIVEN working tree review 2 read, with a.txt marked, a draft on a.txt, and a.txt expanded
// WHEN the staged part is shown
// THEN review 2 keeps its id, marks, drafts and expanded files
// AND the only effect is one load of the staged part
// WHEN the staged part is shown again
// THEN no effect is returned
// WHEN a commit check is made from branch review 4 with the message "note"
// THEN the new review holds the message "note"
#[test]
fn showing_a_part_keeps_the_review_and_a_commit_check_carries_the_message() {
    let mut state = ready(false, base_staging(), screen(&["a.txt"]));
    ui(
        &mut state,
        UiMsg::MarkViewed(ReviewId(2), "a.txt".into(), true),
    );
    ui(
        &mut state,
        UiMsg::SaveDraft(ReviewId(2), draft_input("Why?")),
    );
    let effects = ui(&mut state, UiMsg::ExpandFile(ReviewId(2), "a.txt".into()));
    update(
        &mut state,
        Msg::Git(
            job_of(&effects),
            Ok(GitOutput::Review {
                files: screen(&["a.txt"]),
                commits: Some(commits()),
                staging: Some(Arc::new(base_staging())),
            }),
        ),
    );
    let before = Arc::clone(&state.reviews[&ReviewId(2)]);

    let effects = ui(&mut state, UiMsg::ShowPart(ReviewId(2), Part::Staged));
    let [
        Effect::Git(
            _,
            GitJob::LoadReview {
                part: Part::Staged, ..
            },
        ),
    ] = effects.as_slice()
    else {
        panic!("{effects:?}")
    };
    let review = &state.reviews[&ReviewId(2)];
    assert_eq!(review.review_id, ReviewId(2));
    assert_eq!(review.viewed, before.viewed);
    assert_eq!(review.drafts, before.drafts);
    assert_eq!(review.expanded, before.expanded);

    assert!(ui(&mut state, UiMsg::ShowPart(ReviewId(2), Part::Staged)).is_empty());

    let mut branch = branch_ready();
    ui(&mut branch, UiMsg::SetMessage(ReviewId(4), "note".into()));
    ui(
        &mut branch,
        UiMsg::CheckCommit(ReviewId(4), "c3".into(), false),
    );
    let checked = branch
        .reviews
        .values()
        .find(|review| review.review_id != ReviewId(4) && review.history == feature())
        .expect("a review for the commit check");
    assert_eq!(&*checked.message.text, "note");
}

// AC 9d: a message typed after a commit stays, whether the commit worked or failed.
// GIVEN working tree review 2 with new.txt staged, and a commit "x" started as job 4
// WHEN the message is set to "y"
// AND job 4 works, or fails
// THEN the message is "y"
// AND the last SaveMessage holds "y"
#[test]
fn a_message_typed_after_a_commit_stays_whether_it_worked_or_not() {
    let outcomes: [Result<Arc<str>, WriteError>; 2] = [
        Ok("Committed to main".into()),
        Err(WriteError {
            text: "Commit failed".into(),
            output: "".into(),
        }),
    ];

    for outcome in outcomes {
        let mut state = ready(false, base_staging(), screen(&["a.txt"]));
        let effects = ui(&mut state, UiMsg::Write(ReviewId(2), JobId(3), commit("x")));
        let job = job_of(&effects);

        let mut effects = ui(&mut state, UiMsg::SetMessage(ReviewId(2), "y".into()));
        effects.extend(update(&mut state, Msg::Written(job, outcome)));

        assert_eq!(&*state.reviews[&ReviewId(2)].message.text, "y");
        let last = effects
            .iter()
            .rev()
            .find_map(|effect| match effect {
                Effect::SaveMessage(_, _, message) => Some(message),
                _ => None,
            })
            .expect("a SaveMessage");
        assert_eq!(&*last.text, "y");
    }
}

// AC 9e: a commit from the staged part shows all changes when it works, and stays in the staged part when it fails.
// GIVEN working tree review 2 shown in the staged part, with new.txt staged
// WHEN the commit "x" is made, and works
// THEN the part is All, and the load asks for All
// WHEN the commit "x" is made, and fails
// THEN the part stays Staged, and the load asks for Staged
#[test]
fn a_commit_from_the_staged_part_shows_all_only_when_it_works() {
    let outcomes: [(Result<Arc<str>, WriteError>, Part); 2] = [
        (Ok("Committed to main".into()), Part::All),
        (
            Err(WriteError {
                text: "Commit failed".into(),
                output: "".into(),
            }),
            Part::Staged,
        ),
    ];

    for (outcome, part) in outcomes {
        let mut state = shown_staged(ready(false, base_staging(), screen(&["a.txt"])));
        let load = state.reviews[&ReviewId(2)].load_id;
        let effects = ui(&mut state, UiMsg::Write(ReviewId(2), load, commit("x")));
        let effects = update(&mut state, Msg::Written(job_of(&effects), outcome));

        assert_eq!(state.reviews[&ReviewId(2)].part, part);
        let asked = effects.iter().find_map(|effect| match effect {
            Effect::Git(_, GitJob::LoadReview { part, .. }) => Some(*part),
            _ => None,
        });
        assert_eq!(asked, Some(part));
    }
}

// AC 9f: staging the new name of a rename takes that entry alone.
// GIVEN working tree review 2 showing a.txt renamed to moved.txt, with moved.txt and a.txt unstaged
// WHEN moved.txt is staged
// THEN the write holds moved.txt alone
// AND a.txt stays in the unstaged list
#[test]
fn staging_the_new_name_of_a_rename_takes_that_entry_alone() {
    let mut state = ready(
        false,
        staging(
            &[],
            &[
                modified("moved.txt"),
                entry("a.txt", FileStatus::Deleted, "b1"),
            ],
        ),
        Arc::from(vec![diff("a.txt", "moved.txt", FileStatus::Renamed)]),
    );

    let effects = ui(
        &mut state,
        UiMsg::Write(ReviewId(2), JobId(3), stage("moved.txt")),
    );
    let [Effect::Write(_, write)] = effects.as_slice() else {
        panic!("{effects:?}")
    };
    let GitAction::Stage(files, seen) = &write.action else {
        panic!("{:?}", write.action)
    };
    assert_eq!(*files, Files::One("moved.txt".into()));
    assert_eq!(seen.len(), 1);
    assert_eq!(&*seen[0].entry.path, "moved.txt");
    assert!(
        listed(&state.reviews[&ReviewId(2)].staging.unstaged)
            .contains(&("a.txt", FileStatus::Deleted))
    );
}

// AC 9g: a running write moves to the entry that stays for its repository.
// GIVEN the commit "x" running as job 4, and the folder /r/sub of the same repository opened and active
// WHEN the folder's repository answer arrives, so the older entry goes
// THEN the kept entry has the same running work
// AND a second write is blocked because one is running
// AND once job 4 fails the kept entry's work is Failed
#[test]
fn a_running_write_moves_to_the_entry_that_stays() {
    let mut state = ready(false, base_staging(), screen(&["a.txt"]));
    ui(&mut state, UiMsg::Write(ReviewId(2), JobId(3), commit("x")));
    let running = state.projects[0].work.clone();

    let effects = ui(
        &mut state,
        UiMsg::OpenProject(Source::Local {
            path: PathBuf::from("/r/sub"),
        }),
    );
    let effects = update(
        &mut state,
        Msg::Git(
            job_of(&effects),
            Ok(GitOutput::Repo(Arc::new(sample_repo()))),
        ),
    );
    assert_eq!(state.projects.len(), 1);
    assert_eq!(state.projects[0].work, running);
    assert!(matches!(
        running,
        Work::Running {
            job_id: JobId(4),
            ..
        }
    ));

    let load = job_of(&effects);
    update(
        &mut state,
        Msg::Git(
            load,
            Ok(GitOutput::Review {
                files: screen(&["a.txt"]),
                commits: Some(commits()),
                staging: Some(Arc::new(base_staging())),
            }),
        ),
    );
    let review_id = *state.reviews.keys().next().expect("the new review");
    let effects = ui(&mut state, UiMsg::Write(review_id, load, commit("y")));
    assert!(effects.is_empty());
    assert_eq!(&*state.notices[0].text, "Wait for git to finish");

    update(
        &mut state,
        Msg::Written(
            JobId(4),
            Err(WriteError {
                text: "Commit failed".into(),
                output: "no".into(),
            }),
        ),
    );
    assert_eq!(
        state.projects[0].work,
        Work::Failed {
            job_id: JobId(4),
            text: "Commit failed".into(),
            output: "no".into(),
        }
    );
}

// AC 10: plain output drops control sequences and keeps the last 40 lines, at most 4,000 characters.
// GIVEN output with an ANSI color sequence and a CRLF, 50 numbered lines, and one line of 5,000 "a"
// WHEN each is made plain
// THEN the first is "red\n"
// AND the second is the last 40 lines
// AND the third is the last 4,000 characters
#[test]
fn plain_output_drops_control_sequences_and_caps_the_text() {
    assert_eq!(plain_output(b"\x1b[31mred\x1b[0m\r\n"), "red\n");

    let lines: String = (1..=PLAIN_LINES).map(|n| format!("line {n}\n")).collect();
    let kept: String = (PLAIN_LINES - KEPT_LINES + 1..=PLAIN_LINES)
        .map(|n| format!("line {n}\n"))
        .collect();
    assert_eq!(plain_output(lines.as_bytes()), kept);

    let long = vec![b'a'; LONG_LINE_CHARS];
    assert_eq!(plain_output(&long), "a".repeat(KEPT_CHARS));
}

// AC 10a: the batch ssh command is the first ssh command set, with batch mode.
// GIVEN the environment command, the config command and the GIT_SSH variable in each row
// WHEN the batch command is built
// THEN it is "ssh -o BatchMode=yes" when nothing is set
// AND "ssh -i k -o BatchMode=yes" when the environment command is "ssh -i k"
// AND "/opt/ssh -o BatchMode=yes" when only the config command is set
// AND none when the first word is not ssh
// AND none when only GIT_SSH is set
// Added 2026-12-23 (E25): a quoted program is read up to its closing quote, and without one there is none
#[test]
fn batch_ssh_adds_batch_mode_to_the_first_ssh_command() {
    assert_eq!(
        batch_ssh(None, None, None),
        Some("ssh -o BatchMode=yes".to_string())
    );
    assert_eq!(
        batch_ssh(Some("ssh -i k"), Some("x"), None),
        Some("ssh -i k -o BatchMode=yes".to_string())
    );
    assert_eq!(
        batch_ssh(None, Some("/opt/ssh"), Some("g")),
        Some("/opt/ssh -o BatchMode=yes".to_string())
    );
    assert_eq!(batch_ssh(Some("plink -batch"), None, None), None);
    assert_eq!(batch_ssh(None, None, Some("g")), None);
    assert_eq!(
        batch_ssh(
            Some("\"C:/Program Files/OpenSSH/ssh.exe\" -i k"),
            None,
            None
        ),
        Some("\"C:/Program Files/OpenSSH/ssh.exe\" -i k -o BatchMode=yes".to_string())
    );
    assert_eq!(batch_ssh(Some("\"/opt/my tools/plink\""), None, None), None);
    assert_eq!(batch_ssh(Some("\"ssh"), None, None), None);
}
