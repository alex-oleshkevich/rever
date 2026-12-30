use std::{cell::Cell, rc::Rc, sync::Arc};

use gpui_kit::{
    Anchor as MenuAnchor, AnyElement, App, ElementId, Entity, FontWeight, ImageCacheError,
    ImageSource, InteractiveElement as _, IntoElement, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, WeakEntity, Window,
    base::{TestTextExt as _, text::Link},
    component::{
        ActiveTheme as _, Disableable as _, h_flex,
        input::TextareaState,
        menu::{DropdownMenu as _, PopupMenuItem},
        text::{MarkdownExtensions, TextView, TextViewStyle},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px, rems,
};
use rever_core::{Anchor, DraftId, Note, Thread, ThreadSource, link_url};
use rever_ui::{Palette, inset_ring, menu, text_button};

use crate::{
    comment_view::{
        BLOCK_PADDING, CONTENT_MAX_WIDTH, ComposerButtons, LINE_HEIGHT, block, composer_block,
        composer_content, draft_content, field_button, press_like_a_button,
    },
    drafts::{PlacedDraft, PlacedThread, edited_note},
    review_pane::{ReviewPane, menu_row},
    targets::{display_text, text_tooltip},
};

const PADDING_LEFT: f32 = 16.;
const PADDING_RIGHT: f32 = 12.;
const HEAD_HEIGHT: f32 = 28.;
const HEAD_GAP: f32 = 8.;
const NOTE_PADDING: f32 = 6.;
const ACTIONS_GAP: f32 = 4.;
const ACTIONS_PADDING: f32 = 4.;
const SMALL_TEXT_SIZE: f32 = 12.;
const HEADING_SIZE: f32 = 14.;
// one row shows less, and a whole note would be shaped for it every frame
const FIRST_LINE_CHARS: usize = 200;

pub struct ThreadLook {
    pub me: Option<u64>,
    pub project_url: Arc<str>,
    pub open: bool,
    pub location: Option<SharedString>,
    // the thread's pending replies and edits, each with whether it is on its way
    pub drafts: Vec<(PlacedDraft, bool)>,
    pub composer: Option<ThreadComposer>,
    pub resolving: bool,
    pub deleting: Vec<u64>,
}

// a new reply is the field in the thread's last row, an edited one stands among the drafts
pub struct ThreadComposer {
    // the note it edits, in whose place it stands
    pub note_id: Option<u64>,
    // that note's text when the edit began
    pub quote: Arc<str>,
    pub draft_id: Option<DraftId>,
    pub text: Entity<TextareaState>,
    pub scroll_in: Rc<Cell<bool>>,
    pub buttons: ComposerButtons,
}

pub fn thread_block(
    item: &PlacedThread,
    look: &ThreadLook,
    pane: WeakEntity<ReviewPane>,
    cx: &App,
) -> AnyElement {
    let palette = *cx.global::<Palette>();
    let mono = cx.theme().mono_font_family.clone();
    let thread = &item.thread;
    let first = &thread.notes[0];
    let resolved = thread.resolved == Some(true);
    let open = !resolved || look.open || !look.drafts.is_empty() || look.composer.is_some();

    let location = look.location.clone().map(|location| {
        div()
            .min_w_0()
            .truncate()
            .text_size(px(SMALL_TEXT_SIZE))
            .font_family(mono)
            .text_color(palette.muted)
            .child(location.clone())
            .test_text(location)
    });
    let head_row = || {
        h_flex()
            .h(px(HEAD_HEIGHT))
            .gap(px(HEAD_GAP))
            .pl(px(PADDING_LEFT))
            .pr(px(PADDING_RIGHT))
            .max_w(px(CONTENT_MAX_WIDTH))
    };
    let head = if resolved {
        let who = author(first, look.me);
        let line = first_line(&first.shown);
        let thread_id = thread.thread_id.clone();
        let pane = pane.clone();
        let row = head_row()
            .id(("resolved-thread", first.note_id))
            .role(Role::Button)
            .aria_label(format!("Resolved thread by {who}"))
            .aria_expanded(open)
            .tab_index(0)
            .on_any_mouse_down(press_like_a_button)
            .focus_visible(move |row| row.shadow(inset_ring(palette.accent)))
            .hover(|row| row.bg(palette.hover))
            .child(semibold(who))
            .children(location)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(palette.muted)
                    .child(line.clone())
                    .test_text(line),
            )
            .child(
                div()
                    .text_size(px(SMALL_TEXT_SIZE))
                    .text_color(palette.muted)
                    .child("Resolved")
                    .test_text("Resolved"),
            )
            .on_click(move |_, _, cx| {
                // a file's thread stands in its header, which would fold the file
                cx.stop_propagation();
                pane.update(cx, |pane, cx| pane.toggle_thread(&thread_id, cx))
                    .ok();
            })
            .test_support();
        Some(row.into_any_element())
    } else {
        location.map(|location| head_row().child(location).into_any_element())
    };

    let editor = look
        .composer
        .as_ref()
        .filter(|composer| !matches!(composer.buttons, ComposerButtons::Field));
    let edit = |composer: &ThreadComposer| {
        composer_content(
            &composer.text,
            composer.scroll_in.clone(),
            composer.buttons,
            pane.clone(),
            cx,
        )
        .into_any_element()
    };
    // the drafts of one note, or the replies for `None`
    let pending = |note_id: Option<u64>| -> Vec<AnyElement> {
        let drafts = || {
            look.drafts
                .iter()
                .filter(move |(placed, _)| edited_note(&placed.draft.anchor) == note_id)
        };
        let editor = editor.filter(|composer| composer.note_id == note_id);
        let mut rows: Vec<AnyElement> = drafts()
            .map(|(placed, posting)| {
                editor
                    .filter(|composer| composer.draft_id == Some(placed.draft.draft_id))
                    .map_or_else(
                        || draft_content(placed, *posting, None, pane.clone(), cx),
                        edit,
                    )
            })
            .collect();
        // its draft can settle while more text is typed, which leaves a composer without one
        let without_draft = editor.filter(|composer| {
            !drafts().any(|(placed, _)| composer.draft_id == Some(placed.draft.draft_id))
        });
        rows.extend(without_draft.map(edit));
        rows.into_iter()
            .map(|row| div().bg(palette.draft).child(row).into_any_element())
            .collect()
    };

    let notes = open.then(|| {
        thread.notes.iter().flat_map(|note| {
            let rows = pending(Some(note.note_id));
            // newer text on the server is never hidden by an edit of the older one
            let newer = look
                .drafts
                .iter()
                .filter(|(placed, _)| edited_note(&placed.draft.anchor) == Some(note.note_id))
                .map(|(placed, _)| &placed.draft.quote)
                .chain(
                    editor
                        .filter(|composer| composer.note_id == Some(note.note_id))
                        .map(|composer| &composer.quote),
                )
                .any(|quote| *quote != note.body);
            let own_buttons = rows.is_empty();
            let shown = (own_buttons || newer)
                .then(|| note_content(note, thread, own_buttons, look, &pane, cx));
            shown.into_iter().chain(rows)
        })
    });
    let replies = open.then(|| pending(None));
    let acts = open
        .then(|| actions(item, look, pane.clone(), cx))
        .flatten();

    let content = v_flex()
        .id(("thread-block", first.note_id))
        .children(head)
        .children(notes.into_iter().flatten())
        .children(replies.into_iter().flatten())
        .children(acts)
        .test_support();
    let padding = if open { BLOCK_PADDING } else { 0. };
    block(content, palette.panel, padding, cx).into_any_element()
}

fn note_content(
    note: &Note,
    thread: &Thread,
    with_buttons: bool,
    look: &ThreadLook,
    pane: &WeakEntity<ReviewPane>,
    cx: &App,
) -> AnyElement {
    let palette = *cx.global::<Palette>();
    let deleting = look.deleting.contains(&note.note_id);
    // rever can't change the summary of a review
    let own = look.me == Some(note.author_id) && thread.source != ThreadSource::Summary;
    let group = SharedString::from(format!("note-{}", note.note_id));
    let small = |text: &'static str| {
        div()
            .text_size(px(SMALL_TEXT_SIZE))
            .text_color(palette.muted)
            .child(text)
            .test_text(text)
    };
    let buttons = (with_buttons && own && !deleting).then(|| {
        note_buttons(
            note.note_id,
            &thread.thread_id,
            group.clone(),
            pane.clone(),
            cx,
        )
    });

    v_flex()
        .group(group)
        .relative()
        .max_w(px(CONTENT_MAX_WIDTH))
        .px(px(PADDING_LEFT))
        .py(px(NOTE_PADDING))
        .child(
            h_flex()
                .gap(px(HEAD_GAP))
                .child(semibold(author(note, look.me)))
                .when(note.internal, |head| head.child(small("Internal note")))
                .when(deleting, |head| head.child(small("Deleting…"))),
        )
        .child(note_text(
            ("note", note.note_id).into(),
            &note.shown,
            &look.project_url,
        ))
        .children(buttons)
        .into_any_element()
}

// transparent, not hidden: Tab still reaches them
fn note_buttons(
    note_id: u64,
    thread_id: &Arc<str>,
    group: SharedString,
    pane: WeakEntity<ReviewPane>,
    cx: &App,
) -> AnyElement {
    let edit_pane = pane.clone();
    let edit_thread_id = thread_id.clone();
    let edit = text_button(("edit-note", note_id), "Edit", cx)
        .opacity(0.)
        .group_hover(group.clone(), |button| button.opacity(1.))
        .focus(|button| button.opacity(1.))
        .on_click(move |_, window, cx| {
            // a file's thread stands in its header, which would fold the file
            cx.stop_propagation();
            edit_pane
                .update(cx, |pane, cx| {
                    pane.edit_note(&edit_thread_id, note_id, window, cx)
                })
                .ok();
        });
    let thread_id = thread_id.clone();
    let delete = text_button(("delete-note", note_id), "Delete", cx)
        .opacity(0.)
        .group_hover(group, |button| button.opacity(1.))
        .focus(|button| button.opacity(1.))
        .dropdown_menu_with_anchor(MenuAnchor::TopRight, move |popup, _, _| {
            let pane = pane.clone();
            let thread_id = thread_id.clone();
            menu(popup).item(
                PopupMenuItem::element(|_, cx| menu_row("Delete comment", None, false, cx))
                    .accessibility_label("Delete comment")
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        pane.update(cx, |pane, cx| {
                            pane.delete_note(&thread_id, note_id, window, cx)
                        })
                        .ok();
                    }),
            )
        });

    h_flex()
        .absolute()
        .top(px(NOTE_PADDING))
        .right(px(PADDING_RIGHT))
        .h(rems(LINE_HEIGHT))
        .gap(px(ACTIONS_GAP))
        .child(edit)
        .child(delete)
        .into_any_element()
}

fn actions(
    item: &PlacedThread,
    look: &ThreadLook,
    pane: WeakEntity<ReviewPane>,
    cx: &App,
) -> Option<AnyElement> {
    let thread = &item.thread;
    let note_id = thread.notes[0].note_id;
    let takes_replies = match thread.source {
        ThreadSource::Discussion | ThreadSource::Review => true,
        ThreadSource::Conversation | ThreadSource::Summary => false,
    };
    let reply = look
        .composer
        .as_ref()
        .filter(|composer| matches!(composer.buttons, ComposerButtons::Field));
    // GitLab takes one draft reply per thread
    let replied = look.composer.is_none()
        && look
            .drafts
            .iter()
            .any(|(placed, _)| matches!(placed.draft.anchor, Anchor::Reply { .. }));
    let field = match reply {
        Some(composer) => Some(composer_block(
            &composer.text,
            composer.scroll_in.clone(),
            composer.buttons,
            pane.clone(),
            cx,
        )),
        None => (takes_replies && !replied).then(|| {
            let thread_id = thread.thread_id.clone();
            let pane = pane.clone();
            field_button(("reply", note_id), "Reply", "Reply", cx)
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    pane.update(cx, |pane, cx| pane.reply(&thread_id, window, cx))
                        .ok();
                })
                .test_support()
                .into_any_element()
        }),
    };
    let resolve = thread
        .resolved
        .filter(|_| thread.can_resolve)
        .map(|resolved| {
            let thread_id = thread.thread_id.clone();
            let label = if resolved { "Unresolve" } else { "Resolve" };
            text_button(("resolve", note_id), label, cx)
                .disabled(look.resolving)
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    pane.update(cx, |pane, cx| pane.resolve(&thread_id, !resolved, cx))
                        .ok();
                })
        });

    if field.is_none() && resolve.is_none() {
        return None;
    }
    let row = h_flex()
        .max_w(px(CONTENT_MAX_WIDTH))
        .items_end()
        .gap(px(ACTIONS_GAP))
        .py(px(ACTIONS_PADDING))
        .pl(px(PADDING_LEFT))
        .pr(px(PADDING_RIGHT))
        .child(div().flex_1().min_w_0().children(field))
        .children(resolve);
    Some(row.into_any_element())
}

pub fn note_text(id: ElementId, shown: &Arc<str>, project_url: &Arc<str>) -> AnyElement {
    // the same allocation every frame, which the kit doesn't parse again
    let text = SharedString::from(shown);
    let base = project_url.clone();
    // the kit's own sizes would top the title of the merge request
    let style = TextViewStyle::default().heading_font_size(|_, _| px(HEADING_SIZE));
    let view = TextView::markdown(id, text.clone())
        .style(style)
        .markdown_extensions(MarkdownExtensions::default().raw_html(false))
        .image_source(|_| refused_image())
        .link(move |link, _| link_url(&base, &link.url).map(Link::new))
        .link_tooltip(|url, window, cx| text_tooltip(url.clone())(window, cx))
        .on_link_click(move |url, event, _, cx| {
            // the kit hands a handler the right button too
            if !event.is_right_click() {
                cx.open_url(url);
            }
        });
    div()
        .min_w_0()
        .child(view)
        .test_text(text)
        .into_any_element()
}

// already failed, so nothing is ever fetched
fn refused_image() -> ImageSource {
    ImageSource::from(|_: &mut Window, _: &mut App| {
        Some(Err(ImageCacheError::Asset("not loaded".into())))
    })
}

fn author(note: &Note, me: Option<u64>) -> SharedString {
    if me == Some(note.author_id) {
        "You".into()
    } else {
        display_text(&note.author)
    }
}

fn semibold(text: SharedString) -> impl IntoElement {
    div()
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.clone())
        .test_text(text)
}

pub(crate) fn first_line(shown: &str) -> SharedString {
    let line = shown
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or_default();
    display_text(&line.chars().take(FIRST_LINE_CHARS).collect::<String>())
}
