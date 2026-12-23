use gpui_kit::component::tree::TreeItem;

#[derive(Default)]
struct Dir {
    dirs: Vec<(String, Dir)>,
    files: Vec<String>,
}

pub fn path_tree<'a>(
    paths: impl IntoIterator<Item = &'a str>,
    compact: bool,
    expanded: impl Fn(&str) -> bool,
) -> Vec<TreeItem> {
    let mut root = Dir::default();
    for path in paths {
        insert(&mut root, path);
    }

    children(&root, "", compact, &expanded)
}

fn insert(root: &mut Dir, path: &str) {
    let (dirs, file) = path.rsplit_once('/').unwrap_or(("", path));
    let mut dir = root;
    for name in dirs.split('/').filter(|name| !name.is_empty()) {
        // sorted input repeats the last folder, so look from the end
        let found = dir.dirs.iter().rposition(|(other, _)| other == name);
        let index = found.unwrap_or_else(|| {
            dir.dirs.push((name.to_string(), Dir::default()));
            dir.dirs.len() - 1
        });
        dir = &mut dir.dirs[index].1;
    }
    dir.files.push(file.to_string());
}

fn children(
    dir: &Dir,
    parent: &str,
    compact: bool,
    expanded: &dyn Fn(&str) -> bool,
) -> Vec<TreeItem> {
    let mut items: Vec<TreeItem> = dir
        .dirs
        .iter()
        .map(|(name, node)| folder(name, node, parent, compact, expanded))
        .collect();
    items.extend(dir.files.iter().map(|name| {
        let id = join(parent, name);
        TreeItem::new(id, name.as_str())
    }));

    items
}

fn folder(
    name: &str,
    mut dir: &Dir,
    parent: &str,
    compact: bool,
    expanded: &dyn Fn(&str) -> bool,
) -> TreeItem {
    let mut id = join(parent, name);
    let mut label = name.to_string();
    loop {
        let only = dir
            .dirs
            .first()
            .filter(|_| compact && dir.files.is_empty() && dir.dirs.len() == 1);
        let Some((child, node)) = only else { break };
        id.push('/');
        id.push_str(child);
        label.push('/');
        label.push_str(child);
        dir = node;
    }

    let open = expanded(&id);
    let kids = children(dir, &id, compact, expanded);
    TreeItem::new(id, label).expanded(open).children(kids)
}

fn join(parent: &str, name: &str) -> String {
    if parent.is_empty() {
        name.to_string()
    } else {
        format!("{parent}/{name}")
    }
}
