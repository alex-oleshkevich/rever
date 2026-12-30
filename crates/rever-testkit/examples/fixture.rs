use std::path::Path;

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = args
        .next()
        .expect("usage: fixture <dir> [diff|clean|stress|sidebar|staging]");
    let path = Path::new(&dir);
    match args.next().as_deref() {
        None => rever_testkit::build_repo_with_changes(path),
        Some("diff") => rever_testkit::build_diff_repo(path),
        Some("clean") => rever_testkit::build_clean_repo(path),
        Some("stress") => rever_testkit::build_stress_repo(path),
        Some("sidebar") => rever_testkit::build_sidebar_repo(path),
        Some("staging") => rever_testkit::build_staging_repo(path),
        Some(_) => panic!("usage: fixture <dir> [diff|clean|stress|sidebar|staging]"),
    }
}
