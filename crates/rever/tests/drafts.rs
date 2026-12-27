use std::sync::Arc;

use gpui_kit::component::diff::{DiffLinePosition, DiffLineRange, DiffSide};
use rever::drafts::{
    Place, PlacedDraft, Segment, can_comment, export_markdown, location, pick, pick_new,
    place_drafts, segments, suggestion,
};
use rever::nav::{NavLine, nav_lines};
use rever_core::{Anchor, Draft, DraftId, FileDiff, FileKind, FileStatus, LineRef, LineSide};

const CONTEXT: usize = 3;
const P: &str = "@@ -1,12 +1,12 @@\n one\n-two\n+TWO\n three\n four\n five\n six\n seven\n eight\n nine\n ten\n eleven\n-twelve\n+TWELVE\n";
const P3: &str =
    "@@ -1,2 +1,2 @@\n-x\n+X\n y\n@@ -10,2 +10,2 @@\n p\n-q\n+Q\n\\ No newline at end of file\n";

fn lines(patch: &str) -> Vec<NavLine> {
    nav_lines(&"src/a.rs".into(), patch, Some(CONTEXT), 0)
}

fn modified(line: usize) -> DiffLinePosition {
    DiffLinePosition::new("src/a.rs", DiffSide::Modified, line)
}

fn original(line: usize) -> DiffLinePosition {
    DiffLinePosition::new("src/a.rs", DiffSide::Original, line)
}

fn range(side: DiffSide, start: usize, end: usize) -> DiffLineRange {
    DiffLineRange::new("src/a.rs", side, start, end)
}

fn new_ref(line: u32) -> LineRef {
    LineRef {
        side: LineSide::New,
        line,
    }
}

fn old_ref(line: u32) -> LineRef {
    LineRef {
        side: LineSide::Old,
        line,
    }
}

fn anchor(start: LineRef, end: LineRef) -> Anchor {
    Anchor::Line {
        path: "src/a.rs".into(),
        start,
        end,
    }
}

fn draft(id: u64, anchor: Anchor, quote: &str, body: &str) -> Draft {
    Draft {
        draft_id: DraftId(id),
        anchor,
        quote: quote.into(),
        body: body.into(),
        sent: None,
        at: None,
        outdated: false,
    }
}

fn file(patch: &str) -> Arc<FileDiff> {
    Arc::new(FileDiff {
        old_path: "src/a.rs".into(),
        new_path: "src/a.rs".into(),
        status: FileStatus::Modified,
        old_mode: 0o100644,
        new_mode: 0o100644,
        kind: FileKind::Text,
        added: 1,
        removed: 1,
        patch: patch.into(),
        generated: false,
        full_context: false,
        blob: "blob".into(),
    })
}

// AC 25
// GIVEN P
// WHEN pick is called on new 2, on old 2 and on old 3
// THEN the anchors are new 2, old 2 and new 3
// AND the quotes are "+TWO", "-two" and " three"
#[test]
fn pick_takes_one_line_on_either_side() {
    let lines = lines(P);

    let added = pick(&lines, P, &range(DiffSide::Modified, 2, 2)).unwrap();
    let deleted = pick(&lines, P, &range(DiffSide::Original, 2, 2)).unwrap();
    let unchanged = pick(&lines, P, &range(DiffSide::Original, 3, 3)).unwrap();

    assert_eq!(added.anchor, anchor(new_ref(2), new_ref(2)));
    assert_eq!(added.quote, "+TWO");
    assert_eq!(deleted.anchor, anchor(old_ref(2), old_ref(2)));
    assert_eq!(deleted.quote, "-two");
    assert_eq!(unchanged.anchor, anchor(new_ref(3), new_ref(3)));
    assert_eq!(unchanged.quote, " three");
}

// AC 26
// GIVEN P
// WHEN pick is called from old 2 to new 3
// THEN the anchor is old 2 to new 3
// AND the quote is "-two\n+TWO\n three"
// AND the end is new 3
#[test]
fn pick_across_sides_keeps_every_line_between() {
    let to = range(DiffSide::Original, 2, 3).with_end_side(DiffSide::Modified);

    let picked = pick(&lines(P), P, &to).unwrap();

    assert_eq!(picked.anchor, anchor(old_ref(2), new_ref(3)));
    assert_eq!(picked.quote, "-two\n+TWO\n three");
    assert_eq!(picked.end, modified(3));
}

// AC 27
// GIVEN P
// WHEN pick is called from new 1 to new 3, and from new 3 to new 1
// THEN both give the anchor new 1 to new 3
// AND both give the quote " one\n+TWO\n three"
#[test]
fn pick_of_new_lines_leaves_out_the_deleted_ones() {
    let lines = lines(P);

    let forward = pick(&lines, P, &range(DiffSide::Modified, 1, 3)).unwrap();
    let backward = pick(&lines, P, &range(DiffSide::Modified, 3, 1)).unwrap();

    assert_eq!(forward.anchor, anchor(new_ref(1), new_ref(3)));
    assert_eq!(forward.quote, " one\n+TWO\n three");
    assert_eq!(backward.anchor, anchor(new_ref(1), new_ref(3)));
    assert_eq!(backward.quote, " one\n+TWO\n three");
}

// AC 28
// GIVEN P, where lines 6 to 8 are outside the hunks
// WHEN pick is called on new 6, on new 5 to new 9, and on new 40
// THEN each gives None
#[test]
fn pick_refuses_lines_outside_the_hunks() {
    let lines = lines(P);

    assert!(pick(&lines, P, &range(DiffSide::Modified, 6, 6)).is_none());
    assert!(pick(&lines, P, &range(DiffSide::Modified, 5, 9)).is_none());
    assert!(pick(&lines, P, &range(DiffSide::Modified, 40, 40)).is_none());
}

// AC 28a
// GIVEN P3, whose second hunk starts at new line 10 and has a gap before it
// WHEN pick is called from new 2 to new 10
// THEN it gives None
#[test]
fn pick_refuses_a_range_across_a_gap() {
    let lines = lines(P3);

    assert!(pick(&lines, P3, &range(DiffSide::Modified, 2, 10)).is_none());
}

// AC 28b
// GIVEN a patch with two sections: a symlink "l" deleted (its old text "target"), then a file "l" added with "one" and "two"
// WHEN pick is called for new line 2
// THEN the anchor is new 2 to new 2 and the quote is "+two"
// AND pick on old line 1 gives the anchor old 1 to old 1 and the quote "-target"
#[test]
fn a_type_change_keeps_each_section_apart() {
    let patch = "diff --git a/l b/l\ndeleted file mode 120000\n--- a/l\n+++ /dev/null\n@@ -1 +0,0 @@\n-target\n\\ No newline at end of file\ndiff --git a/l b/l\nnew file mode 100644\n--- /dev/null\n+++ b/l\n@@ -0,0 +1,2 @@\n+one\n+two\n";
    let lines = nav_lines(&"l".into(), patch, Some(CONTEXT), 0);

    let added = pick(
        &lines,
        patch,
        &DiffLineRange::new("l", DiffSide::Modified, 2, 2),
    )
    .unwrap();
    let deleted = pick(
        &lines,
        patch,
        &DiffLineRange::new("l", DiffSide::Original, 1, 1),
    )
    .unwrap();

    assert_eq!(
        added.anchor,
        Anchor::Line {
            path: "l".into(),
            start: new_ref(2),
            end: new_ref(2),
        }
    );
    assert_eq!(added.quote, "+two");
    assert_eq!(
        deleted.anchor,
        Anchor::Line {
            path: "l".into(),
            start: old_ref(1),
            end: old_ref(1),
        }
    );
    assert_eq!(deleted.quote, "-target");
}

// AC 29
// GIVEN P
// WHEN pick_new is called from old 2 to new 3, and on old 2
// THEN the first gives the anchor new 2 to new 3 and the quote "+TWO\n three"
// AND the second gives None
#[test]
fn pick_new_narrows_to_the_new_lines() {
    let lines = lines(P);
    let across = range(DiffSide::Original, 2, 3).with_end_side(DiffSide::Modified);

    let narrowed = pick_new(&lines, P, &across).unwrap();

    assert_eq!(narrowed.anchor, anchor(new_ref(2), new_ref(3)));
    assert_eq!(narrowed.quote, "+TWO\n three");
    assert!(pick_new(&lines, P, &range(DiffSide::Original, 2, 2)).is_none());
}

// AC 30
// GIVEN P
// WHEN can_comment is asked about new 5, new 6, new 9 and old 12
// THEN the answers are true, false, true and true
#[test]
fn only_shown_lines_take_a_comment() {
    let lines = lines(P);

    assert!(can_comment(&lines, &modified(5)));
    assert!(!can_comment(&lines, &modified(6)));
    assert!(can_comment(&lines, &modified(9)));
    assert!(can_comment(&lines, &original(12)));
}

// AC 31
// GIVEN the quotes "+TWO\n three" and "+a```b"
// WHEN suggestion is called on each
// THEN the first is "```suggestion\nTWO\nthree\n```"
// AND the second is "````suggestion\na```b\n````"
#[test]
fn suggestion_fence_is_longer_than_any_backtick_run() {
    assert_eq!(suggestion("+TWO\n three"), "```suggestion\nTWO\nthree\n```");
    assert_eq!(suggestion("+a```b"), "````suggestion\na```b\n````");
}

// AC 32
// GIVEN the body "Why?\n\n```suggestion\nTWO\n```"
// WHEN segments is called on it
// THEN it gives Text("Why?") and Suggestion("TWO")
// GIVEN a body whose fence is never closed
// WHEN segments is called on it
// THEN it gives one Text with the whole body
#[test]
fn segments_split_closed_suggestion_fences_only() {
    assert_eq!(
        segments("Why?\n\n```suggestion\nTWO\n```"),
        [
            Segment::Text("Why?".into()),
            Segment::Suggestion("TWO".into())
        ]
    );

    let open = "Why?\n\n```suggestion\nTWO";

    assert_eq!(segments(open), [Segment::Text(open.into())]);
}

// AC 33
// GIVEN a draft on new 2 with the quote "+TWO"
// WHEN it is placed on P
// THEN the place is that line
// WHEN it is placed on a patch where new 2 is "+Two"
// THEN the place is File
// WHEN it is placed on a patch where "+TWO" is on new 3
// THEN the place is File
// WHEN it is placed with no src/a.rs in the diff
// THEN the place is Gone
#[test]
fn a_draft_is_placed_on_its_line_only_while_the_text_matches() {
    let mine = draft(1, anchor(new_ref(2), new_ref(2)), "+TWO", "Why?");
    let place = |files: &[Arc<FileDiff>]| {
        place_drafts(files, std::slice::from_ref(&mine))[0]
            .place
            .clone()
    };

    assert_eq!(place(&[file(P)]), Place::Line(modified(2)));
    assert_eq!(
        place(&[file("@@ -1,2 +1,2 @@\n one\n-two\n+Two\n")]),
        Place::File("src/a.rs".into())
    );
    assert_eq!(
        place(&[file("@@ -1,1 +1,3 @@\n one\n+new\n+TWO\n")]),
        Place::File("src/a.rs".into())
    );
    assert_eq!(place(&[]), Place::Gone);
}

// AC 50a of E17
// GIVEN a draft on new 2 that came back from the browser, so without a quote
// THEN its place is that line
#[test]
fn a_draft_without_a_quote_is_placed_on_its_line() {
    let mine = draft(1, anchor(new_ref(2), new_ref(2)), "", "Why?");
    let placed = place_drafts(&[file(P)], &[mine]);
    assert_eq!(placed[0].place, Place::Line(modified(2)));
}

// AC 34
// GIVEN drafts made in this order: new 12 of src/a.rs, a line in gone.rs, new 2 of src/a.rs,
//   and a file comment on src/a.rs
// WHEN they are placed on P
// THEN the order is the file comment, new 2, new 12, then the draft in gone.rs
#[test]
fn drafts_are_placed_in_the_order_of_the_diff() {
    let drafts = [
        draft(1, anchor(new_ref(12), new_ref(12)), "+TWELVE", "twelve"),
        draft(
            2,
            Anchor::Line {
                path: "gone.rs".into(),
                start: new_ref(1),
                end: new_ref(1),
            },
            "+x",
            "gone",
        ),
        draft(3, anchor(new_ref(2), new_ref(2)), "+TWO", "two"),
        draft(
            4,
            Anchor::File {
                path: "src/a.rs".into(),
            },
            "",
            "file",
        ),
    ];

    let placed = place_drafts(&[file(P)], &drafts);
    let bodies: Vec<String> = placed
        .iter()
        .map(|item| item.draft.body.to_string())
        .collect();

    assert_eq!(bodies, ["file", "two", "twelve", "gone"]);
}

// AC 35
// GIVEN a file anchor on src/a.rs, and line anchors new 2, new 2 to new 3, and old 2 to new 3
// WHEN location is called on each
// THEN they are "src/a.rs", "src/a.rs:2", "src/a.rs:2-3" and "src/a.rs:3"
#[test]
fn location_names_one_line_number_across_sides() {
    let file = Anchor::File {
        path: "src/a.rs".into(),
    };

    assert_eq!(location(&file), "src/a.rs");
    assert_eq!(location(&anchor(new_ref(2), new_ref(2))), "src/a.rs:2");
    assert_eq!(location(&anchor(new_ref(2), new_ref(3))), "src/a.rs:2-3");
    assert_eq!(location(&anchor(old_ref(2), new_ref(3))), "src/a.rs:3");
}

// AC 36
// GIVEN a file comment "Split this file" on src/a/x.rs
// AND "Why?" on new 2 of src/a/x.rs with the quote "+x2"
// AND "Stale" on old 3 of old.rs with the quote "-x", a file not in the diff
// WHEN export_markdown is called with the title "feature"
// THEN it is "# Review: feature\n\n## src/a/x.rs\n\nSplit this file\n\n## src/a/x.rs:2\n\n```\n+x2\n```\n\nWhy?\n\n## old.rs:3\n\n```\n-x\n```\n\nStale\n"
#[test]
fn export_lists_each_draft_in_order() {
    let drafts = [
        PlacedDraft {
            draft: draft(
                1,
                Anchor::File {
                    path: "src/a/x.rs".into(),
                },
                "",
                "Split this file",
            ),
            place: Place::File("src/a/x.rs".into()),
            order: (0, None),
        },
        PlacedDraft {
            draft: draft(
                2,
                Anchor::Line {
                    path: "src/a/x.rs".into(),
                    start: new_ref(2),
                    end: new_ref(2),
                },
                "+x2",
                "Why?",
            ),
            place: Place::Line(DiffLinePosition::new("src/a/x.rs", DiffSide::Modified, 2)),
            order: (0, Some(1)),
        },
        PlacedDraft {
            draft: draft(
                3,
                Anchor::Line {
                    path: "old.rs".into(),
                    start: old_ref(3),
                    end: old_ref(3),
                },
                "-x",
                "Stale",
            ),
            place: Place::Gone,
            order: (usize::MAX, None),
        },
    ];

    assert_eq!(
        export_markdown("feature", &drafts),
        "# Review: feature\n\n## src/a/x.rs\n\nSplit this file\n\n## src/a/x.rs:2\n\n```\n+x2\n```\n\nWhy?\n\n## old.rs:3\n\n```\n-x\n```\n\nStale\n"
    );
}

// AC 37
// GIVEN the quote "+a\u{1b}[31m\tb\u{202e}" on new 1 of src/a.rs
// WHEN export_markdown is called with the title "t"
// THEN it is "# Review: t\n\n## src/a.rs:1\n\n```\n+a[31m\tb\n```\n\nWhy?\n"
#[test]
fn export_drops_control_and_bidi_characters_and_keeps_tabs() {
    let hostile = draft(
        1,
        anchor(new_ref(1), new_ref(1)),
        "+a\u{1b}[31m\tb\u{202e}",
        "Why?",
    );
    let drafts = [PlacedDraft {
        draft: hostile,
        place: Place::Line(modified(1)),
        order: (0, Some(0)),
    }];

    assert_eq!(
        export_markdown("t", &drafts),
        "# Review: t\n\n## src/a.rs:1\n\n```\n+a[31m\tb\n```\n\nWhy?\n"
    );
}

// AC 37, added 2026-12-23 (break-it run l)
// GIVEN the draft "Wh\u{202a}y?\u{1b}" on new 1 of src/a.rs
// WHEN export_markdown is called with the title "t\u{202e}", a branch name can hold that
// THEN both are clean: "# Review: t\n\n## src/a.rs:1\n\n```\n+x\n```\n\nWhy?\n"
#[test]
fn export_cleans_the_title_and_the_comment_too() {
    let drafts = [PlacedDraft {
        draft: draft(
            1,
            anchor(new_ref(1), new_ref(1)),
            "+x",
            "Wh\u{202a}y?\u{1b}",
        ),
        place: Place::Line(modified(1)),
        order: (0, Some(0)),
    }];

    assert_eq!(
        export_markdown("t\u{202e}", &drafts),
        "# Review: t\n\n## src/a.rs:1\n\n```\n+x\n```\n\nWhy?\n"
    );
}

// AC 91
// GIVEN a draft whose quote is a space, two backticks, U+202A and one backtick, on new 1 of src/a.rs
// WHEN export_markdown is called with the title "t"
// THEN the fence has four backticks: it is "# Review: t\n\n## src/a.rs:1\n\n````\n ```\n````\n\nWhy?\n"
// AND no line between the fences is three or more backticks alone
// WHEN suggestion is called on the same line
// THEN the text starts with "````suggestion\n" and ends with "\n````"
#[test]
fn a_fence_outlasts_the_backticks_left_after_dropping_characters() {
    let quote = " ``\u{202A}`";
    let drafts = [PlacedDraft {
        draft: draft(1, anchor(new_ref(1), new_ref(1)), quote, "Why?"),
        place: Place::Line(modified(1)),
        order: (0, Some(0)),
    }];

    let markdown = export_markdown("t", &drafts);

    assert_eq!(
        markdown,
        "# Review: t\n\n## src/a.rs:1\n\n````\n ```\n````\n\nWhy?\n"
    );
    let inside: Vec<&str> = markdown
        .lines()
        .skip_while(|line| *line != "````")
        .skip(1)
        .take_while(|line| *line != "````")
        .collect();
    assert!(
        inside
            .iter()
            .all(|line| line.len() < 3 || !line.chars().all(|c| c == '`'))
    );

    let fenced = suggestion(quote);

    assert!(fenced.starts_with("````suggestion\n"));
    assert!(fenced.ends_with("\n````"));
}

// AC 93
// GIVEN the body "```suggestion" and "```" with nothing between
// WHEN segments is called on it
// THEN it gives [Suggestion("")]
// GIVEN the same fences with a blank line and "x" between them
// WHEN segments is called on it
// THEN it gives [Suggestion("\nx")]
#[test]
fn an_empty_or_blank_suggestion_is_kept() {
    assert_eq!(
        segments("```suggestion\n```"),
        [Segment::Suggestion(String::new())]
    );
    assert_eq!(
        segments("```suggestion\n\nx\n```"),
        [Segment::Suggestion("\nx".into())]
    );
}

// AC 96
// GIVEN a draft on new 1 of the path "a\nb.rs" with the quote "+x" and the body "Why?"
// WHEN export_markdown is called with the title "t"
// THEN the heading is "## ab.rs:1"
#[test]
fn export_heading_has_no_newline_from_the_path() {
    let drafts = [PlacedDraft {
        draft: draft(
            1,
            Anchor::Line {
                path: "a\nb.rs".into(),
                start: new_ref(1),
                end: new_ref(1),
            },
            "+x",
            "Why?",
        ),
        place: Place::Line(DiffLinePosition::new("a\nb.rs", DiffSide::Modified, 1)),
        order: (0, Some(0)),
    }];

    assert_eq!(
        export_markdown("t", &drafts),
        "# Review: t\n\n## ab.rs:1\n\n```\n+x\n```\n\nWhy?\n"
    );
}

// AC 18
// GIVEN a draft on new 2 with the quote "+TWO", the text now on new 2 of P
// WHEN it is outdated and placed on P
// THEN the place is File, not the line
// WHEN it is placed on a diff without P
// THEN the place is Overview, and that of the draft that isn't outdated is Gone
#[test]
fn an_outdated_draft_stands_at_its_file() {
    let kept = draft(1, anchor(new_ref(2), new_ref(2)), "+TWO", "Why?");
    let lost = Draft {
        outdated: true,
        ..kept.clone()
    };

    let place = |files: &[Arc<FileDiff>], draft: &Draft| {
        place_drafts(files, std::slice::from_ref(draft))[0]
            .place
            .clone()
    };

    assert_eq!(place(&[file(P)], &kept), Place::Line(modified(2)));
    assert_eq!(place(&[file(P)], &lost), Place::File("src/a.rs".into()));
    assert_eq!(place(&[], &kept), Place::Gone);
    assert_eq!(place(&[], &lost), Place::Overview);
}
