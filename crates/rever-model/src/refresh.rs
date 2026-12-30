use std::sync::Arc;

use crate::draft::move_drafts;
use crate::forge::{DiffRefs, ForgeCall, ForgeReply, account_project, host_of, no_account};
use crate::post::settle;
use crate::pushes::{Pushes, find_new, take_pushes};
use crate::review::{
    JobId, Listing, Load, Review, ReviewId, Target, open_file, ready_repo, reload, review_mut,
    take_id,
};
use crate::thread::{ThreadList, load_threads, take_list};
use crate::{Effect, NoticeSource, State, retain_notices, show_notice};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Refresh {
    #[default]
    Idle,
    Looking(JobId),
    Running(JobId),
    Done(JobId),
}

#[derive(Clone, Debug)]
pub(crate) struct Next {
    pub diff_refs: DiffRefs,
    pub threads: ThreadList,
    pub pushes: Option<Pushes>,
    pub stale: bool,
}

pub(crate) fn look(state: &mut State, review_id: ReviewId) -> Vec<Effect> {
    if matches!(state.refresh, Refresh::Looking(_) | Refresh::Running(_)) {
        return Vec::new();
    }
    let Some(review) = state.reviews.get(&review_id) else {
        return Vec::new();
    };
    if matches!(review.threads.load, Load::Loading { .. }) {
        return Vec::new();
    }
    let Some(call) = call(state, review, false) else {
        return Vec::new();
    };
    vec![send(state, Refresh::Looking, call)]
}

pub(crate) fn refresh(state: &mut State, review_id: ReviewId) -> Vec<Effect> {
    if matches!(state.refresh, Refresh::Running(_)) {
        return Vec::new();
    }
    let Some(review) = state.reviews.get(&review_id) else {
        return Vec::new();
    };
    if matches!(review.load, Load::Failed(_)) {
        return Vec::new();
    }
    let Target::Mr { project, .. } = &review.history else {
        let shown_path = review.open_file.as_ref().map(|open| open.path.clone());
        let mut effects = reload_running(state, review_id);
        if let Some(path) = shown_path {
            effects.extend(open_file(state, review_id, path));
        }
        return effects;
    };
    if review.diff_refs.is_none() {
        return Vec::new();
    }
    let project = project.clone();
    let call = call(state, review, true);

    retain_notices(state, |notice| notice.source != NoticeSource::Action);
    let mut effects = stop(state);
    match call {
        Some(call) => effects.push(send(state, Refresh::Running, call)),
        None => {
            let text = no_account(host_of(&project), false);
            show_notice(state, NoticeSource::Action, text);
        }
    }
    effects
}

pub(crate) fn refreshed(state: &mut State, result: Result<ForgeReply, String>) -> Vec<Effect> {
    let (job_id, quiet) = match state.refresh {
        Refresh::Looking(job_id) => (job_id, true),
        Refresh::Running(job_id) => (job_id, false),
        Refresh::Idle | Refresh::Done(_) => return Vec::new(),
    };
    state.refresh = Refresh::Idle;

    let (diff_refs, mr, threads, pushes) = match result {
        Ok(ForgeReply::Refreshed(diff_refs, mr, threads, pushes)) => {
            (diff_refs, mr, threads, pushes)
        }
        Ok(
            ForgeReply::Opened(..)
            | ForgeReply::Mrs(_)
            | ForgeReply::Threads(_)
            | ForgeReply::Fetched
            | ForgeReply::DraftNotes { .. },
        ) => {
            return Vec::new();
        }
        Err(text) => {
            if !quiet {
                show_notice(state, NoticeSource::Action, text);
            }
            return Vec::new();
        }
    };

    let Some(review) = state.reviews.values().next() else {
        return Vec::new();
    };
    let review_id = review.review_id;
    let history = review.history.clone();
    let same_version = review.diff_refs.as_ref() == Some(&diff_refs);
    let offline = review.offline.is_some();
    if review.mr.as_deref() != Some(&mr)
        && let Some(review) = review_mut(state, review_id)
    {
        review.mr = Some(Arc::new(mr));
    }

    // a look at another version asks for no threads
    let Some(threads) = threads else {
        state.newer = Some(history);
        return Vec::new();
    };
    if same_version {
        state.newer = None;
        state.refresh = if quiet {
            Refresh::Idle
        } else {
            Refresh::Done(job_id)
        };
        if let Some(pushes) = pushes
            && let Some(review) = review_mut(state, review_id)
        {
            take_pushes(review, pushes);
        }
        let mut effects = replace_threads(state, review_id, threads);
        // the forge answered, the server still owes its part
        if offline {
            effects.extend(reload_running(state, review_id));
        }
        return effects;
    }

    state.newer = Some(history);
    let next = Next {
        diff_refs,
        threads,
        pushes,
        stale: false,
    };
    state.next = Some(next);
    reload_running(state, review_id)
}

pub(crate) fn show_next(state: &mut State, review_id: ReviewId, next: Next) -> Vec<Effect> {
    state.newer = None;
    let Some(review) = review_mut(state, review_id) else {
        return Vec::new();
    };
    // set before `take_list`, which keeps old places only inside one version
    review.diff_refs = Some(next.diff_refs);
    review.target = review.history.clone();
    if let Some(pushes) = next.pushes {
        take_pushes(review, pushes);
    }
    let listing = std::mem::take(&mut review.listing);
    let open_path = review.open_file.as_ref().map(|open| open.path.clone());

    let mut effects = Vec::new();
    if let Listing::Loading { job_id } = listing {
        effects.push(Effect::Cancel(job_id));
    }
    effects.extend(replace_threads(state, review_id, next.threads));
    if let Some(path) = open_path {
        effects.extend(open_file(state, review_id, path));
    }
    effects.extend(move_drafts(state));
    effects.extend(find_new(state));
    if next.stale {
        effects.extend(load_threads(state, review_id));
    }
    effects
}

// an answer still under way was read before the post, and would drop the new comment
pub(crate) fn posted_meanwhile(state: &mut State, review_id: ReviewId) -> Vec<Effect> {
    if let Some(next) = &mut state.next {
        next.stale = true;
        return Vec::new();
    }
    let (job_id, fetch) = match state.refresh {
        Refresh::Looking(job_id) => (job_id, false),
        Refresh::Running(job_id) => (job_id, true),
        Refresh::Idle | Refresh::Done(_) => return Vec::new(),
    };
    let again = state
        .reviews
        .get(&review_id)
        .and_then(|review| call(state, review, fetch));
    let Some(again) = again else {
        return stop(state);
    };
    let running = if fetch {
        Refresh::Running
    } else {
        Refresh::Looking
    };
    vec![Effect::Cancel(job_id), send(state, running, again)]
}

pub(crate) fn stop(state: &mut State) -> Vec<Effect> {
    state.next = None;
    match std::mem::take(&mut state.refresh) {
        Refresh::Looking(job_id) | Refresh::Running(job_id) => vec![Effect::Cancel(job_id)],
        Refresh::Idle | Refresh::Done(_) => Vec::new(),
    }
}

// None: not an MR with its refs, or its account is gone
fn call(state: &State, review: &Review, fetch: bool) -> Option<ForgeCall> {
    let Target::Mr {
        project, number, ..
    } = &review.history
    else {
        return None;
    };
    let repo = ready_repo(state, review.project_id)?;
    Some(ForgeCall::Refresh {
        repo: repo.path.clone(),
        from: account_project(repo, &state.settings.accounts, project)?,
        number: *number,
        shown: review.diff_refs.clone()?,
        fetch,
    })
}

fn send(state: &mut State, running: fn(JobId) -> Refresh, call: ForgeCall) -> Effect {
    let job_id = JobId(take_id(state));
    state.refresh = running(job_id);
    Effect::Forge(job_id, call)
}

fn reload_running(state: &mut State, review_id: ReviewId) -> Vec<Effect> {
    let effects = reload(state, review_id);
    if let Some(review) = state.reviews.get(&review_id)
        && let Load::Loading { job_id } = review.load
    {
        state.refresh = Refresh::Running(job_id);
    }
    effects
}

fn replace_threads(state: &mut State, review_id: ReviewId, found: ThreadList) -> Vec<Effect> {
    let mut effects = take_newer_list(state, review_id, found);
    effects.extend(settle(state, review_id));
    effects
}

pub(crate) fn take_newer_list(
    state: &mut State,
    review_id: ReviewId,
    found: ThreadList,
) -> Vec<Effect> {
    let Some(review) = state.reviews.get(&review_id) else {
        return Vec::new();
    };
    let old = review.threads.found.clone();
    let mut effects = Vec::new();
    // a load still running was asked for before this list
    if let Load::Loading { job_id } = review.threads.load {
        effects.push(Effect::Cancel(job_id));
    }
    take_list(state, review_id, old, found);
    effects
}
