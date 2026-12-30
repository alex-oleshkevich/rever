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
const MAX_INJECTION_DEPTH: u8 = 2;
const MAX_YAML_NESTING: usize = 200;
const MAX_PYTHON_INDENT: usize = 200;
const MAX_RUBY_HEREDOC_WORD: usize = 255;
const MAX_RUBY_STATE: usize = 1000;
const MAX_KOTLIN_DOLLARS: usize = 500;
const READ_SIZE: usize = 4096;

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
        let Some(grammar) = grammar_named(language, text) else {
            return Spans::default();
        };
        // the C scanners take a NUL for the end of the text; Kotlin's then loses count and aborts
        if text.is_empty() || text.len() > MAX_TEXT || text.contains('\0') {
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
        let deadline = started + self.limit;
        let in_time = paint(grammar, compiled, text, &mut kinds, deadline, 0);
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
    injections: &'static str,
    safe: fn(&str) -> bool,
    compiled: OnceLock<Option<Compiled>>,
}

struct Compiled {
    language: Language,
    query: Query,
    kinds: Vec<Option<Option<Kind>>>,
    local: Vec<bool>,
    injections: Query,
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
            injections: "",
            safe: |_| true,
            compiled: OnceLock::new(),
        }
    }

    const fn injecting(mut self, injections: &'static str) -> Grammar {
        self.injections = injections;
        self
    }

    const fn guarded(mut self, safe: fn(&str) -> bool) -> Grammar {
        self.safe = safe;
        self
    }

    fn compiled(&self) -> Option<&Compiled> {
        self.compiled.get_or_init(|| self.compile()).as_ref()
    }

    fn compile(&self) -> Option<Compiled> {
        let started = Instant::now();
        let language = (self.language)();
        let compile = |source: &str| {
            Query::new(&language, source)
                .inspect_err(|error| {
                    warn!(language = self.name, error = %error, "grammar failed to load");
                })
                .ok()
        };
        let query = compile(&self.highlights.join("\n"))?;
        let injections = compile(self.injections)?;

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
            injections,
        })
    }
}

// a later capture paints over an earlier one, so "ours" goes last
static GRAMMARS: [Grammar; 26] = [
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
    Grammar::new(
        "python",
        || tree_sitter_python::LANGUAGE.into(),
        &[
            tree_sitter_python::HIGHLIGHTS_QUERY,
            "(call function: (attribute attribute: (identifier) @function.method))",
        ],
    )
    .guarded(python_safe),
    Grammar::new(
        "yaml",
        || tree_sitter_yaml::LANGUAGE.into(),
        &[tree_sitter_yaml::HIGHLIGHTS_QUERY],
    )
    .guarded(yaml_safe),
    Grammar::new(
        "html",
        || tree_sitter_html::LANGUAGE.into(),
        &[tree_sitter_html::HIGHLIGHTS_QUERY],
    )
    .injecting(tree_sitter_html::INJECTIONS_QUERY),
    Grammar::new(
        "markdown",
        || tree_sitter_md::LANGUAGE.into(),
        &["(atx_heading) @text.title"],
    )
    .injecting(
        r#"
(fenced_code_block (info_string (language) @injection.language) (code_fence_content) @injection.content)
((inline) @injection.content (#set! injection.language "markdown_inline"))
((html_block) @injection.content (#set! injection.language "html"))
((minus_metadata) @injection.content (#set! injection.language "yaml"))
((plus_metadata) @injection.content (#set! injection.language "toml"))
"#,
    ),
    Grammar::new(
        "markdown_inline",
        || tree_sitter_md::INLINE_LANGUAGE.into(),
        &["(code_span) @text.literal"],
    ),
    Grammar::new(
        "c",
        || tree_sitter_c::LANGUAGE.into(),
        &[tree_sitter_c::HIGHLIGHT_QUERY],
    ),
    Grammar::new(
        "cpp",
        || tree_sitter_cpp::LANGUAGE.into(),
        &[
            tree_sitter_c::HIGHLIGHT_QUERY,
            tree_sitter_cpp::HIGHLIGHT_QUERY,
        ],
    ),
    Grammar::new(
        "java",
        || tree_sitter_java::LANGUAGE.into(),
        &[tree_sitter_java::HIGHLIGHTS_QUERY],
    ),
    Grammar::new(
        "csharp",
        || tree_sitter_c_sharp::LANGUAGE.into(),
        &[tree_sitter_c_sharp::HIGHLIGHTS_QUERY],
    ),
    Grammar::new(
        "ruby",
        || tree_sitter_ruby::LANGUAGE.into(),
        &[tree_sitter_ruby::HIGHLIGHTS_QUERY],
    )
    .guarded(ruby_safe),
    Grammar::new(
        "php",
        || tree_sitter_php::LANGUAGE_PHP.into(),
        &[tree_sitter_php::HIGHLIGHTS_QUERY],
    ),
    Grammar::new(
        "php_only",
        || tree_sitter_php::LANGUAGE_PHP_ONLY.into(),
        &[tree_sitter_php::HIGHLIGHTS_QUERY],
    ),
    Grammar::new(
        "swift",
        || tree_sitter_swift::LANGUAGE.into(),
        &[tree_sitter_swift::HIGHLIGHTS_QUERY],
    ),
    Grammar::new(
        "kotlin",
        || tree_sitter_kotlin_sg::LANGUAGE.into(),
        &[tree_sitter_kotlin_sg::HIGHLIGHTS_QUERY],
    )
    .guarded(kotlin_safe),
    Grammar::new(
        "lua",
        || tree_sitter_lua::LANGUAGE.into(),
        &[tree_sitter_lua::HIGHLIGHTS_QUERY],
    ),
    Grammar::new(
        "sql",
        || tree_sitter_sequel::LANGUAGE.into(),
        &[tree_sitter_sequel::HIGHLIGHTS_QUERY],
    ),
    Grammar::new(
        "diff",
        || tree_sitter_diff::LANGUAGE.into(),
        &[tree_sitter_diff::HIGHLIGHTS_QUERY],
    ),
];

fn grammar_named(name: &str, text: &str) -> Option<&'static Grammar> {
    // most hunks and many fences start inside PHP code, without its opening tag
    let name = match name {
        "php" if !text.contains("<?php") && !text.contains("<?=") => "php_only",
        _ => name,
    };
    GRAMMARS.iter().find(|grammar| grammar.name == name)
}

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

fn fence_language(name: &str) -> &str {
    match name {
        "rs" => "rust",
        "js" | "jsx" => "javascript",
        "ts" => "typescript",
        "py" => "python",
        "sh" | "shell" => "bash",
        "yml" => "yaml",
        "md" => "markdown",
        "jsonc" => "json",
        "golang" => "go",
        "c++" => "cpp",
        "cs" | "c#" => "csharp",
        "rb" => "ruby",
        "kt" => "kotlin",
        "patch" => "diff",
        _ => name,
    }
}

// too deep for a scanner's saved state ends the process: YAML at 254 levels, Python at 384
fn yaml_safe(text: &str) -> bool {
    text.split(['\n', '\r']).enumerate().all(|(row, line)| {
        let line = line.as_bytes();
        let indicator = |at: usize| {
            matches!(line[at], b'-' | b'?' | b':')
                && matches!(line.get(at + 1), None | Some(b' ' | b'\t' | 0))
        };
        let lead = (0..line.len())
            .find(|&at| !(matches!(line[at], b' ' | b'\t' | b'>') || indicator(at)))
            .unwrap_or(line.len());
        let rest = (lead..line.len()).filter(|&at| indicator(at)).count();
        // past that its row or column counter wraps, and nesting starts over from below zero
        row <= i16::MAX as usize
            && line.len() <= i16::MAX as usize
            && 2 * lead + rest <= MAX_YAML_NESTING
    })
}

fn python_safe(text: &str) -> bool {
    let mut width = 0;
    let mut continued = false;
    text.bytes().all(|byte| {
        match byte {
            b' ' => width += 1,
            b'\t' => width += 8,
            b'\\' => {}
            b'\r' | b'\n' if continued => {}
            _ => width = 0,
        }
        // a continuation's line break can be CRLF
        continued = byte == b'\\' || (continued && byte == b'\r');
        width <= MAX_PYTHON_INDENT
    })
}

// Ruby's scanner overflows with many open literals plus a heredoc, or a long heredoc word
fn ruby_safe(text: &str) -> bool {
    let bytes = text.as_bytes();
    let openers = bytes
        .iter()
        .filter(|byte| matches!(byte, b'"' | b'\'' | b'`' | b'/' | b'%'))
        .count();
    let mut heredocs = 0;
    for (at, _) in text.match_indices('<') {
        let Some(rest) = bytes[at + 1..].strip_prefix(b"<") else {
            continue;
        };
        let rest = match rest {
            [b'-' | b'~', rest @ ..] => rest,
            _ => rest,
        };
        let word = match rest {
            [quote @ (b'"' | b'\'' | b'`'), word @ ..] => {
                word.iter().take_while(|&byte| byte != quote).count()
            }
            _ => rest
                .iter()
                .take_while(|&&byte| {
                    byte.is_ascii_alphanumeric() || byte == b'_' || !byte.is_ascii()
                })
                .count(),
        };
        // `a << 1` opens no heredoc
        if word == 0 {
            continue;
        }
        if word > MAX_RUBY_HEREDOC_WORD {
            return false;
        }
        heredocs += 4 + word;
    }
    heredocs == 0 || 5 * openers + heredocs <= MAX_RUBY_STATE
}

// Kotlin's scanner aborts at 513 nested strings, and nesting takes a `$` each
fn kotlin_safe(text: &str) -> bool {
    text.bytes().filter(|&byte| byte == b'$').count() <= MAX_KOTLIN_DOLLARS
}

fn paint(
    grammar: &Grammar,
    compiled: &Compiled,
    text: &str,
    kinds: &mut [Option<Kind>],
    deadline: Instant,
    depth: u8,
) -> bool {
    if !(grammar.safe)(text) {
        return true;
    }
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
    let mut reading = |at: usize, _| {
        if Instant::now() >= deadline {
            return &[][..];
        }
        let from = at.min(bytes.len());
        // the empty piece stops a scanner reading ahead; a piece cut inside a char reads a null pointer
        &bytes[from..text.floor_char_boundary(from + READ_SIZE)]
    };
    let Some(tree) = parser.parse_with_options(
        &mut reading,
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

    if depth < MAX_INJECTION_DEPTH && compiled.injections.pattern_count() > 0 {
        let mut querying = |_: &QueryCursorState| check();
        let mut cursor = QueryCursor::new();
        let mut matches = cursor.matches_with_options(
            &compiled.injections,
            tree.root_node(),
            bytes,
            QueryCursorOptions::new().progress_callback(&mut querying),
        );
        while let Some(found) = matches.next() {
            let mut language = compiled
                .injections
                .property_settings(found.pattern_index)
                .first()
                .and_then(|property| property.value.as_deref())
                .map(str::to_owned);
            let mut content = None;
            for capture in found.captures() {
                let range = capture.node.byte_range();
                match compiled.injections.capture_names()[capture.index as usize] {
                    "injection.language" => language = Some(text[range].to_ascii_lowercase()),
                    "injection.content" => content = Some(range),
                    _ => {}
                }
            }

            let (Some(language), Some(content)) = (language, content) else {
                continue;
            };
            let Some(grammar) = grammar_named(fence_language(&language), &text[content.clone()])
            else {
                continue;
            };
            let Some(compiled) = grammar.compiled() else {
                continue;
            };
            let (text, kinds) = (&text[content.clone()], &mut kinds[content]);
            if !paint(grammar, compiled, text, kinds, deadline, depth + 1) {
                return false;
            }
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
