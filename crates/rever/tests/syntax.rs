use std::sync::Arc;

use gpui_kit::component::{diff::DiffFile, input::HighlightStyleResolver};
use gpui_kit::{FontStyle, HighlightStyle};
use rever::syntax::{highlighter, language, style, text_colors};
use rever_core::{Kind, Spans};
use rever_ui::Palette;

// E7, AC 10
// GIVEN the dark palette
// WHEN style is called for the seven kinds
// THEN Keyword, String, Type, Function, Number and Macro are colored keyword, string, type_name, function, number and macro_name
// AND Comment is colored comment, in italic
// AND every other field is None for all seven
#[test]
fn each_kind_has_its_color() {
    let palette = Palette::dark();

    assert_eq!(
        style(Kind::Keyword, &palette),
        HighlightStyle {
            color: Some(palette.keyword),
            ..Default::default()
        }
    );
    assert_eq!(
        style(Kind::String, &palette),
        HighlightStyle {
            color: Some(palette.string),
            ..Default::default()
        }
    );
    assert_eq!(
        style(Kind::Comment, &palette),
        HighlightStyle {
            color: Some(palette.comment),
            font_style: Some(FontStyle::Italic),
            ..Default::default()
        }
    );
    assert_eq!(
        style(Kind::Type, &palette),
        HighlightStyle {
            color: Some(palette.type_name),
            ..Default::default()
        }
    );
    assert_eq!(
        style(Kind::Function, &palette),
        HighlightStyle {
            color: Some(palette.function),
            ..Default::default()
        }
    );
    assert_eq!(
        style(Kind::Number, &palette),
        HighlightStyle {
            color: Some(palette.number),
            ..Default::default()
        }
    );
    assert_eq!(
        style(Kind::Macro, &palette),
        HighlightStyle {
            color: Some(palette.macro_name),
            ..Default::default()
        }
    );
}

// E7, AC 11
// GIVEN the light palette and a highlighter with an empty cache
// WHEN it is called with "rust" and "fn main() {}"
// THEN the result is fn as Keyword and main as Function, both styled from the light palette
#[test]
fn the_hook_returns_styles() {
    let hook = highlighter(Arc::default(), Palette::light());

    assert_eq!(
        hook("rust", "fn main() {}"),
        vec![
            (0..2, style(Kind::Keyword, &Palette::light())),
            (3..7, style(Kind::Function, &Palette::light())),
        ]
    );
}

struct NoStyles;

impl HighlightStyleResolver for NoStyles {
    fn style(&self, _: &str) -> Option<HighlightStyle> {
        None
    }
}

// rever-fnn, AC 1
// GIVEN the dark palette and text_colors with spans [(0..2, Keyword), (3..7, Function)]
// WHEN the rust highlighter is asked for the styles of 0..12, 1..5 and 8..12
// THEN 0..12 is [(0..2, keyword), (2..3, default), (3..7, function), (7..12, default)]
// AND 1..5 is [(1..2, keyword), (2..3, default), (3..5, function)]
// AND 8..12 is [(8..12, default)]
// WHEN the spans are empty and 0..12 is asked for
// THEN it is [(0..12, default)]
#[test]
fn text_colors_fill_the_gaps() {
    let palette = Palette::dark();
    let spans: Spans = Arc::from(vec![(0..2, Kind::Keyword), (3..7, Kind::Function)]);
    let hook = text_colors(spans, palette)("rust").expect("rust");

    assert_eq!(
        hook.styles(&(0..12), &NoStyles),
        vec![
            (0..2, style(Kind::Keyword, &palette)),
            (2..3, HighlightStyle::default()),
            (3..7, style(Kind::Function, &palette)),
            (7..12, HighlightStyle::default()),
        ]
    );
    assert_eq!(
        hook.styles(&(1..5), &NoStyles),
        vec![
            (1..2, style(Kind::Keyword, &palette)),
            (2..3, HighlightStyle::default()),
            (3..5, style(Kind::Function, &palette)),
        ]
    );
    assert_eq!(
        hook.styles(&(8..12), &NoStyles),
        vec![(8..12, HighlightStyle::default())]
    );

    let empty = text_colors(Spans::default(), palette)("rust").expect("rust");
    assert_eq!(
        empty.styles(&(0..12), &NoStyles),
        vec![(0..12, HighlightStyle::default())]
    );
}

// rever-fnn, AC 2
// GIVEN the paths src/a.rs, web/a.tsx, a.scss, x/run.sh, Cargo.toml, notes and dir.rs/README
// WHEN language is called for each
// THEN the names are rust, tsx, css, bash, toml, text and text
// AND each name is the language of a parsed diff of that whole path
#[test]
fn language_is_the_diff_language() {
    let names = [
        ("src/a.rs", "rust"),
        ("web/a.tsx", "tsx"),
        ("a.scss", "css"),
        ("x/run.sh", "bash"),
        ("Cargo.toml", "toml"),
        ("notes", "text"),
        ("dir.rs/README", "text"),
    ];

    for (path, name) in names {
        assert_eq!(language(path), name, "{path}");
        let patch = format!(
            "diff --git a/{path} b/{path}\nindex 1111111..2222222 100644\n--- a/{path}\n+++ b/{path}\n@@ -1 +1 @@\n-x\n+y\n"
        );
        let files = DiffFile::parse(&patch).expect("a patch");
        assert_eq!(files[0].language(), language(path), "{path}");
    }
}

// E7, AC 25
// GIVEN the path fixes/a.patch, which the kit takes for plain text
// WHEN language is called for it
// THEN the name is diff, so the file view colors it too
#[test]
fn a_patch_file_is_a_diff() {
    assert_eq!(language("fixes/a.patch"), "diff");
}
