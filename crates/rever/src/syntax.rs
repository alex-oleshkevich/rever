use std::{ops::Range, sync::Arc};

use gpui_kit::{FontStyle, HighlightStyle};
use rever_core::{Highlights, Kind};
use rever_ui::Palette;

pub fn style(kind: Kind, palette: &Palette) -> HighlightStyle {
    let color = match kind {
        Kind::Keyword => palette.keyword,
        Kind::String => palette.string,
        Kind::Comment => palette.comment,
        Kind::Type => palette.type_name,
        Kind::Function => palette.function,
        Kind::Number => palette.number,
        Kind::Macro => palette.macro_name,
    };
    HighlightStyle {
        color: Some(color),
        font_style: (kind == Kind::Comment).then_some(FontStyle::Italic),
        ..Default::default()
    }
}

pub fn highlighter(
    highlights: Arc<Highlights>,
    palette: Palette,
) -> impl Fn(&str, &str) -> Vec<(Range<usize>, HighlightStyle)> + Send + Sync + 'static {
    move |language, text| {
        highlights
            .highlight(language, text)
            .iter()
            .map(|(range, kind)| {
                let range = range.start as usize..range.end as usize;
                (range, style(*kind, &palette))
            })
            .collect()
    }
}
