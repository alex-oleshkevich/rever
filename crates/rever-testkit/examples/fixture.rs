use std::path::Path;

fn main() {
    let dir = std::env::args().nth(1).expect("usage: fixture <dir>");
    rever_testkit::build_repo_with_changes(Path::new(&dir));
}
