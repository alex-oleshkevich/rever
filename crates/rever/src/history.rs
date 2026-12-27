use std::{iter, sync::Arc};

use gpui_kit::{
    AnyElement, Context, Div, EventEmitter, FocusHandle, Hsla, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, Render, ScrollStrategy, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, UniformListScrollHandle,
    WeakEntity, Window,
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
use rever_core::{
    Load, Push, Pushes, Rebase, Review, Target, UiMsg, commit_span, compare, first_new_push,
    has_hidden_new,
};
use rever_ui::{Palette, menu, outline_button};

use crate::{
    sidebar::{
        COMMIT_ROW_HEIGHT, INDENT_BASE, SidebarEvent, TREE_PADDING_BOTTOM, TREE_PADDING_TOP,
        focus_border, menu_row,
    },
    targets::{display_text, text_tooltip},
    workspace::ToggleCommit,
};

const SHA_LENGTH: usize = 7;
const SMALL_TEXT_SIZE: f32 = 12.;
const ROW_GAP: f32 = 8.;
const DOT_SIZE: f32 = 6.;

#[derive(Clone, Copy)]
enum Row {
    Heading(&'static str),
    PushesFailed,
    Push(usize),
    Commit(usize),
}

impl Row {
    fn is_stop(&self) -> bool {
        matches!(self, Row::Push(_) | Row::Commit(_))
    }
}

#[derive(Clone, PartialEq, Eq)]
enum Selected {
    Push(u32),
    // by sha: checking a commit makes a new review
    Commit(Arc<str>),
}

pub struct HistoryView {
    pub(crate) focus: FocusHandle,
    selected: Option<Selected>,
    // the one checked push; two are a comparison, which the target holds
    picked: Option<u32>,
    review: Option<Arc<Review>>,
    rows: Arc<[Row]>,
    scroll: UniformListScrollHandle,
}

impl EventEmitter<SidebarEvent> for HistoryView {}

impl HistoryView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            selected: None,
            picked: None,
            review: None,
            rows: Arc::from([]),
            scroll: UniformListScrollHandle::new(),
        }
    }

    pub fn show(&mut self, review: &Arc<Review>, cx: &mut Context<Self>) {
        if let Some(old) = &self.review {
            if Arc::ptr_eq(old, review) {
                return;
            }
            if old.project_id != review.project_id || old.history != review.history {
                self.picked = None;
                self.selected = None;
            }
        }
        self.rows = rows(review);
        self.review = Some(review.clone());
        cx.notify();
    }

    pub(crate) fn select_first(&mut self, cx: &mut Context<Self>) {
        let first = || self.rows.iter().position(Row::is_stop);
        if let Some(index) = self.selected_index().or_else(first) {
            self.select(index, cx);
        }
    }

    fn selected_index(&self) -> Option<usize> {
        let selected = self.selected.as_ref()?;
        let review = self.review.as_ref()?;
        self.rows
            .iter()
            .position(|row| selection(review, *row).as_ref() == Some(selected))
    }

    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(review) = &self.review else {
            return;
        };
        self.selected = selection(review, self.rows[index]);
        self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn move_selection(&mut self, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        let Some(first) = self.rows.iter().position(Row::is_stop) else {
            return;
        };
        let count = self.rows.len();
        let step = if down { 1 } else { count - 1 };
        let index = match self.selected_index() {
            None => first,
            Some(mut index) => loop {
                index = (index + step) % count;
                if self.rows[index].is_stop() {
                    break index;
                }
            },
        };
        self.select(index, cx);
    }

    fn toggle_commit(&mut self, _: &ToggleCommit, window: &mut Window, cx: &mut Context<Self>) {
        // a checkbox reached with Tab toggles itself
        if !self.focus.is_focused(window) {
            cx.propagate();
            return;
        }
        let (Some(selected), Some(review)) = (&self.selected, &self.review) else {
            return;
        };
        match selected {
            Selected::Push(number) => {
                let number = *number;
                let checked = push_checked(&review.target, self.picked, number);
                self.check_push(number, !checked, cx);
            }
            Selected::Commit(sha) => {
                let Some(index) = review.commits.iter().position(|commit| commit.sha == *sha)
                else {
                    return;
                };
                let checked = commit_span(review)
                    .is_some_and(|(newest, oldest)| (newest..=oldest).contains(&index));
                cx.emit(SidebarEvent::Send(UiMsg::CheckCommit(
                    review.review_id,
                    sha.clone(),
                    !checked,
                )));
            }
        }
    }

    fn check_push(&mut self, number: u32, on: bool, cx: &mut Context<Self>) {
        let Some(review) = &self.review else {
            return;
        };
        let pushes = review.past.pushes.list();
        let find = |number: u32| pushes.iter().find(|push| push.number == number);
        let target = match &review.target {
            // the older of the two makes room
            Target::Pushes { to, .. } if on => find(number).map(|push| compare(to, push)),
            Target::Pushes { from, to, .. } => {
                let kept = if from.number == number { to } else { from };
                self.picked = Some(kept.number);
                Some(review.history.clone())
            }
            _ => match self.picked {
                Some(picked) if on => {
                    self.picked = None;
                    find(picked).zip(find(number)).map(|(a, b)| compare(a, b))
                }
                _ => {
                    self.picked = on.then_some(number);
                    None
                }
            },
        };
        if let Some(target) = target {
            let message = UiMsg::OpenReview(review.project_id, target);
            cx.emit(SidebarEvent::Send(message));
        }
        cx.notify();
    }
}

fn rows(review: &Review) -> Arc<[Row]> {
    let commits = (0..review.commits.len()).map(Row::Commit);
    let pushes: Vec<Row> = match &review.past.pushes {
        Pushes::Listed(pushes) if pushes.len() > 1 => (0..pushes.len()).map(Row::Push).collect(),
        Pushes::Failed(_) => vec![Row::PushesFailed],
        _ => return commits.collect(),
    };

    iter::once(Row::Heading("Pushes"))
        .chain(pushes)
        .chain(iter::once(Row::Heading("Commits")))
        .chain(commits)
        .collect()
}

fn selection(review: &Review, row: Row) -> Option<Selected> {
    match row {
        Row::Push(index) => Some(Selected::Push(review.past.pushes.list()[index].number)),
        Row::Commit(index) => Some(Selected::Commit(review.commits[index].sha.clone())),
        Row::Heading(_) | Row::PushesFailed => None,
    }
}

fn push_checked(target: &Target, picked: Option<u32>, number: u32) -> bool {
    match target {
        Target::Pushes { from, to, .. } => from.number == number || to.number == number,
        _ => picked == Some(number),
    }
}

// the row of the menu and the palette, with the comparison it opens
pub(crate) fn rebase_toggle(review: &Review) -> Option<(&'static str, Target)> {
    let Target::Pushes { from, to, rebase } = &review.target else {
        return None;
    };
    if from.diff_refs.base_sha == to.diff_refs.base_sha {
        return None;
    }
    let (label, rebase) = match rebase {
        Rebase::Hidden => ("Show rebase-only changes", Rebase::Shown),
        Rebase::Shown => ("Hide rebase-only changes", Rebase::Hidden),
        Rebase::Conflicts => return None,
    };
    let target = Target::Pushes {
        from: from.clone(),
        to: to.clone(),
        rebase,
    };

    Some((label, target))
}

// "2026-01-07 14:05" as "Jan 7"
fn day(at: &str) -> Option<String> {
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let month: usize = at.get(5..7)?.parse().ok()?;
    let day: u8 = at.get(8..10)?.parse().ok()?;

    Some(format!("{} {day}", months.get(month.checked_sub(1)?)?))
}

#[derive(Clone)]
struct Look {
    view: WeakEntity<HistoryView>,
    palette: Palette,
    highlight: Hsla,
    focused: bool,
    selected: Option<Selected>,
}

impl Look {
    // a row that the arrows stop on
    fn row(&self, id: SharedString, selection: Selected, has_menu: bool) -> Stateful<Div> {
        let highlighted = self.selected.as_ref() == Some(&selection);
        let palette = self.palette;
        let highlight = self.highlight;
        let press_view = self.view.clone();
        let press_selection = selection.clone();
        let right_view = self.view.clone();

        h_flex()
            .id(id)
            .w_full()
            .h(px(COMMIT_ROW_HEIGHT))
            .px(px(INDENT_BASE))
            .gap(px(ROW_GAP))
            .items_center()
            .relative()
            .aria_selected(highlighted)
            .when(highlighted, |row| row.bg(highlight))
            // a conditional registration leaves a stale hover style behind
            .hover(move |style| {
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
                        this.selected = Some(press_selection.clone());
                        this.focus.focus(window, cx);
                        cx.notify();
                    })
                    .ok();
            })
            .when(has_menu, |row| {
                row.on_mouse_down(MouseButton::Right, move |_, _, cx| {
                    right_view
                        .update(cx, |this, cx| {
                            this.selected = Some(selection.clone());
                            cx.notify();
                        })
                        .ok();
                })
            })
            .when(highlighted && self.focused, |row| {
                row.child(focus_border(&palette))
            })
    }

    // the place is kept free without a dot, so that the texts line up
    fn dot(&self, id: Option<String>) -> Div {
        let accent = self.palette.accent;
        let dot = id.map(|id| {
            div()
                .id(SharedString::from(id))
                .size_full()
                .rounded_full()
                .bg(accent)
                .tooltip(text_tooltip("New since your last review".into()))
                .test_support()
        });

        div().flex_none().size(px(DOT_SIZE)).children(dot)
    }
}

fn heading(text: &'static str, palette: &Palette) -> AnyElement {
    h_flex()
        .w_full()
        .h(px(COMMIT_ROW_HEIGHT))
        .px(px(INDENT_BASE))
        .items_center()
        .text_size(px(SMALL_TEXT_SIZE))
        .text_color(palette.muted)
        .child(div().child(text).test_text(text))
        .into_any_element()
}

impl Render for HistoryView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = *cx.global::<Palette>();
        let mono = cx.theme().mono_font_family.clone();
        let look = Look {
            view: cx.entity().downgrade(),
            palette,
            highlight: cx.theme().list_active,
            focused: self.focus.is_focused(window),
            selected: self.selected.clone(),
        };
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

        let rows = self.rows.clone();
        let span = commit_span(&review);
        let has_new = has_hidden_new(&review);
        let picked = self.picked;
        let first_new = first_new_push(&review.past);
        let toggle = rebase_toggle(&review);
        let list = uniform_list("history-list", rows.len(), move |range, _, cx| {
            range
                .map(|row| match rows[row] {
                    Row::Heading(text) => heading(text, &palette),
                    Row::PushesFailed => {
                        let Pushes::Failed(reason) = &review.past.pushes else {
                            return div().into_any_element();
                        };
                        let text = display_text(&format!("Couldn't load the pushes: {reason}"));
                        let message = match review.load {
                            Load::Failed(_) => {
                                UiMsg::OpenReview(review.project_id, review.target.clone())
                            }
                            _ => UiMsg::Refresh(review.review_id),
                        };
                        let view = look.view.clone();

                        h_flex()
                            .id("pushes-failed")
                            .w_full()
                            .h(px(COMMIT_ROW_HEIGHT))
                            .px(px(INDENT_BASE))
                            .gap(px(ROW_GAP))
                            .items_center()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(palette.muted)
                                    .child(text.clone())
                                    .test_text(text.clone()),
                            )
                            .child(outline_button("retry-pushes", "Retry", cx).on_click(
                                move |_, _, cx| {
                                    let message = message.clone();
                                    view.update(cx, |_, cx| cx.emit(SidebarEvent::Send(message)))
                                        .ok();
                                },
                            ))
                            .tooltip(text_tooltip(text))
                            .test_support()
                            .into_any_element()
                    }
                    Row::Push(index) => {
                        let pushes = review.past.pushes.list();
                        let push: &Push = &pushes[index];
                        let number = push.number;
                        let new = first_new.is_some_and(|first| number >= first);
                        // newest first
                        let new_base = pushes.get(index + 1).is_some_and(|before| {
                            before.diff_refs.base_sha != push.diff_refs.base_sha
                        });
                        let label: SharedString = format!("Push {number}").into();
                        let check_label: SharedString = if new {
                            format!("{label}, new since your last review").into()
                        } else {
                            label.clone()
                        };
                        let short = push
                            .diff_refs
                            .head_sha
                            .chars()
                            .take(SHA_LENGTH)
                            .collect::<String>();
                        let about = display_text(&format!("{}, {short}", push.at));
                        let check_view = look.view.clone();
                        let toggle = toggle.clone();
                        let select_view = look.view.clone();
                        let project_id = review.project_id;
                        let note = |text: SharedString| {
                            div()
                                .flex_none()
                                .text_size(px(SMALL_TEXT_SIZE))
                                .text_color(palette.faint)
                                .child(text.clone())
                                .test_text(text)
                        };

                        look.row(
                            format!("push-{number}").into(),
                            Selected::Push(number),
                            true,
                        )
                        .child(
                            Checkbox::new(SharedString::from(format!("check-push-{number}")))
                                .checked(push_checked(&review.target, picked, number))
                                .accessibility_label(check_label)
                                .on_change(move |checked, _, cx| {
                                    check_view
                                        .update(cx, |this, cx| {
                                            this.check_push(number, *checked, cx)
                                        })
                                        .ok();
                                }),
                        )
                        .child(look.dot(new.then(|| format!("new-push-{number}"))))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(palette.text)
                                .child(label.clone())
                                .test_text(label),
                        )
                        .when(new_base, |row| row.child(note("new base".into())))
                        .children(day(&push.at).map(|day| note(day.into())))
                        .tooltip(text_tooltip(about))
                        .test_support()
                        .context_menu(move |popup, _, _| {
                            let Some((label, target)) = toggle.clone() else {
                                return popup;
                            };
                            let select_view = select_view.clone();
                            menu(popup).item(menu_row(label, move |cx| {
                                let message = UiMsg::OpenReview(project_id, target.clone());
                                select_view
                                    .update(cx, |_, cx| cx.emit(SidebarEvent::Send(message)))
                                    .ok();
                            }))
                        })
                        .into_any_element()
                    }
                    Row::Commit(index) => {
                        let commit = &review.commits[index];
                        let sha = commit.sha.clone();
                        let checked =
                            span.is_some_and(|(newest, oldest)| (newest..=oldest).contains(&index));
                        let check_view = look.view.clone();
                        let check_sha = sha.clone();
                        let review_id = review.review_id;
                        let select_view = look.view.clone();
                        let project_id = review.project_id;
                        let history = review.history.clone();
                        let branch = matches!(history, Target::Branch { .. } | Target::Mr { .. });
                        let mr = matches!(history, Target::Mr { .. });
                        let new = review.past.since.new.contains(&sha);
                        let new_view = look.view.clone();
                        let short = sha.chars().take(SHA_LENGTH).collect::<String>();
                        let subject = display_text(&commit.subject);

                        let only_checked = branch && span == Some((index, index));
                        let check_label: SharedString = if new {
                            format!("{subject}, new since your last review").into()
                        } else {
                            subject.clone()
                        };

                        look.row(
                            format!("commit-{sha}").into(),
                            Selected::Commit(sha.clone()),
                            branch,
                        )
                        .child(
                            Checkbox::new(SharedString::from(format!("check-{sha}")))
                                .checked(checked)
                                .disabled(only_checked)
                                .accessibility_label(check_label)
                                .on_change(move |checked, _, cx| {
                                    let message =
                                        UiMsg::CheckCommit(review_id, check_sha.clone(), *checked);
                                    check_view
                                        .update(cx, |_, cx| cx.emit(SidebarEvent::Send(message)))
                                        .ok();
                                }),
                        )
                        .when(mr, |row| {
                            row.child(look.dot(new.then(|| format!("new-{sha}"))))
                        })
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
                                .text_size(px(SMALL_TEXT_SIZE))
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
                            let mut popup = menu(popup);
                            if has_new {
                                let new_view = new_view.clone();
                                popup = popup.item(menu_row(
                                    "Select new since last review",
                                    move |cx| {
                                        new_view
                                            .update(cx, |_, cx| cx.emit(SidebarEvent::ShowNew))
                                            .ok();
                                    },
                                ));
                            }
                            popup.item(select)
                        })
                        .into_any_element()
                    }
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
