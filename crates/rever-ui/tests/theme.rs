use gpui_kit::component::oklch;
use gpui_kit::component::theme::{ActiveTheme, ThemeMode};
use gpui_kit::{TestAppContext, WindowDecorations, px, size};
use rever_ui::{Metrics, Palette, apply_theme, window_options};

const UI_FONT_SIZE: f32 = 14.;
const CODE_FONT_SIZE: f32 = 13.;
const LARGE_UI_FONT_SIZE: f32 = 16.;

const METRICS: Metrics = Metrics {
    title_bar: px(38.),
    status_bar: px(28.),
    panel_head: px(36.),
    control: px(26.),
    window_control_width: px(44.),
    window_min: size(px(800.), px(500.)),
    window_initial: size(px(1280.), px(800.)),
};

// GIVEN gpui_kit is initialized
// WHEN apply_theme is called with dark mode, the dark palette, 14 px UI and 13 px code fonts
// THEN the theme is dark
// AND its background is the dark palette's bg
// AND font_size is 14 px and mono_font_size is 13 px
// AND the Palette global is the dark palette
#[gpui_kit::test]
fn apply_theme_dark(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);

    cx.update(|cx| {
        apply_theme(
            ThemeMode::Dark,
            Palette::dark(),
            px(UI_FONT_SIZE),
            px(CODE_FONT_SIZE),
            cx,
        );

        assert!(cx.theme().mode.is_dark());
        assert_eq!(cx.theme().background, Palette::dark().bg);
        assert_eq!(cx.theme().font_size, px(UI_FONT_SIZE));
        assert_eq!(cx.theme().mono_font_size, px(CODE_FONT_SIZE));
        assert_eq!(*cx.global::<Palette>(), Palette::dark());
    });
}

// GIVEN the dark theme is applied
// WHEN apply_theme is called with light mode, the light palette and a 16 px UI font
// THEN the theme is not dark
// AND its background is the light palette's bg
// AND font_size is 16 px
#[gpui_kit::test]
fn apply_theme_switches_to_light(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);

    cx.update(|cx| {
        apply_theme(
            ThemeMode::Dark,
            Palette::dark(),
            px(UI_FONT_SIZE),
            px(CODE_FONT_SIZE),
            cx,
        );
        apply_theme(
            ThemeMode::Light,
            Palette::light(),
            px(LARGE_UI_FONT_SIZE),
            px(CODE_FONT_SIZE),
            cx,
        );

        assert!(!cx.theme().mode.is_dark());
        assert_eq!(cx.theme().background, Palette::light().bg);
        assert_eq!(cx.theme().font_size, px(LARGE_UI_FONT_SIZE));
    });
}

// GIVEN gpui_kit is initialized
// WHEN apply_theme is called with the dark palette, then with the light palette
// THEN tokens.button_primary is the palette accent in each mode
// AND tokens.button_primary_foreground is the palette on_accent in each mode
#[gpui_kit::test]
fn primary_button_uses_the_accent(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);

    cx.update(|cx| {
        apply_theme(
            ThemeMode::Dark,
            Palette::dark(),
            px(UI_FONT_SIZE),
            px(CODE_FONT_SIZE),
            cx,
        );

        assert_eq!(
            cx.theme().tokens.button_primary.color,
            Palette::dark().accent
        );
        assert_eq!(
            cx.theme().tokens.button_primary_foreground.color,
            Palette::dark().on_accent
        );

        apply_theme(
            ThemeMode::Light,
            Palette::light(),
            px(UI_FONT_SIZE),
            px(CODE_FONT_SIZE),
            cx,
        );

        assert_eq!(
            cx.theme().tokens.button_primary.color,
            Palette::light().accent
        );
        assert_eq!(
            cx.theme().tokens.button_primary_foreground.color,
            Palette::light().on_accent
        );
    });
}

// GIVEN gpui_kit is initialized
// WHEN apply_theme is called with the dark palette, then with the light palette
// THEN tokens.tab_bar_segmented is the palette active color in each mode
#[gpui_kit::test]
fn segmented_tab_bar_uses_the_active_fill(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);

    cx.update(|cx| {
        apply_theme(
            ThemeMode::Dark,
            Palette::dark(),
            px(UI_FONT_SIZE),
            px(CODE_FONT_SIZE),
            cx,
        );

        assert_eq!(
            cx.theme().tokens.tab_bar_segmented.color,
            Palette::dark().active
        );

        apply_theme(
            ThemeMode::Light,
            Palette::light(),
            px(UI_FONT_SIZE),
            px(CODE_FONT_SIZE),
            cx,
        );

        assert_eq!(
            cx.theme().tokens.tab_bar_segmented.color,
            Palette::light().active
        );
    });
}

// GIVEN gpui_kit and rever_ui are initialized
// WHEN window_options("rever", "rever") is called
// THEN app_id is Some("rever")
// AND window_decorations is Some(WindowDecorations::Client)
#[gpui_kit::test]
fn window_options_are_client_decorated(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        rever_ui::init(METRICS, cx);

        let options = window_options("rever", "rever", cx);

        assert_eq!(options.app_id, Some("rever".to_string()));
        assert_eq!(options.window_decorations, Some(WindowDecorations::Client));
    });
}

// GIVEN gpui_kit is initialized
// WHEN apply_theme is called with the dark palette, then with the light palette
// THEN Palette::dark().add is oklch(0.79, 0.11, 155.) and Palette::light().add is oklch(0.43, 0.11, 155.)
// AND after each call the theme's success is the palette add
// AND after each call the theme's danger is the palette error
#[gpui_kit::test]
fn diff_colors_follow_the_palette(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);

    cx.update(|cx| {
        assert_eq!(Palette::dark().add, oklch(0.79, 0.11, 155.));
        assert_eq!(Palette::light().add, oklch(0.43, 0.11, 155.));

        apply_theme(
            ThemeMode::Dark,
            Palette::dark(),
            px(UI_FONT_SIZE),
            px(CODE_FONT_SIZE),
            cx,
        );

        assert_eq!(cx.theme().success, Palette::dark().add);
        assert_eq!(cx.theme().danger, Palette::dark().error);

        apply_theme(
            ThemeMode::Light,
            Palette::light(),
            px(UI_FONT_SIZE),
            px(CODE_FONT_SIZE),
            cx,
        );

        assert_eq!(cx.theme().success, Palette::light().add);
        assert_eq!(cx.theme().danger, Palette::light().error);
    });
}
