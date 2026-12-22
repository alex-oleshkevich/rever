use gpui_kit::component::tree::TreeItem;
use rever_ui::path_tree;

fn flat(items: &[TreeItem]) -> Vec<(usize, &str, &str)> {
    fn walk<'a>(items: &'a [TreeItem], depth: usize, out: &mut Vec<(usize, &'a str, &'a str)>) {
        for item in items {
            out.push((depth, &*item.id, &*item.label));
            walk(&item.children, depth + 1, out);
        }
    }
    let mut out = Vec::new();
    walk(items, 0, &mut out);
    out
}

fn find<'a>(items: &'a [TreeItem], id: &str) -> Option<&'a TreeItem> {
    for item in items {
        if &*item.id == id {
            return Some(item);
        }
        if let Some(found) = find(&item.children, id) {
            return Some(found);
        }
    }
    None
}

fn paths() -> [&'static str; 5] {
    [
        "src/a/y.rs",
        "README.md",
        "src/b.rs",
        "docs/guide/intro.md",
        "src/a/x.rs",
    ]
}

// GIVEN five changed paths in folders and at the top
// WHEN the tree is built compact with every folder expanded
// THEN a chain of single folders becomes one row: "docs/guide" and "src/a"
// AND dirs come first, then files, each sorted by name
#[test]
fn compact_tree_joins_single_folder_chains() {
    let items = path_tree(paths(), true, |_| true);

    assert_eq!(
        flat(&items),
        vec![
            (0, "docs/guide", "docs/guide"),
            (1, "docs/guide/intro.md", "intro.md"),
            (0, "src", "src"),
            (1, "src/a", "a"),
            (2, "src/a/x.rs", "x.rs"),
            (2, "src/a/y.rs", "y.rs"),
            (1, "src/b.rs", "b.rs"),
            (0, "README.md", "README.md"),
        ]
    );
}

// GIVEN the same five changed paths
// WHEN the tree is built with one row per folder
// THEN every folder is its own row with its own name as label
#[test]
fn plain_tree_has_one_row_per_folder() {
    let items = path_tree(paths(), false, |_| true);

    assert_eq!(
        flat(&items),
        vec![
            (0, "docs", "docs"),
            (1, "docs/guide", "guide"),
            (2, "docs/guide/intro.md", "intro.md"),
            (0, "src", "src"),
            (1, "src/a", "a"),
            (2, "src/a/x.rs", "x.rs"),
            (2, "src/a/y.rs", "y.rs"),
            (1, "src/b.rs", "b.rs"),
            (0, "README.md", "README.md"),
        ]
    );
}

// GIVEN the plain tree of five changed paths
// WHEN only the folder "src" is open
// THEN "src" reports expanded
// AND "docs" and "src/a" report collapsed
// AND a file is not a folder
#[test]
fn only_the_asked_folder_is_open() {
    let items = path_tree(paths(), false, |dir| dir == "src");

    assert!(find(&items, "src").is_some_and(TreeItem::is_expanded));
    assert!(!find(&items, "docs").is_some_and(TreeItem::is_expanded));
    assert!(!find(&items, "src/a").is_some_and(TreeItem::is_expanded));
    assert!(!find(&items, "src/b.rs").is_some_and(TreeItem::is_folder));
}

// GIVEN three top-level paths in mixed case
// WHEN the tree is built with one row per folder
// THEN the files sort by name ignoring case: a.txt, b.txt, then README.md
#[test]
fn names_sort_ignoring_case() {
    let items = path_tree(["b.txt", "README.md", "a.txt"], false, |_| true);

    assert_eq!(
        flat(&items),
        vec![
            (0, "a.txt", "a.txt"),
            (0, "b.txt", "b.txt"),
            (0, "README.md", "README.md"),
        ]
    );
}
