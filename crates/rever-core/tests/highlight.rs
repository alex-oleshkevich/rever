use std::ops::Range;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use rever_core::{Highlights, Kind, Spans};

const TWO_MIB: usize = 2 * 1024 * 1024;
const HOSTILE_BYTES: usize = 8 * 1024;
const LONG_REPEATS: usize = 100_000;
const SLOW_PARSE_REPEATS: usize = 200_000;
const THREADS: usize = 4;
const GENEROUS: Duration = Duration::from_secs(60);
const HOSTILE_LIMIT: Duration = Duration::from_secs(2);
const DEADLINE: Duration = Duration::from_secs(1);
const FIRST_BOUND: Duration = Duration::from_secs(5);
const SECOND_BOUND: Duration = Duration::from_millis(100);
const COLOR_LIMIT: Duration = Duration::from_millis(100);
const PARSE_LIMIT: Duration = Duration::from_millis(10);
const YAML_NESTED: [usize; 3] = [253, 254, 255];
const YAML_ROWS: [usize; 3] = [99, 126, 127];
const YAML_ROWS_SAFE: usize = 99;
const YAML_LAST_SAFE: usize = 50;
const WRAP_COLUMNS: usize = 32_768;
const WRAP_DASHES: usize = 150;
const WRAP_ROWS: usize = 98;
const WRAP_LINES: usize = 65_535;
const LINES_LAST_SAFE: usize = 32_767;
const PYTHON_ROWS: [usize; 3] = [510, 511, 512];
const PYTHON_FSTRINGS: [usize; 3] = [200, 384, 385];
const PYTHON_LAST_SAFE: usize = 200;
const PYTHON_LAST_TABS: usize = 25;
const FSTRING_OPENERS: usize = 255;
const RUBY_QUOTES: [usize; 3] = [202, 203, 204];
const RUBY_LONG_WORD: usize = 300;
const RUBY_STRINGS: usize = 200;
const RUBY_SLASHES_LAST_SAFE: usize = 199;
const RUBY_LETTERS_LAST_SAFE: usize = 255;
const KOTLIN_DOLLARS: [usize; 3] = [512, 513, 514];
const KOTLIN_DOLLARS_LAST_SAFE: usize = 500;
const KOTLIN_OPEN_STRINGS: usize = 600;
const SCANNER_CHARS: usize = 200_000;
const SCANNER_LIMIT: Duration = Duration::from_millis(500);
const SCANNER_BOUND: Duration = Duration::from_secs(5);
const ACCENTS_IN_COMMENT: usize = 3_000;
const ALIGNMENTS: usize = 4;
const EURO_LIMITS_MS: [u64; 4] = [1, 2, 5, 10];
const EUROS_IN_TEXT: usize = 690_000;

// a word, which occurrence of it, and its color
type Word<'a> = (&'a str, usize, Option<Kind>);

fn kind_at(spans: &Spans, byte: usize) -> Option<Kind> {
    spans
        .iter()
        .find(|(range, _)| range.contains(&(byte as u32)))
        .map(|(_, kind)| *kind)
}

fn occurrence(text: &str, word: &str, nth: usize) -> Range<usize> {
    let (start, _) = text
        .match_indices(word)
        .nth(nth)
        .unwrap_or_else(|| panic!("{word:?} occurrence {nth} is not in {text:?}"));
    start..start + word.len()
}

fn assert_well_formed(context: &str, text: &str, spans: &Spans) {
    let mut end = 0;
    for (range, _) in spans.iter() {
        let (start, stop) = (range.start as usize, range.end as usize);
        assert!(
            start >= end,
            "{context}: {range:?} starts before the previous span ends"
        );
        assert!(start < stop, "{context}: {range:?} is empty");
        assert!(
            stop <= text.len(),
            "{context}: {range:?} ends past the text"
        );
        assert!(
            text.is_char_boundary(start) && text.is_char_boundary(stop),
            "{context}: {range:?} splits a character"
        );
        end = stop;
    }
}

fn assert_words(context: &str, text: &str, spans: &Spans, words: &[Word]) {
    for &(word, nth, kind) in words {
        let range = occurrence(text, word, nth);
        let got: Vec<Option<Kind>> = range.clone().map(|byte| kind_at(spans, byte)).collect();
        assert_eq!(
            got,
            vec![kind; range.len()],
            "{context}: {word:?} occurrence {nth}"
        );
    }
}

fn assert_in_markdown(
    highlights: &Highlights,
    label: &str,
    head: &str,
    tail: &str,
    text: &str,
    refused: bool,
) {
    let markdown = format!("{head}{text}{tail}");
    let spans = highlights.highlight("markdown", &markdown);
    assert_words(
        label,
        &markdown,
        &spans,
        &[("# T", 0, Some(Kind::Function))],
    );
    if refused {
        let body = head.len()..head.len() + text.len();
        assert!(
            body.clone().all(|byte| kind_at(&spans, byte).is_none()),
            "{label}: a refused byte is colored"
        );
    }
}

#[test]
fn every_language_colors_its_sample() {
    // AC 1: each sample has its words in their colors.
    // GIVEN the nine languages of AC 1 with their samples
    // WHEN each sample is highlighted with a limit of 60 s
    // THEN every byte of the first occurrence of each listed word has its kind
    // AND a word listed as plain has no color on any byte
    // Superseded 2026-12-23 (E7): the table also has the python, yaml, html and markdown samples of AC 17.
    let highlights = Highlights::new(GENEROUS);
    let cases: &[(&str, &str, &[Word])] = &[
        (
            "rust",
            "#[derive(Debug)]\nfn main() { let x = vec![1]; log(\"s\"); } // c\n",
            &[
                ("#", 0, Some(Kind::Macro)),
                ("fn", 0, Some(Kind::Keyword)),
                ("main", 0, Some(Kind::Function)),
                ("x", 0, None),
                ("vec", 0, Some(Kind::Macro)),
                ("1", 0, Some(Kind::Number)),
                ("\"s\"", 0, Some(Kind::String)),
                ("// c", 0, Some(Kind::Comment)),
            ],
        ),
        (
            "go",
            "func main() { x := \"s\" } // c\n",
            &[
                ("func", 0, Some(Kind::Keyword)),
                ("main", 0, Some(Kind::Function)),
                ("x", 0, None),
                ("\"s\"", 0, Some(Kind::String)),
                ("// c", 0, Some(Kind::Comment)),
            ],
        ),
        (
            "json",
            "{\"a\": \"s\", \"b\": 1, \"c\": true}",
            &[
                ("\"a\"", 0, None),
                ("\"s\"", 0, Some(Kind::String)),
                ("1", 0, Some(Kind::Number)),
                ("true", 0, Some(Kind::Number)),
            ],
        ),
        (
            "toml",
            "[t]\na = \"s\"\nb = 1 # c\n",
            &[
                ("t", 0, Some(Kind::Type)),
                ("a", 0, None),
                ("\"s\"", 0, Some(Kind::String)),
                ("1", 0, Some(Kind::Number)),
                ("# c", 0, Some(Kind::Comment)),
            ],
        ),
        (
            "rust",
            "fn f() { match x { Some(y) => Some(y) } }",
            &[("Some", 0, Some(Kind::Type)), ("Some", 1, Some(Kind::Type))],
        ),
        (
            "javascript",
            "console.log(1)",
            &[("console", 0, None), ("log", 0, Some(Kind::Function))],
        ),
        (
            "css",
            "// c\np { color: red; }",
            &[("// c", 0, Some(Kind::Comment))],
        ),
        (
            "css",
            "p { color: #fff; width: 1px; } /* c */\n",
            &[
                ("p", 0, Some(Kind::Type)),
                ("color", 0, None),
                ("fff", 0, Some(Kind::String)),
                ("1", 0, Some(Kind::Number)),
                ("/* c */", 0, Some(Kind::Comment)),
            ],
        ),
        (
            "bash",
            "if run; then echo \"s\"; fi # c\n",
            &[
                ("if", 0, Some(Kind::Keyword)),
                ("run", 0, Some(Kind::Function)),
                ("\"s\"", 0, Some(Kind::String)),
                ("# c", 0, Some(Kind::Comment)),
            ],
        ),
        (
            "javascript",
            "const f = () => run(\"s\", 1, true); // c\n",
            &[
                ("const", 0, Some(Kind::Keyword)),
                ("f", 0, Some(Kind::Function)),
                ("run", 0, Some(Kind::Function)),
                ("\"s\"", 0, Some(Kind::String)),
                ("1", 0, Some(Kind::Number)),
                ("true", 0, Some(Kind::Number)),
                ("// c", 0, Some(Kind::Comment)),
            ],
        ),
        (
            "typescript",
            "interface A { b: string } // c\n",
            &[
                ("interface", 0, Some(Kind::Keyword)),
                ("A", 0, Some(Kind::Type)),
                ("b", 0, None),
                ("string", 0, Some(Kind::Type)),
                ("// c", 0, Some(Kind::Comment)),
            ],
        ),
        (
            "tsx",
            "const a = <div id=\"x\">hi</div>;\n",
            &[
                ("const", 0, Some(Kind::Keyword)),
                ("div", 0, Some(Kind::Type)),
                ("id", 0, Some(Kind::Macro)),
                ("\"x\"", 0, Some(Kind::String)),
            ],
        ),
        (
            "python",
            "def run(a):\n    return a.go(\"s\", 1)  # c\n",
            &[
                ("def", 0, Some(Kind::Keyword)),
                ("run", 0, Some(Kind::Function)),
                ("go", 0, Some(Kind::Function)),
                ("\"s\"", 0, Some(Kind::String)),
                ("1", 0, Some(Kind::Number)),
                ("# c", 0, Some(Kind::Comment)),
            ],
        ),
        (
            "yaml",
            "a: \"s\"\nb: 1\nc: true # c\n",
            &[
                ("a", 0, None),
                ("\"s\"", 0, Some(Kind::String)),
                ("1", 0, Some(Kind::Number)),
                ("true", 0, Some(Kind::Number)),
                ("# c", 0, Some(Kind::Comment)),
            ],
        ),
        (
            "html",
            "<p id=\"x\">t</p><script>let a = 1;</script><!-- c -->\n",
            &[
                ("p", 0, Some(Kind::Type)),
                ("id", 0, Some(Kind::Macro)),
                ("x", 0, Some(Kind::String)),
                ("let", 0, Some(Kind::Keyword)),
                ("1", 0, Some(Kind::Number)),
                ("<!-- c -->", 0, Some(Kind::Comment)),
            ],
        ),
        (
            "markdown",
            "# Title\n\nText `code`\n\n```rust\nfn main() {}\n```\n",
            &[
                ("# Title", 0, Some(Kind::Function)),
                ("Text", 0, None),
                ("code", 0, Some(Kind::String)),
                ("fn", 0, Some(Kind::Keyword)),
                ("main", 0, Some(Kind::Function)),
            ],
        ),
    ];
    for (language, text, expected) in cases {
        let spans = highlights.highlight(language, text);
        for &(word, nth, kind) in expected.iter() {
            let range = occurrence(text, word, nth);
            let got: Vec<Option<Kind>> = range.clone().map(|byte| kind_at(&spans, byte)).collect();
            assert_eq!(
                got,
                vec![kind; range.len()],
                "{language}: {word:?} occurrence {nth} in {text:?}"
            );
        }
    }
}

#[test]
fn slice_three_languages_color_their_samples() {
    // AC 1 for the eleven languages of slice 3.
    // GIVEN the eleven samples of slice 3 with their words
    // WHEN each sample is highlighted with a limit of 60 s
    // THEN every byte of the first occurrence of each listed word has its kind
    // AND a word listed as plain has no color on any byte
    let highlights = Highlights::new(GENEROUS);
    let cases: &[(&str, &str, &[Word])] = &[
        (
            "c",
            "int main(void) { return 1; } // c\n",
            &[
                ("int", 0, Some(Kind::Type)),
                ("main", 0, Some(Kind::Function)),
                ("return", 0, Some(Kind::Keyword)),
                ("1", 0, Some(Kind::Number)),
                ("// c", 0, Some(Kind::Comment)),
            ],
        ),
        (
            "cpp",
            "class A { int b; }; // c\n",
            &[
                ("class", 0, Some(Kind::Keyword)),
                ("A", 0, Some(Kind::Type)),
                ("int", 0, Some(Kind::Type)),
                ("// c", 0, Some(Kind::Comment)),
            ],
        ),
        (
            "java",
            "class A { int f() { return 1; } } // c\n",
            &[
                ("class", 0, Some(Kind::Keyword)),
                ("A", 0, Some(Kind::Type)),
                ("int", 0, Some(Kind::Type)),
                ("f", 0, Some(Kind::Function)),
                ("1", 0, Some(Kind::Number)),
                ("// c", 0, Some(Kind::Comment)),
            ],
        ),
        (
            "csharp",
            "class A { int F() { return 1; } } // c\n",
            &[
                ("class", 0, Some(Kind::Keyword)),
                ("A", 0, Some(Kind::Type)),
                ("int", 0, Some(Kind::Type)),
                ("F", 0, Some(Kind::Function)),
                ("1", 0, Some(Kind::Number)),
                ("// c", 0, Some(Kind::Comment)),
            ],
        ),
        (
            "ruby",
            "def run(a)\n  a.go(\"s\", 1)\nend # c\n",
            &[
                ("def", 0, Some(Kind::Keyword)),
                ("run", 0, Some(Kind::Function)),
                ("a", 0, None),
                ("go", 0, Some(Kind::Function)),
                ("\"s\"", 0, Some(Kind::String)),
                ("1", 0, Some(Kind::Number)),
                ("# c", 0, Some(Kind::Comment)),
            ],
        ),
        (
            "php",
            "<?php\nfunction run() { return \"s\"; } // c\n",
            &[
                ("function", 0, Some(Kind::Keyword)),
                ("run", 0, Some(Kind::Function)),
                ("\"s\"", 0, Some(Kind::String)),
                ("// c", 0, Some(Kind::Comment)),
            ],
        ),
        (
            "swift",
            "func run() { let a = \"s\" } // c\n",
            &[
                ("func", 0, Some(Kind::Keyword)),
                ("run", 0, Some(Kind::Function)),
                ("let", 0, Some(Kind::Keyword)),
                ("\"s\"", 0, Some(Kind::String)),
                ("// c", 0, Some(Kind::Comment)),
            ],
        ),
        (
            "kotlin",
            "fun run() { val a = \"s\" } // c\n",
            &[
                ("fun", 0, Some(Kind::Keyword)),
                ("run", 0, Some(Kind::Function)),
                ("val", 0, Some(Kind::Keyword)),
                ("\"s\"", 0, Some(Kind::String)),
                ("// c", 0, Some(Kind::Comment)),
            ],
        ),
        (
            "lua",
            "local function run() return \"s\" end -- c\n",
            &[
                ("local", 0, Some(Kind::Keyword)),
                ("function", 0, Some(Kind::Keyword)),
                ("run", 0, Some(Kind::Function)),
                ("\"s\"", 0, Some(Kind::String)),
                ("-- c", 0, Some(Kind::Comment)),
            ],
        ),
        (
            "sql",
            "SELECT a FROM t WHERE b = 1; -- c\n",
            &[
                ("SELECT", 0, Some(Kind::Keyword)),
                ("t", 0, Some(Kind::Type)),
                ("1", 0, Some(Kind::Number)),
                ("-- c", 0, Some(Kind::Comment)),
            ],
        ),
        (
            "diff",
            "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-old\n+new\n",
            &[
                ("@@ -1 +1 @@", 0, Some(Kind::Macro)),
                ("-old", 0, Some(Kind::Keyword)),
                ("+new", 0, Some(Kind::String)),
            ],
        ),
    ];
    for (language, text, words) in cases {
        let spans = highlights.highlight(language, text);
        assert_words(language, text, &spans, words);
    }
}

#[test]
fn unknown_languages_stay_plain() {
    // AC 2: an unknown language or an empty text has no spans.
    // GIVEN the pairs make/"a: b", text/"fn", ""/"fn" and rust/""
    // WHEN each pair is highlighted
    // THEN each returns no spans
    let highlights = Highlights::new(GENEROUS);
    for (language, text) in [("make", "a: b"), ("text", "fn"), ("", "fn"), ("rust", "")] {
        assert_eq!(
            highlights.highlight(language, text).to_vec(),
            vec![],
            "{language:?} with {text:?}"
        );
    }
}

#[test]
fn text_over_two_mebibytes_stays_plain() {
    // AC 3: a json text over 2 MiB has no spans, one at the limit is colored.
    // GIVEN a json text: a quote, n times a, a quote, with n = 2_097_150
    // WHEN it is highlighted, then the same with n = 2_097_151
    // THEN the first returns one String span over the whole text
    // AND the second returns no spans
    let highlights = Highlights::new(GENEROUS);
    let at_limit = format!("\"{}\"", "a".repeat(TWO_MIB - 2));
    assert_eq!(
        highlights.highlight("json", &at_limit).to_vec(),
        vec![(0..TWO_MIB as u32, Kind::String)]
    );
    let over_limit = format!("\"{}\"", "a".repeat(TWO_MIB - 1));
    assert_eq!(highlights.highlight("json", &over_limit).to_vec(), vec![]);
}

#[test]
fn a_slow_text_stays_plain() {
    // AC 4: a text that runs out of time has no spans, and a second try is cached.
    // GIVEN a limit of 1 s and the rust grammar loaded
    // AND the text "fn a() {}" with a newline, then "- " repeated 100_000 times
    // WHEN it is highlighted as rust, then the same text again
    // THEN both return no spans
    // AND the first takes under 5 s, the second under 100 ms
    let highlights = Highlights::new(DEADLINE);
    highlights.highlight("rust", "fn main() {}");
    let text = "fn a() {}\n".to_owned() + &"- ".repeat(LONG_REPEATS);
    let started = Instant::now();
    let first = highlights.highlight("rust", &text);
    let first_took = started.elapsed();
    let started = Instant::now();
    let second = highlights.highlight("rust", &text);
    let second_took = started.elapsed();
    assert_eq!(first.to_vec(), vec![]);
    assert_eq!(second.to_vec(), vec![]);
    assert!(first_took < FIRST_BOUND, "first try took {first_took:?}");
    assert!(
        second_took < SECOND_BOUND,
        "second try took {second_took:?}"
    );
}

#[test]
fn a_slow_parse_stops_too() {
    // AC 4a: a text that the parser itself is slow on stays plain, not only one with a slow query.
    // GIVEN "a<" repeated 200_000 times, highlighted as typescript in the time it takes
    // WHEN it is highlighted with a limit of 10 ms
    // THEN it returns no spans, in less than a quarter of that time
    let text = "a<".repeat(SLOW_PARSE_REPEATS);
    let timed = |limit| {
        let highlights = Highlights::new(limit);
        highlights.highlight("typescript", "let a = 1;");
        let started = Instant::now();
        (highlights.highlight("typescript", &text), started.elapsed())
    };

    let (_, full) = timed(GENEROUS);
    let (spans, took) = timed(PARSE_LIMIT);

    assert!(spans.is_empty());
    assert!(took < full / 4, "{took:?} of {full:?}");
}

#[test]
fn four_slow_texts_end_the_colors_of_a_review() {
    // AC 5: after four slow texts of one review, later texts stay plain.
    // GIVEN a limit of 100 ms
    // WHEN "fn main() {}" is highlighted as rust
    // AND "- " repeated 100_000 + i times, for i = 0 to 2
    // AND "fn c() {}"
    // AND "- " repeated 100_003 times
    // AND "fn b() {}", then "fn main() {}" again
    // THEN the first returns Keyword 0..2 and Function 3..7
    // AND the four long texts return no spans
    // AND "fn c() {}" returns Keyword 0..2 and Function 3..4
    // AND "fn b() {}" returns no spans
    // AND the last is the same Arc as the first
    let highlights = Highlights::new(COLOR_LIMIT);
    let first = highlights.highlight("rust", "fn main() {}");
    let slow: Vec<Spans> = (0..3)
        .map(|i| highlights.highlight("rust", &"- ".repeat(LONG_REPEATS + i)))
        .collect();
    let c = highlights.highlight("rust", "fn c() {}");
    let fourth = highlights.highlight("rust", &"- ".repeat(LONG_REPEATS + 3));
    let b = highlights.highlight("rust", "fn b() {}");
    let again = highlights.highlight("rust", "fn main() {}");
    assert_eq!(
        first.to_vec(),
        vec![(0..2, Kind::Keyword), (3..7, Kind::Function)]
    );
    for spans in slow.iter().chain([&fourth]) {
        assert_eq!(spans.to_vec(), vec![]);
    }
    assert_eq!(
        c.to_vec(),
        vec![(0..2, Kind::Keyword), (3..4, Kind::Function)]
    );
    assert_eq!(b.to_vec(), vec![]);
    assert!(Arc::ptr_eq(&again, &first));
}

#[test]
fn one_slow_text_counts_once() {
    // AC 5a: four threads at one slow text count as one slow text.
    // GIVEN a limit of 100 ms, the rust grammar loaded
    // AND "- " repeated 100_000 times
    // WHEN four threads highlight that text as rust at once
    // AND "fn b() {}" is highlighted after they end
    // THEN each of the four returns no spans
    // AND "fn b() {}" returns Keyword 0..2 and Function 3..4
    let highlights = Highlights::new(COLOR_LIMIT);
    highlights.highlight("rust", "fn main() {}");
    let text = "- ".repeat(LONG_REPEATS);
    let slow: Vec<Spans> = thread::scope(|scope| {
        let handles: Vec<_> = (0..THREADS)
            .map(|_| scope.spawn(|| highlights.highlight("rust", &text)))
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().expect("a thread ended with a panic"))
            .collect()
    });
    for spans in &slow {
        assert_eq!(spans.to_vec(), vec![]);
    }
    let after = highlights.highlight("rust", "fn b() {}");
    assert_eq!(
        after.to_vec(),
        vec![(0..2, Kind::Keyword), (3..4, Kind::Function)]
    );
}

#[test]
fn the_cache_serves_a_text_again() {
    // AC 6: a text highlighted twice gets the same colors, the same Arc.
    // GIVEN the json text "1"
    // WHEN it is highlighted twice with a limit of 60 s
    // THEN both return a Number span over 0..1
    // AND the second is the same Arc as the first
    let highlights = Highlights::new(GENEROUS);
    let first = highlights.highlight("json", "1");
    let second = highlights.highlight("json", "1");
    assert_eq!(first.to_vec(), vec![(0..1, Kind::Number)]);
    assert_eq!(second.to_vec(), vec![(0..1, Kind::Number)]);
    assert!(Arc::ptr_eq(&second, &first));
}

#[test]
fn the_cache_keeps_languages_apart() {
    // AC 6a: one text in two languages has the colors of each.
    // GIVEN "1" highlighted as json
    // WHEN "1" is highlighted as bash
    // THEN json gave a Number and bash gives a Function, the name of a command
    let highlights = Highlights::new(GENEROUS);

    let json = highlights.highlight("json", "1");
    let bash = highlights.highlight("bash", "1");

    assert_eq!(*json, [(0..1, Kind::Number)]);
    assert_eq!(*bash, [(0..1, Kind::Function)]);
}

#[test]
fn hostile_text_never_breaks_the_highlighter() {
    // AC 7: hostile text in every language gives well-formed spans.
    // GIVEN the nine languages of AC 1, and python, yaml, html and markdown
    // AND each hostile input repeated to about 8 KB
    // WHEN each pair is highlighted with a limit of 2 s, in a fresh Highlights
    // THEN the spans are in order, do not overlap and are not empty
    // AND they end within the text
    // AND they start and end on character boundaries
    // Superseded 2026-12-23 (E7): the list also has the eleven languages of slice 3.
    let languages = [
        "rust",
        "go",
        "json",
        "toml",
        "javascript",
        "css",
        "bash",
        "typescript",
        "tsx",
        "python",
        "yaml",
        "html",
        "markdown",
        "c",
        "cpp",
        "java",
        "csharp",
        "ruby",
        "php",
        "swift",
        "kotlin",
        "lua",
        "sql",
        "diff",
    ];
    let pieces = [
        "(",
        "[{",
        "<a ",
        "\"",
        "/*",
        "```\n",
        "${",
        "#{",
        "a: &a [*a, ",
        "fn f<",
        "- ",
        "> ",
        "<<A ",
        "\"${",
        "\"#{",
        "\u{0}",
        "\u{E9}\u{202E}\u{1F600}\r\n",
    ];
    for language in languages {
        for piece in pieces {
            let text = piece.repeat(HOSTILE_BYTES / piece.len());
            let spans = Highlights::new(HOSTILE_LIMIT).highlight(language, &text);
            assert_well_formed(&format!("{language} with {piece:?}"), &text, &spans);
        }
    }
}

#[test]
fn markdown_colors_its_fences_and_headings() {
    // AC 18: a fence names its language, a heading is a title, a code span is a string.
    // GIVEN markdown "```JS\nlet a = 1;\n```\n"
    // AND markdown "```nope\nlet a = 1;\n```\n"
    // AND markdown "## `foo` option\n"
    // AND markdown "---\na: \"s\"\n---\n"
    // AND markdown "+++\na = \"s\"\n+++\n"
    // AND markdown "<div><script>let a = 1;</script></div>\n"
    // WHEN each is highlighted with a limit of 60 s
    // THEN "let" in the first is Keyword
    // AND "let" in the second is plain
    // AND "foo" in the third is String and "option" is Function
    // AND "s" in the fourth and in the fifth is String
    // AND "div" in the sixth is Type and "let" is Keyword
    let highlights = Highlights::new(GENEROUS);
    let cases: &[(&str, &[Word])] = &[
        (
            "```JS\nlet a = 1;\n```\n",
            &[("let", 0, Some(Kind::Keyword))],
        ),
        ("```nope\nlet a = 1;\n```\n", &[("let", 0, None)]),
        (
            "## `foo` option\n",
            &[
                ("foo", 0, Some(Kind::String)),
                ("option", 0, Some(Kind::Function)),
            ],
        ),
        ("---\na: \"s\"\n---\n", &[("\"s\"", 0, Some(Kind::String))]),
        ("+++\na = \"s\"\n+++\n", &[("\"s\"", 0, Some(Kind::String))]),
        (
            "<div><script>let a = 1;</script></div>\n",
            &[
                ("div", 0, Some(Kind::Type)),
                ("let", 0, Some(Kind::Keyword)),
            ],
        ),
    ];
    for (text, words) in cases {
        let spans = highlights.highlight("markdown", text);
        assert_words(&format!("{text:?}"), text, &spans, words);
    }
}

#[test]
fn markdown_colors_the_fences_of_slice_three() {
    // AC 18 for the fence names of slice 3: each names its language and its inner text is colored.
    // GIVEN markdown fences named c++, cs, c#, rb, kt and patch, each with a sample of its language
    // WHEN each is highlighted with a limit of 60 s
    // THEN each listed word is colored as in the sample of its language
    let highlights = Highlights::new(GENEROUS);
    let cases: &[(&str, &[Word])] = &[
        (
            "```c++\nclass A { int b; }; // c\n```\n",
            &[
                ("class", 0, Some(Kind::Keyword)),
                ("int", 0, Some(Kind::Type)),
            ],
        ),
        (
            "```cs\nclass A { int F() { return 1; } } // c\n```\n",
            &[
                ("class", 0, Some(Kind::Keyword)),
                ("F", 0, Some(Kind::Function)),
            ],
        ),
        (
            "```c#\nclass A { int F() { return 1; } } // c\n```\n",
            &[
                ("class", 0, Some(Kind::Keyword)),
                ("F", 0, Some(Kind::Function)),
            ],
        ),
        (
            "```rb\ndef run(a)\n  a.go(\"s\", 1)\nend # c\n```\n",
            &[
                ("def", 0, Some(Kind::Keyword)),
                ("run", 0, Some(Kind::Function)),
                ("\"s\"", 0, Some(Kind::String)),
            ],
        ),
        (
            "```kt\nfun run() { val a = \"s\" } // c\n```\n",
            &[
                ("fun", 0, Some(Kind::Keyword)),
                ("val", 0, Some(Kind::Keyword)),
            ],
        ),
        (
            "```patch\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-old\n+new\n```\n",
            &[
                ("@@ -1 +1 @@", 0, Some(Kind::Macro)),
                ("+new", 0, Some(Kind::String)),
            ],
        ),
    ];
    for (text, words) in cases {
        let spans = highlights.highlight("markdown", text);
        assert_words(&format!("{text:?}"), text, &spans, words);
    }
}

#[test]
fn deep_yaml_stays_plain() {
    // AC 19: deep yaml ends no process and stays plain, alone and in markdown.
    // GIVEN yaml "- " repeated n times, then "a", for n = 253, 254 and 255
    // AND yaml rows for d = 0 to m: d spaces, "a:", a line feed, d spaces, "-", a line feed; then m + 1 spaces and "\"s\"", for m = 99, 126 and 127
    // AND each text alone, in a markdown fence "# T\n\n```yaml\n" + text + "\n```\n", and as front matter "---\n" + text + "\n---\n\n# T\n"
    // WHEN each is highlighted with a limit of 60 s
    // THEN no text ends the process
    // AND alone every text but m = 99 returns no spans, and that one has its string
    // AND in both markdown forms "# T" is Function
    // AND no byte of a refused text is in a span
    let highlights = Highlights::new(GENEROUS);
    let rows = |depth: usize| -> String {
        let rows: String = (0..=depth)
            .map(|d| {
                let pad = " ".repeat(d);
                format!("{pad}a:\n{pad}-\n")
            })
            .collect();
        format!("{rows}{}\"s\"", " ".repeat(depth + 1))
    };
    let mut cases: Vec<(String, String, bool)> = YAML_NESTED
        .iter()
        .map(|&n| (format!("{n} dashes"), "- ".repeat(n) + "a", true))
        .collect();
    cases.extend(
        YAML_ROWS
            .iter()
            .map(|&m| (format!("rows to {m}"), rows(m), m != YAML_ROWS_SAFE)),
    );
    for (label, text, refused) in &cases {
        let alone = highlights.highlight("yaml", text);
        let strings = if *refused { 0 } else { 1 };
        assert_eq!(alone.len(), strings, "{label} alone");
        assert_in_markdown(
            &highlights,
            &format!("{label} in a fence"),
            "# T\n\n```yaml\n",
            "\n```\n",
            text,
            *refused,
        );
        assert_in_markdown(
            &highlights,
            &format!("{label} as front matter"),
            "---\n",
            "\n---\n\n# T\n",
            text,
            *refused,
        );
    }
}

#[test]
fn yaml_columns_never_wrap() {
    // AC 19a: a text whose columns wrap in the scanner stays plain, it would end the process.
    // GIVEN a byte order mark, 32_768 spaces, "- " repeated 150 times and a line feed
    // AND rows for d = 0 to 97: d spaces, "?", a line feed, d spaces, "-", a line feed
    // AND the same with 32_768 times "a" in quotes and a space in place of the mark and the spaces
    // WHEN each is highlighted as yaml, alone and in a markdown fence, with a limit of 60 s
    // THEN no text ends the process
    // AND alone each returns no spans
    // AND a byte order mark before "a: \"s\"" leaves the string its color
    let highlights = Highlights::new(GENEROUS);
    let rows: String = (0..WRAP_ROWS)
        .map(|d| format!("{pad}?\n{pad}-\n", pad = " ".repeat(d)))
        .collect();
    let dashes = "- ".repeat(WRAP_DASHES);
    let spaces = format!("\u{feff}{}{dashes}\n{rows}", " ".repeat(WRAP_COLUMNS));
    let quoted = format!("\"{}\" {dashes}\n{rows}", "a".repeat(WRAP_COLUMNS));

    for text in [&spaces, &quoted] {
        assert_eq!(highlights.highlight("yaml", text).to_vec(), vec![]);
        highlights.highlight("markdown", &format!("# T\n\n```yaml\n{text}\n```\n"));
    }
    assert_eq!(
        highlights.highlight("yaml", "\u{feff}a: \"s\"\n").to_vec(),
        vec![(6..9, Kind::String)]
    );
}

#[test]
fn yaml_rows_never_wrap() {
    // AC 19b: a text whose rows wrap in the scanner stays plain, it would end the process.
    // GIVEN rows for d = 0 to 97: d spaces, "?", a line feed, d spaces, "-", a line feed
    // AND line feeds up to 65_535 of them, 98 spaces, "a:", a line feed, and the same rows again
    // WHEN it is highlighted as yaml, alone and in a markdown fence, with a limit of 60 s
    // THEN no text ends the process
    // AND alone it returns no spans
    // AND "\"s\"" after 32_767 line feeds has its color, after 32_768 it has none
    let highlights = Highlights::new(GENEROUS);
    let rows: String = (0..WRAP_ROWS)
        .map(|d| format!("{pad}?\n{pad}-\n", pad = " ".repeat(d)))
        .collect();
    let blank = "\n".repeat(WRAP_LINES - 2 * WRAP_ROWS);
    let text = format!("{rows}{blank}{}a:\n{rows}", " ".repeat(WRAP_ROWS));

    assert_eq!(highlights.highlight("yaml", &text).to_vec(), vec![]);
    highlights.highlight("markdown", &format!("# T\n\n```yaml\n{text}\n```\n"));

    let last = "\n".repeat(LINES_LAST_SAFE) + "\"s\"";
    assert_eq!(highlights.highlight("yaml", &last).len(), 1);
    assert_eq!(
        highlights.highlight("yaml", &format!("\n{last}")).to_vec(),
        vec![]
    );
}

#[test]
fn deep_python_stays_plain() {
    // AC 20: deep python ends no process and stays plain, alone and in a markdown fence.
    // GIVEN python rows for d = 0 to n - 1: d spaces, "if x:", a line feed; then n spaces, the string, a line feed
    // AND the string is "s" for n = 510, 511 and 512
    // AND for n = 200, 384 and 385 the string is "f\"{" repeated 255 times
    // AND each text alone and in a markdown fence "# T\n\n```python\n" + text + "\n```\n"
    // WHEN each is highlighted with a limit of 60 s
    // THEN no text ends the process
    // AND alone every text but n = 200 returns no spans
    // AND n = 200, the one the guard lets through, returns spans
    // AND in the fence "# T" is Function
    // AND no byte of a refused text is in a span
    let highlights = Highlights::new(GENEROUS);
    let rows = |n: usize, string: &str| -> String {
        let defs: String = (0..n)
            .map(|d| format!("{}if x:\n", " ".repeat(d)))
            .collect();
        format!("{defs}{}{string}\n", " ".repeat(n))
    };
    let mut cases: Vec<(String, String, bool)> = PYTHON_ROWS
        .iter()
        .map(|&n| (format!("{n} rows, a string"), rows(n, "\"s\""), true))
        .collect();
    cases.extend(PYTHON_FSTRINGS.iter().map(|&n| {
        let openers = "f\"{".repeat(FSTRING_OPENERS);
        (
            format!("{n} rows, f-strings"),
            rows(n, &openers),
            n != PYTHON_LAST_SAFE,
        )
    }));
    for (label, text, refused) in &cases {
        let alone = highlights.highlight("python", text);
        if *refused {
            assert_eq!(alone.to_vec(), vec![], "{label} alone");
        } else {
            assert!(!alone.is_empty(), "{label} alone");
        }
        assert_in_markdown(
            &highlights,
            &format!("{label} in a fence"),
            "# T\n\n```python\n",
            "\n```\n",
            text,
            *refused,
        );
    }
}

#[test]
fn the_guards_leave_normal_text_alone() {
    // AC 21: the last text each guard lets through is colored, the first it refuses is plain.
    // GIVEN yaml "- " repeated 50 times, then "a"
    // AND yaml "- " repeated 51 times, then "a"
    // AND python "if x:", a line feed, 200 spaces, "pass", a line feed
    // AND python "if x:", a line feed, 201 spaces, "pass", a line feed
    // AND python "if x:", a line feed, 25 tabs, "pass", a line feed, and the same with 26 tabs
    // WHEN each is highlighted with a limit of 60 s
    // THEN the first yaml returns String 100..101
    // AND the second yaml returns no spans
    // AND the first python returns Keyword 0..2 and Keyword 206..210
    // AND the second python returns no spans
    // AND 25 tabs return Keyword 0..2 and Keyword 31..35, 26 return no spans
    let highlights = Highlights::new(GENEROUS);
    let python = |spaces: usize| format!("if x:\n{}pass\n", " ".repeat(spaces));
    assert_eq!(
        highlights
            .highlight("yaml", &("- ".repeat(YAML_LAST_SAFE) + "a"))
            .to_vec(),
        vec![(100..101, Kind::String)]
    );
    assert_eq!(
        highlights
            .highlight("yaml", &("- ".repeat(YAML_LAST_SAFE + 1) + "a"))
            .to_vec(),
        vec![]
    );
    assert_eq!(
        highlights
            .highlight("python", &python(PYTHON_LAST_SAFE))
            .to_vec(),
        vec![(0..2, Kind::Keyword), (206..210, Kind::Keyword)]
    );
    assert_eq!(
        highlights
            .highlight("python", &python(PYTHON_LAST_SAFE + 1))
            .to_vec(),
        vec![]
    );
    let tabs = |tabs: usize| format!("if x:\n{}pass\n", "\t".repeat(tabs));
    assert_eq!(
        highlights
            .highlight("python", &tabs(PYTHON_LAST_TABS))
            .to_vec(),
        vec![(0..2, Kind::Keyword), (31..35, Kind::Keyword)]
    );
    assert_eq!(
        highlights
            .highlight("python", &tabs(PYTHON_LAST_TABS + 1))
            .to_vec(),
        vec![]
    );
}

#[test]
fn nested_ruby_heredocs_stay_plain() {
    // AC 22: ruby texts past the guard end no process and stay plain, alone and in a fence.
    // GIVEN ruby "\"#{" repeated n times, then "<<AAAA" and a line feed, for n = 202, 203 and 204
    // AND ruby "<<", then "A" repeated 300 times, and a line feed
    // AND ruby "x = 1", a line feed, then "<<-" and 300 "A"; "<<~'" and 300 "A" and "'"; "<<" and 150 "é", each with a line feed
    // AND each text alone and in a markdown fence "# T\n\n```ruby\n" + text + "\n```\n"
    // WHEN each is highlighted with a limit of 60 s
    // THEN no text ends the process
    // AND alone each returns no spans
    // AND in the fence "# T" is Function and no byte of a refused text is in a span
    let highlights = Highlights::new(GENEROUS);
    let mut cases: Vec<(String, String)> = RUBY_QUOTES
        .iter()
        .map(|&n| (format!("{n} quotes"), "\"#{".repeat(n) + "<<AAAA\n"))
        .collect();
    cases.push((
        format!("a heredoc word of {RUBY_LONG_WORD}"),
        "<<".to_owned() + &"A".repeat(RUBY_LONG_WORD) + "\n",
    ));
    let long = "A".repeat(RUBY_LONG_WORD);
    let accents = "é".repeat(RUBY_LONG_WORD / "é".len());
    for (label, heredoc) in [
        ("a dash", format!("<<-{long}")),
        ("a quoted word", format!("<<~'{long}'")),
        ("accents", format!("<<{accents}")),
    ] {
        cases.push((label.into(), format!("x = 1\n{heredoc}\n")));
    }
    for (label, text) in &cases {
        assert_eq!(
            highlights.highlight("ruby", text).to_vec(),
            vec![],
            "{label} alone"
        );
        assert_in_markdown(
            &highlights,
            &format!("{label} in a fence"),
            "# T\n\n```ruby\n",
            "\n```\n",
            text,
            true,
        );
    }
}

#[test]
fn nested_kotlin_strings_stay_plain() {
    // AC 23: kotlin texts with more than 500 dollar signs end no process and stay plain.
    // GIVEN kotlin "\"${" repeated n times, for n = 512, 513 and 514
    // AND each text alone and in a markdown fence "# T\n\n```kotlin\n" + text + "\n```\n"
    // WHEN each is highlighted with a limit of 60 s
    // THEN no text ends the process
    // AND alone each returns no spans
    // AND in the fence "# T" is Function and no byte of a refused text is in a span
    let highlights = Highlights::new(GENEROUS);
    for n in KOTLIN_DOLLARS {
        let text = "\"${".repeat(n);
        assert_eq!(
            highlights.highlight("kotlin", &text).to_vec(),
            vec![],
            "{n} dollars alone"
        );
        assert_in_markdown(
            &highlights,
            &format!("{n} dollars in a fence"),
            "# T\n\n```kotlin\n",
            "\n```\n",
            &text,
            true,
        );
    }
}

#[test]
fn a_text_with_a_nul_stays_plain() {
    // A NUL ends a scanner's string early, so strings nest without any "$".
    // GIVEN kotlin "val y = \"\0;\n" 600 times
    // AND rust "fn a() {}\0"
    // WHEN each is highlighted
    // THEN no text ends the process
    // AND each returns no spans
    let highlights = Highlights::new(GENEROUS);
    for (language, text) in [
        ("kotlin", "val y = \"\0;\n".repeat(KOTLIN_OPEN_STRINGS)),
        ("rust", "fn a() {}\0".to_string()),
    ] {
        assert_eq!(
            highlights.highlight(language, &text).to_vec(),
            vec![],
            "{language}"
        );
    }
}

#[test]
fn the_guards_count_comment_text_too() {
    // AC 24: comment text counts toward the ruby and kotlin guards, one past the limit stays plain.
    // GIVEN ruby "# <<A " and "/" repeated 199 times, then the same with 200
    // AND ruby "# <<" and "A" repeated 255 times, then the same with 256
    // AND kotlin "// " and "$" repeated 500 times, then the same with 501
    // WHEN each is highlighted with a limit of 60 s
    // THEN the first of each pair returns one Comment span over the whole text, 0..205, 0..259 and 0..503
    // AND the second of each pair returns no spans
    let highlights = Highlights::new(GENEROUS);
    let slashes = |n: usize| format!("# <<A {}", "/".repeat(n));
    let letters = |n: usize| format!("# <<{}", "A".repeat(n));
    let dollars = |n: usize| format!("// {}", "$".repeat(n));
    assert_eq!(
        highlights
            .highlight("ruby", &slashes(RUBY_SLASHES_LAST_SAFE))
            .to_vec(),
        vec![(0..205, Kind::Comment)]
    );
    assert_eq!(
        highlights
            .highlight("ruby", &slashes(RUBY_SLASHES_LAST_SAFE + 1))
            .to_vec(),
        vec![]
    );
    assert_eq!(
        highlights
            .highlight("ruby", &letters(RUBY_LETTERS_LAST_SAFE))
            .to_vec(),
        vec![(0..259, Kind::Comment)]
    );
    assert_eq!(
        highlights
            .highlight("ruby", &letters(RUBY_LETTERS_LAST_SAFE + 1))
            .to_vec(),
        vec![]
    );
    assert_eq!(
        highlights
            .highlight("kotlin", &dollars(KOTLIN_DOLLARS_LAST_SAFE))
            .to_vec(),
        vec![(0..503, Kind::Comment)]
    );
    assert_eq!(
        highlights
            .highlight("kotlin", &dollars(KOTLIN_DOLLARS_LAST_SAFE + 1))
            .to_vec(),
        vec![]
    );
}

#[test]
fn ruby_shifts_are_no_heredocs() {
    // AC 24a: "<<" without a word behind it doesn't count toward the ruby guard.
    // GIVEN ruby "items << 1", a line feed, then "x = \"s\"" and a line feed 200 times
    // AND the same with "class << self" in front
    // WHEN each is highlighted with a limit of 60 s
    // THEN "s" is String in both
    let highlights = Highlights::new(GENEROUS);
    for start in ["items << 1\n", "class << self\n"] {
        let text = start.to_owned() + &"x = \"s\"\n".repeat(RUBY_STRINGS);
        let spans = highlights.highlight("ruby", &text);
        assert_words(start, &text, &spans, &[("\"s\"", 0, Some(Kind::String))]);
    }
}

#[test]
fn read_ahead_scanners_stop_at_the_limit() {
    // AC 26: a bash, swift or kotlin text whose scanner reads ahead ends within the limit, with no spans.
    // GIVEN bash with 200_000 NUL characters
    // AND swift with 200_000 "#"
    // AND kotlin with a quote and 200_000 "^"
    // WHEN each is highlighted with a limit of 500 ms
    // THEN each returns no spans
    // AND each returns within 5 s
    let highlights = Highlights::new(SCANNER_LIMIT);
    let cases = [
        ("bash", "\u{0}".repeat(SCANNER_CHARS)),
        ("swift", "#".repeat(SCANNER_CHARS)),
        ("kotlin", format!("\"{}", "^".repeat(SCANNER_CHARS))),
    ];
    for (language, text) in &cases {
        // loading a grammar has no limit, and swift's takes seconds in a debug build
        highlights.highlight(language, "x");

        let started = Instant::now();
        let spans = highlights.highlight(language, text);
        let took = started.elapsed();
        assert_eq!(spans.to_vec(), vec![], "{language}");
        assert!(took < SCANNER_BOUND, "{language} took {took:?}");
    }
}

#[test]
fn php_is_colored_with_and_without_the_tag() {
    // AC 27: php is colored with or without its opening tag, alone and in a markdown fence.
    // GIVEN php "function run() { return \"s\"; } // c" and a line feed
    // AND the same after "<?php" and a line feed
    // AND the same in a markdown fence "```php" and "```"
    // AND php "<p class=\"a\">it's a new function</p>" and a line feed, then "<?php echo \"s\"; ?>" and a line feed
    // WHEN each is highlighted with a limit of 60 s
    // THEN the first three have "function" Keyword, "s" String and "// c" Comment
    // AND in the fourth "s" is String, and the HTML before the tag is plain
    // AND php "return \"<?xml version='1.0'?>\"; // c" and a line feed has "return" Keyword and "// c" Comment
    let highlights = Highlights::new(GENEROUS);
    let code = "function run() { return \"s\"; } // c\n";
    let words: &[Word] = &[
        ("function", 0, Some(Kind::Keyword)),
        ("\"s\"", 0, Some(Kind::String)),
        ("// c", 0, Some(Kind::Comment)),
    ];

    let bare = highlights.highlight("php", code);
    assert_words("php without the tag", code, &bare, words);

    let tagged = format!("<?php\n{code}");
    let tagged_spans = highlights.highlight("php", &tagged);
    assert_words("php with the tag", &tagged, &tagged_spans, words);

    let fenced = format!("```php\n{code}```\n");
    let fenced_spans = highlights.highlight("markdown", &fenced);
    assert_words("php in a fence", &fenced, &fenced_spans, words);

    let html = "<p class=\"a\">it's a new function</p>\n<?php echo \"s\"; ?>\n";
    let html_spans = highlights.highlight("php", html);
    assert_words(
        "php after html",
        html,
        &html_spans,
        &[
            ("\"a\"", 0, None),
            ("new", 0, None),
            ("function", 0, None),
            ("\"s\"", 0, Some(Kind::String)),
        ],
    );

    let xml = "return \"<?xml version='1.0'?>\"; // c\n";
    let xml_spans = highlights.highlight("php", xml);
    assert_words(
        "php with another tag in a string",
        xml,
        &xml_spans,
        &[
            ("return", 0, Some(Kind::Keyword)),
            ("// c", 0, Some(Kind::Comment)),
        ],
    );
}

#[test]
fn the_reader_keeps_characters_whole() {
    // AC 28: a text longer than one read piece keeps its characters whole, and a text cut off while it is read ends no process.
    // GIVEN rust "// " and 3,000 "é", then a line feed, "let a = \"s\";" and a line feed
    // AND the same with 0, 1, 2 and 3 spaces in front
    // AND rust 690,000 "€" alone: three bytes each, so every piece of 4096 bytes would end inside one
    // WHEN the first four are highlighted with a limit of 60 s, and the last with 1, 2, 5 and 10 ms
    // THEN the string "s" in each of the first four has its color
    // AND the last returns no spans
    let highlights = Highlights::new(GENEROUS);
    let accents = "\u{e9}".repeat(ACCENTS_IN_COMMENT);
    for spaces in 0..ALIGNMENTS {
        let text = format!("{}// {accents}\nlet a = \"s\";\n", " ".repeat(spaces));
        let spans = highlights.highlight("rust", &text);
        assert_words(
            &format!("{spaces} spaces in front"),
            &text,
            &spans,
            &[("\"s\"", 0, Some(Kind::String))],
        );
    }

    let euros = "\u{20ac}".repeat(EUROS_IN_TEXT);
    for limit in EURO_LIMITS_MS {
        let quick = Highlights::new(Duration::from_millis(limit));
        assert_eq!(quick.highlight("rust", &euros).to_vec(), vec![]);
    }
}
