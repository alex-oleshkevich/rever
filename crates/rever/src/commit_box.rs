use std::{sync::Arc, time::Duration};

use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, ScrollHandle, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Task, TestSupportExt as _, Window,
    base::TestTextExt as _,
    component::{
        ActiveTheme as _, h_flex,
        input::{InputEvent, Textarea, TextareaState},
        scroll::ScrollableElement as _,
        v_flex,
    },
    div, px, relative,
};
use rever_core::{Change, JobId, Load, Project, Review, ReviewId, Target, UiMsg, Work};
use rever_ui::{Palette, hint, outline_button};

use crate::{
    file_view::code_size,
    sidebar::SidebarEvent,
    targets::{display_lines, display_text, text_tooltip},
    workspace::{Commit, Push},
};

const PADDING: f32 = 8.;
const GAP: f32 = 8.;
const ROW_GAP: f32 = 4.;
const MIN_ROWS: usize = 2;
const MAX_ROWS: usize = 8;
const OUTPUT_ROWS: f32 = 8.;
const OUTPUT_LINE_HEIGHT: f32 = 1.5;
const WAITING_TEXT_SIZE: f32 = 12.;
const WAITING_SECONDS: u64 = 10;

#[derive(Clone)]
struct PushButton {
    label: SharedString,
    tip: SharedString,
}

pub struct CommitBox {
    text: Entity<TextareaState>,
    sent: SharedString,
    message: Arc<str>,
    review_id: Option<ReviewId>,
    visible: bool,
    staged: bool,
    placeholder: SharedString,
    push: Option<PushButton>,
    failure: Option<(SharedString, SharedString)>,
    failed_job: Option<JobId>,
    output_scroll: ScrollHandle,
    running_job: Option<JobId>,
    waiting_text: SharedString,
    waiting: bool,
    _timer: Option<Task<()>>,
    _subscription: Subscription,
}

impl EventEmitter<SidebarEvent> for CommitBox {}

impl CommitBox {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let text = cx.new(|cx| TextareaState::new(window, cx).auto_grow(MIN_ROWS, MAX_ROWS));
        let subscription = cx.subscribe(&text, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Blur) {
                this.save(cx);
            }
        });

        Self {
            text,
            sent: SharedString::default(),
            message: Arc::default(),
            review_id: None,
            visible: false,
            staged: false,
            placeholder: SharedString::default(),
            push: None,
            failure: None,
            failed_job: None,
            output_scroll: ScrollHandle::new(),
            running_job: None,
            waiting_text: SharedString::default(),
            waiting: false,
            _timer: None,
            _subscription: subscription,
        }
    }

    pub fn show(
        &mut self,
        project: &Project,
        review: &Review,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_message(review, window, cx);

        let staging = &review.staging;
        self.staged = !staging.staged.is_empty();
        let placeholder: SharedString = match &staging.branch {
            Some(branch) => format!("Commit to {}", display_text(branch)).into(),
            None => "Commit without a branch".into(),
        };
        if placeholder != self.placeholder {
            self.placeholder = placeholder.clone();
            self.text
                .update(cx, |text, cx| text.set_placeholder(placeholder, window, cx));
        }
        self.push = staging
            .push
            .as_ref()
            .zip(staging.branch.as_ref())
            .map(|(to, branch)| {
                let same = format!("refs/remotes/{}/{branch}", to.remote);
                let tip: SharedString = format!(
                    "Push to {}/{}",
                    display_text(&to.remote),
                    display_text(branch)
                )
                .into();
                let label = if to.upstream.as_deref() == Some(same.as_str()) {
                    "Push".into()
                } else {
                    tip.clone()
                };
                PushButton { label, tip }
            });
        self.visible = review.target == Target::WorkingTree
            && !staging.conflicts
            && !matches!(review.load, Load::Failed(_))
            && (self.staged || self.push.is_some());

        self.failure = match &project.work {
            Work::Failed {
                job_id,
                text,
                output,
            } => {
                if self.failed_job != Some(*job_id) {
                    self.failed_job = Some(*job_id);
                    self.output_scroll.scroll_to_bottom();
                }
                let output = display_lines(output.trim_end_matches('\n')).into();
                Some((display_text(text), output))
            }
            _ => None,
        };
        self.time_work(project, review, cx);
        cx.notify();
    }

    pub fn message(&self) -> &Entity<TextareaState> {
        &self.text
    }

    pub fn take_unsaved(&mut self, cx: &App) -> Option<Arc<str>> {
        let value = self.text.read(cx).value();
        if value == self.sent {
            return None;
        }
        self.sent = value.clone();
        Some(Arc::from(&*value))
    }

    pub(crate) fn commit(&mut self, cx: &mut Context<Self>) {
        // saved first: a refused commit must not leave the text unsaved
        self.save(cx);
        let text = self.text.read(cx).value();
        cx.emit(SidebarEvent::Change(Change::Commit(Arc::from(&*text))));
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if let Some(review_id) = self.review_id
            && let Some(text) = self.take_unsaved(cx)
        {
            cx.emit(SidebarEvent::Send(UiMsg::SetMessage(review_id, text)));
        }
    }

    fn show_message(&mut self, review: &Review, window: &mut Window, cx: &mut Context<Self>) {
        let other_review = self.review_id != Some(review.review_id);
        let message = &review.message.text;
        if !other_review && *message == self.message {
            return;
        }
        self.review_id = Some(review.review_id);
        self.message = message.clone();

        // a late echo never replaces newer typing
        let value = self.text.read(cx).value();
        if other_review || value == self.sent {
            self.sent = SharedString::from(message.clone());
            if value != self.sent {
                let sent = self.sent.clone();
                self.text
                    .update(cx, |text, cx| text.set_value(sent, window, cx));
            }
        }
    }

    fn time_work(&mut self, project: &Project, review: &Review, cx: &mut Context<Self>) {
        let running = match &project.work {
            Work::Running {
                job_id,
                change: Change::Commit(_),
            } => Some((*job_id, "Waiting for a hook or your signing key".into())),
            Work::Running {
                job_id,
                change: Change::Push,
            } => {
                let remote = review.staging.push.as_ref().map(|to| &*to.remote);
                let remote = display_text(remote.unwrap_or_default());
                Some((*job_id, format!("Waiting for a hook or {remote}").into()))
            }
            _ => None,
        };
        let job_id = running.as_ref().map(|(job_id, _)| *job_id);
        if job_id == self.running_job {
            return;
        }

        self.running_job = job_id;
        self.waiting = false;
        self._timer = None;
        if let Some((_, text)) = running {
            self.waiting_text = text;
            self._timer = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_secs(WAITING_SECONDS))
                    .await;
                this.update(cx, |this, cx| {
                    this.waiting = true;
                    cx.notify();
                })
                .ok();
            }));
        }
    }
}

impl Render for CommitBox {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.visible {
            return div().into_any_element();
        }
        let palette = *cx.global::<Palette>();

        let message = self.staged.then(|| {
            div()
                .id("commit-message")
                .child(
                    Textarea::new(&self.text)
                        .aria_label("Commit message")
                        .text_base()
                        .bg(palette.editor),
                )
                .test_support()
        });
        let failure = self.failure.clone().map(|(text, output)| {
            let output = (!output.is_empty()).then(|| {
                let text = div()
                    .id("commit-output")
                    .min_h_0()
                    .max_h(code_size(cx) * OUTPUT_LINE_HEIGHT * OUTPUT_ROWS)
                    .overflow_y_scroll()
                    .track_scroll(&self.output_scroll)
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(code_size(cx))
                    .line_height(relative(OUTPUT_LINE_HEIGHT))
                    .text_color(palette.muted)
                    .child(div().child(output.clone()).test_text(output))
                    .test_support();
                v_flex()
                    .relative()
                    .min_h_0()
                    .child(text)
                    .vertical_scrollbar(&self.output_scroll)
            });
            v_flex()
                .min_h_0()
                .gap(px(GAP))
                .child(
                    div()
                        .text_base()
                        .text_color(palette.error)
                        .child(text.clone())
                        .test_text(text),
                )
                .children(output)
        });
        let waiting = self.waiting.then(|| {
            let text = self.waiting_text.clone();
            div()
                .id("commit-waiting")
                .text_size(px(WAITING_TEXT_SIZE))
                .text_color(palette.muted)
                .tooltip(text_tooltip("To stop it, end it outside rever".into()))
                .child(div().child(text.clone()).test_text(text))
                .test_support()
        });
        let commit = self.staged.then(|| {
            outline_button("commit", "Commit", cx)
                .tooltip(hint(&self.placeholder, &Commit, cx))
                .on_click(cx.listener(|this, _, _, cx| this.commit(cx)))
        });
        let push = self.push.clone().map(|PushButton { label, tip }| {
            outline_button("push", label, cx)
                .ml_auto()
                .min_w_0()
                .flex_shrink_1()
                .tooltip(hint(&tip, &Push, cx))
                .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::Change(Change::Push))))
        });

        v_flex()
            .id("commit-box")
            .key_context("CommitBox")
            .w_full()
            .min_h_0()
            .p(px(PADDING))
            .gap(px(GAP))
            .border_t_1()
            .border_color(palette.line)
            .children(message)
            .children(failure)
            .children(waiting)
            .child(
                h_flex()
                    .w_full()
                    .gap(px(ROW_GAP))
                    .children(commit)
                    .children(push),
            )
            .test_support()
            .into_any_element()
    }
}
