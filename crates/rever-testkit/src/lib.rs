use std::fmt::Write;

mod github;
mod gitlab;
mod mr;
mod repo;
#[cfg(unix)]
mod ssh;

#[cfg(unix)]
pub use github::fake_gh;
pub use github::good_github;
pub use gitlab::{Answer, FakeGitLab, Request, good, tls_ca};
pub use mr::{MrOrigin, Publish, build_mr_origin};
pub use repo::{
    FixtureRepo, build_clean_repo, build_diff_repo, build_repo_with_changes, build_sidebar_repo,
    build_staging_repo, build_stress_repo, clean_repo, diff_repo, empty_repo, remote_pair,
    repo_with_changes, sidebar_repo, staging_repo,
};
#[cfg(unix)]
pub use repo::{editor_bin, fake_editor, fake_git, own_git, slow_git};
#[cfg(unix)]
pub use ssh::{FakeSsh, SshRun, fake_ssh};

pub const FILE_COUNT: usize = 2_000;
pub const BIG_FILE_INDEX: usize = 0;
pub const BIG_FILE_LINES: usize = 50_000;
pub const LONG_LINE_FILE_INDEX: usize = 1;
pub const LONG_LINE_CHARS: usize = 20_000;
const SMALL_FILE_LINES: usize = 150;
const BIG_FILE_CHANGE_EVERY: usize = 5;
const SMALL_FILE_CHANGE_EVERY: usize = 8;
const SMALL_FILE_CHANGE_OFFSET: usize = 3;

pub struct FixtureFile {
    pub path: String,
    pub patch: String,
    pub old: String,
    pub new: String,
    pub changed_lines: usize,
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

const NAMES: [&str; 12] = [
    "state", "buffer", "config", "request", "session", "cursor", "index", "total", "path", "token",
    "query", "frame",
];
const TYPES: [&str; 8] = [
    "usize",
    "String",
    "Vec<u8>",
    "Option<Arc<str>>",
    "HashMap<String, u32>",
    "PathBuf",
    "bool",
    "f64",
];

fn code_line(rng: &mut Rng) -> String {
    let a = NAMES[rng.below(NAMES.len())];
    let b = NAMES[rng.below(NAMES.len())];
    let t = TYPES[rng.below(TYPES.len())];
    let n = rng.below(1000);
    match rng.below(10) {
        0 => format!("    let {a}_{n}: {t} = {b}.clone();"),
        1 => format!("    if {a}.len() > {n} {{ return Err(Error::Limit(\"{b}\")); }}"),
        2 => format!("    // {a} is checked before {b} is used, see issue {n}"),
        3 => format!("pub fn {a}_{b}_{n}(&self, {b}: &{t}) -> Result<{t}, Error> {{"),
        4 => format!("    for ({a}, {b}) in self.{a}s.iter().enumerate() {{"),
        5 => format!("    let {a} = format!(\"{{}}-{{}}\", {b}, {n});"),
        6 => format!("    match {a} {{ Some({b}) => {b}, None => {n} }}"),
        7 => format!("    self.{a}.push({b}.to_string());"),
        8 => "}".to_string(),
        _ => format!("    const {}_{n}: usize = {n} * 4;", a.to_uppercase()),
    }
}

fn changed(line: &str, salt: usize) -> String {
    format!("{} // rev {salt}", line.replace("self", "this"))
}

fn long_line() -> String {
    let mut line = String::from("    let table = [");
    let mut i = 0;
    while line.len() < LONG_LINE_CHARS {
        write!(line, "{i}, ").ok();
        i += 1;
    }
    line.push_str("];");
    line
}

fn build_file(index: usize) -> FixtureFile {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15 ^ ((index as u64 + 1) * 0x1000_0000_01B3));
    let (lines, every, offset) = if index == BIG_FILE_INDEX {
        (BIG_FILE_LINES, BIG_FILE_CHANGE_EVERY, 0)
    } else {
        (
            SMALL_FILE_LINES,
            SMALL_FILE_CHANGE_EVERY,
            SMALL_FILE_CHANGE_OFFSET,
        )
    };
    let path = format!("src/module_{:02}/file_{index:04}.rs", index / 50);
    let long = long_line();

    let mut old = String::new();
    let mut new = String::new();
    let mut body = String::new();
    let mut changed_lines = 0;
    for n in 0..lines {
        let mut line = code_line(&mut rng);
        if index == LONG_LINE_FILE_INDEX && n == 2 {
            line = long.clone();
        }
        old.push_str(&line);
        old.push('\n');
        if n % every == offset % every {
            let edited = changed(&line, n);
            writeln!(body, "-{line}").ok();
            writeln!(body, "+{edited}").ok();
            new.push_str(&edited);
            new.push('\n');
            changed_lines += 2;
        } else {
            writeln!(body, " {line}").ok();
            new.push_str(&line);
            new.push('\n');
        }
    }
    let patch = format!(
        "diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n@@ -1,{lines} +1,{lines} @@\n{body}"
    );
    FixtureFile {
        path,
        patch,
        old,
        new,
        changed_lines,
    }
}

pub fn stress_file(index: usize) -> FixtureFile {
    build_file(index)
}

pub fn stress_fixture() -> Vec<FixtureFile> {
    (0..FILE_COUNT).map(build_file).collect()
}

pub fn multiline_literal_file() -> FixtureFile {
    let mut lines: Vec<String> = vec!["fn before() {}".into(), "/*".into()];
    lines.extend((0..30).map(|n| format!("    let in_comment_{n} = \"not code\";")));
    lines.extend(["*/".into(), "const TEXT: &str = \"first".into()]);
    lines.extend((0..30).map(|n| format!("    let in_string_{n} = 1; // still text")));
    lines.extend(["end\";".into(), "fn after() {}".into()]);

    let edited = [15, 50];
    let mut old = String::new();
    let mut new = String::new();
    let mut body = String::new();
    for (n, line) in lines.iter().enumerate() {
        old.push_str(line);
        old.push('\n');
        if edited.contains(&n) {
            let line = format!("{line} edited");
            writeln!(body, "-{}\n+{line}", lines[n]).ok();
            new.push_str(&line);
        } else {
            writeln!(body, " {line}").ok();
            new.push_str(line);
        }
        new.push('\n');
    }
    let path = "src/literal.rs".to_string();
    let count = lines.len();
    let patch = format!(
        "diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n@@ -1,{count} +1,{count} @@\n{body}"
    );
    FixtureFile {
        path,
        patch,
        old,
        new,
        changed_lines: edited.len() * 2,
    }
}
