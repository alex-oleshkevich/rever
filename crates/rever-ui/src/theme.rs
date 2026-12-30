use std::borrow::Cow;
use std::sync::Arc;

use gpui_kit::component::{ActiveTheme as _, Theme, ThemeMode, oklch};
use gpui_kit::{App, Global, Hsla, Pixels, Rgba, SharedString, px};

const ACCENT_SOFT_WEIGHT: f32 = 0.16;
const WINDOW_RADIUS: f32 = 10.;
const WINDOWS_WINDOW_RADIUS: f32 = 8.;
const UI_FONTS: [&str; 7] = [
    "Adwaita Sans",
    "Cantarell",
    "Inter",
    "Noto Sans",
    "Ubuntu",
    "DejaVu Sans",
    "Liberation Sans",
];
const CODE_FONTS: [&str; 6] = [
    "Adwaita Mono",
    "JetBrains Mono",
    "DejaVu Sans Mono",
    "Noto Sans Mono",
    "Ubuntu Mono",
    "Liberation Mono",
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub bg: Hsla,
    pub panel: Hsla,
    pub chrome: Hsla,
    pub editor: Hsla,
    pub raised: Hsla,
    pub hover: Hsla,
    pub active: Hsla,
    pub line: Hsla,
    pub line_strong: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub faint: Hsla,
    pub accent: Hsla,
    pub accent_soft: Hsla,
    pub on_accent: Hsla,
    pub selection: Hsla,
    pub cursor: Hsla,
    pub add: Hsla,
    pub modified: Hsla,
    pub draft: Hsla,
    pub suggestion: Hsla,
    pub diff_add: Hsla,
    pub diff_del: Hsla,
    pub keyword: Hsla,
    pub string: Hsla,
    pub number: Hsla,
    pub type_name: Hsla,
    pub function: Hsla,
    pub comment: Hsla,
    pub macro_name: Hsla,
    pub error: Hsla,
    pub close_hover: Hsla,
    pub on_close_hover: Hsla,
    pub shadow: Hsla,
}

impl Palette {
    pub fn dark() -> Self {
        let editor = oklch(0.205, 0.008, 255.);
        let accent = oklch(0.77, 0.1, 255.);

        Self {
            bg: oklch(0.205, 0.008, 255.),
            panel: oklch(0.232, 0.008, 255.),
            chrome: oklch(0.265, 0.008, 255.),
            editor,
            raised: oklch(0.25, 0.009, 255.),
            hover: oklch(0.29, 0.01, 255.),
            active: oklch(0.33, 0.012, 255.),
            line: oklch(0.33, 0.01, 255.),
            line_strong: oklch(0.56, 0.012, 255.),
            text: oklch(0.92, 0.006, 255.),
            muted: oklch(0.77, 0.01, 255.),
            faint: oklch(0.7, 0.01, 255.),
            accent,
            accent_soft: mix_srgb(accent, editor, ACCENT_SOFT_WEIGHT),
            on_accent: oklch(0.2, 0.02, 255.),
            selection: oklch(0.68, 0.11, 255.).alpha(0.13),
            cursor: oklch(1., 0., 0.).alpha(0.06),
            add: oklch(0.79, 0.11, 155.),
            modified: oklch(0.82, 0.1, 80.),
            draft: oklch(0.78, 0.09, 80.).alpha(0.07),
            suggestion: oklch(0.72, 0.1, 155.).alpha(0.09),
            diff_add: oklch(0.685, 0.11, 155.),
            diff_del: oklch(0.71, 0.11, 20.),
            keyword: oklch(0.84, 0.09, 300.),
            string: oklch(0.825, 0.08, 140.),
            number: oklch(0.84, 0.08, 60.),
            type_name: oklch(0.83, 0.07, 210.),
            function: oklch(0.835, 0.08, 255.),
            comment: oklch(0.835, 0.01, 255.),
            macro_name: oklch(0.845, 0.08, 350.),
            error: oklch(0.78, 0.11, 20.),
            close_hover: oklch(0.54, 0.2, 27.),
            on_close_hover: oklch(0.99, 0.002, 27.),
            shadow: oklch(0., 0., 0.).alpha(0.45),
        }
    }

    pub fn light() -> Self {
        let editor = oklch(0.995, 0.002, 255.);
        let accent = oklch(0.46, 0.15, 255.);

        Self {
            bg: oklch(0.96, 0.004, 255.),
            panel: oklch(0.965, 0.003, 255.),
            chrome: oklch(0.93, 0.003, 255.),
            editor,
            raised: oklch(0.995, 0.002, 255.),
            hover: oklch(0.915, 0.006, 255.),
            active: oklch(0.885, 0.012, 255.),
            line: oklch(0.87, 0.006, 255.),
            line_strong: oklch(0.6, 0.01, 255.),
            text: oklch(0.23, 0.01, 255.),
            muted: oklch(0.44, 0.01, 255.),
            faint: oklch(0.48, 0.01, 255.),
            accent,
            accent_soft: mix_srgb(accent, editor, ACCENT_SOFT_WEIGHT),
            on_accent: oklch(0.99, 0.002, 255.),
            selection: oklch(0.52, 0.14, 255.).alpha(0.1),
            cursor: oklch(0., 0., 0.).alpha(0.045),
            add: oklch(0.43, 0.11, 155.),
            modified: oklch(0.47, 0.1, 70.),
            draft: oklch(0.8, 0.1, 80.).alpha(0.12),
            suggestion: oklch(0.6, 0.12, 155.).alpha(0.08),
            diff_add: oklch(0.483, 0.12, 155.),
            diff_del: oklch(0.512, 0.12, 20.),
            keyword: oklch(0.415, 0.16, 300.),
            string: oklch(0.39, 0.1, 140.),
            number: oklch(0.405, 0.1, 60.),
            type_name: oklch(0.39, 0.07, 210.),
            function: oklch(0.4, 0.14, 255.),
            comment: oklch(0.4, 0.01, 255.),
            macro_name: oklch(0.415, 0.14, 350.),
            error: oklch(0.46, 0.16, 20.),
            close_hover: oklch(0.54, 0.2, 27.),
            on_close_hover: oklch(0.99, 0.002, 27.),
            shadow: Hsla::from(Rgba {
                r: 20. / 255.,
                g: 30. / 255.,
                b: 50. / 255.,
                a: 0.18,
            }),
        }
    }
}

impl Global for Palette {}

#[derive(Clone)]
struct SystemFonts {
    ui: SharedString,
    code: SharedString,
}

impl Global for SystemFonts {}

fn mix_srgb(color: Hsla, base: Hsla, weight: f32) -> Hsla {
    let (color, base) = (color.to_rgb(), base.to_rgb());
    let channel = |color: f32, base: f32| color * weight + base * (1. - weight);

    Hsla::from(Rgba {
        r: channel(color.r, base.r),
        g: channel(color.g, base.g),
        b: channel(color.b, base.b),
        a: channel(color.a, base.a),
    })
}

pub fn first_installed(candidates: &[&str], installed: &[String]) -> Option<SharedString> {
    candidates
        .iter()
        .find(|&&name| installed.iter().any(|family| family == name))
        .map(|&name| SharedString::from(name.to_owned()))
}

pub(crate) fn find_system_fonts(cx: &mut App) {
    let theme = cx.theme();
    let mut fonts = SystemFonts {
        ui: theme.font_family.clone(),
        code: theme.mono_font_family.clone(),
    };

    // elsewhere the kit's default font is the system one
    if cfg!(target_os = "linux") {
        let installed = cx.text_system().all_font_names();
        if let Some(ui) = first_installed(&UI_FONTS, &installed) {
            fonts.ui = ui;
        }
        if let Some(code) = first_installed(&CODE_FONTS, &installed) {
            fonts.code = code;
        }

        // Adwaita Sans is one variable file, and gpui's Linux text system ignores its weight axis;
        // without the installed family this face would draw all text semibold
        if installed.iter().any(|family| family == "Adwaita Sans") {
            let semibold = include_bytes!("../assets/fonts/AdwaitaSans-SemiBold.ttf").as_slice();
            cx.text_system()
                .add_fonts(vec![Cow::Borrowed(semibold)])
                .ok();
        }
    }

    cx.set_global(fonts);
}

pub fn set_fonts(ui: Option<SharedString>, code: Option<SharedString>, cx: &mut App) {
    let system = cx.global::<SystemFonts>().clone();

    Theme::update(cx, |theme| {
        theme.font_family = ui.unwrap_or(system.ui);
        theme.mono_font_family = code.unwrap_or(system.code);
    });
}

fn fill<const N: usize>(fields: [&mut Hsla; N], color: Hsla) {
    for field in fields {
        *field = color;
    }
}

pub fn apply_theme(
    mode: ThemeMode,
    palette: Palette,
    ui_font_size: Pixels,
    code_font_size: Pixels,
    cx: &mut App,
) {
    Theme::change(mode, None, cx);
    let fonts = cx.try_global::<SystemFonts>().cloned();

    Theme::update(cx, |theme| {
        let colors = &mut theme.colors;
        colors.background = palette.bg;
        fill(
            [
                &mut colors.foreground,
                &mut colors.accent_foreground,
                &mut colors.secondary_foreground,
                &mut colors.popover_foreground,
                &mut colors.sidebar_foreground,
                &mut colors.sidebar_accent_foreground,
                &mut colors.tab_active_foreground,
                &mut colors.caret,
            ],
            palette.text,
        );
        fill(
            [
                &mut colors.muted_foreground,
                &mut colors.tab_foreground,
                &mut colors.table_head_foreground,
            ],
            palette.muted,
        );
        fill(
            [
                &mut colors.muted,
                &mut colors.accent,
                &mut colors.secondary,
                &mut colors.secondary_hover,
                &mut colors.list_hover,
                &mut colors.tab_active,
                &mut colors.table_head,
            ],
            palette.hover,
        );
        fill(
            [
                &mut colors.secondary_active,
                &mut colors.tab_bar_segmented,
                &mut colors.sidebar_accent,
            ],
            palette.active,
        );
        colors.list_active = palette.accent_soft;
        fill(
            [
                &mut colors.border,
                &mut colors.title_bar_border,
                &mut colors.status_bar_border,
                &mut colors.sidebar_border,
            ],
            palette.line,
        );
        colors.window_border = palette.line_strong;
        colors.input = palette.line_strong;
        fill(
            [
                &mut colors.primary,
                &mut colors.primary_hover,
                &mut colors.primary_active,
                &mut colors.button_primary,
                &mut colors.button_primary_hover,
                &mut colors.button_primary_active,
                &mut colors.ring,
            ],
            palette.accent,
        );
        fill(
            [
                &mut colors.primary_foreground,
                &mut colors.button_primary_foreground,
            ],
            palette.on_accent,
        );
        fill(
            [
                &mut colors.sidebar,
                &mut colors.tab_bar,
                &mut colors.tab,
                &mut colors.list,
            ],
            palette.panel,
        );
        colors.popover = palette.raised;
        fill(
            [&mut colors.danger_hover, &mut colors.danger_active],
            palette.error,
        );
        colors.danger = palette.diff_del;
        colors.title_bar = palette.chrome;
        colors.status_bar = palette.chrome;
        colors.success = palette.diff_add;
        colors.selection = palette.selection;
        colors.danger_foreground = palette.on_close_hover;
        let style = &mut Arc::make_mut(&mut theme.highlight_theme).style;
        // without it the kit's Editor falls back to the input field color
        style.editor_background = Some(palette.editor);
        style.editor_gutter_background = Some(palette.editor);
        style.editor_active_line = None;
        theme.window_radius = px(if cfg!(target_os = "windows") {
            WINDOWS_WINDOW_RADIUS
        } else {
            WINDOW_RADIUS
        });

        theme.font_size = ui_font_size;
        theme.mono_font_size = code_font_size;
        if let Some(fonts) = fonts {
            theme.font_family = fonts.ui;
            theme.mono_font_family = fonts.code;
        }
    });

    cx.set_global(palette);
}
