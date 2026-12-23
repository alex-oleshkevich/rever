use gpui_kit::{
    SharedString,
    component::diff::{DiffLinePosition, DiffSide},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NavLine {
    pub position: DiffLinePosition,
    pub new_line: u32,
    pub old_line: Option<u32>,
    pub changed: bool,
    pub shown: bool,
    pub gap_before: bool,
}

// the kit keeps its lines and folds private, so this repeats its rules
pub fn nav_lines(
    path: &SharedString,
    patch: &str,
    context: Option<usize>,
    min_collapsed: usize,
) -> Vec<NavLine> {
    let mut lines = Vec::new();
    let mut hunk_starts = Vec::new();
    let (mut original, mut modified) = (0, 0);
    let mut in_hunk = false;

    for text in patch.lines() {
        if let Some(header) = text.strip_prefix("@@ ") {
            let mut ranges = header.split(' ').map(first_line);
            original = ranges.next().unwrap_or_default();
            modified = ranges.next().unwrap_or_default();
            hunk_starts.push(lines.len());
            in_hunk = true;
            continue;
        }
        // a type change puts two sections in one patch
        if text.starts_with("diff ") {
            in_hunk = false;
        }
        if !in_hunk {
            continue;
        }

        let (side, line, new_line, old_line) = match text.as_bytes().first() {
            Some(b'-') => (DiffSide::Original, original, modified.max(1), None),
            Some(b'+') => (DiffSide::Modified, modified, modified, None),
            Some(b' ') | None => (DiffSide::Modified, modified, modified, Some(original)),
            _ => continue,
        };
        let changed = old_line.is_none();
        lines.push(NavLine {
            position: DiffLinePosition::new(path.clone(), side, line as usize),
            new_line,
            old_line,
            changed,
            shown: context.is_none(),
            gap_before: false,
        });
        original += u32::from(!changed || side == DiffSide::Original);
        modified += u32::from(!changed || side == DiffSide::Modified);
    }

    hunk_starts.push(lines.len());
    for hunk in hunk_starts.windows(2) {
        if let Some(context) = context {
            show_hunk(&mut lines[hunk[0]..hunk[1]], context, min_collapsed);
        }
        for ix in hunk[0].max(1)..hunk[1] {
            lines[ix].gap_before = lines[ix].shown && (ix == hunk[0] || !lines[ix - 1].shown);
        }
    }

    lines
}

pub fn is_stop(lines: &[NavLine], ix: usize) -> bool {
    lines[ix].changed && (ix == 0 || !lines[ix - 1].changed || lines[ix].gap_before)
}

fn first_line(range: &str) -> u32 {
    range
        .get(1..)
        .and_then(|range| range.split(',').next())
        .and_then(|line| line.parse().ok())
        .unwrap_or_default()
}

fn show_hunk(hunk: &mut [NavLine], context: usize, min_collapsed: usize) {
    show_near_changes(hunk.iter_mut(), context);
    show_near_changes(hunk.iter_mut().rev(), context);

    for run in hunk.chunk_by_mut(|a, b| a.shown == b.shown) {
        if run.len() < min_collapsed {
            run.iter_mut().for_each(|line| line.shown = true);
        }
    }
}

fn show_near_changes<'a>(lines: impl Iterator<Item = &'a mut NavLine>, context: usize) {
    let mut since_change: Option<usize> = None;
    for line in lines {
        since_change = if line.changed {
            Some(0)
        } else {
            since_change.map(|since| since + 1)
        };
        line.shown |= since_change.is_some_and(|since| since <= context);
    }
}
