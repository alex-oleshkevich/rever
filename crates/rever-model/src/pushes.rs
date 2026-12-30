use std::collections::BTreeSet;
use std::sync::Arc;

use crate::forge::{DiffRefs, ForgeCall, account_project};
use crate::post::Post;
use crate::review::{
    Commit, GitJob, JobId, Repo, Review, ReviewId, Target, repo_path, review_mut, span_target,
    take_id,
};
use crate::{Account, Effect, State};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Since {
    // the shown commits that the reviewed head doesn't have
    pub new: Arc<BTreeSet<Arc<str>>>,
    // the reviewed head is no longer an ancestor
    pub rewritten: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Past {
    pub reviewed: Option<Arc<str>>,
    pub since: Since,
    pub pushes: Pushes,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Push {
    // from 1; on GitLab the version's number
    pub number: u32,
    // "2026-01-07 14:05" as the forge wrote it, or ""
    pub at: Arc<str>,
    pub diff_refs: DiffRefs,
}

// newest first
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Pushes {
    #[default]
    Unread,
    Listed(Arc<[Push]>),
    Failed(Arc<str>),
}

impl Pushes {
    pub fn list(&self) -> &[Push] {
        match self {
            Pushes::Listed(pushes) => pushes,
            Pushes::Unread | Pushes::Failed(_) => &[],
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Rebase {
    #[default]
    Hidden,
    Shown,
    Conflicts,
}

pub fn compare(a: &Push, b: &Push) -> Target {
    let (from, to) = if a.number <= b.number { (a, b) } else { (b, a) };
    Target::Pushes {
        from: from.clone(),
        to: to.clone(),
        rebase: Rebase::Hidden,
    }
}

pub fn first_new_push(past: &Past) -> Option<u32> {
    let reviewed = past.reviewed.as_ref()?;
    let pushes = past.pushes.list();
    let newest = pushes
        .iter()
        .position(|push| push.diff_refs.head_sha == *reviewed)?;
    (newest > 0).then(|| pushes[newest].number + 1)
}

// a failed read must not take away a list that is there, nor an activity of GitHub's that doesn't
// have the newest head yet
pub(crate) fn take_pushes(review: &mut Review, pushes: Pushes) {
    let keeps = match (&review.past.pushes, &pushes) {
        (Pushes::Listed(_), Pushes::Failed(_)) => true,
        (Pushes::Listed(old), Pushes::Listed(new)) => new.is_empty() && !old.is_empty(),
        _ => false,
    };
    if !keeps {
        review.past.pushes = pushes;
    }
}

// None: not a comparison of pushes, or its account is gone
pub(crate) fn fetch_call(
    repo: &Repo,
    accounts: &[Account],
    history: &Target,
    target: &Target,
) -> Option<ForgeCall> {
    let (
        Target::Mr {
            project, number, ..
        },
        Target::Pushes { from, to, .. },
    ) = (history, target)
    else {
        return None;
    };
    Some(ForgeCall::FetchPushes {
        repo: repo.path.clone(),
        from: account_project(repo, accounts, project)?,
        number: *number,
        heads: [
            from.diff_refs.head_sha.clone(),
            to.diff_refs.head_sha.clone(),
        ],
    })
}

pub fn new_target(review: &Review) -> Option<Target> {
    let since = &review.past.since;
    if since.rewritten {
        return Some(review.history.clone());
    }
    let is_new = |commit: &Commit| since.new.contains(&commit.sha);
    let newest = review.commits.iter().position(is_new)?;
    let oldest = review.commits.iter().rposition(is_new)?;
    Some(span_target(review, (newest, oldest)))
}

pub fn has_hidden_new(review: &Review) -> bool {
    new_target(review).is_some_and(|target| review.past.since.rewritten || target != review.target)
}

pub(crate) fn find_new(state: &mut State) -> Vec<Effect> {
    let Some(review) = Arc::make_mut(&mut state.reviews).values_mut().next() else {
        return Vec::new();
    };
    let review = Arc::make_mut(review);
    // the old version's answer must not stand on the new list
    review.past.since = Since::default();
    let (Some(reviewed), Some(to)) = (review.past.reviewed.clone(), review.diff_refs.clone())
    else {
        return Vec::new();
    };
    if reviewed == to.head_sha {
        return Vec::new();
    }
    let project_id = review.project_id;
    let Some(repo) = repo_path(state, project_id) else {
        return Vec::new();
    };
    let job_id = JobId(take_id(state));
    vec![Effect::Git(job_id, GitJob::FindNew { repo, reviewed, to })]
}

pub(crate) fn new_found(state: &mut State, reviewed: &str, to: &DiffRefs, since: Since) {
    let Some(review) = Arc::make_mut(&mut state.reviews).values_mut().next() else {
        return;
    };
    if review.past.reviewed.as_deref() == Some(reviewed) && review.diff_refs.as_ref() == Some(to) {
        Arc::make_mut(review).past.since = since;
    }
}

// `review_id` is the open review of the post's MR, if there is one
pub(crate) fn reviewed(state: &mut State, review_id: Option<ReviewId>, post: &Post) -> Vec<Effect> {
    let head = post.diff_refs.head_sha.clone();
    let mut effects = vec![Effect::SaveReviewed(
        post.repo.clone(),
        post.history.clone(),
        head.clone(),
    )];
    if let Some(review) = review_id.and_then(|review_id| review_mut(state, review_id)) {
        review.past.reviewed = Some(head);
        effects.extend(find_new(state));
    }
    effects
}
