use std::{cell::Cell, rc::Rc};

use gpui_kit::base::test_support::texts;
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::component::theme::ThemeMode;
use gpui_kit::test::{TestEventExt, TestQueryExt, TestSupportExt, TestWindowExt};
use gpui_kit::{
    AppContext, Context, FocusHandle, Focusable, InteractiveElement, IntoElement, KeyBinding,
    MouseButton, ParentElement, Render, Role, Styled, TestAppContext, Window, div, px, size,
};
use rever_ui::{Palette, apply_theme, menu, menu_entry_with_disabled};

gpui_kit::actions!(test_menu, [DoIt]);

const WINDOW_SIZE: f32 = 400.;
const HOST_SIZE: f32 = 200.;
const UI_FONT_SIZE: f32 = 14.;
const CODE_FONT_SIZE: f32 = 13.;
const ROW_HEIGHT: f32 = 24.;
const MENU_MIN_WIDTH: f32 = 200.;

struct Host {
    focus: FocusHandle,
    done: Rc<Cell<usize>>,
    disabled: bool,
}

impl Focusable for Host {
    fn focus_handle(&self, _: &gpui_kit::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let disabled = self.disabled;
        div().size_full().child(
            div()
                .id("host")
                .test_support()
                .size(px(HOST_SIZE))
                .track_focus(&self.focus)
                .on_action(cx.listener(|this, _: &DoIt, _, _| this.done.set(this.done.get() + 1)))
                .context_menu(move |m, _, _| {
                    menu_entry_with_disabled(menu(m), "Do it", disabled, Box::new(DoIt))
                }),
        )
    }
}

fn open_menu(cx: &mut TestAppContext) -> (gpui_kit::WindowHandle<Host>, Rc<Cell<usize>>) {
    open_menu_with(cx, false)
}

fn open_menu_with(
    cx: &mut TestAppContext,
    disabled: bool,
) -> (gpui_kit::WindowHandle<Host>, Rc<Cell<usize>>) {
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
            Host {
                focus,
                done,
                disabled,
            }
        }
    });

    cx.update_window(window.into(), |_, window, cx| {
        window.set_rem_size(px(UI_FONT_SIZE));
        window.render_frame(cx);
        window.render_frame(cx);
        window.right_click("host", cx);
    })
    .unwrap();
    cx.run_until_parked();
    (window, done)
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
// Superseded 2026-12-23 (E27, Changed): AND a visible text "Ctrl+D" is drawn
#[gpui_kit::test]
fn menu_entry_runs_its_action(cx: &mut TestAppContext) {
    let (window, done) = open_menu(cx);

    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);

        window.find_by_label("Do it");
        assert!(
            texts(window)
                .iter()
                .any(|text| text.text() == "Ctrl+D" && text.visible())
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

// AC 10
// GIVEN the context menu of "host" opened
// THEN the row "Do it" is 26 px high
// AND the menu is at least 200 px wide
// Superseded 2026-12-23 (E27, Changed): THEN the row "Do it" is 24 px high
#[gpui_kit::test]
fn context_menu_rows_are_24_px_high(cx: &mut TestAppContext) {
    let (window, _) = open_menu(cx);

    cx.update_window(window.into(), |_, window, _| {
        let row = window.find_by_label("Do it").bounds();
        let menus = window.find_all_by_role(Role::Menu);

        assert_eq!(f32::from(row.size.height), ROW_HEIGHT);
        assert_eq!(menus.len(), 1);
        assert!(f32::from(menus[0].bounds().size.width) >= MENU_MIN_WIDTH);
    })
    .unwrap();
}

fn click_do_it(cx: &mut TestAppContext, disabled: bool) -> usize {
    let (window, done) = open_menu_with(cx, disabled);

    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);

        let center = window.find_by_label("Do it").bounds().center();
        window.pointer_down(center, MouseButton::Left, cx);
        window.pointer_up(center, MouseButton::Left, cx);
    })
    .unwrap();
    cx.run_until_parked();

    done.get()
}

// E27, AC 9
// GIVEN gpui_kit and the dark theme are initialized
// AND "ctrl-d" is bound to DoIt
// AND a focused 200 by 200 div "host" handles DoIt and has a context menu holding menu_entry_with_disabled "Do it" for DoIt
// WHEN the entry is disabled and "Do it" is clicked
// THEN DoIt did not run
// WHEN the same entry is enabled and clicked
// THEN DoIt ran once
#[gpui_kit::test]
fn disabled_menu_entry_does_not_run(cx: &mut TestAppContext) {
    assert_eq!(click_do_it(cx, true), 0);
    assert_eq!(click_do_it(cx, false), 1);
}
