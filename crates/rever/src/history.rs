use std::sync::Arc;

use gpui_kit::{
    Context, EventEmitter, FocusHandle, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Render, ScrollStrategy, SharedString, StatefulInteractiveElement as _,
    Styled as _, TestSupportExt as _, UniformListScrollHandle, Window,
    base::{
        TestTextExt as _,
        actions::{SelectDown, SelectUp},
    },
    component::{
        ActiveTheme as _, Disableable as _, checkbox::Checkbox, h_flex, menu::ContextMenuExt as _,
    },
    div,
    prelude::FluentBuilder as _,
    px, uniform_list,
};
use rever_core::{Review, Target, UiMsg, commit_span};
use rever_ui::{Palette, menu};

use crate::{
    sidebar::{
        COMMIT_ROW_HEIGHT, INDENT_BASE, SidebarEvent, TREE_PADDING_BOTTOM, TREE_PADDING_TOP,
        focus_border, menu_row,
    },
    targets::{display_text, text_tooltip},
    workspace::ToggleCommit,
};

const SHA_LENGTH: usize = 7;
const SHA_TEXT_SIZE: f32 = 12.;
const ROW_GAP: f32 = 8.;

pub struct HistoryView {
    pub(crate) focus: FocusHandle,
    // by sha: checking a commit makes a new review
    selected: Option<Arc<str>>,
    review: Option<Arc<Review>>,
    scroll: UniformListScrollHandle,
}

impl EventEmitter<SidebarEvent> for HistoryView {}

impl HistoryView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            selected: None,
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

    pub(crate) fn select_first(&mut self, cx: &mut Context<Self>) {
        self.select(self.selected_index().unwrap_or(0), cx);
    }

    fn selected_index(&self) -> Option<usize> {
        let sha = self.selected.as_ref()?;
        let commits = &self.review.as_ref()?.commits;
        commits.iter().position(|commit| commit.sha == *sha)
    }

    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(commit) = self
            .review
            .as_ref()
            .and_then(|review| review.commits.get(index))
        else {
            return;
        };
        self.selected = Some(commit.sha.clone());
        self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn move_selection(&mut self, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        let count = self
            .review
            .as_ref()
            .map_or(0, |review| review.commits.len());
        if count == 0 {
            return;
        }
        let index = match self.selected_index() {
            None => 0,
            Some(index) if down => (index + 1) % count,
            Some(index) => (index + count - 1) % count,
        };
        self.select(index, cx);
    }

    fn toggle_commit(&mut self, _: &ToggleCommit, window: &mut Window, cx: &mut Context<Self>) {
        // a checkbox reached with Tab toggles itself
        if !self.focus.is_focused(window) {
            cx.propagate();
            return;
        }
        let (Some(index), Some(review)) = (self.selected_index(), &self.review) else {
            return;
        };
        let checked =
            commit_span(review).is_some_and(|(newest, oldest)| (newest..=oldest).contains(&index));
        let sha = review.commits[index].sha.clone();
        cx.emit(SidebarEvent::Send(UiMsg::CheckCommit(
            review.review_id,
            sha,
            !checked,
        )));
    }
}

impl Render for HistoryView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.is_focused(window);
        let palette = *cx.global::<Palette>();
        let mono = cx.theme().mono_font_family.clone();
        let highlight = cx.theme().list_active;
        // "Tree" brings the kit's arrows and the diff's single keys
        let root =
            div()
                .id("history")
                .key_context("Sidebar Tree History")
                .track_focus(&self.focus)
                .on_action(cx.listener(|this, _: &SelectUp, window, cx| {
                    this.move_selection(false, window, cx)
                }))
                .on_action(cx.listener(|this, _: &SelectDown, window, cx| {
                    this.move_selection(true, window, cx)
                }))
                .on_action(cx.listener(Self::toggle_commit))
                .size_full();
        let Some(review) = self.review.clone() else {
            return root.test_support();
        };

        let view = cx.entity().downgrade();
        let span = commit_span(&review);
        let selected = self.selected.clone();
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
                    let branch = matches!(history, Target::Branch { .. } | Target::Mr { .. });
                    let short = sha.chars().take(SHA_LENGTH).collect::<String>();
                    let subject = display_text(&commit.subject);
                    let highlighted = selected.as_ref() == Some(&sha);
                    let press_view = view.clone();
                    let press_sha = sha.clone();
                    let right_view = view.clone();
                    let right_sha = sha.clone();

                    let only_checked = branch && span == Some((index, index));

                    h_flex()
                        .id(SharedString::from(format!("commit-{sha}")))
                        .w_full()
                        .h(px(COMMIT_ROW_HEIGHT))
                        .px(px(INDENT_BASE))
                        .gap(px(ROW_GAP))
                        .items_center()
                        .relative()
                        .aria_selected(highlighted)
                        .when(highlighted, |row| row.bg(highlight))
                        // a conditional registration leaves a stale hover style behind
                        .hover(|style| {
                            if highlighted {
                                style
                            } else {
                                style.bg(palette.hover)
                            }
                        })
                        // the checkbox keeps the press from moving focus
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            press_view
                                .update(cx, |this, cx| {
                                    this.selected = Some(press_sha.clone());
                                    this.focus.focus(window, cx);
                                    cx.notify();
                                })
                                .ok();
                        })
                        .when(branch, |row| {
                            row.on_mouse_down(MouseButton::Right, move |_, _, cx| {
                                right_view
                                    .update(cx, |this, cx| {
                                        this.selected = Some(right_sha.clone());
                                        cx.notify();
                                    })
                                    .ok();
                            })
                        })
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
                        .when(highlighted && focused, |row| {
                            row.child(focus_border(&palette))
                        })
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
        .size_full()
        .pt(px(TREE_PADDING_TOP))
        .pb(px(TREE_PADDING_BOTTOM));

        root.child(list).test_support()
    }
}
