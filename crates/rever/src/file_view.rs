use std::sync::Arc;

use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _,
    TestSupportExt as _, Window,
    base::TestTextExt as _,
    component::{
        IconName,
        input::{Copy, Editor, EditorState},
        v_flex,
    },
    div, px,
};
use rever_core::{FileLoad, FileText, OpenFile, ReviewId, UiMsg};
use rever_ui::{Palette, empty_state, error_detail, icon_button, panel_head};

use crate::{
    commands::key_tooltip, review_pane::OpenInEditor, sidebar::SidebarEvent, targets::display_text,
    workspace::CloseFile,
};

const HEAD_HEIGHT: f32 = 34.;
const HEAD_GAP: f32 = 8.;
const FAILED_GAP: f32 = 4.;

pub struct FileView {
    editor: Entity<EditorState>,
    review_id: Option<ReviewId>,
    file: Option<OpenFile>,
}

impl EventEmitter<SidebarEvent> for FileView {}

fn text(file: &OpenFile) -> Option<&Arc<str>> {
    match &file.load {
        FileLoad::Ready(FileText::Text(text)) => Some(text),
        _ => None,
    }
}

impl FileView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            editor: cx.new(|cx| EditorState::new(window, cx)),
            review_id: None,
            file: None,
        }
    }

    pub fn editor_focus(&self, cx: &App) -> Option<FocusHandle> {
        self.file.as_ref().and_then(text)?;
        Some(self.editor.read(cx).focus_handle(cx))
    }

    pub fn line(&self, cx: &App) -> u32 {
        if self.file.as_ref().and_then(text).is_none() {
            return 1;
        }
        self.editor.read(cx).cursor_position().line + 1
    }

    pub fn show(
        &mut self,
        review_id: ReviewId,
        file: &OpenFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.review_id == Some(review_id) && self.file.as_ref() == Some(file) {
            return;
        }

        let new = text(file);
        let same = match (self.file.as_ref().and_then(text), new) {
            (Some(old), Some(new)) => Arc::ptr_eq(old, new),
            (None, None) => true,
            _ => false,
        };
        if !same && let Some(new) = new {
            self.editor
                .update(cx, |editor, cx| editor.set_value(new.clone(), window, cx));
        }
        self.review_id = Some(review_id);
        self.file = Some(file.clone());
        cx.notify();
    }
}

impl Render for FileView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = *cx.global::<Palette>();
        let root = v_flex().id("file-view").size_full().bg(palette.editor);
        let (Some(review_id), Some(file)) = (self.review_id, self.file.as_ref()) else {
            return root.test_support();
        };

        let path = display_text(&file.path);
        let (dir, name) = path.rsplit_once('/').unwrap_or(("", &path));
        let tooltip = key_tooltip("Close", &CloseFile, cx);
        let view = cx.entity().downgrade();
        let close = icon_button("close-file", IconName::Close, false, cx)
            .tooltip(tooltip)
            .accessibility_label("Close file")
            .on_click(move |_, _, cx| {
                view.update(cx, |_, cx| {
                    cx.emit(SidebarEvent::Send(UiMsg::CloseFile(review_id)))
                })
                .ok();
            });
        let head = panel_head(cx)
            .h(px(HEAD_HEIGHT))
            .gap(px(HEAD_GAP))
            .child(
                div()
                    .flex_none()
                    .whitespace_nowrap()
                    .text_color(palette.text)
                    .child(name.to_string())
                    .test_text(name.to_string()),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(palette.faint)
                    .child(dir.to_string())
                    .test_text(dir.to_string()),
            )
            .child(div().flex_1())
            .child(close);

        let body = match &file.load {
            FileLoad::Loading { .. } => div().flex_1().into_any_element(),
            FileLoad::Ready(FileText::Text(_)) => {
                let editor = self.editor.clone();
                div()
                    .flex_1()
                    .min_h_0()
                    .child(
                        Editor::new(&self.editor)
                            .readonly(true)
                            .bordered(false)
                            .size_full()
                            .context_menu(move |menu, _, cx| {
                                menu.menu_with_disabled(
                                    "Copy",
                                    !editor.read(cx).is_copyable(),
                                    Box::new(Copy),
                                )
                                .menu("Open in editor", Box::new(OpenInEditor))
                            }),
                    )
                    .into_any_element()
            }
            FileLoad::Ready(FileText::Binary) => empty_state("Binary file", cx).into_any_element(),
            FileLoad::Ready(FileText::TooLarge) => {
                empty_state("File too large to show", cx).into_any_element()
            }
            FileLoad::Failed(error) => {
                let title = format!("Couldn't read {name}");
                let detail = display_text(error);
                v_flex()
                    .flex_1()
                    .gap(px(FAILED_GAP))
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .text_color(palette.text)
                            .child(title.clone())
                            .test_text(title),
                    )
                    .child(error_detail(detail.clone(), cx).test_text(detail))
                    .into_any_element()
            }
        };

        root.child(head).child(body).test_support()
    }
}
