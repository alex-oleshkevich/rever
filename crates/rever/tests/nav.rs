use gpui_kit::component::diff::DiffSide;
use rever::nav::{NavLine, is_stop, nav_lines};

const P1: &str = "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1,9 +1,9 @@\n one\n-two\n+TWO\n three\n four\n five\n six\n seven\n-eight\n+EIGHT\n nine\n";
const P2: &str = "diff --git a/n.rs b/n.rs\n--- a/n.rs\n+++ b/n.rs\n@@ -0,0 +1,2 @@\n+a\n+b\n";
const P3: &str = "diff --git a/h.rs b/h.rs\n--- a/h.rs\n+++ b/h.rs\n@@ -1,2 +1,2 @@\n-x\n+X\n y\n@@ -10,2 +10,2 @@\n p\n-q\n+Q\n\\ No newline at end of file\n";

fn places(lines: &[NavLine]) -> Vec<(DiffSide, usize, u32)> {
    lines
        .iter()
        .map(|line| (line.position.side(), line.position.line(), line.new_line))
        .collect()
}

fn stops(lines: &[NavLine]) -> Vec<usize> {
    (0..lines.len()).filter(|&ix| is_stop(lines, ix)).collect()
}

fn gaps(lines: &[NavLine]) -> Vec<usize> {
    (0..lines.len())
        .filter(|&ix| lines[ix].gap_before)
        .collect()
}

// AC 11
// GIVEN P1, a hunk of nine lines that changes lines two and eight
// WHEN nav_lines(&"a.rs".into(), P1, Some(1), 2)
// THEN (side, line, new_line) == [(Modified,1,1),(Original,2,2),(Modified,2,2),(Modified,3,3),
//   (Modified,4,4),(Modified,5,5),(Modified,6,6),(Modified,7,7),(Original,8,8),(Modified,8,8),
//   (Modified,9,9)]
// AND old_line == [Some(1),None,None,Some(3),Some(4),Some(5),Some(6),Some(7),None,None,Some(9)]
// AND shown == [true,true,true,true,false,false,false,true,true,true,true]
// AND stops == [1, 8]
// AND gap_before indices == [7]
#[test]
fn lines_folds_and_stops_at_context_one() {
    use DiffSide::{Modified, Original};

    let lines = nav_lines(&"a.rs".into(), P1, Some(1), 2);

    assert_eq!(
        places(&lines),
        [
            (Modified, 1, 1),
            (Original, 2, 2),
            (Modified, 2, 2),
            (Modified, 3, 3),
            (Modified, 4, 4),
            (Modified, 5, 5),
            (Modified, 6, 6),
            (Modified, 7, 7),
            (Original, 8, 8),
            (Modified, 8, 8),
            (Modified, 9, 9),
        ]
    );
    assert_eq!(
        lines.iter().map(|line| line.old_line).collect::<Vec<_>>(),
        [
            Some(1),
            None,
            None,
            Some(3),
            Some(4),
            Some(5),
            Some(6),
            Some(7),
            None,
            None,
            Some(9)
        ]
    );
    assert_eq!(
        lines.iter().map(|line| line.shown).collect::<Vec<_>>(),
        [
            true, true, true, true, false, false, false, true, true, true, true
        ]
    );
    assert_eq!(stops(&lines), [1, 8]);
    assert_eq!(gaps(&lines), [7]);
}

// AC 12
// GIVEN P1
// WHEN nav_lines(.., P1, Some(2), 2)
// THEN every line is shown
// AND stops == [1, 8]
#[test]
fn a_short_hidden_run_stays_shown() {
    let lines = nav_lines(&"a.rs".into(), P1, Some(2), 2);

    assert_eq!(lines.len(), 11);
    assert!(lines.iter().all(|line| line.shown));
    assert_eq!(stops(&lines), [1, 8]);
}

// AC 13
// GIVEN P1
// WHEN nav_lines(.., P1, None, 2)
// THEN every line is shown
// AND gap_before indices == []
#[test]
fn full_context_folds_nothing() {
    let lines = nav_lines(&"a.rs".into(), P1, None, 2);

    assert_eq!(lines.len(), 11);
    assert!(lines.iter().all(|line| line.shown));
    assert_eq!(gaps(&lines), Vec::<usize>::new());
}

// AC 14
// GIVEN P2, a new file of two lines
// WHEN nav_lines(&"n.rs".into(), P2, Some(3), 2)
// THEN (side, line, new_line) == [(Modified,1,1),(Modified,2,2)]
// AND stops == [0]
#[test]
fn an_added_file_is_one_stop() {
    let lines = nav_lines(&"n.rs".into(), P2, Some(3), 2);

    assert_eq!(
        places(&lines),
        [(DiffSide::Modified, 1, 1), (DiffSide::Modified, 2, 2)]
    );
    assert_eq!(stops(&lines), [0]);
}

// AC 15
// GIVEN P3, two hunks and a "No newline" marker
// WHEN nav_lines(&"h.rs".into(), P3, Some(3), 2)
// THEN (side, line, new_line) == [(Original,1,1),(Modified,1,1),(Modified,2,2),(Modified,10,10),
//   (Original,11,11),(Modified,11,11)]
// AND old_line == [None,None,Some(2),Some(10),None,None]
// AND stops == [0, 4]
// AND gap_before indices == [3]
#[test]
fn a_second_hunk_starts_after_a_gap() {
    use DiffSide::{Modified, Original};

    let lines = nav_lines(&"h.rs".into(), P3, Some(3), 2);

    assert_eq!(
        places(&lines),
        [
            (Original, 1, 1),
            (Modified, 1, 1),
            (Modified, 2, 2),
            (Modified, 10, 10),
            (Original, 11, 11),
            (Modified, 11, 11),
        ]
    );
    assert_eq!(
        lines.iter().map(|line| line.old_line).collect::<Vec<_>>(),
        [None, None, Some(2), Some(10), None, None]
    );
    assert_eq!(stops(&lines), [0, 4]);
    assert_eq!(gaps(&lines), [3]);
}

// AC 16
// GIVEN the text "not a patch"
// WHEN nav_lines(&"x".into(), "not a patch", Some(3), 2)
// THEN the result is empty
#[test]
fn text_without_a_hunk_has_no_lines() {
    assert!(nav_lines(&"x".into(), "not a patch", Some(3), 2).is_empty());
}

// AC 16a
// GIVEN P1 with an empty third line, printed as a single space, and as nothing at all (git's diff.suppressBlankEmpty)
// WHEN nav_lines reads both
// THEN the lines, numbers and folds are the same
#[test]
fn an_empty_context_line_without_its_space_counts() {
    let lines = |third: &str| {
        let patch = P1.replace("\n three\n", &format!("\n{third}\n"));
        nav_lines(&"a.rs".into(), &patch, Some(1), 2)
    };

    assert_eq!(lines(""), lines(" "));
    assert_eq!(lines("").len(), 11);
}
