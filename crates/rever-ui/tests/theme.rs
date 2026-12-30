use gpui_kit::component::oklch;
use gpui_kit::component::theme::{ActiveTheme, ThemeMode};
use gpui_kit::{App, Hsla, TestAppContext, WindowDecorations, px, size};
use rever_ui::{Metrics, Palette, apply_theme, first_installed, set_fonts, window_options};

const UI_FONT_SIZE: f32 = 14.;
const CODE_FONT_SIZE: f32 = 13.;
const LARGE_UI_FONT_SIZE: f32 = 16.;
const ALPHA_TOLERANCE: f32 = 0.001;
const WINDOW_RADIUS: f32 = if cfg!(windows) { 8. } else { 10. };

const METRICS: Metrics = Metrics {
    title_bar: px(34.),
    status_bar: px(30.),
    panel_head: px(32.),
    control: px(28.),
    window_control_width: px(46.),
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
// Superseded 2026-12-23 (E7): THEN after each call success is diff_add, danger is diff_del and danger_hover is the palette error
#[gpui_kit::test]
fn diff_colors_follow_the_palette(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);

    cx.update(|cx| {
        apply_theme(
            ThemeMode::Dark,
            Palette::dark(),
            px(UI_FONT_SIZE),
            px(CODE_FONT_SIZE),
            cx,
        );

        assert_eq!(cx.theme().success, Palette::dark().diff_add);
        assert_eq!(cx.theme().danger, Palette::dark().diff_del);
        assert_eq!(cx.theme().danger_hover, Palette::dark().error);

        apply_theme(
            ThemeMode::Light,
            Palette::light(),
            px(UI_FONT_SIZE),
            px(CODE_FONT_SIZE),
            cx,
        );

        assert_eq!(cx.theme().success, Palette::light().diff_add);
        assert_eq!(cx.theme().danger, Palette::light().diff_del);
        assert_eq!(cx.theme().danger_hover, Palette::light().error);
    });
}

// E7, AC 8
// GIVEN the dark palette and the light palette
// WHEN the syntax, diff and add fields are read
// THEN diff_add is oklch(0.685, 0.11, 155.) in dark and oklch(0.483, 0.12, 155.) in light
// AND diff_del is oklch(0.71, 0.11, 20.) in dark and oklch(0.512, 0.12, 20.) in light
// AND keyword is oklch(0.84, 0.09, 300.) in dark and oklch(0.415, 0.16, 300.) in light
// AND string is oklch(0.825, 0.08, 140.) in dark and oklch(0.39, 0.1, 140.) in light
// AND number is oklch(0.84, 0.08, 60.) in dark and oklch(0.405, 0.1, 60.) in light
// AND type_name is oklch(0.83, 0.07, 210.) in dark and oklch(0.39, 0.07, 210.) in light
// AND function is oklch(0.835, 0.08, 255.) in dark and oklch(0.4, 0.14, 255.) in light
// AND comment is oklch(0.835, 0.01, 255.) in dark and oklch(0.4, 0.01, 255.) in light
// AND macro_name is oklch(0.845, 0.08, 350.) in dark and oklch(0.415, 0.14, 350.) in light
// AND add is oklch(0.79, 0.11, 155.) in dark and oklch(0.43, 0.11, 155.) in light
// AND error is oklch(0.78, 0.11, 20.) in dark and oklch(0.46, 0.16, 20.) in light
#[test]
fn syntax_colors_follow_the_mockup() {
    let dark = Palette::dark();
    let light = Palette::light();

    assert_eq!(dark.diff_add, oklch(0.685, 0.11, 155.));
    assert_eq!(light.diff_add, oklch(0.483, 0.12, 155.));
    assert_eq!(dark.diff_del, oklch(0.71, 0.11, 20.));
    assert_eq!(light.diff_del, oklch(0.512, 0.12, 20.));
    assert_eq!(dark.keyword, oklch(0.84, 0.09, 300.));
    assert_eq!(light.keyword, oklch(0.415, 0.16, 300.));
    assert_eq!(dark.string, oklch(0.825, 0.08, 140.));
    assert_eq!(light.string, oklch(0.39, 0.1, 140.));
    assert_eq!(dark.number, oklch(0.84, 0.08, 60.));
    assert_eq!(light.number, oklch(0.405, 0.1, 60.));
    assert_eq!(dark.type_name, oklch(0.83, 0.07, 210.));
    assert_eq!(light.type_name, oklch(0.39, 0.07, 210.));
    assert_eq!(dark.function, oklch(0.835, 0.08, 255.));
    assert_eq!(light.function, oklch(0.4, 0.14, 255.));
    assert_eq!(dark.comment, oklch(0.835, 0.01, 255.));
    assert_eq!(light.comment, oklch(0.4, 0.01, 255.));
    assert_eq!(dark.macro_name, oklch(0.845, 0.08, 350.));
    assert_eq!(light.macro_name, oklch(0.415, 0.14, 350.));
    assert_eq!(dark.add, oklch(0.79, 0.11, 155.));
    assert_eq!(light.add, oklch(0.43, 0.11, 155.));
    assert_eq!(dark.error, oklch(0.78, 0.11, 20.));
    assert_eq!(light.error, oklch(0.46, 0.16, 20.));
}

// AC 83
// GIVEN the dark palette and the light palette
// WHEN draft and suggestion are read
// THEN Palette::dark().draft is oklch(0.78, 0.09, 80.) with alpha 0.07
// AND Palette::light().draft is oklch(0.8, 0.1, 80.) with alpha 0.12
// AND Palette::dark().suggestion is oklch(0.72, 0.1, 155.) with alpha 0.09
// AND Palette::light().suggestion is oklch(0.6, 0.12, 155.) with alpha 0.08
#[test]
fn draft_and_suggestion_colors_follow_the_palette() {
    assert_eq!(Palette::dark().draft, oklch(0.78, 0.09, 80.).alpha(0.07));
    assert_eq!(Palette::light().draft, oklch(0.8, 0.1, 80.).alpha(0.12));
    assert_eq!(
        Palette::dark().suggestion,
        oklch(0.72, 0.1, 155.).alpha(0.09)
    );
    assert_eq!(
        Palette::light().suggestion,
        oklch(0.6, 0.12, 155.).alpha(0.08)
    );
}

// AC 1
// GIVEN the dark palette and the light palette
// THEN dark raised is oklch(0.25, 0.009, 255.)
// AND light raised is oklch(0.995, 0.002, 255.)
#[test]
fn raised_is_the_popover_step() {
    assert_eq!(Palette::dark().raised, oklch(0.25, 0.009, 255.));
    assert_eq!(Palette::light().raised, oklch(0.995, 0.002, 255.));
}

// AC 2
// GIVEN the dark palette and the light palette
// THEN accent_soft in sRGB, each channel times 255 and rounded, is (39, 49, 61) in dark
// AND (212, 227, 241) in light
#[test]
fn accent_soft_is_the_accent_mixed_into_the_editor() {
    assert_eq!(srgb_channels(Palette::dark().accent_soft), [39., 49., 61.]);
    assert_eq!(
        srgb_channels(Palette::light().accent_soft),
        [212., 227., 241.]
    );
}

// AC 3
// GIVEN the dark palette and the light palette
// THEN dark shadow is oklch(0., 0., 0.) with alpha 0.45
// AND light shadow is rgb(20, 30, 50) with alpha 0.18
#[test]
fn shadows_follow_the_palette() {
    assert_eq!(Palette::dark().shadow, oklch(0., 0., 0.).alpha(0.45));

    let light = Palette::light().shadow.to_rgb();
    assert_eq!(srgb_channels(Palette::light().shadow), [20., 30., 50.]);
    assert!((light.a - 0.18).abs() <= ALPHA_TOLERANCE);
}

// AC 4
// GIVEN apply_theme ran with the dark palette, then with the light palette
// THEN cx.theme() popover is the palette raised, list_active the palette accent_soft
// AND window_border the palette line_strong, sidebar the palette panel and title_bar the palette chrome
// Added 2026-12-24 (E15, step 1): table_head is the palette hover and table_head_foreground the palette muted
#[gpui_kit::test]
fn the_theme_takes_its_surfaces_from_the_palette(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);

    cx.update(|cx| {
        apply_theme(
            ThemeMode::Dark,
            Palette::dark(),
            px(UI_FONT_SIZE),
            px(CODE_FONT_SIZE),
            cx,
        );
        assert_surfaces(cx, Palette::dark());

        apply_theme(
            ThemeMode::Light,
            Palette::light(),
            px(UI_FONT_SIZE),
            px(CODE_FONT_SIZE),
            cx,
        );
        assert_surfaces(cx, Palette::light());
    });
}

// AC 19
// GIVEN the candidates "A" and "B"
// WHEN first_installed runs with "B" and "A" installed
// THEN the result is Some("A")
// AND with no candidate installed the result is None
#[test]
fn first_installed_takes_the_first_candidate_in_the_list() {
    let installed = ["B".to_string(), "A".to_string()];

    assert_eq!(
        first_installed(&["A", "B"], &installed).as_deref(),
        Some("A")
    );
    assert!(first_installed(&["A", "B"], &["C".to_string()]).is_none());
}

// AC 126
// GIVEN gpui_kit is initialized
// WHEN apply_theme is called with the dark palette, then with the light palette
// THEN highlight_theme.style.editor_background is the palette editor in each mode
#[gpui_kit::test]
fn highlight_background_is_the_editor_color(cx: &mut TestAppContext) {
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
            cx.theme().highlight_theme.style.editor_background,
            Some(Palette::dark().editor)
        );

        apply_theme(
            ThemeMode::Light,
            Palette::light(),
            px(UI_FONT_SIZE),
            px(CODE_FONT_SIZE),
            cx,
        );

        assert_eq!(
            cx.theme().highlight_theme.style.editor_background,
            Some(Palette::light().editor)
        );
    });
}

fn srgb_channels(color: Hsla) -> [f32; 3] {
    let rgb = color.to_rgb();
    [rgb.r, rgb.g, rgb.b].map(|channel| (channel * 255.).round())
}

fn assert_surfaces(cx: &App, palette: Palette) {
    assert_eq!(cx.theme().popover, palette.raised);
    assert_eq!(cx.theme().list_active, palette.accent_soft);
    assert_eq!(cx.theme().window_border, palette.line_strong);
    assert_eq!(cx.theme().sidebar, palette.panel);
    assert_eq!(cx.theme().sidebar_accent, palette.active);
    assert_eq!(cx.theme().title_bar, palette.chrome);
    assert_eq!(cx.theme().table_head, palette.hover);
    assert_eq!(cx.theme().table_head_foreground, palette.muted);
}

// E27, AC 15
// GIVEN gpui_kit is initialized
// WHEN apply_theme is called with the dark palette, then with the light palette
// THEN window_radius is 10 px, or 8 px on Windows
// AND editor_gutter_background is the palette editor in each mode
// AND editor_active_line is None in each mode
#[gpui_kit::test]
fn apply_theme_sets_window_radius_and_editor_gutter(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);

    cx.update(|cx| {
        apply_theme(
            ThemeMode::Dark,
            Palette::dark(),
            px(UI_FONT_SIZE),
            px(CODE_FONT_SIZE),
            cx,
        );

        assert_eq!(cx.theme().window_radius, px(WINDOW_RADIUS));
        assert_eq!(
            cx.theme().highlight_theme.style.editor_gutter_background,
            Some(Palette::dark().editor)
        );
        assert_eq!(cx.theme().highlight_theme.style.editor_active_line, None);

        apply_theme(
            ThemeMode::Light,
            Palette::light(),
            px(UI_FONT_SIZE),
            px(CODE_FONT_SIZE),
            cx,
        );

        assert_eq!(cx.theme().window_radius, px(WINDOW_RADIUS));
        assert_eq!(
            cx.theme().highlight_theme.style.editor_gutter_background,
            Some(Palette::light().editor)
        );
        assert_eq!(cx.theme().highlight_theme.style.editor_active_line, None);
    });
}

// E27, AC 16
// GIVEN gpui_kit and rever_ui are initialized, and the families found then are kept
// WHEN set_fonts is called with "A" and "B"
// THEN font_family is "A" and mono_font_family is "B"
// WHEN set_fonts is called with None and None
// THEN font_family and mono_font_family are the families found at start
#[gpui_kit::test]
fn set_fonts_overrides_and_restores_the_found_families(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        rever_ui::init(METRICS, cx);
        let found_ui = cx.theme().font_family.clone();
        let found_code = cx.theme().mono_font_family.clone();

        set_fonts(Some("A".into()), Some("B".into()), cx);

        assert_eq!(cx.theme().font_family.as_ref(), "A");
        assert_eq!(cx.theme().mono_font_family.as_ref(), "B");

        set_fonts(None, None, cx);

        assert_eq!(cx.theme().font_family, found_ui);
        assert_eq!(cx.theme().mono_font_family, found_code);
    });
}
