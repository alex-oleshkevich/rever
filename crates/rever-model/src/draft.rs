use std::{collections::BTreeMap, sync::Arc};

use serde::{Deserialize, Serialize};

use crate::{
    Effect, ReviewId, State,
    forge::DiffRefs,
    post::settle,
    review::{GitJob, JobId, Review, Target, repo_path, review_mut, take_id},
    staging::SavedMessage,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DraftId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LineSide {
    Old,
    New,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineRef {
    pub side: LineSide,
    pub line: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Anchor {
    Line {
        path: Arc<str>,
        start: LineRef,
        end: LineRef,
    },
    File {
        path: Arc<str>,
    },
    Reply {
        thread_id: Arc<str>,
    },
    Edit {
        thread_id: Arc<str>,
        note_id: u64,
    },
    General,
}

// old and new side of a hunk, each (start, count)
pub type Hunk = [(u32, u32); 2];

// None: a changed line has no number on the other side
pub fn counterpart(hunks: &[Hunk], at: LineRef) -> Option<u32> {
    let mut shift = 0;
    for &[old, new] in hunks {
        let ((start, count), (_, other_count)) = match at.side {
            LineSide::Old => (old, new),
            LineSide::New => (new, old),
        };
        // an empty range names the line before it
        let first = if count == 0 { start + 1 } else { start };
        if at.line < first {
            break;
        }
        if at.line < first + count {
            return None;
        }
        shift += i64::from(other_count) - i64::from(count);
    }
    u32::try_from(i64::from(at.line) + shift).ok()
}

// `head` are the hunks from the old head to the new one, `base` those between the bases
pub fn move_anchor(
    anchor: &Anchor,
    path: &Arc<str>,
    head: &[Hunk],
    base: &[Hunk],
) -> Option<Anchor> {
    match anchor {
        Anchor::File { .. } => Some(Anchor::File { path: path.clone() }),
        Anchor::Line { start, end, .. } => {
            let moved = |at: LineRef| {
                let hunks = if at.side == LineSide::New { head } else { base };
                // here `Old` is the older version, not a removed line
                let older = LineRef {
                    side: LineSide::Old,
                    line: at.line,
                };
                Some(LineRef {
                    side: at.side,
                    line: counterpart(hunks, older)?,
                })
            };
            let (new_start, new_end) = (moved(*start)?, moved(*end)?);

            // a suggestion replaces the whole range, so no line in it may have changed
            let hunks = if start.side == LineSide::New {
                head
            } else {
                base
            };
            let broken = hunks.iter().any(|&[(first, count), _]| {
                // an empty range names the line before it
                let first = if count == 0 { first + 1 } else { first };
                start.line < first && first <= end.line
            });
            if start.side == end.side && broken {
                return None;
            }
            Some(Anchor::Line {
                path: path.clone(),
                start: new_start,
                end: new_end,
            })
        }
        Anchor::Reply { .. } | Anchor::Edit { .. } | Anchor::General => None,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    #[serde(skip)]
    pub draft_id: DraftId,
    pub anchor: Anchor,
    pub quote: Arc<str>,
    pub body: Arc<str>,
    // set when posted: the newest note known then, so only a newer one can be this comment
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent: Option<u64>,
    // the version the line numbers belong to
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<DiffRefs>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub outdated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DraftInput {
    pub draft_id: Option<DraftId>,
    pub anchor: Anchor,
    pub quote: Arc<str>,
    pub body: Arc<str>,
    pub at: Option<DiffRefs>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct SavedReview {
    pub viewed: Arc<BTreeMap<Arc<str>, Arc<str>>>,
    pub drafts: Arc<[Draft]>,
    pub message: SavedMessage,
    pub reviewed: Option<Arc<str>>,
    #[serde(skip)]
    pub problem: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stored {
    #[default]
    Loading,
    Loaded,
}

pub(crate) fn save_draft(state: &mut State, review_id: ReviewId, input: DraftInput) -> Vec<Effect> {
    if input.body.trim().is_empty() {
        return Vec::new();
    }
    let draft = draft_from(state, review_id, input);
    keep_draft(state, review_id, draft)
}

pub(crate) fn draft_from(state: &mut State, review_id: ReviewId, input: DraftInput) -> Draft {
    let known = input.draft_id.and_then(|draft_id| {
        let review = state.reviews.get(&review_id)?;
        review
            .drafts
            .iter()
            .find(|draft| draft.draft_id == draft_id)
            .cloned()
    });
    match known {
        // it may have moved while its text was open, so only the text is taken
        Some(draft) => Draft {
            // an edited text must not be settled by the mark of the one that failed
            sent: draft.sent.filter(|_| input.body == draft.body),
            body: input.body,
            ..draft
        },
        None => {
            let target = state.reviews.get(&review_id).map(|review| &review.target);
            // of two compared pushes only the newer one's line numbers belong to a version
            let at = match (target, &input.anchor) {
                (Some(Target::Pushes { to, .. }), Anchor::File { .. }) => {
                    Some(to.diff_refs.clone())
                }
                (Some(Target::Pushes { to, .. }), Anchor::Line { start, end, .. }) => {
                    (start.side == LineSide::New && end.side == LineSide::New)
                        .then(|| to.diff_refs.clone())
                }
                _ => input.at,
            };
            Draft {
                draft_id: DraftId(take_id(state)),
                anchor: input.anchor,
                quote: input.quote,
                body: input.body,
                sent: None,
                at,
                outdated: false,
            }
        }
    }
}

// written on another version, a draft still has that version's line numbers
pub(crate) fn keep_draft(state: &mut State, review_id: ReviewId, draft: Draft) -> Vec<Effect> {
    let Some(review) = state.reviews.get(&review_id) else {
        return Vec::new();
    };
    let other_version = draft.at.is_some() && draft.at != review.diff_refs;
    let mut effects = put_draft(state, review_id, draft);
    if other_version {
        effects.extend(move_drafts(state));
    }
    effects
}

pub(crate) fn restore_draft(state: &mut State, review_id: ReviewId, draft: Draft) -> Vec<Effect> {
    let mut effects = keep_draft(state, review_id, draft);
    // the loaded list can already hold its note
    effects.extend(settle(state, review_id));
    effects
}

pub(crate) fn move_drafts(state: &mut State) -> Vec<Effect> {
    let Some(review) = state.reviews.values().next() else {
        return Vec::new();
    };
    let Some(to) = review.diff_refs.clone() else {
        return Vec::new();
    };
    let Some(repo) = repo_path(state, review.project_id) else {
        return Vec::new();
    };

    // an outdated line can come back with a later push, or with a force-push to its own version
    let drafts: Vec<Draft> = review
        .drafts
        .iter()
        .filter(|draft| {
            draft
                .at
                .as_ref()
                .is_some_and(|at| *at != to || draft.outdated)
        })
        .filter(|draft| !has_post(state, review, draft))
        .cloned()
        .collect();
    if drafts.is_empty() {
        return Vec::new();
    }
    let job_id = JobId(take_id(state));
    vec![Effect::Git(job_id, GitJob::MoveDrafts { repo, to, drafts })]
}

pub(crate) fn drafts_moved(
    state: &mut State,
    to: &DiffRefs,
    moves: Vec<(Draft, Option<Anchor>)>,
) -> Vec<Effect> {
    let Some(review) = state.reviews.values().next() else {
        return Vec::new();
    };
    if review.diff_refs.as_ref() != Some(to) {
        return Vec::new();
    }
    let review_id = review.review_id;

    let mut drafts = review.drafts.to_vec();
    for (sent, anchor) in moves {
        let Some(draft) = drafts
            .iter_mut()
            .find(|draft| draft.draft_id == sent.draft_id && !has_post(state, review, draft))
        else {
            continue;
        };
        // else it changed since it was sent, and this answer is for another draft
        if draft.anchor == sent.anchor && draft.at == sent.at {
            match anchor {
                Some(anchor) => {
                    draft.anchor = anchor;
                    draft.at = Some(to.clone());
                    draft.outdated = false;
                }
                None => draft.outdated = true,
            }
        }
    }

    let mut effects = if drafts[..] == review.drafts[..] {
        Vec::new()
    } else {
        set_drafts(state, review_id, drafts)
    };
    // a draft whose answer was lost can only be recognized at its new line
    effects.extend(settle(state, review_id));
    effects
}

// a post finds its draft by place and text, so a draft it carries must not move
fn has_post(state: &State, review: &Review, draft: &Draft) -> bool {
    state
        .posts_of(review)
        .any(|(_, post)| post.write.carries(&draft.anchor, &draft.body))
}

pub(crate) fn put_draft(state: &mut State, review_id: ReviewId, draft: Draft) -> Vec<Effect> {
    let Some(review) = state.reviews.get(&review_id) else {
        return Vec::new();
    };
    let mut drafts = review.drafts.to_vec();
    let index = drafts
        .iter()
        .position(|existing| existing.draft_id == draft.draft_id);
    match index {
        Some(index) => drafts[index] = draft,
        None => drafts.push(draft),
    }
    set_drafts(state, review_id, drafts)
}

pub(crate) fn delete_draft(
    state: &mut State,
    review_id: ReviewId,
    draft_id: DraftId,
) -> Vec<Effect> {
    let Some(review) = state.reviews.get(&review_id) else {
        return Vec::new();
    };
    if !review.drafts.iter().any(|draft| draft.draft_id == draft_id) {
        return Vec::new();
    }
    let drafts = review
        .drafts
        .iter()
        .filter(|draft| draft.draft_id != draft_id)
        .cloned()
        .collect();
    set_drafts(state, review_id, drafts)
}

pub(crate) fn set_drafts(
    state: &mut State,
    review_id: ReviewId,
    drafts: Vec<Draft>,
) -> Vec<Effect> {
    let Some(review) = state.reviews.get(&review_id) else {
        return Vec::new();
    };
    let Some(repo) = repo_path(state, review.project_id) else {
        return Vec::new();
    };
    let history = review.history.clone();
    let loaded = review.stored == Stored::Loaded;

    let drafts: Arc<[Draft]> = drafts.into();
    if let Some(review) = review_mut(state, review_id) {
        review.drafts = drafts.clone();
    }
    if loaded {
        vec![Effect::SaveDrafts(repo, history, drafts)]
    } else {
        Vec::new()
    }
}
