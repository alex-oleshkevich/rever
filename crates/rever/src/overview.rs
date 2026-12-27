use std::sync::Arc;

use gpui_kit::{
    AnyElement, App, FontWeight, IntoElement, ParentElement as _, Styled as _,
    base::TestTextExt as _,
    component::{h_flex, v_flex},
    div,
    prelude::FluentBuilder as _,
    px,
};
use rever_core::{Anchor, Draft, DraftId, Load, MrInfo, MrState, Review, Spot};
use rever_ui::Palette;

use crate::{
    drafts::{Place, PlacedThread, in_thread},
    targets::display_text,
    thread_view::note_text,
};

const TITLE_SIZE: f32 = 15.;
const STATE_SIZE: f32 = 13.;
const STATE_GAP: f32 = 8.;
const TITLE_GAP: f32 = 4.;
const DESCRIPTION_GAP: f32 = 16.;
const DESCRIPTION_MAX_WIDTH: f32 = 560.;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OverviewItem {
    Head,
    Failed(Arc<str>),
    Heading(&'static str),
    Thread(Arc<str>),
    Draft(DraftId),
    Field,
}

pub fn overview_items(review: &Review, threads: &[PlacedThread]) -> Vec<OverviewItem> {
    let mut items = vec![OverviewItem::Head];
    if let Load::Failed(error) = &review.threads.load {
        items.push(OverviewItem::Failed(error.clone()));
    }

    section(&mut items, None, threads, |item| {
        matches!(item.thread.spot, Spot::General)
    });
    drafts_where(&mut items, review, |draft| draft.anchor == Anchor::General);
    items.push(OverviewItem::Field);

    section(&mut items, Some("Outdated threads"), threads, |item| {
        matches!(item.thread.spot, Spot::Outdated(_))
    });
    // a reload keeps the files; before the first diff every file would count as missing
    if review.load == Load::Ready || !review.files.is_empty() {
        section(&mut items, Some("Not in this diff"), threads, |item| {
            matches!(item.thread.spot, Spot::Diff(_)) && item.place == Place::Gone
        });
        drafts_where(&mut items, review, |draft| {
            draft.outdated
                && !matches!(&draft.anchor, Anchor::Line { path, .. } | Anchor::File { path }
                    if review.files.iter().any(|file| file.new_path == *path))
        });
    }

    // until the threads are read every reply's and edit's thread is missing
    if review.threads.found.is_some() || matches!(review.threads.load, Load::Failed(_)) {
        drafts_where(&mut items, review, |draft| {
            matches!(draft.anchor, Anchor::Reply { .. } | Anchor::Edit { .. })
                && !threads
                    .iter()
                    .any(|item| in_thread(&item.thread, &draft.anchor))
        });
    }
    items
}

fn section(
    items: &mut Vec<OverviewItem>,
    heading: Option<&'static str>,
    threads: &[PlacedThread],
    wanted: fn(&PlacedThread) -> bool,
) {
    let mut found = threads.iter().filter(|item| wanted(item)).peekable();
    if found.peek().is_some() {
        items.extend(heading.map(OverviewItem::Heading));
        items.extend(found.map(|item| OverviewItem::Thread(item.thread.thread_id.clone())));
    }
}

fn drafts_where(items: &mut Vec<OverviewItem>, review: &Review, wanted: impl Fn(&Draft) -> bool) {
    let drafts = review.drafts.iter().filter(|draft| wanted(draft));
    items.extend(drafts.map(|draft| OverviewItem::Draft(draft.draft_id)));
}

pub fn overview_head(mr: &MrInfo, cx: &App) -> AnyElement {
    let palette = *cx.global::<Palette>();
    let title = display_text(&mr.title);
    let author = display_text(&mr.author);
    let state = match mr.state {
        MrState::Open => None,
        MrState::Draft => Some("Draft"),
        MrState::Merged => Some("Merged"),
        MrState::Closed => Some("Closed"),
    };

    v_flex()
        .child(
            h_flex()
                .flex_wrap()
                .items_baseline()
                .gap(px(STATE_GAP))
                .mb(px(TITLE_GAP))
                .child(
                    div()
                        .min_w_0()
                        .text_size(px(TITLE_SIZE))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title.clone())
                        .test_text(title),
                )
                .children(state.map(|state| {
                    div()
                        .text_size(px(STATE_SIZE))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.muted)
                        .child(state)
                        .test_text(state)
                })),
        )
        .child(
            div()
                .text_color(palette.muted)
                .child(author.clone())
                .test_text(author),
        )
        .when(!mr.description.is_empty(), |head| {
            head.child(
                div()
                    .mt(px(DESCRIPTION_GAP))
                    .max_w(px(DESCRIPTION_MAX_WIDTH))
                    .child(note_text(
                        "description".into(),
                        &mr.description,
                        &mr.project_url,
                    )),
            )
        })
        .into_any_element()
}
