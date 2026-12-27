use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::gitlab::{Answer, Request, good, json};
#[cfg(unix)]
use crate::repo::script;
use crate::repo::{Git, init};

const FIRST_PAGE: usize = 4;
const FIRST_NEW_NOTE_ID: u64 = 2000;

const OPEN: &str =
    r#""system":false,"resolvable":true,"resolved":false,"resolved_by":null,"internal":false"#;
const RESOLVED: &str = r#""system":false,"resolvable":true,"resolved":true,"resolved_by":{"id":7,"username":"dan","name":"Dan Hale"},"internal":false"#;
const SYSTEM: &str =
    r#""system":true,"resolvable":false,"resolved":false,"resolved_by":null,"internal":false"#;
const INTERNAL: &str =
    r#""system":false,"resolvable":false,"resolved":false,"resolved_by":null,"internal":true"#;

pub struct MrOrigin {
    pub root: PathBuf,
    pub repo: PathBuf,
    pub base: String,
    pub head: String,
    pub merged_head: String,
    pub renamed_head: String,
    pub start: String,
    pub next_head: String,
    pub rebased_base: String,
    pub rebased_head: String,
    pushed: Arc<AtomicBool>,
}

pub fn build_mr_origin(dir: &Path) -> MrOrigin {
    let dir = std::path::absolute(dir).expect("absolute fixture dir");
    let (root, repo, home) = (dir.join("root"), dir.join("repo"), dir.join("home"));
    let (bare, work) = (root.join("acme/api.git"), dir.join("work"));
    let bare_arg = bare.display().to_string();

    let g = init(&work, &home);
    g.write("src/token.rs", "pub fn refresh() {}\n");
    g.write("src/limit.rs", "pub const LIMIT: u32 = 3;\n");
    let client: String = (1..=12).map(|line| format!("// {line}\n")).collect();
    // git's diff methods pair the last lines differently
    let client = client + "// c\n// b\n// b\n";
    g.write("src/client.rs", &client);
    g.git(&["add", "-A"]);
    g.commit("2026-01-01T00:00:00Z", "Add the client");
    let base = g.git(&["rev-parse", "HEAD"]);

    g.git(&["init", "-q", "--bare", "-b", "main", &bare_arg]);
    let origin = Git {
        dir: &bare,
        home: &home,
    };
    origin.git(&["config", "uploadpack.allowAnySHA1InWant", "true"]);
    g.git(&["remote", "add", "origin", &bare_arg]);
    g.git(&["push", "-q", "origin", "main"]);

    let repo_arg = repo.display().to_string();
    g.git(&[
        "clone",
        "-q",
        "-c",
        "core.autocrlf=false",
        &bare_arg,
        &repo_arg,
    ]);
    Git {
        dir: &repo,
        home: &home,
    }
    .append("src/limit.rs", "pub const BURST: u32 = 5;\n");

    g.write("later.txt", "later\n");
    g.git(&["add", "-A"]);
    g.commit("2026-01-02T00:00:00Z", "Later on main");
    let start = g.git(&["rev-parse", "HEAD"]);
    g.git(&["push", "-q", "origin", "main"]);

    g.git(&["checkout", "-q", "-b", "retry", &base]);
    g.write("src/token.rs", "pub fn refresh() {\n    retry();\n}\n");
    g.git(&["add", "-A"]);
    g.commit("2026-01-03T00:00:00Z", "Retry a failed refresh");
    g.write("src/log.rs", "pub fn refreshed() {}\n");
    g.git(&["add", "-A"]);
    g.commit("2026-01-04T00:00:00Z", "Log every refresh");
    let head = g.git(&["rev-parse", "HEAD"]);
    g.git(&["tag", "wip"]);
    g.git(&[
        "push",
        "-q",
        "origin",
        "HEAD:refs/merge-requests/482/head",
        "wip",
    ]);

    g.git(&["checkout", "-q", "-b", "legacy", &base]);
    g.write("src/session.rs", "pub struct Session;\n");
    g.git(&["add", "-A"]);
    g.commit("2026-01-05T00:00:00Z", "Drop legacy session store");
    let merged_head = g.git(&["rev-parse", "HEAD"]);
    g.git(&["push", "-q", "origin", "HEAD:refs/keep-around/471"]);

    g.git(&["checkout", "-q", "-b", "rename", &base]);
    g.git(&["mv", "src/client.rs", "src/http.rs"]);
    let http = "// 1\n// 3\n// 4\n// 5\n// 6\n// new a\n// new b\n// 7\n// 8\n// 9\n// 10\n// 11, changed\n// 12\n// b\n// c\n// a\n// b\n";
    g.write("src/http.rs", http);
    g.git(&["add", "-A"]);
    g.commit("2026-01-06T00:00:00Z", "Rename the client");
    let renamed_head = g.git(&["rev-parse", "HEAD"]);
    g.git(&["push", "-q", "origin", "HEAD:refs/merge-requests/490/head"]);

    // the second versions, each commit under a ref: dumb http finds only what info/refs lists
    g.git(&["checkout", "-q", "retry"]);
    g.write(
        "src/token.rs",
        "// Retries once.\npub fn refresh() {\n    retry();\n}\n",
    );
    g.write("src/log.rs", "pub fn refreshed() { log(); }\n");
    g.git(&["add", "-A"]);
    g.commit("2026-01-07T00:00:00Z", "Count the retries");
    let next_head = g.git(&["rev-parse", "HEAD"]);
    g.git(&["push", "-q", "origin", "HEAD:refs/keep-around/482-next"]);

    g.git(&["checkout", "-q", "-b", "rebased", &start]);
    g.write("src/client.rs", format!("// 0\n{client}"));
    g.git(&["add", "-A"]);
    g.commit("2026-01-08T00:00:00Z", "Number from zero");
    let rebased_base = g.git(&["rev-parse", "HEAD"]);
    g.git(&["push", "-q", "origin", "HEAD:refs/keep-around/490-base"]);

    g.git(&["mv", "src/client.rs", "src/net.rs"]);
    g.write("src/net.rs", format!("// 0\n{http}"));
    g.git(&["add", "-A"]);
    g.commit("2026-01-09T00:00:00Z", "Rename the client");
    let rebased_head = g.git(&["rev-parse", "HEAD"]);
    g.git(&["push", "-q", "origin", "HEAD:refs/keep-around/490-next"]);
    origin.git(&["update-server-info"]);

    MrOrigin {
        root,
        repo,
        base,
        head,
        merged_head,
        renamed_head,
        start,
        next_head,
        rebased_base,
        rebased_head,
        pushed: Arc::default(),
    }
}

impl MrOrigin {
    pub fn push(&self) {
        self.pushed.store(true, Ordering::SeqCst);
    }

    pub fn set_origin(&self, url: &str) {
        self.git(&["remote", "set-url", "origin", url]);
    }

    #[cfg(unix)]
    pub fn use_ssh(&self) {
        let body = format!(
            "#!/bin/sh\nfor last; do :; done; cd '{}' && eval \"$last\"\n",
            self.root.display()
        );
        let ssh = script(&self.root, "ssh", &body);
        self.set_origin("git@127.0.0.1:acme/api.git");
        self.git(&["config", "core.sshCommand", &ssh.display().to_string()]);
    }

    pub fn answer(
        &self,
        token: &str,
    ) -> impl Fn(&Request) -> Answer + Send + Sync + 'static + use<> {
        let bearer = format!("Bearer {token}");
        let root = self.root.clone();
        let mr = |iid: u64, state: &str, head: &str, about: &str| {
            format!(
                r#"{{"iid":{iid},"state":"{state}",{about},"diff_refs":{{"base_sha":"{}","start_sha":"{}","head_sha":"{head}"}}}}"#,
                self.base, self.start
            )
        };
        let listed = |iid: u64, title: &str, author_id: u64, username: &str, name: &str| {
            format!(
                r#"{{"iid":{iid},"title":"{title}","state":"opened","author":{{"id":{author_id},"username":"{username}","name":"{name}"}},"description":"","updated_at":"2026-01-06T00:00:00Z"}}"#
            )
        };
        let first = listed(482, "Fix token refresh race", 9, "devbot", "devbot");
        let second = listed(475, "Cache the tenant lookup", 7, "dan", "Dan Hale");
        let third = listed(
            468,
            "Document the retry limits",
            11,
            "priya",
            "Priya\u{202e} Raman",
        );
        let review_requested = format!("[{first}]");
        let mine = format!("[{second}]");
        let all = format!("[{first},{second},{third}]");
        let opened = mr(
            482,
            "opened",
            &self.head,
            r#""title":"Fix token refresh race","description":"Concurrent requests could each refresh the token.\n\n![spikes](/uploads/0123456789abcdef/spikes.png){width=900}\n\nOnly one caller refreshes now.","draft":false,"author":{"id":9,"username":"devbot","name":"devbot"}"#,
        );
        let merged = mr(
            471,
            "merged",
            &self.merged_head,
            r#""title":"Drop legacy session store","description":"","draft":false,"author":{"id":7,"username":"dan","name":"Dan Hale"}"#,
        );
        let renamed = mr(
            490,
            "opened",
            &self.renamed_head,
            r#""title":"Rename the client","description":"","draft":false,"author":{"id":9,"username":"devbot","name":"devbot"}"#,
        );
        let opened_next = opened.replace(&self.head, &self.next_head);
        let renamed_next = renamed
            .replace(&self.renamed_head, &self.rebased_head)
            .replace(&self.base, &self.rebased_base)
            .replace(&self.start, &self.rebased_base);
        let (head, next_head) = (self.head.clone(), self.next_head.clone());
        let pushed = Arc::clone(&self.pushed);
        // the discussions of !482, which the writes change
        let discussions = Mutex::new(self.discussions());
        let next_note_id = AtomicU64::new(FIRST_NEW_NOTE_ID);
        // GitLab sends the header on the last page too, with nothing in it
        let page = |body: &str, next: &str| {
            let mut answer = json(200, body);
            answer.headers.push(("x-next-page".into(), next.into()));
            answer
        };

        move |request: &Request| {
            let (path, query) = request
                .path
                .split_once('?')
                .unwrap_or((request.path.as_str(), ""));
            let sent = request.authorization.as_deref();
            if request.method == "POST" && path == "/push" {
                pushed.store(true, Ordering::SeqCst);
                return json(200, "{}");
            }
            let pushed = pushed.load(Ordering::SeqCst);
            if path.starts_with("/api/v4/") {
                if sent != Some(bearer.as_str()) {
                    return json(401, r#"{"message":"401 Unauthorized"}"#);
                }
                let asks = |wanted: &str| query.split('&').any(|part| part == wanted);
                if path == "/api/v4/user" {
                    return json(200, r#"{"id":7,"username":"dan"}"#);
                }
                if path == "/api/v4/projects/acme%2Fapi/merge_requests" {
                    return if asks("reviewer_id=7") {
                        json(200, &review_requested)
                    } else if asks("scope=created_by_me") {
                        json(200, &mine)
                    } else {
                        json(200, &all)
                    };
                }
                let below = path.strip_prefix("/api/v4/projects/acme%2Fapi/merge_requests/");
                if request.method != "GET"
                    && let Some((iid, below)) =
                        below.and_then(|below| below.split_once("/discussions"))
                {
                    // only !482 keeps what is written
                    let mut unkept = Vec::new();
                    let mut kept = discussions.lock().expect("discussions");
                    let threads = if iid == "482" {
                        &mut *kept
                    } else {
                        &mut unkept
                    };
                    return write(request, below, query, threads, &next_note_id);
                }
                return match below {
                    Some("482") => json(200, if pushed { &opened_next } else { &opened }),
                    Some("471") => json(200, &merged),
                    Some("490") => json(200, if pushed { &renamed_next } else { &renamed }),
                    Some("482/discussions") => {
                        let mut threads = discussions.lock().expect("discussions").clone();
                        if pushed {
                            move_positions(&mut threads, &head, &next_head);
                        }
                        let (first, last) = threads.split_at(FIRST_PAGE.min(threads.len()));
                        let body = |threads: &[Value]| Value::from(threads.to_vec()).to_string();
                        if asks("page=2") {
                            page(&body(last), "")
                        } else {
                            page(&body(first), "2")
                        }
                    }
                    Some("471/discussions" | "490/discussions") => page("[]", ""),
                    _ => good(request),
                };
            }
            if !path.starts_with("/acme/api.git/") || path.contains("..") {
                return good(request);
            }

            if !sent.is_some_and(|sent| sent.starts_with("Basic ")) {
                return Answer {
                    status: 401,
                    headers: vec![("WWW-Authenticate".into(), r#"Basic realm="GitLab""#.into())],
                    body: Vec::new(),
                };
            }
            let (status, body) = match fs::read(root.join(&path[1..])) {
                Ok(body) => (200, body),
                Err(_) => (404, Vec::new()),
            };
            Answer {
                status,
                headers: Vec::new(),
                body,
            }
        }
    }

    fn discussions(&self) -> Vec<Value> {
        let sam = user(12, "sam", "Sam Ito");
        let devbot = user(9, "devbot", "devbot");
        let dan = user(7, "dan", "Dan Hale");
        let priya = user(11, "priya", "Priya Raman");
        let discussion_note = r#""DiscussionNote""#;
        let diff_note = r#""DiffNote""#;
        let on = |flags: &str, head: &str, path: &str, line: Option<u32>| {
            format!("{flags},{}", self.position(head, path, line))
        };
        let general = |flags: &str| format!(r#"{flags},"position":null"#);
        let token = on(OPEN, &self.head, "src/token.rs", Some(2));
        let log = on(RESOLVED, &self.head, "src/log.rs", Some(1));
        let outdated = on(OPEN, &"0".repeat(40), "src/token.rs", Some(31));
        let file = on(OPEN, &self.head, "src/log.rs", None);

        let first = [
            discussion(
                "1",
                false,
                &[
                    note(
                        1126,
                        discussion_note,
                        &sam,
                        "Does this also fix the 401 spikes we saw on Monday?",
                        &general(OPEN),
                    ),
                    note(
                        1129,
                        discussion_note,
                        &devbot,
                        "Yes. The new test reproduces it.",
                        &general(OPEN),
                    ),
                ],
            ),
            discussion(
                "2",
                true,
                &[note(
                    1127,
                    "null",
                    &devbot,
                    "added 1 commit",
                    &general(SYSTEM),
                )],
            ),
            discussion(
                "3",
                false,
                &[
                    note(
                        1130,
                        diff_note,
                        &dan,
                        "Should this retry more than once?",
                        &token,
                    ),
                    note(1131, diff_note, &devbot, "Once is enough for now.", &token),
                ],
            ),
            discussion(
                "4",
                false,
                &[note(1132, diff_note, &priya, "Log the tenant too?", &log)],
            ),
        ];
        let last = [
            discussion(
                "5",
                false,
                &[
                    note(
                        1133,
                        diff_note,
                        &dan,
                        "This returns true one second early.",
                        &outdated,
                    ),
                    note(
                        1134,
                        diff_note,
                        &devbot,
                        "Fixed by comparing Instants.",
                        &outdated,
                    ),
                ],
            ),
            discussion(
                "6",
                true,
                &[note(
                    1135,
                    "null",
                    &sam,
                    "Ask security before the merge.",
                    &general(INTERNAL),
                )],
            ),
            discussion(
                "7",
                false,
                &[note(1136, diff_note, &devbot, "New module.", &file)],
            ),
        ];
        first
            .iter()
            .chain(&last)
            .map(|thread| serde_json::from_str(thread).expect("fixture discussion"))
            .collect()
    }

    fn position(&self, head: &str, path: &str, line: Option<u32>) -> String {
        let (kind, new_line, range) = match line {
            Some(line) => {
                let end = format!(
                    r#"{{"line_code":"{}_0_{line}","type":"new","old_line":null,"new_line":{line}}}"#,
                    "c".repeat(40)
                );
                let range = format!(r#"{{"start":{end},"end":{end}}}"#);
                ("text", line.to_string(), range)
            }
            None => ("file", "null".into(), "null".into()),
        };
        format!(
            r#""commit_id":"{head}","position":{{"base_sha":"{}","start_sha":"{}","head_sha":"{head}","old_path":"{path}","new_path":"{path}","position_type":"{kind}","old_line":null,"new_line":{new_line},"line_range":{range}}},"suggestions":[]"#,
            self.base, self.start
        )
    }

    fn git(&self, args: &[&str]) {
        let home = self.repo.with_file_name("home");
        Git {
            dir: &self.repo,
            home: &home,
        }
        .git(args);
    }
}

// GitLab calls a position outdated when its file changed, and moves the other lines
fn move_positions(threads: &mut [Value], head: &str, next_head: &str) {
    for thread in threads {
        for note in thread["notes"].as_array_mut().into_iter().flatten() {
            let position = &mut note["position"];
            if position["head_sha"] != head
                || position["new_path"] != "src/token.rs"
                || position["position_type"] != "text"
            {
                continue;
            }
            position["head_sha"] = next_head.into();
            for pointer in [
                "/new_line",
                "/line_range/start/new_line",
                "/line_range/end/new_line",
            ] {
                if let Some(line) = position.pointer_mut(pointer)
                    && let Some(number) = line.as_u64()
                {
                    *line = (number + 1).into();
                }
            }
        }
    }
}

// GitLab's answers to the writes; `below` is the path after "discussions"
fn write(
    request: &Request,
    below: &str,
    query: &str,
    threads: &mut Vec<Value>,
    next_note_id: &AtomicU64,
) -> Answer {
    let sent: Value = serde_json::from_slice(&request.body).unwrap_or_default();
    let written = |position: &Value| {
        let note_id = next_note_id.fetch_add(1, Ordering::SeqCst);
        let kind = if position.is_null() {
            "DiscussionNote"
        } else {
            "DiffNote"
        };
        let note = json!({
            "id": note_id,
            "type": kind,
            "body": sent["body"],
            "author": {"id": 7, "username": "dan", "name": "Dan Hale"},
            "system": false,
            "resolvable": true,
            "resolved": false,
            "internal": false,
            "position": position,
        });
        (note_id, note)
    };

    let mut parts = below.split('/').skip(1);
    let Some(thread_id) = parts.next() else {
        let (note_id, note) = written(&sent["position"]);
        let thread = json!({
            "id": format!("{note_id:040x}"),
            "individual_note": false,
            "notes": [note],
        });
        threads.push(thread.clone());
        return json(201, &thread.to_string());
    };
    let missing = json(404, r#"{"message":"404 Discussion Not Found"}"#);
    let Some(at) = threads.iter().position(|thread| thread["id"] == thread_id) else {
        return missing;
    };
    let Some(notes) = threads[at]["notes"].as_array_mut() else {
        return missing;
    };
    match (request.method.as_str(), parts.next(), parts.next()) {
        ("POST", Some("notes"), None) => {
            let (_, note) = written(&notes[0]["position"]);
            notes.push(note.clone());
            threads[at]["individual_note"] = false.into();
            json(201, &note.to_string())
        }
        ("PUT", None, None) => {
            for note in notes.iter_mut().filter(|note| note["resolvable"] == true) {
                note["resolved"] = (query == "resolved=true").into();
            }
            json(200, &threads[at].to_string())
        }
        ("PUT", Some("notes"), Some(note_id)) => match of_note(notes, note_id) {
            Some(index) => {
                notes[index]["body"] = sent["body"].clone();
                json(200, &notes[index].to_string())
            }
            None => missing,
        },
        ("DELETE", Some("notes"), Some(note_id)) => match of_note(notes, note_id) {
            Some(index) => {
                notes.remove(index);
                if notes.is_empty() {
                    threads.remove(at);
                }
                json(204, "")
            }
            None => missing,
        },
        _ => missing,
    }
}

fn of_note(notes: &[Value], note_id: &str) -> Option<usize> {
    notes
        .iter()
        .position(|note| note["id"].as_u64() == note_id.parse().ok())
}

fn user(user_id: u64, username: &str, name: &str) -> String {
    format!(
        r#"{{"id":{user_id},"name":"{name}","username":"{username}","state":"active","avatar_url":"http://localhost:3000/avatar.png","web_url":"http://localhost:3000/{username}"}}"#
    )
}

fn note(note_id: u64, kind: &str, author: &str, body: &str, rest: &str) -> String {
    format!(
        r#"{{"id":{note_id},"type":{kind},"body":"{body}","attachment":null,"author":{author},"created_at":"2026-01-06T00:00:00Z","updated_at":"2026-01-06T00:00:00Z","noteable_id":3,"noteable_type":"MergeRequest","project_id":5,"noteable_iid":null,{rest}}}"#
    )
}

fn discussion(digit: &str, individual_note: bool, notes: &[String]) -> String {
    format!(
        r#"{{"id":"{}","individual_note":{individual_note},"notes":[{}]}}"#,
        digit.repeat(40),
        notes.join(",")
    )
}
