use std::{collections::BTreeMap, sync::Arc};

use serde::{Deserialize, Serialize};

use crate::{
    Effect, ReviewId, State,
    review::{repo_path, review_mut, take_id},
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
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    #[serde(skip)]
    pub draft_id: DraftId,
    pub anchor: Anchor,
    pub quote: Arc<str>,
    pub body: Arc<str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DraftInput {
    pub draft_id: Option<DraftId>,
    pub anchor: Anchor,
    pub quote: Arc<str>,
    pub body: Arc<str>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct SavedReview {
    pub viewed: Arc<BTreeMap<Arc<str>, Arc<str>>>,
    pub drafts: Arc<[Draft]>,
    pub message: SavedMessage,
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
    let Some(review) = state.reviews.get(&review_id) else {
        return Vec::new();
    };
    let mut drafts = review.drafts.to_vec();

    let draft_id = input
        .draft_id
        .filter(|draft_id| drafts.iter().any(|draft| draft.draft_id == *draft_id))
        .unwrap_or_else(|| DraftId(take_id(state)));
    let draft = Draft {
        draft_id,
        anchor: input.anchor,
        quote: input.quote,
        body: input.body,
    };
    let index = drafts
        .iter()
        .position(|existing| existing.draft_id == draft_id);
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

fn set_drafts(state: &mut State, review_id: ReviewId, drafts: Vec<Draft>) -> Vec<Effect> {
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
