use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use tempfile::TempDir;

use crate::stress_fixture;

const SMALL_LINES: usize = 10;
const FAR_LINES: usize = 40;
const HUGE_LINES: usize = 6000;
const HUGE_CHANGED_LINES: usize = 2600;
const BIG_FILE_BYTES: usize = 1_048_576;
const HUNK_BLOCKS: usize = 6;

pub struct FixtureRepo {
    _dir: TempDir,
    path: PathBuf,
}

impl FixtureRepo {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

pub(crate) struct Git<'a> {
    pub(crate) dir: &'a Path,
    pub(crate) home: &'a Path,
}

impl Git<'_> {
    pub(crate) fn run(&self, args: &[&str], env: &[(&str, &str)], input: &[u8]) -> String {
        let mut command = Command::new("git");
        for (key, _) in env::vars_os() {
            if key.to_string_lossy().starts_with("GIT_") {
                command.env_remove(key);
            }
        }
        let mut child = command
            .current_dir(self.dir)
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", null_device())
            .env("HOME", self.home)
            .env("XDG_CONFIG_HOME", self.home)
            .envs(env.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn git");
        child
            .stdin
            .take()
            .expect("git stdin")
            .write_all(input)
            .expect("write git stdin");
        let output = child.wait_with_output().expect("wait for git");
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout)
            .trim_end()
            .to_owned()
    }

    pub(crate) fn git(&self, args: &[&str]) -> String {
        self.run(args, &[], &[])
    }

    pub(crate) fn commit(&self, date: &str, message: &str) {
        self.run(
            &["commit", "-q", "-m", message],
            &[("GIT_AUTHOR_DATE", date), ("GIT_COMMITTER_DATE", date)],
            &[],
        );
    }

    pub(crate) fn hash(&self, contents: &str) -> String {
        self.run(&["hash-object", "-w", "--stdin"], &[], contents.as_bytes())
    }

    pub(crate) fn write(&self, rel: &str, contents: impl AsRef<[u8]>) {
        let file = self.dir.join(rel);
        fs::create_dir_all(file.parent().expect("fixture file has a parent"))
            .expect("create fixture dir");
        fs::write(&file, contents).expect("write fixture file");
    }

    pub(crate) fn append(&self, rel: &str, text: &str) {
        let mut file = OpenOptions::new()
            .append(true)
            .open(self.dir.join(rel))
            .expect("open fixture file");
        file.write_all(text.as_bytes())
            .expect("append fixture file");
    }
}

fn null_device() -> &'static str {
    if cfg!(windows) { "NUL" } else { "/dev/null" }
}

pub(crate) fn init<'a>(dir: &'a Path, home: &'a Path) -> Git<'a> {
    fs::create_dir_all(dir).expect("create fixture dir");
    let g = Git { dir, home };
    g.git(&["init", "-q", "-b", "main"]);
    g.git(&["config", "core.excludesFile", null_device()]);
    g.git(&["config", "core.attributesFile", null_device()]);
    g.git(&["config", "user.name", "Fixture"]);
    g.git(&["config", "user.email", "fixture@example.com"]);
    g.git(&["config", "core.autocrlf", "false"]);
    g.git(&["config", "commit.gpgsign", "false"]);
    g.git(&["config", "tag.gpgsign", "false"]);
    g.git(&["config", "core.hooksPath", ".git/hooks"]);
    g
}

fn build(path: &Path, home: &Path) {
    let g = init(path, home);
    g.write(
        "moved.txt",
        (1..=40).map(|n| format!("{n}\n")).collect::<String>(),
    );
    g.write("mode.sh", "echo hi\n");
    g.write("b.bin", b"bin\0ary\n");
    g.write(
        "big.psd",
        "version https://git-lfs.github.com/spec/v1\noid sha256:aaaa\nsize 1\n",
    );
    g.write("crlf.txt", "one\r\ntwo\r\n");
    g.write("gone.txt", "gone\n");
    g.write("kind.txt", "kind\n");
    g.git(&[
        "add",
        "moved.txt",
        "mode.sh",
        "b.bin",
        "big.psd",
        "crlf.txt",
        "gone.txt",
        "kind.txt",
    ]);
    let link = g.hash("target");
    g.git(&[
        "update-index",
        "--add",
        "--cacheinfo",
        &format!("120000,{link},link"),
    ]);
    g.git(&[
        "update-index",
        "--add",
        "--cacheinfo",
        "160000,1111111111111111111111111111111111111111,sm",
    ]);
    g.commit("2026-01-01T00:00:00Z", "Base");

    g.git(&["checkout", "-q", "-b", "feature"]);
    g.git(&["mv", "moved.txt", "renamed.txt"]);
    g.append("renamed.txt", "41\n");
    g.git(&["add", "renamed.txt"]);
    g.git(&["update-index", "--chmod=+x", "mode.sh"]);
    g.commit("2026-01-02T00:00:00Z", "Rename and chmod");

    let other = g.hash("other");
    g.git(&[
        "update-index",
        "--cacheinfo",
        &format!("120000,{other},link"),
    ]);
    g.write("b.bin", b"bin\0ary2\n");
    g.write(
        "big.psd",
        "version https://git-lfs.github.com/spec/v1\noid sha256:bbbb\nsize 2\n",
    );
    g.write("crlf.txt", "one\r\ntwo changed\r\n");
    g.git(&["rm", "-q", "gone.txt"]);
    g.git(&[
        "update-index",
        "--cacheinfo",
        &format!("120000,{other},kind.txt"),
    ]);
    g.git(&[
        "update-index",
        "--cacheinfo",
        "160000,2222222222222222222222222222222222222222,sm",
    ]);
    g.write("new.txt", "new\n");
    g.write("with space.txt", "space\n");
    g.git(&[
        "add",
        "b.bin",
        "big.psd",
        "crlf.txt",
        "new.txt",
        "with space.txt",
    ]);
    g.commit("2026-01-03T00:00:00Z", "Change every kind");

    g.git(&["checkout", "-q", "-f", "main"]);
    g.write("main-only.txt", "main\n");
    g.git(&["add", "main-only.txt"]);
    g.commit("2026-01-04T00:00:00Z", "Main moves");
    g.git(&["update-ref", "refs/remotes/origin/main", "main"]);
    g.git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main",
    ]);
    g.git(&["update-ref", "refs/remotes/origin/feature", "feature"]);
    g.git(&["update-ref", "refs/remotes/origin/only-remote", "main~1"]);

    g.git(&["checkout", "-q", "-f", "feature"]);
    g.append("renamed.txt", "42\n");
    g.git(&["mv", "new.txt", "fresh.txt"]);
    g.write("notes/todo.txt", "todo\n");
    g.git(&["init", "-q", "nested"]);
    g.write("nested/n.txt", "n\n");
}

fn empty(path: &Path, home: &Path) {
    let g = init(path, home);
    g.write("staged.txt", "staged\n");
    g.git(&["add", "staged.txt"]);
    g.write("untracked.txt", "untracked\n");
}

fn numbered(prefix: &str, range: RangeInclusive<usize>) -> String {
    range.map(|n| format!("{prefix}{n}\n")).collect()
}

fn edited(prefix: &str, count: usize, edits: &[(usize, &str)]) -> String {
    (1..=count)
        .map(|n| match edits.iter().find(|(at, _)| *at == n) {
            Some((_, text)) => format!("{text}\n"),
            None => format!("{prefix}{n}\n"),
        })
        .collect()
}

fn diff(path: &Path, home: &Path) {
    let g = init(path, home);
    g.write(
        ".gitattributes",
        "gen.js linguist-generated\nlab.js gitlab-generated\nplain.js linguist-generated=false\n",
    );
    g.write("Cargo.lock", edited("l", SMALL_LINES, &[]));
    g.write("gen.js", edited("g", SMALL_LINES, &[]));
    g.write("lab.js", edited("b", SMALL_LINES, &[]));
    g.write("plain.js", edited("p", SMALL_LINES, &[]));
    g.write("far.txt", edited("f", FAR_LINES, &[]));
    g.write("ws.txt", "a\nb\nc\n");
    g.write("huge.txt", numbered("h", 1..=HUGE_LINES));
    g.git(&["add", "-A"]);
    g.commit("2026-01-01T00:00:00Z", "Base");

    g.git(&["branch", "same"]);
    g.git(&["checkout", "-q", "-b", "feature"]);

    g.write("Cargo.lock", edited("l", SMALL_LINES, &[(5, "L5")]));
    g.write("gen.js", edited("g", SMALL_LINES, &[(5, "G5")]));
    g.write("lab.js", edited("b", SMALL_LINES, &[(5, "B5")]));
    g.write("plain.js", edited("p", SMALL_LINES, &[(5, "P5")]));
    g.write("far.txt", edited("f", FAR_LINES, &[(2, "F2"), (38, "F38")]));
    g.write("ws.txt", "a \nb\nc\n");
    g.write(
        "huge.txt",
        numbered("H", 1..=HUGE_CHANGED_LINES) + &numbered("h", HUGE_CHANGED_LINES + 1..=HUGE_LINES),
    );
    g.write("new.txt", "n1\nn2\nn3\n");
    g.git(&["add", "-A"]);
    g.commit("2026-01-02T00:00:00Z", "Change");

    g.write(".gitattributes", "lab.js gitlab-generated\n");
    g.write("gen.js", edited("g", SMALL_LINES, &[(5, "G5"), (6, "G6")]));
}

fn sidebar(path: &Path, home: &Path) {
    let g = init(path, home);
    g.write("README.md", "readme\n");
    g.write("docs/guide/intro.md", "intro\n");
    g.write("src/a/x.rs", "x\n");
    g.write("src/a/y.rs", "y\n");
    g.write("src/b.rs", "b\n");
    let mut big = vec![b'a'; BIG_FILE_BYTES];
    big.push(b'\n');
    g.write("big.txt", big);
    g.write("logo.png", b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR");
    g.git(&["add", "-A"]);
    g.commit("2026-01-01T00:00:00Z", "Base");

    g.git(&["checkout", "-q", "-b", "feature"]);
    g.write("src/c.rs", numbered("c", 1..=120));
    g.git(&["add", "-A"]);
    g.commit("2026-01-02T00:00:00Z", "Add c");

    g.write("src/b.rs", "b\nb2\n");
    g.git(&["add", "-A"]);
    g.commit("2026-01-03T00:00:00Z", "Edit b");

    g.write("src/a/x.rs", "x\nx2\n");
    g.git(&["add", "-A"]);
    g.commit("2026-01-04T00:00:00Z", "Edit x");

    g.write("README.md", "readme\nmore\n");
    g.write("notes/todo.txt", "todo\n");
}

fn clean(path: &Path, home: &Path) {
    let g = init(path, home);
    g.write("a.txt", "a\n");
    g.git(&["add", "-A"]);
    g.commit("2026-01-01T00:00:00Z", "Base");

    g.git(&["checkout", "-q", "-b", "topic"]);
    g.write("b.txt", "b\n");
    g.git(&["add", "-A"]);
    g.commit("2026-01-02T00:00:00Z", "Topic");

    g.git(&["checkout", "-q", "main"]);
}

fn stress(path: &Path, home: &Path) {
    let g = init(path, home);
    let files = stress_fixture();
    for file in &files {
        g.write(&file.path, &file.old);
    }
    g.git(&["add", "-A"]);
    g.commit("2026-01-01T00:00:00Z", "Base");

    g.git(&["checkout", "-q", "-b", "feature"]);
    for file in &files {
        g.write(&file.path, &file.new);
    }
    g.git(&["add", "-A"]);
    g.commit("2026-01-02T00:00:00Z", "Change");
}

fn block_file(lead: &str, edited: &[usize]) -> String {
    let blocks: String = (1..=HUNK_BLOCKS)
        .map(|n| {
            let x = if edited.contains(&n) { "y" } else { "x" };
            format!("{{\n  {x}\n}}\n\n")
        })
        .collect();
    format!("{lead}a\nb\nc\nd\n{blocks}")
}

fn staging(path: &Path, home: &Path) {
    let g = init(path, home);
    g.write("back.txt", "back\n");
    g.write("both.txt", numbered("l", 1..=20));
    g.write("f.txt", block_file("", &[]));
    g.write("g.txt", block_file("", &[3]));
    g.write("gone.txt", "gone\n");
    g.write("old.txt", numbered("o", 1..=10));
    g.git(&["add", "-A"]);
    g.commit("2026-01-01T00:00:00Z", "Base");

    g.write("back.txt", "back\nstaged\n");
    g.write("both.txt", edited("l", 20, &[(2, "L2")]));
    g.write("g.txt", block_file(&numbered("n", 1..=4), &[3, 4]));
    g.write("new.txt", "new\n");
    g.git(&["mv", "old.txt", "name.txt"]);
    g.git(&["add", "back.txt", "both.txt", "g.txt", "new.txt"]);

    g.write("back.txt", "back\n");
    g.write("both.txt", edited("l", 20, &[(2, "L2"), (18, "L18")]));
    g.write("f.txt", block_file(&numbered("n", 1..=4), &[4]));
    fs::remove_file(path.join("gone.txt")).expect("remove gone.txt");
    g.write("note1.txt", "1\n");
    g.write("note[1].txt", "1\n");
}

fn temp_repo(setup: fn(&Path, &Path)) -> FixtureRepo {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("repo");
    setup(&path, &dir.path().join("home"));
    FixtureRepo { _dir: dir, path }
}

pub fn build_repo_with_changes(path: &Path) {
    let home = PathBuf::from(format!("{}.home", path.display()));
    build(path, &home);
}

pub fn repo_with_changes() -> FixtureRepo {
    temp_repo(build)
}

pub fn build_diff_repo(path: &Path) {
    let home = PathBuf::from(format!("{}.home", path.display()));
    diff(path, &home);
}

pub fn diff_repo() -> FixtureRepo {
    temp_repo(diff)
}

pub fn build_sidebar_repo(path: &Path) {
    let home = PathBuf::from(format!("{}.home", path.display()));
    sidebar(path, &home);
}

pub fn sidebar_repo() -> FixtureRepo {
    temp_repo(sidebar)
}

pub fn build_clean_repo(path: &Path) {
    let home = PathBuf::from(format!("{}.home", path.display()));
    clean(path, &home);
}

pub fn clean_repo() -> FixtureRepo {
    temp_repo(clean)
}

pub fn build_stress_repo(path: &Path) {
    let home = PathBuf::from(format!("{}.home", path.display()));
    stress(path, &home);
}

pub fn empty_repo() -> FixtureRepo {
    temp_repo(empty)
}

pub fn build_staging_repo(path: &Path) {
    let home = PathBuf::from(format!("{}.home", path.display()));
    staging(path, &home);
}

pub fn staging_repo() -> FixtureRepo {
    temp_repo(staging)
}

pub fn remote_pair() -> (FixtureRepo, PathBuf) {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("repo");
    let home = dir.path().join("home");
    clean(&path, &home);
    let origin = dir.path().join("origin.git");
    let origin_arg = origin.display().to_string();
    Git {
        dir: dir.path(),
        home: &home,
    }
    .git(&["init", "-q", "--bare", "-b", "main", &origin_arg]);
    let g = Git {
        dir: &path,
        home: &home,
    };
    g.git(&["remote", "add", "origin", &origin_arg]);
    g.git(&["push", "-q", "origin", "main"]);
    (FixtureRepo { _dir: dir, path }, origin)
}

#[cfg(unix)]
pub(crate) fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    let mut child = Command::new("sh")
        .arg("-c")
        .arg(r#"cat > "$1" && chmod 755 "$1""#)
        .arg("sh")
        .arg(&path)
        .stdin(Stdio::piped())
        .spawn()
        .expect("spawn sh for fake git");
    child
        .stdin
        .take()
        .expect("sh stdin")
        .write_all(body.as_bytes())
        .expect("write fake git");
    let status = child.wait().expect("wait for sh");
    assert!(status.success(), "write {} failed", path.display());
    path
}

#[cfg(unix)]
pub fn fake_git(dir: &Path, version: &str) -> PathBuf {
    script(
        dir,
        "git",
        &format!("#!/bin/sh\necho \"git version {version}\"\n"),
    )
}

#[cfg(unix)]
pub fn fake_editor(dir: &Path, name: &str, out: &Path, code: i32) -> PathBuf {
    let body = format!(
        "#!/bin/sh\n{{ basename \"$0\"; printf '%s\\n' \"$@\"; }} > '{}'\nexit {code}\n",
        out.display()
    );
    script(dir, name, &body)
}

#[cfg(unix)]
fn system_git() -> PathBuf {
    let path = env::var_os("PATH").expect("PATH is set");
    env::split_paths(&path)
        .map(|entry| entry.join("git"))
        .find(|candidate| candidate.is_file())
        .expect("git on PATH")
}

#[cfg(unix)]
pub fn editor_bin(dir: &Path) -> PathBuf {
    fs::create_dir_all(dir).expect("create editor bin dir");
    std::os::unix::fs::symlink(system_git(), dir.join("git")).expect("link git");
    dir.to_path_buf()
}

#[cfg(unix)]
pub fn slow_git(dir: &Path, pids: &Path) -> PathBuf {
    let body = r#"#!/bin/sh
for a in "$@"; do
  case "$a" in
    --version) echo "git version 2.45.0"; exit 0 ;;
    rev-parse) pwd; exit 0 ;;
    status) printf '# branch.oid 1111111111111111111111111111111111111111\000# branch.head main\000'; exit 0 ;;
    for-each-ref) exit 0 ;;
    diff|log) echo $$ >> "<PIDS>"; exec sleep 30 ;;
  esac
done
exit 2
"#;
    script(
        dir,
        "git",
        &body.replace("<PIDS>", &pids.display().to_string()),
    )
}

#[cfg(unix)]
pub fn own_git(dir: &Path) -> PathBuf {
    fs::create_dir_all(dir.join("home")).expect("create git home");
    let body = r#"#!/bin/sh
dir='<DIR>'
unset GIT_AUTHOR_NAME GIT_AUTHOR_EMAIL GIT_AUTHOR_DATE GIT_COMMITTER_NAME GIT_COMMITTER_EMAIL GIT_COMMITTER_DATE EMAIL
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 HOME="$dir/home" XDG_CONFIG_HOME="$dir/home"
printf '%s\n' "$*" >> "$dir/log"
sub= skip=
for a in "$@"; do
  if [ -n "$skip" ]; then skip=; continue; fi
  case "$a" in -c) skip=1 ;; -*) ;; *) sub=$a; break ;; esac
done
if [ -x "$dir/before-$sub" ]; then "$dir/before-$sub" "$@" </dev/null || exit; fi
'<GIT>' "$@"
code=$?
if [ -x "$dir/after-$sub" ]; then "$dir/after-$sub" "$@" </dev/null; fi
exit $code
"#;
    let body = body
        .replace("<DIR>", &dir.display().to_string())
        .replace("<GIT>", &system_git().display().to_string());
    script(dir, "git", &body);
    dir.to_path_buf()
}
