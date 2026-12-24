use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use rever_model::{
    Branch, Change, Commit, Effect, Entry, FileDiff, FileKind, FileStatus, GitOutput, HunkAction,
    JobId, LineRef, LineSide, Msg, Part, Repo, ReviewId, SavedReview, Source, Staging, State,
    UiMsg, blocked, pick_hunk, update,
};

fn ui(state: &mut State, msg: UiMsg) -> Vec<Effect> {
    update(state, Msg::Ui(msg))
}

fn sample_repo() -> Repo {
    Repo {
        path: Path::new("/r").into(),
        name: "~/r".into(),
        head: Some("refs/heads/main".into()),
        dirty: true,
        base: None,
        remotes: Default::default(),
        branches: [Branch {
            refname: "refs/heads/main".into(),
            name: "main".into(),
        }]
        .into(),
    }
}

fn commits() -> Arc<[Commit]> {
    Arc::from([Commit {
        sha: "abc123".into(),
        subject: "Add a".into(),
    }])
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

fn staging(staged: &[Entry], unstaged: &[Entry]) -> Staging {
    Staging {
        head: "aa".into(),
        branch: Some("main".into()),
        staged: staged.into(),
        unstaged: unstaged.into(),
        ..Default::default()
    }
}

fn diff(path: &str, status: FileStatus) -> Arc<FileDiff> {
    Arc::new(FileDiff {
        old_path: path.into(),
        new_path: path.into(),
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
        .map(|path| diff(path, FileStatus::Modified))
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

fn job_of(effects: &[Effect]) -> JobId {
    effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Git(job_id, _) => Some(*job_id),
            _ => None,
        })
        .expect("an effect that starts a job")
}

fn shown(mut state: State, part: Part) -> State {
    let effects = ui(&mut state, UiMsg::ShowPart(ReviewId(2), part));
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

fn at(side: LineSide, line: u32) -> LineRef {
    LineRef { side, line }
}

fn blocked_text(state: &State, change: &Change) -> Option<String> {
    blocked(
        &state.projects[0],
        &state.reviews[&ReviewId(2)],
        state.hide_whitespace,
        change,
    )
}

fn some(text: &str) -> Option<String> {
    Some(text.into())
}

fn f_patch() -> &'static [u8] {
    concat!(
        "diff --git a/f.txt b/f.txt\n",
        "index b13cfac0e9b23a3222c773d0857aa2723045875e..297e9d943c91ca46e6aa594b86df70f58566dcc7 100644\n",
        "--- a/f.txt\n",
        "+++ b/f.txt\n",
        "@@ -1,3 +1,7 @@\n",
        "+n1\n",
        "+n2\n",
        "+n3\n",
        "+n4\n",
        " a\n",
        " b\n",
        " c\n",
        "@@ -15,7 +19,7 @@ d\n",
        " }\n",
        " \n",
        " {\n",
        "-  x\n",
        "+  y\n",
        " }\n",
        " \n",
        " {\n",
    )
    .as_bytes()
}

fn g_patch() -> &'static [u8] {
    concat!(
        "diff --git a/g.txt b/g.txt\n",
        "index c424b66f434d070e482fef5c5f32317a41fe39be..554588d880ba2d55882e1ca56db5342243c42146 100644\n",
        "--- a/g.txt\n",
        "+++ b/g.txt\n",
        "@@ -1,3 +1,7 @@\n",
        "+n1\n",
        "+n2\n",
        "+n3\n",
        "+n4\n",
        " a\n",
        " b\n",
        " c\n",
        "@@ -15,7 +19,7 @@ d\n",
        " }\n",
        " \n",
        " {\n",
        "-  x\n",
        "+  y\n",
        " }\n",
        " \n",
        " {\n",
    )
    .as_bytes()
}

fn first_hunk() -> &'static [u8] {
    concat!(
        "diff --git a/f.txt b/f.txt\n",
        "--- a/f.txt\n",
        "+++ b/f.txt\n",
        "@@ -1,3 +1,7 @@\n",
        "+n1\n",
        "+n2\n",
        "+n3\n",
        "+n4\n",
        " a\n",
        " b\n",
        " c\n",
    )
    .as_bytes()
}

fn stage_hunk() -> &'static [u8] {
    concat!(
        "diff --git a/f.txt b/f.txt\n",
        "--- a/f.txt\n",
        "+++ b/f.txt\n",
        "@@ -15,7 +15,7 @@\n",
        " }\n",
        " \n",
        " {\n",
        "-  x\n",
        "+  y\n",
        " }\n",
        " \n",
        " {\n",
    )
    .as_bytes()
}

fn unstage_hunk() -> &'static [u8] {
    concat!(
        "diff --git a/g.txt b/g.txt\n",
        "--- a/g.txt\n",
        "+++ b/g.txt\n",
        "@@ -19,7 +19,7 @@\n",
        " }\n",
        " \n",
        " {\n",
        "-  x\n",
        "+  y\n",
        " }\n",
        " \n",
        " {\n",
    )
    .as_bytes()
}

// AC 40: a picked hunk keeps git's text and takes its start in the index.
// GIVEN the patch of F0 to F1
// WHEN New 22 and then Old 18 are picked to stage
// THEN both give the second hunk under "@@ -15,7 +15,7 @@"
#[test]
fn a_picked_hunk_takes_its_start_in_the_index() {
    assert_eq!(
        pick_hunk(f_patch(), at(LineSide::New, 22), HunkAction::Stage),
        Some(stage_hunk().to_vec())
    );
    assert_eq!(
        pick_hunk(f_patch(), at(LineSide::Old, 18), HunkAction::Stage),
        Some(stage_hunk().to_vec())
    );
}

// AC 41: a line picks the hunk that holds it, and none when no hunk does.
// GIVEN the patch of F0 to F1
// WHEN New 2, New 19, New 25, New 8 and New 26 are picked to stage
// THEN New 2 gives the first hunk under "@@ -1,3 +1,7 @@"
// AND New 19 and New 25 give the second hunk
// AND New 8 and New 26 give none
#[test]
fn a_line_picks_the_hunk_that_holds_it() {
    let pick = |line| pick_hunk(f_patch(), at(LineSide::New, line), HunkAction::Stage);
    assert_eq!(pick(2), Some(first_hunk().to_vec()));
    assert_eq!(pick(19), Some(stage_hunk().to_vec()));
    assert_eq!(pick(25), Some(stage_hunk().to_vec()));
    assert_eq!(pick(8), None);
    assert_eq!(pick(26), None);
}

// AC 42: an unstaged hunk takes its new start in the index, on both sides.
// GIVEN the patch of G0 to G1
// WHEN New 22 is picked to unstage
// THEN the eight lines of the second hunk are under "@@ -19,7 +19,7 @@"
#[test]
fn an_unstaged_hunk_takes_its_new_start() {
    assert_eq!(
        pick_hunk(g_patch(), at(LineSide::New, 22), HunkAction::Unstage),
        Some(unstage_hunk().to_vec())
    );
}

// AC 43: the bytes of a hunk come out as they went in.
// GIVEN a hunk with CRLF line ends, a byte 0xE9 and a last line without a newline
// WHEN New 1 is picked to stage
// THEN the output has the same bytes, with the fresh header and no index line
#[test]
fn a_hunk_keeps_its_bytes() {
    let patch: &[u8] = b"diff --git a/w.txt b/w.txt\nindex 1111111..2222222 100644\n--- a/w.txt\n+++ b/w.txt\n@@ -1,3 +1,3 @@\n-caf\xE9\r\n+caf\xE9 ok\r\n b\r\n-tail\n\\ No newline at end of file\n+tail ok\n\\ No newline at end of file\n";
    let expected: &[u8] = b"diff --git a/w.txt b/w.txt\n--- a/w.txt\n+++ b/w.txt\n@@ -1,3 +1,3 @@\n-caf\xE9\r\n+caf\xE9 ok\r\n b\r\n-tail\n\\ No newline at end of file\n+tail ok\n\\ No newline at end of file\n";
    assert_eq!(
        pick_hunk(patch, at(LineSide::New, 1), HunkAction::Stage),
        Some(expected.to_vec())
    );
}

// AC 43a: a blank context line without its space is context.
// GIVEN the patch of F0 to F1, with its blank context lines empty
// WHEN New 22 is picked to stage
// THEN the output is the text of AC 40 with those lines empty
#[test]
fn a_blank_context_line_without_a_space_is_context() {
    let patch = String::from_utf8_lossy(f_patch()).replace("\n \n", "\n\n");
    assert_eq!(
        pick_hunk(patch.as_bytes(), at(LineSide::New, 22), HunkAction::Stage),
        Some(
            concat!(
                "diff --git a/f.txt b/f.txt\n",
                "--- a/f.txt\n",
                "+++ b/f.txt\n",
                "@@ -15,7 +15,7 @@\n",
                " }\n",
                "\n",
                " {\n",
                "-  x\n",
                "+  y\n",
                " }\n",
                "\n",
                " {\n",
            )
            .as_bytes()
            .to_vec()
        )
    );
}

// AC 44: mode lines stay out of a picked hunk.
// GIVEN the patch of F0 to F1 with the mode changed from 100644 to 100755
// WHEN New 22 is picked to stage
// THEN the output is the second hunk of AC 40, with neither mode line
#[test]
fn mode_lines_stay_out_of_a_picked_hunk() {
    let patch = String::from_utf8_lossy(f_patch()).replacen(
        "diff --git a/f.txt b/f.txt\n",
        "diff --git a/f.txt b/f.txt\nold mode 100644\nnew mode 100755\n",
        1,
    );
    assert_eq!(
        pick_hunk(patch.as_bytes(), at(LineSide::New, 22), HunkAction::Stage),
        Some(stage_hunk().to_vec())
    );
}

// AC 45: a hunk that can't be picked says why, in the first row that fits.
// GIVEN f.txt changed, shown in All and in Unstaged, and again with whitespace hidden
// AND note1.txt untracked, g.txt staged and changed on screen, both.txt staged and changed on screen
// WHEN blocked is asked for a hunk of each
// THEN f.txt in All and in Unstaged gives none
// AND with whitespace hidden it says "Show whitespace changes to stage" and "Show whitespace changes to unstage a hunk"
// AND note1.txt says "Only the whole file can be staged or unstaged"
// AND g.txt in All says "g.txt is already staged"
// AND both.txt in All says "Click both.txt under Unstaged first, to see what you stage"
// AND an entry with a reason of its own says that
#[test]
fn a_hunk_says_why_it_is_blocked() {
    let stage_f = Change::Hunk(HunkAction::Stage, "f.txt".into(), at(LineSide::New, 22));

    let state = ready(
        false,
        staging(&[], &[modified("f.txt")]),
        screen(&["f.txt"]),
    );
    assert_eq!(blocked_text(&state, &stage_f), None);

    let state = shown(
        ready(
            false,
            staging(&[], &[modified("f.txt")]),
            screen(&["f.txt"]),
        ),
        Part::Unstaged,
    );
    assert_eq!(blocked_text(&state, &stage_f), None);

    let state = ready(true, staging(&[], &[modified("f.txt")]), screen(&["f.txt"]));
    assert_eq!(
        blocked_text(&state, &stage_f),
        some("Show whitespace changes to stage")
    );
    let unstage_f = Change::Hunk(HunkAction::Unstage, "f.txt".into(), at(LineSide::New, 22));
    assert_eq!(
        blocked_text(&state, &unstage_f),
        some("Show whitespace changes to unstage a hunk")
    );

    let note = Arc::from([diff("note1.txt", FileStatus::Added)]);
    let state = ready(
        false,
        staging(&[], &[entry("note1.txt", FileStatus::Added, "")]),
        note,
    );
    let stage_note = Change::Hunk(HunkAction::Stage, "note1.txt".into(), at(LineSide::New, 1));
    assert_eq!(
        blocked_text(&state, &stage_note),
        some("Only the whole file can be staged or unstaged")
    );

    let state = ready(
        false,
        staging(&[modified("g.txt")], &[]),
        screen(&["g.txt"]),
    );
    let stage_g = Change::Hunk(HunkAction::Stage, "g.txt".into(), at(LineSide::New, 22));
    assert_eq!(
        blocked_text(&state, &stage_g),
        some("g.txt is already staged")
    );

    let state = ready(
        false,
        staging(&[modified("both.txt")], &[modified("both.txt")]),
        screen(&["both.txt"]),
    );
    let stage_both = Change::Hunk(HunkAction::Stage, "both.txt".into(), at(LineSide::New, 18));
    assert_eq!(
        blocked_text(&state, &stage_both),
        some("Click both.txt under Unstaged first, to see what you stage")
    );

    let own = Entry {
        blocked: Some("its own reason"),
        ..modified("f.txt")
    };
    let state = ready(false, staging(&[], &[own]), screen(&["f.txt"]));
    assert_eq!(blocked_text(&state, &stage_f), some("its own reason"));
}
