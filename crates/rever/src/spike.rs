use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Instant,
};

use gpui_kit::{
    App, Context, Entity, FocusHandle, Focusable, HighlightStyle, IntoElement, KeyBinding,
    ParentElement, Render, SharedString, Styled, Subscription, Window, actions,
    component::{
        ActiveTheme,
        diff::{
            Diff, DiffAnnotation, DiffFile, DiffInlineUnit, DiffLinePosition, DiffMode,
            DiffParseOptions, DiffSide, DiffState,
        },
        input::{Textarea, TextareaState},
    },
    div,
    prelude::*,
};
use rever_core::{Kind, highlight};

pub const COMPOSER_FILE_INDEX: usize = 3;
pub const COMPOSER_LINE: usize = 4;
const COMPOSER_MIN_ROWS: usize = 2;
const COMPOSER_MAX_ROWS: usize = 12;
const CONTEXT_LINES: usize = 3;
const TIMING_EVERY_CALLS: usize = 1000;

actions!(rever, [ToggleMode]);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("u", ToggleMode, Some("Diff"))]);
}

pub struct SpikeView {
    launched: Instant,
    diff: Entity<DiffState>,
    composer: Entity<TextareaState>,
    composer_path: Option<SharedString>,
    highlight_calls: Arc<AtomicUsize>,
    ready: bool,
    painted: bool,
    _observe: Subscription,
}

impl SpikeView {
    pub fn new(
        load: impl FnOnce() -> Vec<String> + Send + 'static,
        launched: Instant,
        highlights: bool,
        word_diff: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let highlight_calls = Arc::new(AtomicUsize::new(0));
        let styles = highlights.then(|| {
            let theme = &cx.theme().highlight_theme;
            let style = |name| theme.style(name);
            [
                style("keyword"),
                style("string"),
                style("comment"),
                style("type"),
                style("function"),
                style("number"),
            ]
        });
        let calls = highlight_calls.clone();
        let diff = cx.new(|cx| {
            let state = DiffState::new([], cx)
                .with_context_lines(Some(CONTEXT_LINES))
                .with_inline_unit(word_diff.then_some(DiffInlineUnit::Word));
            let Some(styles) = styles else {
                return state;
            };
            state.with_syntax_highlighter(move |language, text| {
                let n = calls.fetch_add(1, Ordering::Relaxed) + 1;
                if n.is_multiple_of(TIMING_EVERY_CALLS) {
                    timing(&format!("highlight calls {n}"), launched);
                }
                highlight(language, text)
                    .into_iter()
                    .filter_map(|(range, kind)| Some((range, style_of(&styles, kind)?)))
                    .collect()
            })
        });
        let composer = cx.new(|cx| {
            TextareaState::new(window, cx).auto_grow(COMPOSER_MIN_ROWS, COMPOSER_MAX_ROWS)
        });
        diff.read(cx).focus_handle(cx).focus(window, cx);
        let _observe = cx.observe(&diff, |_, _, cx| cx.notify());
        cx.spawn(async move |this, cx| {
            let parsed = cx
                .background_spawn(async move {
                    let patches = load();
                    let started = Instant::now();
                    let parsed = parse(&patches);
                    timing("DiffFile parse", started);
                    parsed
                })
                .await;
            this.update(cx, |this, cx| {
                this.composer_path = parsed
                    .get(COMPOSER_FILE_INDEX)
                    .map(|file| file.path().clone());
                let set = Instant::now();
                this.diff.update(cx, |diff, cx| diff.set_files(parsed, cx));
                timing("set_files", set);
                this.ready = true;
                cx.notify();
            })
            .ok();
        })
        .detach();
        Self {
            launched,
            diff,
            composer,
            composer_path: None,
            highlight_calls,
            ready: false,
            painted: false,
            _observe,
        }
    }

    pub fn diff(&self) -> &Entity<DiffState> {
        &self.diff
    }

    pub fn is_ready(&self) -> bool {
        self.ready
    }

    pub fn highlight_calls(&self) -> usize {
        self.highlight_calls.load(Ordering::Relaxed)
    }

    pub fn composer_focus(&self, cx: &App) -> FocusHandle {
        self.composer.focus_handle(cx)
    }

    pub fn toggle_mode(&mut self, cx: &mut Context<Self>) {
        self.diff.update(cx, |diff, cx| {
            let mode = match diff.mode() {
                DiffMode::Unified => DiffMode::Split,
                _ => DiffMode::Unified,
            };
            diff.set_mode(mode, cx);
        });
    }
}

impl Render for SpikeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.painted && std::env::var_os("REVER_TIMINGS").is_some() {
            let launched = self.launched;
            window.on_next_frame(move |_, _| {
                println!("first frame painted: {} ms", launched.elapsed().as_millis());
            });
            self.painted = true;
        }
        let composer = self.composer.clone();
        let annotations = self.composer_path.iter().map(|path| {
            DiffAnnotation::line(
                "composer",
                DiffLinePosition::new(path.clone(), DiffSide::Modified, COMPOSER_LINE),
            )
        });
        div()
            .size_full()
            .on_action(cx.listener(|this, _: &ToggleMode, _, cx| this.toggle_mode(cx)))
            .child(
                Diff::new(&self.diff)
                    .annotations(annotations)
                    .render_annotation(move |_, _, _| {
                        div().id("composer").p_2().child(Textarea::new(&composer))
                    })
                    .size_full(),
            )
    }
}

fn style_of(styles: &[Option<HighlightStyle>; 6], kind: Kind) -> Option<HighlightStyle> {
    match kind {
        Kind::Keyword => styles[0],
        Kind::String => styles[1],
        Kind::Comment => styles[2],
        Kind::Type => styles[3],
        Kind::Function => styles[4],
        Kind::Number => styles[5],
        Kind::Other => None,
    }
}

fn timing(label: &str, since: Instant) {
    if std::env::var_os("REVER_TIMINGS").is_some() {
        println!("{label}: {} ms", since.elapsed().as_millis());
    }
}

fn parse(patches: &[String]) -> Vec<DiffFile> {
    patches
        .iter()
        .filter_map(|patch| DiffFile::parse_with(patch, DiffParseOptions::new()).ok())
        .flatten()
        .collect()
}
