use std::collections::BTreeMap;
use std::ops::RangeInclusive;
use std::sync::Arc;

use crate::forge::{ForgeCall, ForgeReply, account_project, forge_done, host_of, no_account};
use crate::post::settle;
use crate::review::{JobId, Load, ReviewId, Target, ready_repo, review_mut, take_id};
use crate::{Anchor, Effect, State};

const BIDI_EMBEDDINGS: RangeInclusive<char> = '\u{202A}'..='\u{202E}';
const BIDI_ISOLATES: RangeInclusive<char> = '\u{2066}'..='\u{2069}';

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MrState {
    Open,
    Draft,
    Merged,
    Closed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MrInfo {
    pub title: Arc<str>,
    pub state: MrState,
    pub author: Arc<str>,
    pub description: Arc<str>,
    pub project_url: Arc<str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Spot {
    General,
    Diff(Anchor),
    Outdated(Anchor),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub note_id: u64,
    pub author_id: u64,
    pub author: Arc<str>,
    pub internal: bool,
    pub shown: Arc<str>,
    pub body: Arc<str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThreadSource {
    // GitLab's: every note on it counts in one row of ids
    Discussion,
    // GitHub's three, each with its own row of ids
    Review,
    Conversation,
    Summary,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thread {
    pub thread_id: Arc<str>,
    pub source: ThreadSource,
    pub spot: Spot,
    // None: nobody can resolve it
    pub resolved: Option<bool>,
    // you can, or unresolve it if it is resolved
    pub can_resolve: bool,
    pub notes: Vec<Note>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ThreadList {
    pub me: Option<u64>,
    pub threads: Arc<[Arc<Thread>]>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Threads {
    pub load: Load,
    // None: never loaded
    pub found: Option<ThreadList>,
}

impl Default for Threads {
    fn default() -> Self {
        Self {
            load: Load::Ready,
            found: None,
        }
    }
}

impl Thread {
    pub fn is_open(&self) -> bool {
        self.resolved == Some(false)
    }
}

pub fn display_lines(text: &str) -> String {
    text.chars()
        .filter(|c| *c == '\n' || *c == '\t' || !c.is_control())
        .filter(|c| !BIDI_EMBEDDINGS.contains(c) && !BIDI_ISOLATES.contains(c))
        .collect()
}

pub fn link_url(project_url: &str, url: &str) -> Option<String> {
    // the last three would end the link that it is written into
    let ends = |c: char| c.is_whitespace() || matches!(c, '<' | '>' | '`');
    if url.contains(ends) || display_lines(url) != url {
        return None;
    }

    if let Some((scheme, _)) = url.split_once("://")
        && (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
    {
        return Some(url.into());
    }

    // two slashes would name another host
    if !url.starts_with('/') || url.starts_with("//") {
        return None;
    }
    if url.starts_with("/uploads/") {
        return Some(format!("{project_url}{url}"));
    }
    let (scheme, rest) = project_url.split_once("://")?;
    Some(format!("{scheme}://{}{url}", host_of(rest)))
}

pub(crate) fn load_threads(state: &mut State, review_id: ReviewId) -> Vec<Effect> {
    let Some(review) = state.reviews.get(&review_id) else {
        return Vec::new();
    };
    // a narrowed review has another target, the history stays the MR
    let Target::Mr {
        project, number, ..
    } = &review.history
    else {
        return Vec::new();
    };
    let number = *number;
    let Some(diff_refs) = review.diff_refs.clone() else {
        return Vec::new();
    };
    if matches!(review.threads.load, Load::Loading { .. }) {
        return Vec::new();
    }
    let Some(repo) = ready_repo(state, review.project_id) else {
        return Vec::new();
    };

    let Some(from) = account_project(repo, &state.settings.accounts, project) else {
        let text = no_account(host_of(project), false);
        if let Some(review) = review_mut(state, review_id) {
            review.threads.load = Load::Failed(text.into());
        }
        return Vec::new();
    };

    let job_id = JobId(take_id(state));
    if let Some(review) = review_mut(state, review_id) {
        review.threads.load = Load::Loading { job_id };
    }
    let call = ForgeCall::Threads {
        from,
        number,
        diff_refs,
    };
    vec![Effect::Forge(job_id, call)]
}

// routed here rather than in `forge_done`, which replaces the list without looking at the old one
pub(crate) fn forge_answered(
    state: &mut State,
    job_id: JobId,
    result: Result<ForgeReply, String>,
) -> Vec<Effect> {
    let listing = state
        .reviews
        .values()
        .find(|review| review.threads.load == Load::Loading { job_id })
        .map(|review| (review.review_id, review.threads.found.clone()));
    let mut effects = forge_done(state, job_id, result);

    if let Some((review_id, old)) = listing
        && let Some(review) = state.reviews.get(&review_id)
        && review.threads.load == Load::Ready
        && let Some(new) = review.threads.found.clone()
    {
        take_list(state, review_id, old, new);
        effects.extend(settle(state, review_id));
    }
    effects
}

pub(crate) fn take_list(
    state: &mut State,
    review_id: ReviewId,
    old: Option<ThreadList>,
    mut new: ThreadList,
) {
    let Some(review) = state.reviews.get(&review_id) else {
        return;
    };
    let diff_refs = review.diff_refs.clone();

    // GitLab moves positions on every push: what was in this diff stays in it
    if let Some(old) = old
        && state.listed_refs == diff_refs
    {
        let placed: BTreeMap<&str, &Spot> = old
            .threads
            .iter()
            .filter(|thread| matches!(thread.spot, Spot::Diff(_)))
            .map(|thread| (&*thread.thread_id, &thread.spot))
            .collect();
        new.threads = new
            .threads
            .iter()
            .map(
                |thread| match (&thread.spot, placed.get(&*thread.thread_id)) {
                    (Spot::Outdated(_), Some(&spot)) => Arc::new(Thread {
                        spot: spot.clone(),
                        ..(**thread).clone()
                    }),
                    _ => thread.clone(),
                },
            )
            .collect();
    }

    state.listed_refs = diff_refs;
    let threads = Threads {
        load: Load::Ready,
        found: Some(new),
    };
    let Some(review) = state.reviews.get(&review_id) else {
        return;
    };
    // `review_mut` copies the review, and every view would draw it again
    if review.threads == threads {
        return;
    }
    if let Some(review) = review_mut(state, review_id) {
        review.threads = threads;
    }
}
