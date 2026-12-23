use std::{
    collections::HashMap,
    hash::{BuildHasher, RandomState},
    ops::{ControlFlow, Range},
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError},
    time::{Duration, Instant},
};

use tracing::{debug, warn};
use tree_sitter::{
    Language, ParseOptions, ParseState, Parser, Query, QueryCursor, QueryCursorOptions,
    QueryCursorState, StreamingIterator,
};

const MAX_TEXT: usize = 2 * 1024 * 1024;
const LIMIT: Duration = Duration::from_secs(5);
const MAX_SLOW: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Keyword,
    String,
    Comment,
    Type,
    Function,
    Number,
    Macro,
}

pub type Spans = Arc<[(Range<u32>, Kind)]>;

pub struct Highlights {
    limit: Duration,
    hasher: RandomState,
    cache: Mutex<Cache>,
}

#[derive(Default)]
struct Cache {
    texts: HashMap<(&'static str, usize, u64), Spans>,
    slow: usize,
}

impl Default for Highlights {
    fn default() -> Self {
        Highlights::new(LIMIT)
    }
}

impl Highlights {
    pub fn new(limit: Duration) -> Highlights {
        Highlights {
            limit,
            hasher: RandomState::new(),
            cache: Mutex::default(),
        }
    }

    pub fn highlight(&self, language: &str, text: &str) -> Spans {
        let Some(grammar) = GRAMMARS.iter().find(|grammar| grammar.name == language) else {
            return Spans::default();
        };
        if text.is_empty() || text.len() > MAX_TEXT {
            return Spans::default();
        }

        let started = Instant::now();
        let key = (grammar.name, text.len(), self.hasher.hash_one(text));
        {
            let cache = self.cache();
            if let Some(spans) = cache.texts.get(&key) {
                log_highlighted(grammar.name, text.len(), spans.len(), true, started);
                return spans.clone();
            }
            if cache.slow >= MAX_SLOW {
                return Spans::default();
            }
        }

        let Some(compiled) = grammar.compiled() else {
            return Spans::default();
        };
        let started = Instant::now();
        let mut kinds = vec![None; text.len()];
        let in_time = paint(compiled, text, &mut kinds, started + self.limit);
        let spans = if in_time {
            runs(&kinds)
        } else {
            Spans::default()
        };

        let new = self.cache().texts.insert(key, spans.clone()).is_none();
        if in_time {
            log_highlighted(grammar.name, text.len(), spans.len(), false, started);
        } else if new {
            // a reload can color the same slow text twice at once, it counts once
            self.cache().slow += 1;
            warn!(
                language = grammar.name,
                bytes = text.len(),
                "syntax gave up"
            );
        }
        spans
    }

    fn cache(&self) -> MutexGuard<'_, Cache> {
        self.cache.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn log_highlighted(language: &str, bytes: usize, spans: usize, cached: bool, started: Instant) {
    let elapsed_ms = started.elapsed().as_millis();
    debug!(language, bytes, spans, cached, elapsed_ms, "highlighted");
}

struct Grammar {
    name: &'static str,
    language: fn() -> Language,
    highlights: &'static [&'static str],
    compiled: OnceLock<Option<Compiled>>,
}

struct Compiled {
    language: Language,
    query: Query,
    kinds: Vec<Option<Option<Kind>>>,
    local: Vec<bool>,
}

impl Grammar {
    const fn new(
        name: &'static str,
        language: fn() -> Language,
        highlights: &'static [&'static str],
    ) -> Grammar {
        Grammar {
            name,
            language,
            highlights,
            compiled: OnceLock::new(),
        }
    }

    fn compiled(&self) -> Option<&Compiled> {
        self.compiled.get_or_init(|| self.compile()).as_ref()
    }

    fn compile(&self) -> Option<Compiled> {
        let started = Instant::now();
        let language = (self.language)();
        let query = Query::new(&language, &self.highlights.join("\n"))
            .inspect_err(|error| {
                warn!(language = self.name, error = %error, "grammar failed to load");
            })
            .ok()?;

        let kinds = query
            .capture_names()
            .iter()
            .map(|capture| {
                NAMES
                    .iter()
                    .find(|(name, _)| capture.starts_with(name))
                    .map(|&(_, kind)| kind)
            })
            .collect();
        let local = (0..query.pattern_count())
            .map(|pattern| {
                query
                    .property_predicates(pattern)
                    .iter()
                    .any(|(property, positive)| !positive && &*property.key == "local")
            })
            .collect();

        let elapsed_ms = started.elapsed().as_millis();
        debug!(language = self.name, elapsed_ms, "grammar loaded");
        Some(Compiled {
            language,
            query,
            kinds,
            local,
        })
    }
}

// a later capture paints over an earlier one, so "ours" goes last
static GRAMMARS: [Grammar; 9] = [
    Grammar::new(
        "rust",
        || tree_sitter_rust::LANGUAGE.into(),
        &[
            tree_sitter_rust::HIGHLIGHTS_QUERY,
            r#"
((call_expression function: (identifier) @constructor) (#match? @constructor "^[A-Z]"))
((call_expression function: (scoped_identifier name: (identifier) @constructor)) (#match? @constructor "^[A-Z]"))
"#,
        ],
    ),
    Grammar::new(
        "go",
        || tree_sitter_go::LANGUAGE.into(),
        &[
            tree_sitter_go::HIGHLIGHTS_QUERY,
            "
(function_declaration name: (identifier) @function)
(method_declaration name: (field_identifier) @function.method)
(call_expression function: (identifier) @function)
(call_expression function: (selector_expression field: (field_identifier) @function.method))
",
        ],
    ),
    Grammar::new(
        "json",
        || tree_sitter_json::LANGUAGE.into(),
        &[
            tree_sitter_json::HIGHLIGHTS_QUERY,
            "(pair key: (_) @string.special.key)",
        ],
    ),
    Grammar::new(
        "toml",
        || tree_sitter_toml_ng::LANGUAGE.into(),
        &[tree_sitter_toml_ng::HIGHLIGHTS_QUERY],
    ),
    Grammar::new(
        "css",
        || tree_sitter_css::LANGUAGE.into(),
        &[
            tree_sitter_css::HIGHLIGHTS_QUERY,
            // the kit reads .scss with the css grammar
            "(js_comment) @comment",
        ],
    ),
    Grammar::new(
        "bash",
        || tree_sitter_bash::LANGUAGE.into(),
        &[tree_sitter_bash::HIGHLIGHT_QUERY],
    ),
    Grammar::new(
        "javascript",
        || tree_sitter_javascript::LANGUAGE.into(),
        &[
            tree_sitter_javascript::HIGHLIGHT_QUERY,
            tree_sitter_javascript::JSX_HIGHLIGHT_QUERY,
        ],
    ),
    Grammar::new(
        "typescript",
        || tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        &[
            tree_sitter_javascript::HIGHLIGHT_QUERY,
            tree_sitter_typescript::HIGHLIGHTS_QUERY,
        ],
    ),
    Grammar::new(
        "tsx",
        || tree_sitter_typescript::LANGUAGE_TSX.into(),
        &[
            tree_sitter_javascript::HIGHLIGHT_QUERY,
            tree_sitter_javascript::JSX_HIGHLIGHT_QUERY,
            tree_sitter_typescript::HIGHLIGHTS_QUERY,
        ],
    ),
];

// the first entry that starts the capture's name wins
const NAMES: [(&str, Option<Kind>); 38] = [
    ("variable.builtin", Some(Kind::Keyword)),
    ("function.macro", Some(Kind::Macro)),
    ("constant.macro", Some(Kind::Macro)),
    ("constant.builtin", Some(Kind::Number)),
    ("string.special.key", None),
    ("character.special", None),
    ("keyword", Some(Kind::Keyword)),
    ("conditional", Some(Kind::Keyword)),
    ("repeat", Some(Kind::Keyword)),
    ("include", Some(Kind::Keyword)),
    ("exception", Some(Kind::Keyword)),
    ("storageclass", Some(Kind::Keyword)),
    ("attribute", Some(Kind::Macro)),
    ("preproc", Some(Kind::Macro)),
    ("comment", Some(Kind::Comment)),
    ("string", Some(Kind::String)),
    ("character", Some(Kind::String)),
    ("text.literal", Some(Kind::String)),
    ("number", Some(Kind::Number)),
    ("float", Some(Kind::Number)),
    ("boolean", Some(Kind::Number)),
    ("type", Some(Kind::Type)),
    ("constructor", Some(Kind::Type)),
    ("constant", Some(Kind::Type)),
    ("tag", Some(Kind::Type)),
    ("namespace", Some(Kind::Type)),
    ("module", Some(Kind::Type)),
    ("function", Some(Kind::Function)),
    ("method", Some(Kind::Function)),
    ("text.title", Some(Kind::Function)),
    ("embedded", None),
    ("none", None),
    ("variable", None),
    ("parameter", None),
    ("property", None),
    ("field", None),
    ("operator", None),
    ("punctuation", None),
];

fn paint(compiled: &Compiled, text: &str, kinds: &mut [Option<Kind>], deadline: Instant) -> bool {
    let check = || {
        if Instant::now() < deadline {
            ControlFlow::Continue(())
        } else {
            ControlFlow::Break(())
        }
    };
    let bytes = text.as_bytes();

    let mut parser = Parser::new();
    if parser.set_language(&compiled.language).is_err() {
        return true;
    }
    let mut parsing = |_: &ParseState| check();
    let Some(tree) = parser.parse_with_options(
        &mut |at, _| &bytes[at.min(bytes.len())..],
        None,
        Some(ParseOptions::new().progress_callback(&mut parsing)),
    ) else {
        return false;
    };

    let mut querying = |_: &QueryCursorState| check();
    let mut cursor = QueryCursor::new();
    let mut captures = cursor.captures_with_options(
        &compiled.query,
        tree.root_node(),
        bytes,
        QueryCursorOptions::new().progress_callback(&mut querying),
    );
    while let Some((found, index)) = captures.next() {
        if compiled.local[found.pattern_index] {
            continue;
        }
        let capture = found.captures()[*index];
        if let Some(kind) = compiled.kinds[capture.index as usize] {
            kinds[capture.node.byte_range()].fill(kind);
        }
    }

    // a query stopped by the callback ends like a finished one, only the clock tells
    Instant::now() < deadline
}

fn runs(kinds: &[Option<Kind>]) -> Spans {
    let mut end = 0;
    kinds
        .chunk_by(|a, b| a == b)
        .filter_map(|run| {
            let start = end;
            end += run.len() as u32;
            run[0].map(|kind| (start..end, kind))
        })
        .collect()
}
