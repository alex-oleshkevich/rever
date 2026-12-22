use std::sync::Arc;

use gpui_kit::{
    Context, EventEmitter, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _,
    UniformListScrollHandle, Window,
    base::TestTextExt as _,
    component::{
        ActiveTheme as _, Disableable as _, checkbox::Checkbox, h_flex, menu::ContextMenuExt as _,
    },
    div, px, uniform_list,
};
use rever_core::{Review, Target, UiMsg, commit_span};
use rever_ui::{Palette, menu};

use crate::{
    sidebar::{COMMIT_ROW_HEIGHT, INDENT_BASE, SidebarEvent, menu_row},
    targets::{display_text, text_tooltip},
};

const SHA_LENGTH: usize = 7;
const SHA_TEXT_SIZE: f32 = 12.;
const ROW_GAP: f32 = 8.;

pub struct HistoryView {
    review: Option<Arc<Review>>,
    scroll: UniformListScrollHandle,
}

impl EventEmitter<SidebarEvent> for HistoryView {}

impl HistoryView {
    pub fn new(_: &mut Context<Self>) -> Self {
        Self {
            review: None,
            scroll: UniformListScrollHandle::new(),
        }
    }

    pub fn show(&mut self, review: &Arc<Review>, cx: &mut Context<Self>) {
        if self
            .review
            .as_ref()
            .is_some_and(|old| Arc::ptr_eq(old, review))
        {
            return;
        }
        self.review = Some(review.clone());
        cx.notify();
    }
}

impl Render for HistoryView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = *cx.global::<Palette>();
        let mono = cx.theme().mono_font_family.clone();
        let root = div().id("history").key_context("Sidebar").size_full();
        let Some(review) = self.review.clone() else {
            return root.test_support();
        };

        let view = cx.entity().downgrade();
        let span = commit_span(&review);
        let list = uniform_list("history-list", review.commits.len(), move |range, _, _| {
            range
                .map(|index| {
                    let commit = &review.commits[index];
                    let sha = commit.sha.clone();
                    let checked =
                        span.is_some_and(|(newest, oldest)| (newest..=oldest).contains(&index));
                    let check_view = view.clone();
                    let check_sha = sha.clone();
                    let review_id = review.review_id;
                    let select_view = view.clone();
                    let project_id = review.project_id;
                    let history = review.history.clone();
                    let branch = matches!(history, Target::Branch { .. });
                    let short = sha.chars().take(SHA_LENGTH).collect::<String>();
                    let subject = display_text(&commit.subject);

                    let only_checked = branch && span == Some((index, index));

                    h_flex()
                        .id(SharedString::from(format!("commit-{sha}")))
                        .w_full()
                        .h(px(COMMIT_ROW_HEIGHT))
                        .px(px(INDENT_BASE))
                        .gap(px(ROW_GAP))
                        .items_center()
                        .child(
                            Checkbox::new(SharedString::from(format!("check-{sha}")))
                                .checked(checked)
                                .disabled(only_checked)
                                .accessibility_label(subject.clone())
                                .on_change(move |checked, _, cx| {
                                    let message =
                                        UiMsg::CheckCommit(review_id, check_sha.clone(), *checked);
                                    check_view
                                        .update(cx, |_, cx| cx.emit(SidebarEvent::Send(message)))
                                        .ok();
                                }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(palette.text)
                                .child(subject.clone())
                                .test_text(subject.clone()),
                        )
                        .child(
                            div()
                                .flex_none()
                                .font_family(mono.clone())
                                .text_size(px(SHA_TEXT_SIZE))
                                .text_color(palette.faint)
                                .child(short),
                        )
                        .tooltip(text_tooltip(subject))
                        .test_support()
                        .context_menu(move |popup, _, _| {
                            if !branch {
                                return popup;
                            }
                            let select_view = select_view.clone();
                            let history = history.clone();
                            let select = menu_row("Select all", move |cx| {
                                let message = UiMsg::OpenReview(project_id, history.clone());
                                select_view
                                    .update(cx, |_, cx| cx.emit(SidebarEvent::Send(message)))
                                    .ok();
                            });
                            menu(popup).item(select)
                        })
                })
                .collect::<Vec<_>>()
        })
        .track_scroll(&self.scroll)
        .size_full();

        root.child(list).test_support()
    }
}
