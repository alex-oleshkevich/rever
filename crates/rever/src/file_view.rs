use std::sync::Arc;

use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task,
    TestSupportExt as _, Window,
    base::TestTextExt as _,
    component::{
        ActiveTheme as _, IconName,
        input::{Copy, Editor, EditorState},
        menu::ContextMenuExt as _,
        v_flex,
    },
    div, px,
};
use rever_core::{FileLoad, FileText, Highlights, OpenFile, ReviewId, Spans, UiMsg};
use rever_ui::{
    Palette, empty_state, failed_state, hint, icon_button, kit_rem, menu, menu_entry,
    menu_entry_with_disabled, panel_head,
};

use crate::{
    review_pane::OpenInEditor,
    sidebar::SidebarEvent,
    syntax::{language, text_colors},
    targets::{display_text, text_tooltip},
    workspace::CloseFile,
};

const HEAD_GAP: f32 = 8.;
// where the diff's file names start, in rems
const HEAD_LEFT: f32 = 1.75;
const REM_BASE: f32 = 16.;

pub struct FileView {
    editor: Entity<EditorState>,
    review_id: Option<ReviewId>,
    file: Option<OpenFile>,
    highlights: Arc<Highlights>,
    spans: Spans,
    palette: Palette,
    _palette: Subscription,
    _colors: Option<Task<()>>,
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
        // the global is set on every settings change, font sizes included
        let _palette = cx.observe_global::<Palette>(|view, cx| {
            let palette = *cx.global::<Palette>();
            if palette != view.palette {
                view.palette = palette;
                view.install_colors(cx);
            }
        });
        Self {
            // the kit's own menu takes no element rows
            editor: cx.new(|cx| EditorState::new(window, cx).context_menu(false)),
            review_id: None,
            file: None,
            highlights: Arc::default(),
            spans: Spans::default(),
            palette: *cx.global::<Palette>(),
            _palette,
            _colors: None,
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

        if self.review_id != Some(review_id) {
            self.highlights = Arc::default();
        }
        let new = text(file);
        let same = match (self.file.as_ref().and_then(text), new) {
            (Some(old), Some(new)) => Arc::ptr_eq(old, new),
            (None, None) => true,
            _ => false,
        };
        if !same && let Some(new) = new {
            // the old text's colors would split characters of the new one
            self.spans = Spans::default();
            self.install_colors(cx);
            self.editor
                .update(cx, |editor, cx| editor.set_value(new.clone(), window, cx));
            self.color(language(&file.path), new.clone(), cx);
        }
        self.review_id = Some(review_id);
        self.file = Some(file.clone());
        cx.notify();
    }

    fn color(&mut self, language: SharedString, text: Arc<str>, cx: &mut Context<Self>) {
        let highlights = self.highlights.clone();
        self._colors = Some(cx.spawn(async move |this, cx| {
            let spans = cx
                .background_spawn(async move { highlights.highlight(&language, &text) })
                .await;
            this.update(cx, |view, cx| {
                view.spans = spans;
                view.install_colors(cx);
            })
            .ok();
        }));
    }

    fn install_colors(&mut self, cx: &mut Context<Self>) {
        let colors = text_colors(self.spans.clone(), self.palette);
        self.editor
            .update(cx, |editor, cx| editor.set_highlighter_factory(colors, cx));
        cx.notify();
    }
}

// the code size the diff draws with, for code outside it
pub fn code_size(cx: &App) -> Pixels {
    kit_rem(cx) * (f32::from(cx.theme().mono_font_size) / REM_BASE)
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
        let view = cx.entity().downgrade();
        let close = icon_button("close-file", IconName::Close, false, cx)
            .tooltip(hint("Close", &CloseFile, cx))
            .accessibility_label("Close file")
            .on_click(move |_, _, cx| {
                view.update(cx, |_, cx| {
                    cx.emit(SidebarEvent::Send(UiMsg::CloseFile(review_id)))
                })
                .ok();
            });
        let head = panel_head(cx)
            .pl(kit_rem(cx) * HEAD_LEFT)
            .gap(px(HEAD_GAP))
            .child(
                div()
                    .id("name-tip")
                    .tooltip(text_tooltip(path.clone()))
                    .flex_none()
                    .whitespace_nowrap()
                    .text_color(palette.text)
                    .child(name.to_string())
                    .test_text(name.to_string()),
            )
            .child(
                div()
                    .id("dir-tip")
                    .tooltip(text_tooltip(path.clone()))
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
                let pressed = self.editor.clone();
                let code_size = code_size(cx);
                div()
                    .flex_1()
                    .min_h_0()
                    .child(
                        Editor::new(&self.editor)
                            .readonly(true)
                            .bordered(false)
                            .text_size(code_size)
                            .size_full(),
                    )
                    // the editor, its own menu off, leaves the caret where it was
                    .on_mouse_down(MouseButton::Right, move |event, _, cx| {
                        pressed.update(cx, |editor, cx| {
                            let (offset, _) = editor.index_for_mouse_position(event.position);
                            if !editor.selected_range().contains(&offset) {
                                editor.set_selected_range(offset..offset, cx);
                            }
                        });
                    })
                    .context_menu(move |popup, _, cx| {
                        let editor = editor.read(cx);
                        let popup = menu(popup).action_context(editor.focus_handle(cx));
                        let disabled = !editor.is_copyable();
                        let popup =
                            menu_entry_with_disabled(popup, "Copy", disabled, Box::new(Copy));
                        menu_entry(popup, "Open in editor", Box::new(OpenInEditor))
                    })
                    .into_any_element()
            }
            FileLoad::Ready(FileText::Binary) => empty_state("Binary file", cx).into_any_element(),
            FileLoad::Ready(FileText::TooLarge) => {
                empty_state("File too large to show", cx).into_any_element()
            }
            FileLoad::Failed(error) => {
                failed_state(format!("Couldn't read {name}"), display_text(error), cx)
                    .into_any_element()
            }
        };

        root.child(head).child(body).test_support()
    }
}
