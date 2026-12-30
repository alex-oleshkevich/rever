use std::{cell::Cell, rc::Rc};

use gpui_kit::{
    AnyElement, App, Div, ElementId, Entity, FontWeight, Hsla, InteractiveElement as _,
    IntoElement, MouseDownEvent, ParentElement as _, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, WeakEntity, Window,
    base::TestTextExt as _,
    canvas,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _,
        global_state::GlobalState,
        h_flex,
        input::{Textarea, TextareaState},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px, relative, rems,
};
use rever_core::Anchor;
use rever_ui::{Palette, hint, inset_ring, outline_button, primary_button, rem_scope, text_button};

use crate::{
    drafts::{Place, PlacedDraft, Segment, location, segments},
    file_view::code_size,
    review_pane::{AddComment, CancelComment, CommentNow, ReviewPane},
    targets::{display_lines, display_text, text_tooltip},
};

pub(crate) const CONTENT_MAX_WIDTH: f32 = 760.;
const PADDING_LEFT: f32 = 16.;
const PADDING_RIGHT: f32 = 12.;
pub(crate) const BLOCK_PADDING: f32 = 8.;
const HEAD_HEIGHT: f32 = 28.;
const HEAD_GAP: f32 = 8.;
const BODY_PADDING_BOTTOM: f32 = 6.;
const ROW_PADDING: f32 = 4.;
const BUTTON_GAP: f32 = 4.;
const SUGGESTION_PADDING_X: f32 = 8.;
const SUGGESTION_RADIUS: f32 = 3.;
const SMALL_TEXT_SIZE: f32 = 12.;
const FIELD_HEIGHT: f32 = 28.;
const FIELD_PADDING: f32 = 8.;
const FIELD_RADIUS: f32 = 4.;
// on top of the small textarea's own, for the height of the closed field
const FIELD_TEXT_PADDING: f32 = 2.;
pub(crate) const LINE_HEIGHT: f32 = 1.5;
// the kit pads an annotation by this many rems, and tints it
pub(crate) const KIT_PADDING: f32 = 0.75;

#[derive(Clone, Copy)]
pub enum ComposerButtons {
    Local,
    Mr { blocked: Option<&'static str> },
    Field,
    Edit,
}

pub fn draft_block(
    placed: &PlacedDraft,
    posting: bool,
    pane: WeakEntity<ReviewPane>,
    cx: &App,
) -> AnyElement {
    let at = lost_line(&placed.draft.anchor, &placed.place);
    let content = draft_content(placed, posting, at, pane, cx);
    block(content, cx.global::<Palette>().draft, BLOCK_PADDING, cx).into_any_element()
}

// without the block around it, for a reply inside its thread
pub(crate) fn draft_content(
    placed: &PlacedDraft,
    posting: bool,
    at: Option<SharedString>,
    pane: WeakEntity<ReviewPane>,
    cx: &App,
) -> AnyElement {
    let palette = *cx.global::<Palette>();
    let mono = cx.theme().mono_font_family.clone();
    let code_size = code_size(cx);
    let draft_id = placed.draft.draft_id;
    let edit_pane = pane.clone();
    let edit =
        text_button(("edit-draft", draft_id.0), "Edit", cx).on_click(move |_, window, cx| {
            // a file's draft stands in its header, which would fold the file
            cx.stop_propagation();
            edit_pane
                .update(cx, |pane, cx| pane.edit_draft(draft_id, window, cx))
                .ok();
        });
    let delete =
        text_button(("delete-draft", draft_id.0), "Delete", cx).on_click(move |_, window, cx| {
            cx.stop_propagation();
            pane.update(cx, |pane, cx| pane.delete_draft(draft_id, window, cx))
                .ok();
        });

    let (status, status_color) = match &placed.draft.anchor {
        Anchor::Edit { .. } if posting => ("Saving…", palette.muted),
        _ if posting => ("Posting…", palette.muted),
        _ if placed.draft.outdated => ("Outdated", palette.modified),
        _ => ("Pending", palette.modified),
    };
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
                .text_color(status_color)
                .child(status)
                .test_text(status),
        )
        .when_some(at, |head, at| {
            head.child(
                div()
                    .text_size(px(SMALL_TEXT_SIZE))
                    .when(matches!(placed.draft.anchor, Anchor::Line { .. }), |at| {
                        at.font_family(mono.clone())
                    })
                    .text_color(palette.muted)
                    .child(at.clone())
                    .test_text(at),
            )
        })
        .child(div().flex_1())
        .when(!posting, |head| head.child(edit).child(delete));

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

    v_flex()
        .id(("draft-block", draft_id.0))
        .max_w(px(CONTENT_MAX_WIDTH))
        .child(head)
        .child(body)
        .test_support()
        .into_any_element()
}

// as the kit's buttons: a press neither takes the focus nor starts a text selection, whose end
// would give the focus to the diff
pub(crate) fn press_like_a_button(_: &MouseDownEvent, window: &mut Window, cx: &mut App) {
    window.prevent_default();
    GlobalState::suppress_text_selection(cx);
}

pub(crate) fn field_button(
    id: impl Into<ElementId>,
    text: &'static str,
    name: &'static str,
    cx: &App,
) -> Stateful<Div> {
    let palette = *cx.global::<Palette>();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(name)
        .tab_index(0)
        .on_any_mouse_down(press_like_a_button)
        .focus_visible(move |field| field.shadow(inset_ring(palette.accent)))
        .flex()
        .items_center()
        .w_full()
        .h(px(FIELD_HEIGHT))
        .px(px(FIELD_PADDING))
        .rounded(px(FIELD_RADIUS))
        .border_1()
        .border_color(palette.line_strong)
        .bg(palette.editor)
        .text_color(palette.faint)
        .tooltip(text_tooltip(field_tip(name)))
        .child(div().child(text).test_text(text))
}

// by the field's accessible name
fn field_tip(name: &str) -> SharedString {
    if name == "Reply" {
        "Enter replies now, Ctrl+Enter adds the reply to your review".into()
    } else {
        "Enter comments now, Ctrl+Enter adds the comment to your review".into()
    }
}

// the open form of a `field_button`
pub(crate) fn open_field(
    text: &Entity<TextareaState>,
    scroll_in: Rc<Cell<bool>>,
    name: &'static str,
    cx: &App,
) -> AnyElement {
    let field = Textarea::new(text)
        .aria_label(name)
        .small()
        .text_base()
        .bg(cx.global::<Palette>().editor)
        .py(px(FIELD_TEXT_PADDING));
    div()
        .id("open-field")
        .tooltip(text_tooltip(field_tip(name)))
        .key_context("Reply")
        .relative()
        .w_full()
        .child(field)
        .child(autoscroll(scroll_in))
        .into_any_element()
}

pub fn composer_block(
    text: &Entity<TextareaState>,
    scroll_in: Rc<Cell<bool>>,
    buttons: ComposerButtons,
    pane: WeakEntity<ReviewPane>,
    cx: &App,
) -> AnyElement {
    // the overview's field calls `open_field` itself: any other is a reply's
    if matches!(buttons, ComposerButtons::Field) {
        return open_field(text, scroll_in, "Reply", cx);
    }

    let content = composer_content(text, scroll_in, buttons, pane, cx);
    block(content, cx.global::<Palette>().draft, 0., cx).into_any_element()
}

// without the block around it, for an edited reply inside its thread
pub(crate) fn composer_content(
    text: &Entity<TextareaState>,
    scroll_in: Rc<Cell<bool>>,
    buttons: ComposerButtons,
    pane: WeakEntity<ReviewPane>,
    cx: &App,
) -> Div {
    let blocked = match buttons {
        ComposerButtons::Mr { blocked } => Some(blocked),
        ComposerButtons::Local | ComposerButtons::Field | ComposerButtons::Edit => None,
    };
    let (label, name) = match buttons {
        ComposerButtons::Mr { .. } => ("Add to review", "Comment"),
        ComposerButtons::Edit => ("Save", "Edit comment"),
        ComposerButtons::Local | ComposerButtons::Field => ("Comment", "Comment"),
    };
    let add_pane = pane.clone();
    let add = primary_button("add-comment", label, cx)
        .tooltip(hint(label, &AddComment, cx))
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            add_pane
                .update(cx, |pane, cx| pane.add_comment(window, cx))
                .ok();
        });
    let comment_now = blocked.map(|blocked| {
        let pane = pane.clone();
        let tooltip = match blocked {
            Some(reason) => reason.into(),
            None => hint("Comment now", &CommentNow, cx),
        };
        text_button("comment-now", "Comment now", cx)
            .disabled(blocked.is_some())
            .tooltip(tooltip)
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                pane.update(cx, |pane, cx| pane.comment_now(window, cx))
                    .ok();
            })
    });
    let cancel = outline_button("cancel-comment", "Cancel", cx)
        .tooltip(hint("Cancel", &CancelComment, cx))
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            pane.update(cx, |pane, cx| pane.cancel_comment(window, cx))
                .ok();
        });

    v_flex()
        .key_context("Composer")
        .relative()
        .max_w(px(CONTENT_MAX_WIDTH))
        .py(px(BLOCK_PADDING))
        .child(
            div().px(px(PADDING_LEFT)).py(px(ROW_PADDING)).child(
                Textarea::new(text)
                    .aria_label(name)
                    .text_base()
                    .bg(cx.global::<Palette>().editor),
            ),
        )
        .child(
            h_flex()
                .gap(px(BUTTON_GAP))
                .py(px(ROW_PADDING))
                .pl(px(PADDING_LEFT))
                .pr(px(PADDING_RIGHT))
                .child(add)
                .children(comment_now)
                .child(cancel),
        )
        .child(autoscroll(scroll_in))
}

// the list honors an autoscroll asked for in prepaint; asked once, the wheel still moves away
fn autoscroll(scroll_in: Rc<Cell<bool>>) -> impl IntoElement {
    canvas(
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
    .size_full()
}

// what stands away from where it was made says where it was
pub(crate) fn lost_line(anchor: &Anchor, place: &Place) -> Option<SharedString> {
    match (anchor, place) {
        (Anchor::Line { .. }, Place::File(_)) => {
            let whole = location(anchor);
            let name = whole.rsplit_once('/').map_or(&*whole, |(_, name)| name);
            Some(display_text(name))
        }
        (Anchor::Line { .. } | Anchor::File { .. }, Place::Overview) => {
            Some(display_text(&location(anchor)))
        }
        // asked for a block of its own only: in its thread an edit stands at its note
        (Anchor::Edit { .. }, Place::Thread(_)) => Some(location(anchor).into()),
        _ => None,
    }
}

pub(crate) fn block(content: impl IntoElement, color: Hsla, padding: f32, cx: &App) -> Div {
    let palette = cx.global::<Palette>();

    // the editor color under the translucent one hides the kit's tint
    // the margin stays outside the scope, to cancel the kit's padding at the kit's rem
    div()
        .m(rems(-KIT_PADDING))
        .bg(palette.editor)
        .child(rem_scope(
            cx.theme().font_size,
            div()
                .py(px(padding))
                .bg(color)
                .font_family(cx.theme().font_family.clone())
                .text_base()
                .line_height(relative(LINE_HEIGHT))
                .text_color(palette.text)
                .child(content),
        ))
}
