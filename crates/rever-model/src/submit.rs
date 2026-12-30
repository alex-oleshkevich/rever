use std::mem;
use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::draft::{Anchor, Draft, DraftId, Stored, move_drafts, set_drafts};
use crate::forge::{DiffRefs, ForgeCall, ForgeReply, account_project, host_of, no_account};
use crate::post::{
    ForgeWrite, Outcome, comparable, first_note_id, highest, name_of, old_path, on_its_way,
    outgoing, route, start,
};
use crate::refresh::refresh;
use crate::review::{
    JobId, Load, Review, ReviewId, Target, ready_repo, repo_path, review_mut, take_id,
};
use crate::staging::SavedMessage;
use crate::thread::load_threads;
use crate::{Effect, Forge, NoticeSource, State, retain_notices, show_notice};

// the Submit popover of the open review
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Submission {
    // None: not asked yet
    pub load: Option<Load>,
    pub browser: Arc<[BrowserDraft]>,
    // what GitLab takes from you; empty: not known yet
    pub verdicts: Arc<[Verdict]>,
    pub problem: Option<Arc<str>>,
    // the submit that started last: the form empties its summary for it, and closes when it ends
    pub job_id: Option<JobId>,
    // posted drafts were only in the file, and were saved away once more
    pub(crate) resaved: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Verdict {
    #[default]
    Comment,
    Approve,
    RequestChanges,
}

impl Submission {
    pub fn verdict(&self, selected: Verdict) -> Verdict {
        if self.verdicts.contains(&selected) {
            selected
        } else {
            Verdict::Comment
        }
    }
}

// a draft note rever didn't make
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserDraft {
    pub draft_note_id: u64,
    pub anchor: Anchor,
    pub body: Arc<str>,
    pub at: Option<DiffRefs>,
}

// what the popover showed
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubmitInput {
    pub draft_ids: Vec<DraftId>,
    pub browser: Vec<u64>,
    pub summary: Arc<str>,
    pub verdict: Verdict,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewDraft {
    pub draft: Draft,
    pub old_path: Option<Arc<str>>,
    pub resolved: bool,
    // the thread's first note
    #[serde(default)]
    pub reply_to: Option<u64>,
}

impl State {
    pub fn submitting(&self, review: &Review) -> bool {
        self.posts_of(review)
            .any(|(_, post)| matches!(post.write, ForgeWrite::Submit { .. }))
    }
}

impl Review {
    // a GitHub review has one commit: until a draft is on its line there, that line is another one
    pub fn placing(&self) -> bool {
        self.on_one_commit()
            && self
                .drafts
                .iter()
                .any(|draft| !draft.outdated && draft.at.is_some() && draft.at != self.diff_refs)
    }

    fn on_one_commit(&self) -> bool {
        matches!(
            self.history,
            Target::Mr {
                forge: Forge::GitHub,
                ..
            }
        )
    }
}

pub(crate) fn check(state: &mut State, review_id: ReviewId) -> Vec<Effect> {
    let Some(review) = state.reviews.get(&review_id) else {
        return Vec::new();
    };
    // a draft note that is just going up would show as one from the browser
    if state.submitting(review) {
        return Vec::new();
    }
    drop_problem(state);
    ask(state, review_id)
}

pub(crate) fn checked(state: &mut State, result: Result<ForgeReply, String>) -> Vec<Effect> {
    match result {
        Ok(ForgeReply::DraftNotes {
            browser,
            lost,
            verdicts,
            posted,
        }) => {
            state.submission.browser = browser;
            state.submission.verdicts = verdicts;
            state.submission.load = Some(Load::Ready);
            let resaved = mem::take(&mut state.submission.resaved);
            let Some(review) = state.reviews.values().next() else {
                return Vec::new();
            };
            let review_id = review.review_id;
            // one without a mark was written or edited since, even if it says the same
            let mut left: Vec<&Draft> = posted.iter().collect();
            let mut repeated = false;
            let mut kept = Vec::with_capacity(review.drafts.len());
            for draft in review.drafts.iter() {
                let same = |sent: &Draft| sent.anchor == draft.anchor && sent.body == draft.body;
                let mut draft = draft.clone();
                if draft.sent.is_some() && posted.iter().any(same) {
                    if let Some(index) = left.iter().position(|sent| same(sent)) {
                        left.remove(index);
                        continue;
                    }
                    // a posted draft takes one: an equal one beside it is new, and still to go
                    draft.sent = None;
                    repeated = true;
                }
                kept.push(draft);
            }
            let mut effects = if kept.len() < review.drafts.len() {
                // it says that the review may have arrived: it did, unless a part was left out
                if !repeated && kept.iter().all(|draft| draft.sent.is_none()) {
                    drop_problem(state);
                }
                let mut effects = set_drafts(state, review_id, kept);
                effects.extend(settle_mark(state, review_id));
                effects
            } else if !posted.is_empty() {
                // only the file still names them: its save failed or was still running, and the
                // mark stays for it
                let mut effects = set_drafts(state, review_id, kept);
                if resaved {
                    let text = "Comments that were posted are still in your saved drafts";
                    state.submission.load = Some(Load::Failed(text.into()));
                } else {
                    state.submission.resaved = true;
                    effects.extend(settle_mark(state, review_id));
                }
                effects
            } else {
                Vec::new()
            };
            if !lost.is_empty() {
                let (taken, text) = take_lost(state, review_id, lost.len(), &lost);
                show_problem(state, text);
                effects.extend(taken);
                effects.extend(move_drafts(state));
            }
            effects
        }
        Ok(
            ForgeReply::Opened(..)
            | ForgeReply::Mrs(_)
            | ForgeReply::Threads(_)
            | ForgeReply::Refreshed(..)
            | ForgeReply::Fetched,
        ) => Vec::new(),
        Err(text) => {
            state.submission.load = Some(Load::Failed(text.into()));
            Vec::new()
        }
    }
}

pub(crate) fn submit(state: &mut State, review_id: ReviewId, input: SubmitInput) -> Vec<Effect> {
    let Some(review) = state.reviews.get(&review_id) else {
        return Vec::new();
    };
    let ready = review.target == review.history
        && state.submission.load == Some(Load::Ready)
        && review.threads.load == Load::Ready
        && !review.placing()
        && !state.submitting(review);
    if !ready {
        return Vec::new();
    }
    // a draft on an older version has no place in it
    let one_commit = review.on_one_commit();
    let named: Vec<Draft> = review
        .drafts
        .iter()
        .filter(|draft| input.draft_ids.contains(&draft.draft_id))
        .filter(|draft| !(one_commit && draft.outdated))
        .filter(|draft| !matches!(draft.anchor, Anchor::Edit { .. }))
        .filter(|draft| !on_its_way(state, review, &draft.anchor, &draft.body))
        .cloned()
        .collect();
    let browser: Arc<[BrowserDraft]> = state
        .submission
        .browser
        .iter()
        .filter(|draft| input.browser.contains(&draft.draft_note_id))
        .cloned()
        .collect();
    let summary = input.summary.trim();
    let verdict = state.submission.verdict(input.verdict);
    if verdict == Verdict::Comment && named.is_empty() && browser.is_empty() && summary.is_empty() {
        return Vec::new();
    }
    let Some(route) = route(state, review_id) else {
        return Vec::new();
    };

    let summary = (!summary.is_empty()).then(|| Draft {
        draft_id: DraftId(take_id(state)),
        anchor: Anchor::General,
        quote: "".into(),
        body: summary.into(),
        sent: None,
        at: None,
        outdated: false,
    });
    let Some(review) = state.reviews.get(&review_id) else {
        return Vec::new();
    };
    let forge = route.from.account.forge;
    let said: Vec<(&Draft, bool)> = review
        .drafts
        .iter()
        .map(|draft| {
            let goes = named.iter().any(|other| other.draft_id == draft.draft_id);
            (draft, goes)
        })
        .chain(summary.iter().map(|summary| (summary, true)))
        .collect();
    if let Some(text) = pair(forge, &said, &state.submission.browser, &input.browser) {
        show_problem(state, text);
        return Vec::new();
    }

    let mark = |anchor: &Anchor| {
        let found = review.threads.found.as_ref();
        found.map_or(0, |found| highest(found, anchor))
    };
    // the summary is sent first
    let marked: Vec<Draft> = summary
        .iter()
        .chain(&named)
        .map(|draft| Draft {
            // what an earlier try left on GitHub can go public in the browser: the first mark finds it
            sent: draft
                .sent
                .filter(|_| one_commit)
                .or_else(|| Some(mark(&draft.anchor))),
            ..draft.clone()
        })
        .collect();
    let saved: Arc<[Draft]> = review
        .drafts
        .iter()
        .chain(&summary)
        .map(|draft| {
            let sent = marked.iter().find(|sent| sent.draft_id == draft.draft_id);
            sent.unwrap_or(draft).clone()
        })
        .collect();
    let drafts: Arc<[ReviewDraft]> = marked
        .into_iter()
        .map(|draft| review_draft(review, draft))
        .collect();

    if let Some(review) = review_mut(state, review_id) {
        review.drafts = saved;
        // the post saves this with the drafts, so the summary is in the file once
        review.message = SavedMessage::default();
    }
    let effects = start(
        state,
        review_id,
        route,
        ForgeWrite::Submit {
            drafts,
            browser,
            verdict,
        },
    );
    if let Some(Effect::Post(job_id, ..)) = effects.first() {
        state.submission.problem = None;
        state.submission.job_id = Some(*job_id);
    }
    effects
}

// an outdated draft's note can be anywhere, so equal texts can't be told apart: send neither
pub(crate) fn pair(
    forge: Forge,
    drafts: &[(&Draft, bool)],
    browser: &[BrowserDraft],
    goes: &[u64],
) -> Option<String> {
    let own = || {
        drafts
            .iter()
            .filter(|(draft, _)| !matches!(draft.anchor, Anchor::Edit { .. }))
    };
    let said: Vec<(String, bool)> = own()
        .map(|&(draft, goes)| (comparable(forge, &outgoing(forge, draft)), goes))
        .chain(browser.iter().map(|draft| {
            let said = comparable(forge, &draft.body);
            (said, goes.contains(&draft.draft_note_id))
        }))
        .collect();

    let (_, &(outdated, _)) = own().enumerate().find(|&(index, &(draft, draft_goes))| {
        draft.outdated
            && said.iter().enumerate().any(|(other, (text, other_goes))| {
                other != index && *text == said[index].0 && (draft_goes || *other_goes)
            })
    })?;
    Some(format!(
        "Two drafts say the same, and the one on {} is outdated: change or delete one of them",
        name_of(outdated)
    ))
}

// every end but `Done`; `posted` calls it after it has taken the list
pub(crate) fn not_submitted(
    state: &mut State,
    review_id: ReviewId,
    outcome: Outcome,
) -> Vec<Effect> {
    let Some(review) = state.reviews.get(&review_id) else {
        return Vec::new();
    };
    let history = review.history.clone();
    if review.stored != Stored::Loaded {
        let Some(repo) = repo_path(state, review.project_id) else {
            return Vec::new();
        };
        return unseen(state, &repo, &history, outcome);
    }

    let text = reason(&history, &outcome);
    let mut effects = match outcome {
        Outcome::Done(_) => return Vec::new(),
        // after a 429 more requests only fail too, and the next press reads everything anyway
        Outcome::Refused(_) | Outcome::Partly(_) => Vec::new(),
        Outcome::Unknown(_) | Outcome::Changed => ask(state, review_id),
        Outcome::Missing(missing, lost) => {
            let (mut effects, _) = take_lost(state, review_id, missing, &lost);
            effects.extend(ask(state, review_id));
            effects
        }
        // the refresh brings the threads, and clears the notices: the text comes after it
        Outcome::Moved => {
            let mut effects = refresh(state, review_id);
            effects.extend(ask_drafts(state, review_id));
            effects
        }
    };
    show_problem(state, text);
    effects.extend(move_drafts(state));
    effects
}

// the review was left or isn't read yet: the reason is all there is to show
pub(crate) fn unseen(
    state: &mut State,
    repo: &Arc<Path>,
    history: &Target,
    outcome: Outcome,
) -> Vec<Effect> {
    let Target::Mr { forge, number, .. } = history else {
        return Vec::new();
    };
    let text = reason(history, &outcome);
    // the text of `Moved` starts with the number already
    let text = if matches!(outcome, Outcome::Moved) {
        text
    } else {
        format!("{}: {text}", forge.mr_name(*number))
    };
    show_notice(state, NoticeSource::Action, text);
    if let Outcome::Missing(_, lost) = outcome {
        keep_lost(state, repo, history, &lost)
    } else {
        Vec::new()
    }
}

// GitLab deleted them without posting them, so rever now has the only copy
pub(crate) fn take_lost(
    state: &mut State,
    review_id: ReviewId,
    missing: usize,
    lost: &[BrowserDraft],
) -> (Vec<Effect>, String) {
    let lost = drafts_of(state, lost);
    let effects = match state.reviews.get(&review_id) {
        Some(review) if !lost.is_empty() => {
            let drafts = review.drafts.iter().cloned().chain(lost).collect();
            set_drafts(state, review_id, drafts)
        }
        _ => Vec::new(),
    };
    (effects, missing_text(missing))
}

pub(crate) fn keep_lost(
    state: &mut State,
    repo: &Arc<Path>,
    history: &Target,
    lost: &[BrowserDraft],
) -> Vec<Effect> {
    drafts_of(state, lost)
        .into_iter()
        .map(|draft| Effect::KeepDraft(repo.clone(), history.clone(), draft))
        .collect()
}

pub(crate) fn missing_text(missing: usize) -> String {
    match missing {
        1 => "GitLab didn't take 1 comment: it is still in your list".into(),
        _ => format!("GitLab didn't take {missing} comments: they are still in your list"),
    }
}

fn drafts_of(state: &mut State, browser: &[BrowserDraft]) -> Vec<Draft> {
    browser
        .iter()
        .map(|draft| Draft {
            draft_id: DraftId(take_id(state)),
            anchor: draft.anchor.clone(),
            quote: "".into(),
            body: draft.body.clone(),
            sent: None,
            at: draft.at.clone(),
            outdated: false,
        })
        .collect()
}

pub(crate) fn ask(state: &mut State, review_id: ReviewId) -> Vec<Effect> {
    let mut effects = ask_drafts(state, review_id);
    // so that marks start from a fresh list
    effects.extend(load_threads(state, review_id));
    effects
}

// once the posted drafts are off the disk, a check drops the mark of their GitHub review: until
// then nothing can be submitted, or a new draft that says the same would pass for a posted one
pub(crate) fn settle_mark(state: &mut State, review_id: ReviewId) -> Vec<Effect> {
    match state.reviews.get(&review_id) {
        Some(review) if review.on_one_commit() => ask_drafts(state, review_id),
        _ => Vec::new(),
    }
}

fn ask_drafts(state: &mut State, review_id: ReviewId) -> Vec<Effect> {
    let Some(review) = state.reviews.get(&review_id) else {
        return Vec::new();
    };
    let Target::Mr {
        project, number, ..
    } = &review.history
    else {
        return Vec::new();
    };
    let Some(repo) = ready_repo(state, review.project_id) else {
        return Vec::new();
    };
    let from = account_project(repo, &state.settings.accounts, project)
        .ok_or_else(|| no_account(host_of(project), false));
    let repo = repo.path.clone();
    let history = review.history.clone();
    let number = *number;
    let drafts = review.drafts.clone();

    let mut effects = Vec::new();
    if let Some(Load::Loading { job_id }) = state.submission.load {
        effects.push(Effect::Cancel(job_id));
    }
    match from {
        Ok(from) => {
            let job_id = JobId(take_id(state));
            state.submission.load = Some(Load::Loading { job_id });
            let call = ForgeCall::DraftNotes {
                repo,
                history,
                from,
                number,
                drafts,
            };
            effects.push(Effect::Forge(job_id, call));
        }
        Err(text) => state.submission.load = Some(Load::Failed(text.into())),
    }
    effects
}

fn review_draft(review: &Review, draft: Draft) -> ReviewDraft {
    let old_path = old_path(review, &draft.anchor);
    // publishing a reply without it reopens the thread
    let resolved = match &draft.anchor {
        Anchor::Reply { thread_id } => review
            .threads
            .found
            .iter()
            .flat_map(|found| found.threads.iter())
            .any(|thread| thread.thread_id == *thread_id && thread.resolved == Some(true)),
        Anchor::Line { .. } | Anchor::File { .. } | Anchor::Edit { .. } | Anchor::General => false,
    };
    let reply_to = first_note_id(review, &draft.anchor);
    ReviewDraft {
        draft,
        old_path,
        resolved,
        reply_to,
    }
}

fn reason(history: &Target, outcome: &Outcome) -> String {
    let Target::Mr {
        forge,
        project,
        number,
    } = history
    else {
        return String::new();
    };
    match outcome {
        Outcome::Done(_) => String::new(),
        Outcome::Refused(text) | Outcome::Unknown(text) | Outcome::Partly(text) => text.clone(),
        Outcome::Missing(missing, _) => missing_text(*missing),
        Outcome::Changed => format!(
            "Your drafts on {} have changed and nothing was posted: check the list, then submit again",
            host_of(project)
        ),
        Outcome::Moved => format!(
            "{} has new commits and nothing was posted: check your comments, then submit again",
            forge.mr_name(*number)
        ),
    }
}

fn drop_problem(state: &mut State) {
    if let Some(problem) = state.submission.problem.take() {
        retain_notices(state, |notice| notice.text != problem);
    }
}

fn show_problem(state: &mut State, text: String) {
    state.submission.problem = Some(text.as_str().into());
    show_notice(state, NoticeSource::Action, text);
}
