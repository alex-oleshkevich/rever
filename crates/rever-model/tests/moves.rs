use std::sync::Arc;

use rever_model::{Anchor, Hunk, LineRef, LineSide, move_anchor};

const LINES: usize = 5;
const OLD: [&str; LINES] = ["one", "two", "three", "four", "five"];

// bit i of `keeps` keeps line i, bit i of `inserts` puts a new line before it
fn script(keeps: u32, inserts: u32) -> (Vec<String>, Vec<Hunk>) {
    let mut new = Vec::new();
    let mut hunks = Vec::new();
    let (mut removed, mut added) = (0, 0);
    let mut close = |old_end: u32, new_end: u32, removed: &mut u32, added: &mut u32| {
        if *removed + *added == 0 {
            return;
        }
        // an empty range names the line before it
        let range = |end: u32, count: u32| (end - count + u32::from(count > 0), count);
        hunks.push([range(old_end, *removed), range(new_end, *added)]);
        (*removed, *added) = (0, 0);
    };

    for (index, line) in OLD.iter().enumerate() {
        if inserts & (1 << index) != 0 {
            new.push(format!("new {index}"));
            added += 1;
        }
        if keeps & (1 << index) != 0 {
            close(index as u32, new.len() as u32, &mut removed, &mut added);
            new.push(line.to_string());
        } else {
            removed += 1;
        }
    }
    if inserts & (1 << LINES) != 0 {
        new.push(format!("new {LINES}"));
        added += 1;
    }
    close(LINES as u32, new.len() as u32, &mut removed, &mut added);
    (new, hunks)
}

fn at(side: LineSide, line: u32) -> LineRef {
    LineRef { side, line }
}

fn lines(path: &str, start: LineRef, end: LineRef) -> Anchor {
    Anchor::Line {
        path: path.into(),
        start,
        end,
    }
}

// AC 1
// GIVEN a file of 5 different lines, and every script that keeps or deletes each line
//       and puts 0 or 1 new line into each of the 6 gaps (2,048)
// WHEN every range start..=end on the new side is moved through the script's hunks to b.rs
// THEN it is Some exactly when all its lines are kept and no new line stands between them
// AND its path is b.rs and its lines hold the same text
#[test]
fn a_range_moves_only_when_nothing_in_it_changed() {
    let path: Arc<str> = "b.rs".into();
    let mut moved_ranges = 0;
    for keeps in 0..1 << LINES {
        for inserts in 0..1 << (LINES + 1) {
            let (new, hunks) = script(keeps, inserts);
            for start in 1..=LINES {
                for end in start..=LINES {
                    let anchor = lines(
                        "a.rs",
                        at(LineSide::New, start as u32),
                        at(LineSide::New, end as u32),
                    );
                    let whole = (start - 1..end).all(|index| keeps & (1 << index) != 0)
                        && (start..end).all(|gap| inserts & (1 << gap) == 0);
                    let case = format!("keeps {keeps:05b}, inserts {inserts:06b}, {start}..={end}");

                    let moved = move_anchor(&anchor, &path, &hunks, &[]);

                    assert_eq!(moved.is_some(), whole, "{case}: {hunks:?}");
                    let Some(moved) = moved else {
                        continue;
                    };
                    let Anchor::Line {
                        path,
                        start: first,
                        end: last,
                    } = moved
                    else {
                        panic!("{case}: not a line anchor");
                    };
                    assert_eq!(&*path, "b.rs", "{case}");
                    assert_eq!((first.side, last.side), (LineSide::New, LineSide::New));
                    assert_eq!(
                        new[first.line as usize - 1..last.line as usize],
                        OLD[start - 1..end],
                        "{case}"
                    );
                    moved_ranges += 1;
                }
            }
        }
    }
    assert!(moved_ranges > 0);
}

// AC 2
// GIVEN anchors on a.rs, moved to b.rs
// WHEN old 2 moves with the base hunk [(0, 0), (1, 1)]
// THEN it is old 3
// WHEN old 2 to new 5 moves with that base and the head hunk [(3, 1), (3, 2)]
// THEN it is old 3 to new 6
// WHEN old 2 moves with the base hunk [(2, 1), (2, 1)]
// THEN it is None
// WHEN the file anchor moves
// THEN it is the file b.rs
#[test]
fn removed_lines_move_through_the_bases() {
    let path: Arc<str> = "b.rs".into();
    let base: [Hunk; 1] = [[(0, 0), (1, 1)]];
    let head: [Hunk; 1] = [[(3, 1), (3, 2)]];
    let old = |line| at(LineSide::Old, line);
    let removed = lines("a.rs", old(2), old(2));
    let across = lines("a.rs", old(2), at(LineSide::New, 5));
    let file = Anchor::File {
        path: "a.rs".into(),
    };

    assert_eq!(
        move_anchor(&removed, &path, &[], &base),
        Some(lines("b.rs", old(3), old(3)))
    );
    assert_eq!(
        move_anchor(&across, &path, &head, &base),
        Some(lines("b.rs", old(3), at(LineSide::New, 6)))
    );
    assert_eq!(move_anchor(&removed, &path, &[], &[[(2, 1), (2, 1)]]), None);
    assert_eq!(
        move_anchor(&file, &path, &head, &base),
        Some(Anchor::File { path })
    );
}
