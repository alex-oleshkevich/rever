use std::sync::Arc;

use gpui_kit::{FontStyle, HighlightStyle};
use rever::syntax::{highlighter, style};
use rever_core::Kind;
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
