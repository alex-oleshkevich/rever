use std::{cell::Cell, rc::Rc};

use gpui_kit::{
    AnyElement, App, Div, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, Styled as _, TestSupportExt as _, WeakEntity,
    base::TestTextExt as _,
    canvas,
    component::{
        ActiveTheme as _, h_flex,
        input::{Textarea, TextareaState},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px, relative, rems,
};
use rever_core::Anchor;
use rever_ui::{Palette, hint, outline_button, primary_button, rem_scope, text_button};

use crate::{
    drafts::{Place, PlacedDraft, Segment, location, segments},
    file_view::code_size,
    review_pane::{AddComment, CancelComment, ReviewPane},
    targets::{display_lines, display_text},
};

const CONTENT_MAX_WIDTH: f32 = 760.;
const PADDING_LEFT: f32 = 16.;
const PADDING_RIGHT: f32 = 12.;
const BLOCK_PADDING: f32 = 8.;
const HEAD_HEIGHT: f32 = 28.;
const HEAD_GAP: f32 = 8.;
const BODY_PADDING_BOTTOM: f32 = 6.;
const ROW_PADDING: f32 = 4.;
const BUTTON_GAP: f32 = 4.;
const SUGGESTION_PADDING_X: f32 = 8.;
const SUGGESTION_RADIUS: f32 = 3.;
const SMALL_TEXT_SIZE: f32 = 12.;
const LINE_HEIGHT: f32 = 1.5;
// the kit pads an annotation by this many rems, and tints it
const KIT_PADDING: f32 = 0.75;

pub fn draft_block(placed: &PlacedDraft, pane: WeakEntity<ReviewPane>, cx: &App) -> AnyElement {
    let palette = *cx.global::<Palette>();
    let mono = cx.theme().mono_font_family.clone();
    let code_size = code_size(cx);
    let draft_id = placed.draft.draft_id;
    // a draft that lost its line says where it was
    let lost = match (&placed.draft.anchor, &placed.place) {
        (Anchor::Line { .. }, Place::File(_)) => {
            let whole = location(&placed.draft.anchor);
            let name = whole.rsplit_once('/').map_or(&*whole, |(_, name)| name);
            Some(display_text(name))
        }
        _ => None,
    };

    let edit_pane = pane.clone();
    let edit =
        text_button(("edit-draft", draft_id.0), "Edit", cx).on_click(move |_, window, cx| {
            edit_pane
                .update(cx, |pane, cx| pane.edit_draft(draft_id, window, cx))
                .ok();
        });
    let delete =
        text_button(("delete-draft", draft_id.0), "Delete", cx).on_click(move |_, window, cx| {
            pane.update(cx, |pane, cx| pane.delete_draft(draft_id, window, cx))
                .ok();
        });

    let head = h_flex()
        .h(px(HEAD_HEIGHT))
        .gap(px(HEAD_GAP))
        .pl(px(PADDING_LEFT))
        .pr(px(PADDING_RIGHT))
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .child("You")
                .test_text("You"),
        )
        .child(
            div()
                .text_size(px(SMALL_TEXT_SIZE))
                .text_color(palette.modified)
                .child("Pending")
                .test_text("Pending"),
        )
        .when_some(lost, |head, lost| {
            head.child(
                div()
                    .text_size(px(SMALL_TEXT_SIZE))
                    .font_family(mono.clone())
                    .text_color(palette.muted)
                    .child(lost.clone())
                    .test_text(lost),
            )
        })
        .child(div().flex_1())
        .child(edit)
        .child(delete);

    let body = v_flex()
        .pl(px(PADDING_LEFT))
        .pr(px(PADDING_RIGHT))
        .pb(px(BODY_PADDING_BOTTOM))
        .gap(px(ROW_PADDING))
        .children(
            segments(&placed.draft.body)
                .into_iter()
                .map(|segment| match segment {
                    Segment::Text(text) => {
                        let text = SharedString::from(display_lines(&text));
                        div().child(text.clone()).test_text(text).into_any_element()
                    }
                    Segment::Suggestion(text) => {
                        let text = SharedString::from(display_lines(&text));
                        div()
                            // an empty suggestion deletes its lines, and still has to show
                            .min_h(code_size * LINE_HEIGHT + px(2. * ROW_PADDING))
                            .px(px(SUGGESTION_PADDING_X))
                            .py(px(ROW_PADDING))
                            .rounded(px(SUGGESTION_RADIUS))
                            .bg(palette.suggestion)
                            .font_family(mono.clone())
                            .text_size(code_size)
                            .child(text.clone())
                            .test_text(text)
                            .into_any_element()
                    }
                }),
        );

    let content = v_flex()
        .id(("draft-block", draft_id.0))
        .max_w(px(CONTENT_MAX_WIDTH))
        .child(head)
        .child(body)
        .test_support();
    block(content, cx).into_any_element()
}

pub fn composer_block(
    text: &Entity<TextareaState>,
    scroll_in: Rc<Cell<bool>>,
    pane: WeakEntity<ReviewPane>,
    cx: &App,
) -> AnyElement {
    let add_pane = pane.clone();
    let add = primary_button("add-comment", "Comment", cx)
        .tooltip(hint("Comment", &AddComment, cx))
        .on_click(move |_, window, cx| {
            add_pane
                .update(cx, |pane, cx| pane.add_comment(window, cx))
                .ok();
        });
    let cancel = outline_button("cancel-comment", "Cancel", cx)
        .tooltip(hint("Cancel", &CancelComment, cx))
        .on_click(move |_, window, cx| {
            pane.update(cx, |pane, cx| pane.cancel_comment(window, cx))
                .ok();
        });

    let content = v_flex()
        .max_w(px(CONTENT_MAX_WIDTH))
        .child(
            div()
                .px(px(PADDING_LEFT))
                .py(px(ROW_PADDING))
                .child(Textarea::new(text).aria_label("Comment").text_base()),
        )
        .child(
            h_flex()
                .gap(px(BUTTON_GAP))
                .py(px(ROW_PADDING))
                .pl(px(PADDING_LEFT))
                .pr(px(PADDING_RIGHT))
                .child(add)
                .child(cancel),
        );
    // the list honors an autoscroll asked for in prepaint; asked once, the wheel still moves away
    let autoscroll = canvas(
        move |bounds, window, _| {
            if scroll_in.take() {
                window.request_autoscroll(bounds);
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full();

    block(content, cx)
        .key_context("Composer")
        .relative()
        .child(autoscroll)
        .into_any_element()
}

fn block(content: impl IntoElement, cx: &App) -> Div {
    let palette = cx.global::<Palette>();

    // the editor color under the translucent one hides the kit's tint
    // the margin stays outside the scope, to cancel the kit's padding at the kit's rem
    div()
        .m(rems(-KIT_PADDING))
        .bg(palette.editor)
        .child(rem_scope(
            cx.theme().font_size,
            div()
                .py(px(BLOCK_PADDING))
                .bg(palette.draft)
                .font_family(cx.theme().font_family.clone())
                .text_base()
                .line_height(relative(LINE_HEIGHT))
                .text_color(palette.text)
                .child(content),
        ))
}
