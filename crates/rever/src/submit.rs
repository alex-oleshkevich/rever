use std::sync::Arc;

use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable, SharedString,
    Subscription, Window,
    component::input::{InputEvent, TextareaState},
};
use rever_core::{
    Anchor, Draft, DraftId, Forge, JobId, Load, Review, ReviewId, State, SubmitInput, Target,
    UiMsg, Verdict,
};

use crate::drafts::{Place, PlacedDraft};

const MIN_ROWS: usize = 3;
const MAX_ROWS: usize = 8;

pub struct SubmitForm {
    summary: Entity<TextareaState>,
    // as in the commit box: what was sent last, and what the state said last
    sent: SharedString,
    message: Arc<str>,
    review_id: Option<ReviewId>,
    open: bool,
    verdict: Verdict,
    // the submit the box was emptied for, the one whose end was handled, and what it posts
    emptied: Option<JobId>,
    ended: Option<JobId>,
    posting: (usize, Verdict),
    _subscription: Subscription,
}

pub struct Listed<'a> {
    pub sent: Vec<&'a PlacedDraft>,
    pub gone: Vec<&'a PlacedDraft>,
}

pub fn listed<'a>(
    review: &Review,
    drafts: &'a [PlacedDraft],
    posting: impl Fn(&Draft) -> bool,
) -> Listed<'a> {
    // a GitHub review has one commit, so a draft on an older version has no place in it
    let one_commit = matches!(
        review.history,
        Target::Mr {
            forge: Forge::GitHub,
            ..
        }
    );
    let (gone, mut sent): (Vec<_>, Vec<_>) = drafts
        .iter()
        .filter(|placed| {
            !matches!(placed.draft.anchor, Anchor::Edit { .. }) && !posting(&placed.draft)
        })
        .partition(|placed| {
            // until the files are there every draft looks gone
            (one_commit && placed.draft.outdated)
                || (review.load == Load::Ready && cannot_be_sent(placed))
        });
    // after a failure the summary is one of them, and has to be seen at once
    sent.sort_by_key(|placed| placed.draft.anchor != Anchor::General);
    Listed { sent, gone }
}

// written with commits unchecked, its line numbers hold only where the merge request shows its text
fn cannot_be_sent(placed: &PlacedDraft) -> bool {
    let off_its_line = match placed.draft.anchor {
        Anchor::Line { .. } => !matches!(placed.place, Place::Line(_)),
        Anchor::File { .. } => placed.place == Place::Gone,
        _ => false,
    };
    placed.draft.at.is_none() && off_its_line
}

pub fn done_text(forge: Forge, number: u64, comments: usize, verdict: Verdict) -> String {
    let done = match verdict {
        Verdict::Comment => "Commented on",
        Verdict::Approve => "Approved",
        Verdict::RequestChanges => "Requested changes on",
    };
    let name = forge.mr_name(number);
    if comments == 0 {
        return format!("{done} {name}");
    }
    let noun = if comments == 1 { "comment" } else { "comments" };
    format!("{done} {name}, {comments} {noun} posted")
}

impl EventEmitter<UiMsg> for SubmitForm {}

impl Focusable for SubmitForm {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.summary.focus_handle(cx)
    }
}

impl SubmitForm {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let summary = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(MIN_ROWS, MAX_ROWS)
                .placeholder("Summary")
        });
        let subscription = cx.subscribe(&summary, |this, _, event: &InputEvent, cx| match event {
            InputEvent::Blur => {
                if let Some(message) = this.take_unsaved(cx) {
                    cx.emit(message);
                }
            }
            // the button depends on whether there is a summary
            InputEvent::Change => cx.notify(),
            _ => {}
        });

        Self {
            summary,
            sent: SharedString::default(),
            message: Arc::default(),
            review_id: None,
            open: false,
            verdict: Verdict::default(),
            emptied: None,
            ended: None,
            posting: (0, Verdict::default()),
            _subscription: subscription,
        }
    }

    pub fn summary(&self) -> &Entity<TextareaState> {
        &self.summary
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn set_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.open = open;
        cx.notify();
    }

    // as selected: GitLab may no longer offer it
    pub fn selected(&self) -> Verdict {
        self.verdict
    }

    pub fn select(&mut self, verdict: Verdict, cx: &mut Context<Self>) {
        self.verdict = verdict;
        cx.notify();
    }

    pub fn show(&mut self, review: &Review, window: &mut Window, cx: &mut Context<Self>) {
        let other_review = self.review_id != Some(review.review_id);
        let message = &review.message.text;
        if !other_review && *message == self.message {
            return;
        }
        if other_review {
            self.verdict = Verdict::default();
        }
        self.review_id = Some(review.review_id);
        self.message = message.clone();

        // a late echo never replaces newer typing
        let value = self.summary.read(cx).value();
        if other_review || value == self.sent {
            self.sent = SharedString::from(message.clone());
            if value != self.sent {
                let sent = self.sent.clone();
                self.summary
                    .update(cx, |summary, cx| summary.set_value(sent, window, cx));
            }
        }
    }

    pub fn take_unsaved(&mut self, cx: &App) -> Option<UiMsg> {
        let review_id = self.review_id?;
        let value = self.summary.read(cx).value();
        if value == self.sent {
            return None;
        }
        self.sent = value.clone();
        Some(UiMsg::SetMessage(review_id, Arc::from(&*value)))
    }

    pub fn input(
        &mut self,
        draft_ids: Vec<DraftId>,
        browser: Vec<u64>,
        verdict: Verdict,
        cx: &App,
    ) -> SubmitInput {
        let summary = self.summary.read(cx).value();
        let comments = draft_ids.len() + browser.len() + usize::from(!summary.trim().is_empty());
        self.posting = (comments, verdict);
        SubmitInput {
            draft_ids,
            browser,
            summary: Arc::from(&*summary),
            verdict,
        }
    }

    // how many comments a submit posted, and its verdict, once, when it ended well
    pub fn follow(
        &mut self,
        state: &State,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(usize, Verdict)> {
        let job_id = state.submission.job_id?;
        // not at the press, which may start nothing
        if self.emptied != Some(job_id) {
            self.emptied = Some(job_id);
            self.sent = SharedString::default();
            self.summary
                .update(cx, |summary, cx| summary.set_value("", window, cx));
        }
        if self.ended == Some(job_id) || state.posts.contains_key(&job_id) {
            return None;
        }
        self.ended = Some(job_id);
        if state.submission.problem.is_some() {
            return None;
        }
        self.verdict = Verdict::default();
        Some(self.posting)
    }
}
