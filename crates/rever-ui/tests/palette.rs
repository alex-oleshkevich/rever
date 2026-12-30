use std::{cell::Cell, rc::Rc};

use gpui_kit::base::test_support::texts;
use gpui_kit::component::command::{CommandItem, CommandState};
use gpui_kit::component::theme::ThemeMode;
use gpui_kit::test::{TestEventExt, TestWindowExt};
use gpui_kit::{
    AppContext, Context, Entity, IntoElement, MouseButton, ParentElement, Pixels, Render, Styled,
    TestAppContext, Window, div, point, px, size,
};
use rever_ui::{Metrics, Palette, apply_theme, palette, palette_footer, palette_layer};

const METRICS: Metrics = Metrics {
    title_bar: px(34.),
    status_bar: px(30.),
    panel_head: px(32.),
    control: px(28.),
    window_control_width: px(46.),
    window_min: size(px(800.), px(500.)),
    window_initial: size(px(1280.), px(800.)),
};
const WINDOW_WIDTH: f32 = 1280.;
const WINDOW_HEIGHT: f32 = 800.;
const UI_FONT_SIZE: f32 = 14.;
const CODE_FONT_SIZE: f32 = 13.;
const TOLERANCE: f32 = 1.;
const OUTSIDE_X: f32 = 10.;
const OUTSIDE_Y: f32 = 790.;

struct Host {
    state: Entity<CommandState>,
    dismissed: Rc<Cell<usize>>,
    footer: bool,
}

impl Render for Host {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dismissed = self.dismissed.clone();
        let command = palette(&self.state, window).item(CommandItem::new().label("Alpha"));
        let command = if self.footer {
            palette_footer(command, "Run")
        } else {
            command
        };
        div().relative().size_full().child(palette_layer(
            command,
            move |_, _| dismissed.set(dismissed.get() + 1),
            cx,
        ))
    }
}

fn assert_near(actual: Pixels, expected: f32) {
    let actual = f32::from(actual);
    assert!(
        (actual - expected).abs() <= TOLERANCE,
        "{actual} is not within {TOLERANCE} of {expected}"
    );
}

fn open(cx: &mut TestAppContext, footer: bool) -> (gpui_kit::WindowHandle<Host>, Rc<Cell<usize>>) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        rever_ui::init(METRICS, cx);
        apply_theme(
            ThemeMode::Dark,
            Palette::dark(),
            px(UI_FONT_SIZE),
            px(CODE_FONT_SIZE),
            cx,
        );
    });
    let dismissed = Rc::new(Cell::new(0));
    let window = cx.open_window(size(px(WINDOW_WIDTH), px(WINDOW_HEIGHT)), {
        let dismissed = dismissed.clone();
        move |window, cx| Host {
            state: cx.new(|cx| CommandState::new(window, cx)),
            dismissed,
            footer,
        }
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);
    })
    .unwrap();
    (window, dismissed)
}

// GIVEN gpui_kit, rever_ui and the dark theme are initialized
// AND a 1280 by 800 window whose relative root holds a palette_layer around a palette with the item "Alpha"
// WHEN the window is drawn
// THEN the element "palette" is at top 64 px, left 360 px and 560 px wide, each within 1 px
// Superseded 2026-12-22 (rest-client's look): top 48 px, left 368 px and 544 px wide
#[gpui_kit::test]
fn palette_sits_top_center(cx: &mut TestAppContext) {
    let (window, _) = open(cx, false);

    cx.update_window(window.into(), |_, window, _| {
        let bounds = window.find("palette").bounds();

        assert_near(bounds.origin.y, 48.);
        assert_near(bounds.origin.x, 368.);
        assert_near(bounds.size.width, 544.);
    })
    .unwrap();
}

// AC 7
// GIVEN gpui_kit, rever_ui and the dark theme are initialized
// AND a 1280 by 800 window with a palette wrapped by palette_footer(command, "Run") around the item "Alpha"
// WHEN the window is drawn
// THEN the element "palette-footer" exists and is 32 px high
// AND it holds the texts "Run" and "Enter"
#[gpui_kit::test]
fn palette_footer_shows_the_action_and_enter(cx: &mut TestAppContext) {
    let (window, _) = open(cx, true);

    cx.update_window(window.into(), |_, window, _| {
        let footer = window.find("palette-footer").bounds();

        assert_near(footer.size.height, 32.);
        for text in ["Run", "Enter"] {
            assert!(texts(window).iter().any(|shown| {
                shown.visible() && shown.text() == text && footer.contains(&shown.bounds().center())
            }));
        }
    })
    .unwrap();
}

// AC 8
// GIVEN a palette wrapped by palette_footer(command, "Run") around the item "Alpha"
// WHEN the query "zzz" is set, which matches nothing
// AND the window is drawn
// THEN the element "palette-footer" does not exist
#[gpui_kit::test]
fn palette_footer_leaves_with_the_rows(cx: &mut TestAppContext) {
    let (window, _) = open(cx, true);
    window
        .update(cx, |host, window, cx| {
            host.state
                .update(cx, |state, cx| state.set_query("zzz", window, cx))
        })
        .unwrap();

    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);

        assert!(window.try_find("palette-footer").is_none());
    })
    .unwrap();
}

// GIVEN the same window
// WHEN the mouse goes down and up at (10, 790), outside the palette
// AND the palette's centre is then clicked
// THEN on_dismiss ran exactly once
#[gpui_kit::test]
fn mouse_down_outside_dismisses(cx: &mut TestAppContext) {
    let (window, dismissed) = open(cx, false);

    cx.update_window(window.into(), |_, window, cx| {
        let outside = point(px(OUTSIDE_X), px(OUTSIDE_Y));
        window.pointer_down(outside, MouseButton::Left, cx);
        window.pointer_up(outside, MouseButton::Left, cx);
        window.click("palette", cx);
    })
    .unwrap();
    cx.run_until_parked();

    assert_eq!(dismissed.get(), 1);
}
