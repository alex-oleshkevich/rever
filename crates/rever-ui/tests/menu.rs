use std::{cell::Cell, rc::Rc};

use gpui_kit::base::test_support::texts;
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::component::theme::ThemeMode;
use gpui_kit::test::{TestEventExt, TestQueryExt, TestSupportExt, TestWindowExt};
use gpui_kit::{
    AppContext, Context, FocusHandle, Focusable, InteractiveElement, IntoElement, KeyBinding,
    MouseButton, ParentElement, Render, Styled, TestAppContext, Window, div, px, size,
};
use rever_ui::{Palette, apply_theme, menu, menu_entry};

gpui_kit::actions!(test_menu, [DoIt]);

const WINDOW_SIZE: f32 = 400.;
const HOST_SIZE: f32 = 200.;
const UI_FONT_SIZE: f32 = 14.;
const CODE_FONT_SIZE: f32 = 13.;

struct Host {
    focus: FocusHandle,
    done: Rc<Cell<usize>>,
}

impl Focusable for Host {
    fn focus_handle(&self, _: &gpui_kit::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(
            div()
                .id("host")
                .test_support()
                .size(px(HOST_SIZE))
                .track_focus(&self.focus)
                .on_action(cx.listener(|this, _: &DoIt, _, _| this.done.set(this.done.get() + 1)))
                .context_menu(|m, _, _| menu_entry(menu(m), "Do it", Box::new(DoIt))),
        )
    }
}

// GIVEN gpui_kit and the dark theme are initialized
// AND "ctrl-d" is bound to DoIt
// AND a focused 200 by 200 div "host" handles DoIt and has a context menu holding menu_entry "Do it" for DoIt
// WHEN "host" is right-clicked
// THEN the label "Do it" exists
// AND a visible text "Ctrl-D" is drawn
// WHEN the mouse goes down and up at the centre of "Do it"
// THEN DoIt was handled once
// AND the label "Do it" no longer exists
#[gpui_kit::test]
fn menu_entry_runs_its_action(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        apply_theme(
            ThemeMode::Dark,
            Palette::dark(),
            px(UI_FONT_SIZE),
            px(CODE_FONT_SIZE),
            cx,
        );
        cx.bind_keys([KeyBinding::new("ctrl-d", DoIt, None)]);
    });
    let done = Rc::new(Cell::new(0));
    let window = cx.open_window(size(px(WINDOW_SIZE), px(WINDOW_SIZE)), {
        let done = done.clone();
        move |window, cx| {
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            Host { focus, done }
        }
    });

    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
        window.right_click("host", cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);

        window.find_by_label("Do it");
        assert!(
            texts(window)
                .iter()
                .any(|text| text.text() == "Ctrl-D" && text.visible())
        );

        let center = window.find_by_label("Do it").bounds().center();
        window.pointer_down(center, MouseButton::Left, cx);
        window.pointer_up(center, MouseButton::Left, cx);
    })
    .unwrap();
    cx.run_until_parked();

    assert_eq!(done.get(), 1);
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);

        assert!(window.try_find_by_label("Do it").is_none());
    })
    .unwrap();
}
