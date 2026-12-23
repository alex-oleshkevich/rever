use std::{ops::Range, rc::Rc, sync::Arc};

use gpui_kit::{
    Context, FontStyle, HighlightStyle, SharedString, Window,
    component::{
        diff::DiffFile,
        input::{
            EditorState, FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter,
            InputHighlighterFactory, Rope,
        },
    },
};
use rever_core::{Highlights, Kind, Spans};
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

// the diff view's path table is private to the kit, so a one-line patch asks it
pub fn language(path: &str) -> SharedString {
    if path.ends_with(".patch") {
        return "diff".into();
    }
    let name = path.rsplit('/').next().unwrap_or(path);
    let patch = format!("--- a/{name}\n+++ b/{name}\n@@ -1 +1 @@\n-a\n+b\n");
    DiffFile::parse(&patch)
        .ok()
        .and_then(|files| files.first().map(DiffFile::language))
        .unwrap_or_default()
}

pub fn text_colors(spans: Spans, palette: Palette) -> InputHighlighterFactory {
    Rc::new(move |language| {
        Some(Box::new(TextColors {
            language: SharedString::from(language.to_owned()),
            spans: spans.clone(),
            palette,
        }))
    })
}

struct TextColors {
    language: SharedString,
    spans: Spans,
    palette: Palette,
}

impl InputHighlighter for TextColors {
    fn language(&self) -> SharedString {
        self.language.clone()
    }

    fn update(
        &mut self,
        _: Option<InputEdit>,
        _: &Rope,
        _: bool,
        _: &mut Window,
        _: &mut Context<EditorState>,
    ) {
    }

    // the editor wants runs that cover the range without holes
    fn styles(
        &self,
        range: &Range<usize>,
        _: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        let first = self
            .spans
            .partition_point(|(span, _)| span.end as usize <= range.start);
        let mut runs = Vec::new();
        let mut covered = range.start;
        for (span, kind) in &self.spans[first..] {
            let start = (span.start as usize).max(range.start);
            if start >= range.end {
                break;
            }
            if start > covered {
                runs.push((covered..start, HighlightStyle::default()));
            }
            covered = (span.end as usize).min(range.end);
            runs.push((start..covered, style(*kind, &self.palette)));
        }
        if covered < range.end {
            runs.push((covered..range.end, HighlightStyle::default()));
        }
        runs
    }

    fn fold_ranges(&self, _: &Rope) -> Vec<FoldRange> {
        Vec::new()
    }
}
