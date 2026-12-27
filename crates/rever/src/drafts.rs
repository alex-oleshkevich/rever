use std::collections::HashMap;
use std::sync::Arc;

use gpui_kit::{
    SharedString,
    component::diff::{DiffLinePosition, DiffLineRange, DiffSide},
};
use rever_core::{
    Anchor, Draft, DraftInput, FileDiff, LineRef, LineSide, Review, Spot, Target, Thread,
};

use crate::{
    nav::{NavLine, nav_lines},
    targets::{display_lines, display_text},
};

pub const HUNK_CONTEXT: usize = 3;
const FENCE_MIN: usize = 3;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picked {
    pub anchor: Anchor,
    pub quote: String,
    pub end: DiffLinePosition,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    Line(DiffLinePosition),
    File(SharedString),
    Gone,
    Thread(Arc<str>),
    Overview,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlacedDraft {
    pub draft: Draft,
    pub place: Place,
    pub order: (usize, Option<usize>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlacedThread {
    pub thread: Arc<Thread>,
    pub place: Place,
    pub order: (usize, Option<usize>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Segment {
    Text(String),
    Suggestion(String),
}

pub fn can_comment(lines: &[NavLine], position: &DiffLinePosition) -> bool {
    find(lines, position).is_some_and(|ix| lines[ix].shown)
}

pub fn pick(lines: &[NavLine], patch: &str, range: &DiffLineRange) -> Option<Picked> {
    let (first, last) = span(lines, range)?;
    Some(build(lines, &patch_texts(patch), first, last))
}

pub fn pick_new(lines: &[NavLine], patch: &str, range: &DiffLineRange) -> Option<Picked> {
    let (first, last) = span(lines, range)?;
    let new = |ix: usize| lines[ix].position.side() == DiffSide::Modified;
    let first_new = (first..=last).find(|&ix| new(ix))?;
    let last_new = (first..=last).rev().find(|&ix| new(ix))?;
    Some(build(lines, &patch_texts(patch), first_new, last_new))
}

pub fn place_drafts(files: &[Arc<FileDiff>], drafts: &[Draft]) -> Arc<[PlacedDraft]> {
    let mut parsed = HashMap::new();
    let mut placed: Vec<PlacedDraft> = drafts
        .iter()
        .map(|draft| {
            let (place, order) = if draft.outdated {
                let file = match &draft.anchor {
                    Anchor::Line { path, .. } => Anchor::File { path: path.clone() },
                    anchor => anchor.clone(),
                };
                match locate(files, &file, None, &mut parsed) {
                    (Place::Gone, order) => (Place::Overview, order),
                    found => found,
                }
            } else {
                locate(files, &draft.anchor, Some(&draft.quote), &mut parsed)
            };
            PlacedDraft {
                draft: draft.clone(),
                place,
                order,
            }
        })
        .collect();
    placed.sort_by_key(|item| item.order);
    placed.into()
}

pub fn place_threads(review: &Review) -> Arc<[PlacedThread]> {
    let Some(found) = &review.threads.found else {
        return Arc::from([]);
    };

    // line numbers are the whole MR's: a narrower diff shares only its new side, and only at the head
    let whole = matches!(review.target, Target::Mr { .. });
    let at_head = match (&review.target, &review.diff_refs) {
        (Target::Commit { sha } | Target::Range { to: sha, .. }, Some(refs)) => {
            *sha == refs.head_sha
        }
        _ => false,
    };

    let mut parsed = HashMap::new();
    let mut placed: Vec<PlacedThread> = found
        .threads
        .iter()
        .map(|thread| {
            let (place, order) = match &thread.spot {
                Spot::Diff(anchor @ Anchor::Line { path, start, end }) => {
                    #[rustfmt::skip]
                    let numbers_hold = whole || (at_head && start.side == LineSide::New && end.side == LineSide::New);
                    if numbers_hold {
                        locate(&review.files, anchor, None, &mut parsed)
                    } else {
                        let file = Anchor::File { path: path.clone() };
                        locate(&review.files, &file, None, &mut parsed)
                    }
                }
                Spot::Diff(anchor) => locate(&review.files, anchor, None, &mut parsed),
                Spot::General | Spot::Outdated(_) => (Place::Gone, (usize::MAX, None)),
            };
            PlacedThread {
                thread: thread.clone(),
                place,
                order,
            }
        })
        .collect();
    placed.sort_by_key(|item| item.order);
    placed.into()
}

pub(crate) fn edited_note(anchor: &Anchor) -> Option<u64> {
    match anchor {
        Anchor::Edit { note_id, .. } => Some(*note_id),
        _ => None,
    }
}

// false for an edit whose note is gone
pub(crate) fn in_thread(thread: &Thread, anchor: &Anchor) -> bool {
    match anchor {
        Anchor::Reply { thread_id } => thread.thread_id == *thread_id,
        Anchor::Edit { thread_id, note_id } => {
            thread.thread_id == *thread_id
                && thread.notes.iter().any(|note| note.note_id == *note_id)
        }
        _ => false,
    }
}

pub fn location(anchor: &Anchor) -> String {
    match anchor {
        Anchor::Reply { .. } => "Reply".into(),
        Anchor::Edit { .. } => "Edit comment".into(),
        Anchor::General => "Overview".into(),
        Anchor::File { path } => path.to_string(),
        Anchor::Line { path, start, end } => {
            if start.side == end.side && start.line != end.line {
                format!("{path}:{}-{}", start.line, end.line)
            } else {
                format!("{path}:{}", end.line)
            }
        }
    }
}

pub fn suggestion(quote: &str) -> String {
    let body = quote
        .lines()
        .map(|line| line.get(1..).unwrap_or_default())
        .collect::<Vec<_>>()
        .join("\n");
    fence("suggestion", &body)
}

// saved without an id: the deleted draft's own is gone
pub fn restore_input(draft: &Draft) -> DraftInput {
    DraftInput {
        draft_id: None,
        anchor: draft.anchor.clone(),
        quote: draft.quote.clone(),
        body: draft.body.clone(),
        at: draft.at.clone(),
    }
}

pub fn segments(body: &str) -> Vec<Segment> {
    let lines: Vec<&str> = body.lines().collect();
    let mut segments = Vec::new();
    let mut text = Vec::new();
    let mut rest = lines.as_slice();
    while let Some((&line, after)) = rest.split_first() {
        let end = opening_fence(line)
            .and_then(|fence| after.iter().position(|candidate| candidate.trim() == fence));
        match end {
            Some(end) => {
                segments.extend(part(&text).map(Segment::Text));
                text.clear();
                segments.push(Segment::Suggestion(after[..end].join("\n")));
                rest = &after[end + 1..];
            }
            None => {
                text.push(line);
                rest = after;
            }
        }
    }
    segments.extend(part(&text).map(Segment::Text));
    segments
}

pub fn export_markdown(title: &str, drafts: &[PlacedDraft]) -> String {
    let mut ordered: Vec<&PlacedDraft> = drafts.iter().collect();
    ordered.sort_by_key(|placed| placed.order);

    let mut blocks = vec![format!("# Review: {title}")];
    for placed in ordered {
        blocks.push(format!(
            "## {}",
            display_text(&location(&placed.draft.anchor))
        ));
        if matches!(placed.draft.anchor, Anchor::Line { .. }) {
            blocks.push(fence("", &placed.draft.quote));
        }
        blocks.push(placed.draft.body.to_string());
    }

    let mut text = blocks.join("\n\n");
    text.push('\n');
    display_lines(&text)
}

fn locate<'a>(
    files: &'a [Arc<FileDiff>],
    anchor: &Anchor,
    quote: Option<&str>,
    parsed: &mut HashMap<usize, (Vec<NavLine>, Vec<&'a str>)>,
) -> (Place, (usize, Option<usize>)) {
    let path = match anchor {
        Anchor::Line { path, .. } | Anchor::File { path } => path,
        Anchor::Reply { thread_id } | Anchor::Edit { thread_id, .. } => {
            return (Place::Thread(thread_id.clone()), (usize::MAX, None));
        }
        Anchor::General => return (Place::Overview, (usize::MAX, None)),
    };
    let Some((file_ix, file)) = files
        .iter()
        .enumerate()
        .find(|(_, file)| file.new_path == *path)
    else {
        return (Place::Gone, (usize::MAX, None));
    };

    let shown = SharedString::from(path);
    let on_file = (Place::File(shown.clone()), (file_ix, None));
    let Anchor::Line { start, end, .. } = anchor else {
        return on_file;
    };

    let (lines, texts) = parsed.entry(file_ix).or_insert_with(|| {
        (
            nav_lines(&shown, &file.patch, Some(HUNK_CONTEXT), 0),
            patch_texts(&file.patch),
        )
    });
    let range = DiffLineRange::new(
        shown,
        diff_side(start.side),
        start.line as usize,
        end.line as usize,
    )
    .with_end_side(diff_side(end.side));
    let Some((first, last)) = span(lines, &range) else {
        return on_file;
    };
    let picked = build(lines, texts, first, last);
    if quote.is_some_and(|quote| picked.quote != *quote) {
        return on_file;
    }
    (Place::Line(picked.end), (file_ix, Some(last)))
}

fn find(lines: &[NavLine], position: &DiffLinePosition) -> Option<usize> {
    let exact = lines.iter().position(|line| line.position == *position);
    if exact.is_some() || position.side() == DiffSide::Modified {
        return exact;
    }
    // unchanged lines are stored as new: an old position finds them by their old number
    lines
        .iter()
        .position(|line| line.old_line == Some(position.line() as u32))
}

fn span(lines: &[NavLine], range: &DiffLineRange) -> Option<(usize, usize)> {
    let at = |side: DiffSide, line: usize| {
        find(
            lines,
            &DiffLinePosition::new(range.path().clone(), side, line),
        )
    };
    let start = at(range.side(), range.start())?;
    let end = at(range.end_side(), range.end())?;
    let (first, last) = (start.min(end), start.max(end));

    let inside = &lines[first..=last];
    let valid =
        inside.iter().all(|line| line.shown) && inside.iter().skip(1).all(|line| !line.gap_before);
    valid.then_some((first, last))
}

fn build(lines: &[NavLine], texts: &[&str], first: usize, last: usize) -> Picked {
    let (start, end) = (&lines[first], &lines[last]);
    let keep = |line: &NavLine| match (start.position.side(), end.position.side()) {
        (DiffSide::Modified, DiffSide::Modified) => line.position.side() == DiffSide::Modified,
        (DiffSide::Original, DiffSide::Original) => {
            !(line.changed && line.position.side() == DiffSide::Modified)
        }
        _ => true,
    };

    let quote = (first..=last)
        .filter(|&ix| keep(&lines[ix]))
        .map(|ix| texts.get(ix).copied().unwrap_or_default())
        .collect::<Vec<_>>()
        .join("\n");
    Picked {
        anchor: Anchor::Line {
            path: Arc::from(start.position.path().clone()),
            start: line_ref(start),
            end: line_ref(end),
        },
        quote,
        end: end.position.clone(),
    }
}

// the same lines nav_lines keeps, so text i is NavLine i
fn patch_texts(patch: &str) -> Vec<&str> {
    let mut texts = Vec::new();
    let mut in_hunk = false;
    for text in patch.lines() {
        if text.starts_with("@@ ") {
            in_hunk = true;
            continue;
        }
        if text.starts_with("diff ") {
            in_hunk = false;
        }
        if in_hunk && matches!(text.as_bytes().first(), None | Some(b'-' | b'+' | b' ')) {
            texts.push(text);
        }
    }
    texts
}

fn line_ref(line: &NavLine) -> LineRef {
    LineRef {
        side: match line.position.side() {
            DiffSide::Original => LineSide::Old,
            DiffSide::Modified => LineSide::New,
        },
        line: line.position.line() as u32,
    }
}

fn diff_side(side: LineSide) -> DiffSide {
    match side {
        LineSide::Old => DiffSide::Original,
        LineSide::New => DiffSide::Modified,
    }
}

fn fence(info: &str, body: &str) -> String {
    // measured after the cleaning, which can join backticks into a longer run
    let body = display_lines(body);
    let longest = body
        .split(|c: char| c != '`')
        .map(str::len)
        .max()
        .unwrap_or_default();
    let ticks = "`".repeat(FENCE_MIN.max(longest + 1));
    format!("{ticks}{info}\n{body}\n{ticks}")
}

fn opening_fence(line: &str) -> Option<String> {
    let line = line.trim();
    let ticks = line.len() - line.trim_start_matches('`').len();
    (ticks >= FENCE_MIN && &line[ticks..] == "suggestion").then(|| "`".repeat(ticks))
}

fn part(lines: &[&str]) -> Option<String> {
    let first = lines.iter().position(|line| !line.trim().is_empty())?;
    let last = lines.iter().rposition(|line| !line.trim().is_empty())?;
    Some(lines[first..=last].join("\n"))
}
