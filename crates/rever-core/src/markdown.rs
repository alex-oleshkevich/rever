use std::{
    collections::HashMap,
    mem,
    panic::{self, AssertUnwindSafe},
    sync::Arc,
};

use markdown::{ParseOptions, mdast::Node};
use rever_model::{Forge, display_lines, link_url};

const TEXT_LIMIT: usize = 64 * 1024;
const MAX_NESTING: usize = 32;
const MAX_MARKS: usize = 5_000;
const MAX_CELLS: usize = 10_000;
const MAX_LINES: usize = 2_000;

#[derive(Default)]
struct Tree {
    nodes_deep: usize,
    // in document order, each with whether it is inside a link
    images: Vec<(bool, Node)>,
    definitions: HashMap<String, String>,
    cells: usize,
    // one for each reference link
    link_identifiers: Vec<String>,
}

pub(crate) fn shown(text: &str, project_url: &str, forge: Forge) -> Arc<str> {
    let too_long = text.len() > TEXT_LIMIT;
    let mut text = display_lines(&text[..text.floor_char_boundary(TEXT_LIMIT)]);
    // the LF that ends the last line kept, when more follows: the parser's time grows with the
    // square of the lines, in a code block too
    let lines_end = text
        .match_indices('\n')
        .nth(MAX_LINES - 1)
        .map(|(at, _)| at)
        .filter(|at| at + 1 < text.len());
    if too_long || lines_end.is_some() {
        text.truncate(lines_end.unwrap_or(text.len()));
        text.push_str("\n\nCut here: the rest is on ");
        text.push_str(forge.name());
    }

    let Some(tree) = measured(&text) else {
        return code_block(&text);
    };

    // last first: the offsets before a replaced range stay right
    let mut rewritten = text.clone();
    for (in_link, image) in tree.images.iter().rev() {
        let url = match image {
            Node::Image(image) => Some(&image.url),
            Node::ImageReference(image) => tree.definitions.get(&image.identifier),
            _ => None,
        };
        let (Some(url), Some(position)) = (url, image.position()) else {
            continue;
        };

        // a link in a link's label breaks the outer one, as in every badge
        let url = match link_url(project_url, url) {
            Some(url) if *in_link => format!("`{url}`"),
            Some(url) => format!("<{url}>"),
            None => literal(&display_lines(url)),
        };

        let mut end = position.end.offset;
        // GitLab writes the size of an image behind it: `{width=900}`
        if let Some((size, _)) = rewritten[end..]
            .strip_prefix('{')
            .and_then(|rest| rest.split_once('}'))
            && !size.contains('\n')
        {
            end += size.len() + 2;
        }
        rewritten.replace_range(
            position.start.offset..end,
            &format!("Remote image not loaded: {url}"),
        );
        // one definition can stand behind thousands of images, each repeating its URL
        if rewritten.len() > 2 * TEXT_LIMIT {
            return code_block(&text);
        }
    }

    // a URL goes back into the text as Markdown and may nest only there
    if !tree.images.is_empty() && measured(&rewritten).is_none() {
        return code_block(&text);
    }

    rewritten.into()
}

// on one line, with nothing that Markdown reads
fn literal(text: &str) -> String {
    let mut literal = String::with_capacity(text.len());
    for c in text.chars() {
        if r"\`*_[]<>~$&|@!".contains(c) {
            literal.push('\\');
        }
        literal.push(if c == '\n' { ' ' } else { c });
    }
    literal
}

// the tree with math off, or None for a text the kit can't take
fn measured(text: &str) -> Option<Tree> {
    // the parser's time grows with the square of these
    let marks = text
        .bytes()
        .filter(|byte| {
            matches!(
                byte,
                b'*' | b'_' | b'~' | b'[' | b'`' | b'|' | b'$' | b'\\' | b'@' | b'<' | b'&'
            )
        })
        .count();
    if marks > MAX_MARKS {
        return None;
    }

    // and with the square of the lists and quotes opened on one line
    if text.lines().any(|line| line_openers(line) > MAX_NESTING) {
        return None;
    }

    // the kit reads the text with math, then the inside of `$…$` again without it
    let (math, prose) = (read_tree(text, true)?, read_tree(text, false)?);

    // the kit draws every column of every row, and asks for each link's URL on every render
    let linked: usize = prose
        .link_identifiers
        .iter()
        .filter_map(|identifier| prose.definitions.get(identifier))
        .map(String::len)
        .sum();
    if prose.cells > MAX_CELLS || linked > 2 * TEXT_LIMIT {
        return None;
    }

    (math.nodes_deep.max(prose.nodes_deep) <= MAX_NESTING).then_some(prose)
}

fn line_openers(line: &str) -> usize {
    let mut openers = 0;
    for word in line.split_whitespace() {
        // `>` needs no blank behind it
        let rest = word.trim_start_matches('>');
        openers += word.len() - rest.len();
        if rest.is_empty() {
            continue;
        }

        let numbered = rest.strip_suffix(['.', ')']).is_some_and(|number| {
            !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
        });
        if !numbered && !matches!(rest, "-" | "+" | "*") {
            break;
        }
        openers += 1;
    }
    openers
}

fn read_tree(text: &str, math: bool) -> Option<Tree> {
    // the kit's own options with raw HTML off
    let mut options = ParseOptions::gfm();
    options.constructs.html_flow = false;
    options.constructs.html_text = false;
    options.constructs.math_flow = math;
    options.constructs.math_text = math;

    // markdown 1.0.0 panics on some inputs (wooorm/markdown-rs#275)
    let root = panic::catch_unwind(AssertUnwindSafe(|| markdown::to_mdast(text, &options)))
        .ok()?
        .ok()?;

    // each node loses its children here: walking or dropping a deep tree recurses
    let mut tree = Tree::default();
    let mut math_nodes = Vec::new();
    let mut stack = vec![(1, false, root)];
    while let Some((depth, in_link, mut node)) = stack.pop() {
        tree.nodes_deep = tree.nodes_deep.max(depth);

        if let Node::Table(table) = &node {
            tree.cells += table.align.len() * table.children.len();
        }

        let link = in_link || matches!(node, Node::Link(_) | Node::LinkReference(_));
        if let Some(children) = node.children_mut() {
            let children = mem::take(children).into_iter().rev();
            stack.extend(children.map(|child| (depth + 1, link, child)));
        }

        match node {
            Node::Definition(definition) => {
                tree.definitions
                    .entry(definition.identifier)
                    .or_insert(definition.url);
            }
            Node::LinkReference(reference) => tree.link_identifiers.push(reference.identifier),
            Node::Image(_) | Node::ImageReference(_) => tree.images.push((in_link, node)),
            Node::InlineMath(_) => math_nodes.push((depth, node)),
            _ => {}
        }
    }

    // the kit reads the source of `$…$` alone, without math, and puts it in the node's place.
    // After the walk: returning inside it would drop the rest of the tree by recursion
    for (depth, node) in math_nodes {
        let position = node.position()?;
        let source = text.get(position.start.offset..position.end.offset)?;
        // the root and paragraph of the source stand for the node's parents
        let spliced_deep = depth + read_tree(source, false)?.nodes_deep - 3;
        tree.nodes_deep = tree.nodes_deep.max(spliced_deep);
    }

    Some(tree)
}

fn code_block(text: &str) -> Arc<str> {
    let longest_run = text.split(|c| c != '`').map(str::len).max();
    let fence = "`".repeat(longest_run.unwrap_or_default().max(2) + 1);
    format!("{fence}text\n{text}\n{fence}").into()
}
