use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::ops::Range;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use crate::repo::{own_git, script};

const SERVER_TOOLS: [&str; 26] = [
    "awk", "basename", "cat", "chmod", "cp", "cut", "date", "dirname", "env", "find", "grep",
    "head", "kill", "ls", "mkdir", "od", "printf", "readlink", "rm", "sed", "sh", "sleep", "tail",
    "tr", "touch", "xargs",
];

// ssh as rever runs it: `-G` and `-O` answer from the switches, anything else runs `sh -s` here,
// in a home, a temp folder and an environment of its own
const SSH: &str = r#"#!/bin/sh
dir='<DIR>'
PATH="<PATH>"
id=$$
mode=run
port=22
host=
previous=
for a in "$@"; do
  case "$previous" in
    -O) mode=$a ;;
    -p) port=$a ;;
  esac
  [ "$a" = -G ] && mode=resolve
  previous=$a
done
previous=
for a in "$@"; do
  if [ "$previous" = -- ]; then host=$a; break; fi
  previous=$a
done
[ -n "$host" ] || host=$previous
printf '%s\0' "$@" > "$dir/runs/$id.args"
printf '%s' "${SSH_ASKPASS_REQUIRE-}" > "$dir/runs/$id.askpass"
printf '%s' "${LC_ALL-}" > "$dir/runs/$id.lc-all"
env > "$dir/runs/$id.env"

case $mode in
resolve)
  name=${host#*@}
  printf 'resolve %s\n' "$id" >> "$dir/log"
  printf 'user me\nhostname %s\nport %s\n' "$name" "$port"
  if [ -f "$dir/controlpath" ]; then printf 'controlpath %s\n' "$(cat "$dir/controlpath")"; fi
  exit 0 ;;
run) ;;
*)
  printf '%s %s\n' "$mode" "$id" >> "$dir/log"
  if [ "$mode" = check ] && [ ! -f "$dir/master-alive" ]; then
    echo 'Control socket connect: No such file or directory' >&2
    exit 255
  fi
  exit 0 ;;
esac

printf 'start %s\n' "$id" >> "$dir/log"
cat > "$dir/runs/$id.script"

finish() {
  printf 'end %s\n' "$id" >> "$dir/log"
  exit "$1"
}

if [ -f "$dir/hold" ]; then sleep "$(cat "$dir/hold")" & fi
if [ -f "$dir/fail" ]; then
  tail -n +2 "$dir/fail" >&2
  finish "$(head -n 1 "$dir/fail")"
fi
if [ -f "$dir/delay" ]; then sleep "$(cat "$dir/delay")"; fi
if [ -f "$dir/noise" ]; then cat "$dir/noise"; fi

# the `write-` switches act only on a run whose script holds every line of `of-write`
of_write() {
  [ -f "$dir/of-write" ] || return 1
  while IFS= read -r word || [ -n "$word" ]; do
    grep -qF -e "$word" "$dir/runs/$id.script" || return 1
  done < "$dir/of-write"
}
write=
if of_write; then write=yes; fi
if [ "$write" ] && [ -f "$dir/write-delay" ]; then sleep "$(cat "$dir/write-delay")"; fi
if [ "$write" ] && [ -f "$dir/write-fail" ]; then
  cat "$dir/write-fail" >&2
  finish 255
fi

shell=sh
if [ -f "$dir/shell" ]; then shell=$(cat "$dir/shell"); fi
extra=
if [ -f "$dir/env" ]; then extra=$(cat "$dir/env"); fi
cd "$dir/home" || finish 1

remote() {
  env -i HOME="$dir/home" PATH="$dir/server-bin" TMPDIR="$dir/tmp" $extra $shell -s < "$dir/runs/$id.script"
}

if [ "$write" ]; then
  if [ -f "$dir/write-cut" ] || [ -f "$dir/write-garble" ] || [ -f "$dir/write-keep" ]; then
    remote > "$dir/runs/$id.out"
    code=$?
    if [ -f "$dir/write-cut" ]; then head -n 2 "$dir/runs/$id.out"; finish 255; fi
    if [ -f "$dir/write-garble" ]; then
      head -n 2 "$dir/runs/$id.out"
      echo 'not an answer'
      finish 0
    fi
    cat "$dir/runs/$id.out"
    finish "$code"
  fi
fi
if [ -f "$dir/cut" ]; then
  remote > "$dir/runs/$id.out"
  head_bytes=$(head -n 2 "$dir/runs/$id.out" | wc -c)
  if [ "$(cat "$dir/cut")" = middle ]; then
    all=$(wc -c < "$dir/runs/$id.out")
    head_bytes=$((head_bytes + (all - head_bytes) / 2))
  fi
  head -c "$head_bytes" "$dir/runs/$id.out"
  finish 255
fi
if [ -f "$dir/replay" ]; then
  if [ -f "$dir/last-out" ]; then cat "$dir/last-out"; fi
  remote > "$dir/runs/$id.out"
  code=$?
  cp "$dir/runs/$id.out" "$dir/runs/$id.last" && mv "$dir/runs/$id.last" "$dir/last-out"
  cat "$dir/runs/$id.out"
  finish "$code"
fi
remote
finish $?
"#;

const SERVER_GIT: &str = r#"#!/bin/sh
dir='<DIR>'
if [ -f "$dir/distrust" ]; then
  case " $* " in
    *' --version '*) echo 'git version 2.41.0'; exit 0 ;;
  esac
  echo "fatal: detected dubious ownership in repository at '$(cat "$dir/distrust")'" >&2
  exit 128
fi
if [ -f "$dir/git-version" ]; then
  version=$(cat "$dir/git-version")
  for a in "$@"; do
    case "$a" in
      --version) echo "git version $version"; exit 0 ;;
    esac
  done
  case "$version" in
    2.29.* | 2.3[0-5].*)
      case " $* " in
        *' --source'* | *' --deduplicate '* | *' worktree list -z '*)
          echo 'error: unknown option' >&2; exit 129 ;;
      esac ;;
  esac
fi
exec "$dir/git/git" "$@"
"#;

const SERVER_WC: &str = r#"#!/bin/sh
dir='<DIR>'
if [ -f "$dir/first-length" ]; then
  '<WC>' "$@" | awk -v change="$(cat "$dir/first-length")" 'NR == 1 {
    length_now = $1
    if (change ~ /^[+-]/) length_now = $1 + change; else length_now = change
    sub(/[0-9]+/, length_now)
  } { print }'
else
  exec '<WC>' "$@"
fi
"#;

const SERVER_MKTEMP: &str = r#"#!/bin/sh
if [ -f '<DIR>/full-input' ]; then
  made=$('<MKTEMP>' "$@") || exit
  '<LN>' -s /dev/full "$made/0.i" || exit
  printf '%s\n' "$made"
  exit 0
fi
if [ -f '<DIR>/no-mktemp' ]; then
  echo "mktemp: failed to create directory via template '/x': Permission denied" >&2
  exit 1
fi
exec '<MKTEMP>' "$@"
"#;

pub struct SshRun {
    pub args: Vec<String>,
    pub script: String,
    pub askpass: String,
    // the `LC_ALL` that ssh itself was started with, empty when unset
    pub lc_all: String,
    // the environment ssh was started in, with the fake's own `PATH`
    pub env: String,
    pub pid: u32,
    pub ended: bool,
}

pub struct FakeSsh {
    dir: PathBuf,
}

// `bin` goes first on rever's search path, `dir` holds the server
pub fn fake_ssh(bin: &Path, dir: &Path) -> FakeSsh {
    let server_bin = dir.join("server-bin");
    for folder in [
        bin,
        &server_bin,
        &dir.join("home"),
        &dir.join("tmp"),
        &dir.join("runs"),
    ] {
        fs::create_dir_all(folder).expect("create the fake server");
    }
    fs::write(dir.join("log"), "").expect("create the ssh log");
    own_git(&dir.join("git"));
    for name in SERVER_TOOLS {
        if let Some(found) = find_tool(name) {
            symlink(found, server_bin.join(name)).expect("link a server tool");
        }
    }

    let filled = |body: &str| {
        body.replace("<DIR>", &dir.display().to_string())
            .replace("<PATH>", &env::var("PATH").expect("PATH is set"))
            .replace("<WC>", &tool("wc").display().to_string())
            .replace("<MKTEMP>", &tool("mktemp").display().to_string())
            .replace("<LN>", &tool("ln").display().to_string())
    };
    script(&server_bin, "git", &filled(SERVER_GIT));
    script(&server_bin, "wc", &filled(SERVER_WC));
    script(&server_bin, "mktemp", &filled(SERVER_MKTEMP));
    script(bin, "ssh", &filled(SSH));
    FakeSsh {
        dir: dir.to_path_buf(),
    }
}

fn find_tool(name: &str) -> Option<PathBuf> {
    let path = env::var_os("PATH").expect("PATH is set");
    env::split_paths(&path)
        .map(|entry| entry.join(name))
        .find(|candidate| candidate.is_file())
}

fn tool(name: &str) -> PathBuf {
    find_tool(name).unwrap_or_else(|| panic!("{name} on PATH"))
}

impl FakeSsh {
    // the home folder of the server, where `~` leads
    pub fn home(&self) -> PathBuf {
        self.dir.join("home")
    }

    // the server's TMPDIR
    pub fn tmp(&self) -> PathBuf {
        self.dir.join("tmp")
    }

    // where hooks of the server's git go, as with `own_git`
    pub fn git_dir(&self) -> PathBuf {
        self.dir.join("git")
    }

    pub fn git_log(&self) -> String {
        fs::read_to_string(self.dir.join("git/log")).unwrap_or_default()
    }

    pub fn set(&self, switch: &str, value: &str) {
        fs::write(self.dir.join(switch), value).expect("set a switch");
    }

    pub fn unset(&self, switch: &str) {
        fs::remove_file(self.dir.join(switch)).expect("unset a switch");
    }

    // every run ends with this code and stderr, `-G` and `-O` still answer
    pub fn fail(&self, code: i32, stderr: &str) {
        self.set("fail", &format!("{code}\n{stderr}\n"));
    }

    // the server's git refuses the folder as somebody else's
    pub fn distrust(&self, folder: &str) {
        self.set("distrust", folder);
    }

    pub fn remove_git(&self) {
        fs::remove_file(self.dir.join("server-bin/git")).expect("remove the server's git");
    }

    // the runs of `sh -s`, in the order they started
    pub fn runs(&self) -> Vec<SshRun> {
        let log = self.log();
        log.iter()
            .filter(|(kind, _)| kind == "start")
            .map(|(_, id)| {
                let ended = log.iter().any(|(kind, other)| kind == "end" && other == id);
                self.run(id, ended)
            })
            .collect()
    }

    // what a run that `write-keep` acted on sent back
    pub fn answer(&self, pid: u32) -> Vec<u8> {
        fs::read(self.dir.join(format!("runs/{pid}.out"))).expect("a kept answer")
    }

    // the `ssh -O <command>` runs
    pub fn controls(&self, command: &str) -> Vec<SshRun> {
        self.log()
            .iter()
            .filter(|(kind, _)| kind == command)
            .map(|(_, id)| self.run(id, true))
            .collect()
    }

    // the longest row of runs that each started after the one before had ended,
    // among the runs `from..to` in the order they started
    pub fn chain(&self, runs: Range<usize>) -> usize {
        let mut depths = BTreeMap::new();
        let (mut ended, mut longest, mut started) = (0, 0, 0);
        for (kind, id) in self.log() {
            if kind == "start" {
                if runs.contains(&started) {
                    depths.insert(id, ended + 1);
                    longest = longest.max(ended + 1);
                }
                started += 1;
            } else if kind == "end"
                && let Some(&depth) = depths.get(&id)
            {
                ended = ended.max(depth);
            }
        }
        longest
    }

    fn log(&self) -> Vec<(String, String)> {
        fs::read_to_string(self.dir.join("log"))
            .expect("read the ssh log")
            .lines()
            .filter_map(|line| line.split_once(' '))
            .map(|(kind, id)| (kind.to_string(), id.to_string()))
            .collect()
    }

    fn run(&self, id: &str, ended: bool) -> SshRun {
        let read = |kind: &str| {
            let bytes = fs::read(self.dir.join(format!("runs/{id}.{kind}"))).unwrap_or_default();
            String::from_utf8_lossy(&bytes).into_owned()
        };
        let args = read("args");
        SshRun {
            args: args.split_terminator('\0').map(str::to_string).collect(),
            script: read("script"),
            askpass: read("askpass"),
            lc_all: read("lc-all"),
            env: read("env"),
            pid: id.parse().expect("a pid"),
            ended,
        }
    }
}
