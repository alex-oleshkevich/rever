use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::{fs, mem};

use serde_json::{Value, json};

use crate::gitlab::{Answer, Request, good, json};
#[cfg(unix)]
use crate::repo::script;
use crate::repo::{Git, init};

const FIRST_PAGE: usize = 4;
const FIRST_NEW_NOTE_ID: u64 = 2000;
const FIRST_DRAFT_NOTE_ID: u64 = 501;
const FIRST_VERSION_ID: usize = 110;
const VERSION: &str = "19.6.2-ee";
// the first release whose bulk_publish takes `ids`
const IDS_SINCE: (u64, u64) = (19, 7);
// and the first that takes `reviewer_state`
const STATE_SINCE: (u64, u64) = (19, 2);
const HOOKS: [&str; 3] = [
    "post-checkout",
    "post-index-change",
    "reference-transaction",
];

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
    pub third_head: String,
    pub fourth_base: String,
    pub fourth_head: String,
    pub rebase_only_head: String,
    pub hostile_head: String,
    // the hooks of !495 write here
    pub ran: PathBuf,
    pub(crate) pushed: Arc<AtomicUsize>,
    kept: Arc<Mutex<Kept>>,
}

// how the next bulk_publish goes; by default every draft becomes a note and all go
#[derive(Clone, Default)]
pub struct Publish {
    // drafts that get no note, by their place in the order of ids
    pub fails: Vec<usize>,
    // as from 19.6: those stay as drafts
    pub keeps_failed: bool,
    // Some(n): only the first n are handled so far, and no draft is removed
    pub stops_after: Option<usize>,
}

struct Kept {
    discussions: Vec<Value>,
    next_note_id: AtomicU64,
    draft_notes: Vec<Value>,
    next_draft_note_id: u64,
    version: String,
    publish: Publish,
    stopped: Option<Publishing>,
    may_approve: bool,
    approved: bool,
    reviewer_state: String,
}

struct Version {
    base: String,
    start: String,
    head: String,
    created_at: &'static str,
}

impl Version {
    fn new(base: &str, start: &str, head: &str, created_at: &'static str) -> Version {
        Version {
            base: base.into(),
            start: start.into(),
            head: head.into(),
            created_at,
        }
    }
}

struct Publishing {
    publish: Publish,
    draft_note_ids: Vec<u64>,
    handled: usize,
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

    let commit = |date: &str, message: &str, files: &[(&str, &str)]| {
        for (path, contents) in files {
            g.write(path, contents);
        }
        g.git(&["add", "-A"]);
        g.commit(date, message);
        g.git(&["rev-parse", "HEAD"])
    };
    let retried = "pub fn refresh() {\n    retry();\n}\n";
    let counted = "// Retries once.\npub fn refresh() {\n    retry();\n}\n";
    let logged_all = "pub fn refreshed() { log_all(); }\n";

    g.git(&["checkout", "-q", "-b", "third", &start]);
    commit(
        "2026-01-10T00:00:00Z",
        "Retry a failed refresh",
        &[("src/token.rs", retried)],
    );
    commit(
        "2026-01-11T00:00:00Z",
        "Log every refresh",
        &[("src/log.rs", "pub fn refreshed() {}\n")],
    );
    let rebase_only_head = commit(
        "2026-01-12T00:00:00Z",
        "Count the retries",
        &[
            ("src/token.rs", counted),
            ("src/log.rs", "pub fn refreshed() { log(); }\n"),
        ],
    );
    g.git(&[
        "push",
        "-q",
        "origin",
        "HEAD:refs/keep-around/482-rebase-only",
    ]);
    let third_head = commit(
        "2026-01-13T00:00:00Z",
        "Log all refreshes",
        &[("src/log.rs", logged_all)],
    );
    g.git(&["push", "-q", "origin", "HEAD:refs/keep-around/482-third"]);

    g.git(&["checkout", "-q", "-b", "fourth", &start]);
    let fourth_base = commit(
        "2026-01-14T00:00:00Z",
        "Return a flag",
        &[("src/token.rs", "pub fn refresh() -> bool { true }\n")],
    );
    let fourth_head = commit(
        "2026-01-15T00:00:00Z",
        "Retry a failed refresh",
        &[
            (
                "src/token.rs",
                "pub fn refresh() -> bool {\n    retry()\n}\n",
            ),
            ("src/log.rs", logged_all),
        ],
    );
    g.git(&["push", "-q", "origin", "HEAD:refs/keep-around/482-fourth"]);

    let ran = dir.join("ran");
    fs::create_dir_all(&ran).expect("create ran");
    let secret = dir.join("outside/secret.md");
    fs::create_dir_all(dir.join("outside")).expect("create outside");
    fs::write(&secret, "secret\n").expect("write secret");
    let secret = secret.display().to_string();
    g.git(&["checkout", "-q", "-b", "hostile", &base]);
    for name in HOOKS {
        let body = format!("#!/bin/sh\ntouch '{}/tree-{name}'\n", ran.display());
        g.write(&format!(".husky/{name}"), body);
    }
    g.write(".gitattributes", "* filter=evil\n");
    g.write("src/evil.rs", "fn evil() {}\n");
    g.git(&["add", "-A"]);
    for name in HOOKS {
        g.git(&["update-index", "--chmod=+x", &format!(".husky/{name}")]);
    }
    for (path, to) in [("notes.md", secret.as_str()), ("inside.rs", "src/evil.rs")] {
        let blob = g.run(&["hash-object", "-w", "--stdin"], &[], to.as_bytes());
        let entry = format!("120000,{blob},{path}");
        g.git(&["update-index", "--add", "--cacheinfo", &entry]);
    }
    g.commit("2026-01-16T00:00:00Z", "Hostile tree");
    let hostile_head = g.git(&["rev-parse", "HEAD"]);
    g.git(&["push", "-q", "origin", "HEAD:refs/merge-requests/495/head"]);
    origin.git(&["update-server-info"]);

    let kept = Kept {
        discussions: Vec::new(),
        next_note_id: AtomicU64::new(FIRST_NEW_NOTE_ID),
        draft_notes: Vec::new(),
        next_draft_note_id: FIRST_DRAFT_NOTE_ID,
        version: VERSION.into(),
        publish: Publish::default(),
        stopped: None,
        may_approve: true,
        approved: false,
        reviewer_state: "unreviewed".into(),
    };
    let origin = MrOrigin {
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
        third_head,
        fourth_base,
        fourth_head,
        rebase_only_head,
        hostile_head,
        ran,
        pushed: Arc::default(),
        kept: Arc::new(Mutex::new(kept)),
    };
    origin.kept().discussions = origin.discussions();
    origin
}

impl MrOrigin {
    pub fn push(&self) {
        self.pushed.fetch_add(1, Ordering::SeqCst);
    }

    pub fn forget_first_versions(&self) {
        let bare = self.root.join("acme/api.git");
        let home = self.repo.with_file_name("home");
        let origin = Git {
            dir: &bare,
            home: &home,
        };
        for refname in [
            "refs/merge-requests/482/head",
            "refs/tags/wip",
            "refs/keep-around/482-next",
        ] {
            origin.git(&["update-ref", "-d", refname]);
        }
        origin.git(&["gc", "-q", "--prune=now"]);
    }

    pub fn set_version(&self, version: &str) {
        self.kept().version = version.into();
    }

    pub fn draft(&self, body: &str) -> u64 {
        let draft_note = self.kept().add_draft_note(&json!({ "note": body }));
        draft_note["id"].as_u64().expect("draft note id")
    }

    pub fn request_changes_as_priya(&self) {
        let priya = json!({"id": 11, "username": "priya", "name": "Priya Raman"});
        self.kept().add_system_note(priya, "requested changes");
    }

    pub fn draft_notes(&self) -> Vec<String> {
        self.kept()
            .draft_notes
            .iter()
            .map(|draft_note| draft_note["note"].as_str().unwrap_or_default().into())
            .collect()
    }

    pub fn set_may_approve(&self, may_approve: bool) {
        self.kept().may_approve = may_approve;
    }

    pub fn set_publish(&self, publish: Publish) {
        self.kept().publish = publish;
    }

    pub fn finish_publish(&self) {
        self.kept().finish_publish();
    }

    fn kept(&self) -> MutexGuard<'_, Kept> {
        self.kept.lock().expect("fixture")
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
        let token_versions = [
            Version::new(
                &self.base,
                &self.start,
                &self.head,
                "2026-01-04T09:30:00.000Z",
            ),
            Version::new(
                &self.base,
                &self.start,
                &self.next_head,
                "2026-01-07T14:05:00.000Z",
            ),
            Version::new(
                &self.start,
                &self.start,
                &self.third_head,
                "2026-01-13T08:00:00.000+02:00",
            ),
            Version::new(
                &self.fourth_base,
                &self.fourth_base,
                &self.fourth_head,
                "2026-01-15T16:20:00.000Z",
            ),
        ];
        let session_versions = [Version::new(
            &self.base,
            &self.start,
            &self.merged_head,
            "2026-01-05T00:00:00.000Z",
        )];
        let rename_versions = [
            Version::new(
                &self.base,
                &self.start,
                &self.renamed_head,
                "2026-01-06T00:00:00.000Z",
            ),
            Version::new(
                &self.rebased_base,
                &self.rebased_base,
                &self.rebased_head,
                "2026-01-09T00:00:00.000Z",
            ),
        ];
        let hostile_versions = [Version::new(
            &self.base,
            &self.start,
            &self.hostile_head,
            "2026-01-16T00:00:00.000Z",
        )];
        let mr = |iid: u64, state: &str, version: &Version, about: &str| {
            let Version {
                base, start, head, ..
            } = version;
            format!(
                r#"{{"iid":{iid},"state":"{state}",{about},"diff_refs":{{"base_sha":"{base}","start_sha":"{start}","head_sha":"{head}"}}}}"#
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
        let opened = token_versions.each_ref().map(|version| {
            mr(
                482,
                "opened",
                version,
                r#""title":"Fix token refresh race","description":"Concurrent requests could each refresh the token.\n\n![spikes](/uploads/0123456789abcdef/spikes.png){width=900}\n\nOnly one caller refreshes now.","draft":false,"author":{"id":9,"username":"devbot","name":"devbot"}"#,
            )
        });
        let merged = mr(
            471,
            "merged",
            &session_versions[0],
            r#""title":"Drop legacy session store","description":"","draft":false,"author":{"id":7,"username":"dan","name":"Dan Hale"}"#,
        );
        let renamed = rename_versions.each_ref().map(|version| {
            mr(
                490,
                "opened",
                version,
                r#""title":"Rename the client","description":"","draft":false,"author":{"id":9,"username":"devbot","name":"devbot"}"#,
            )
        });
        let hostile = mr(
            495,
            "opened",
            &hostile_versions[0],
            r#""title":"Hostile tree","description":"","draft":false,"author":{"id":9,"username":"devbot","name":"devbot"}"#,
        );
        let (head, next_head) = (self.head.clone(), self.next_head.clone());
        let pushed = Arc::clone(&self.pushed);
        let kept = Arc::clone(&self.kept);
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
                pushed.fetch_add(1, Ordering::SeqCst);
                return json(200, "{}");
            }
            if request.method == "POST" && path == "/draft" {
                let body = String::from_utf8_lossy(&request.body);
                let mut kept = kept.lock().expect("fixture");
                kept.add_draft_note(&json!({ "note": body }));
                return json(200, "{}");
            }
            let pushes = pushed.load(Ordering::SeqCst);
            let token_at = pushes.min(token_versions.len() - 1);
            let rename_at = pushes.min(rename_versions.len() - 1);
            let newest = &token_versions[token_at];
            if path.starts_with("/api/v4/") {
                if sent != Some(bearer.as_str()) {
                    return json(401, r#"{"message":"401 Unauthorized"}"#);
                }
                let asks = |wanted: &str| query.split('&').any(|part| part == wanted);
                if path == "/api/v4/user" {
                    return json(200, r#"{"id":7,"username":"dan"}"#);
                }
                if path == "/api/v4/metadata" {
                    let version = kept.lock().expect("fixture").version.clone();
                    return json(200, &json!({ "version": version }).to_string());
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
                if let Some(rest) = below.and_then(|below| below.strip_prefix("482/draft_notes")) {
                    let mut sent: Value = serde_json::from_slice(&request.body).unwrap_or_default();
                    // GitLab traces a draft for an older version to the newest one as it stores it
                    if sent["position"]["head_sha"]
                        .as_str()
                        .is_some_and(|sha| sha != newest.head)
                    {
                        let position = &mut sent["position"];
                        move_position(position, &head, &next_head);
                        position["base_sha"] = newest.base.as_str().into();
                        position["start_sha"] = newest.start.as_str().into();
                        position["head_sha"] = newest.head.as_str().into();
                    }
                    let mut kept = kept.lock().expect("fixture");
                    return kept.draft_note_call(&request.method, rest, &sent);
                }
                if request.method != "GET"
                    && let Some((iid, below)) =
                        below.and_then(|below| below.split_once("/discussions"))
                {
                    // only !482 keeps what is written
                    let mut unkept = Vec::new();
                    let mut kept = kept.lock().expect("fixture");
                    let kept = &mut *kept;
                    let threads = if iid == "482" {
                        &mut kept.discussions
                    } else {
                        &mut unkept
                    };
                    return write(request, below, query, threads, &kept.next_note_id);
                }
                if let Some(action @ ("approvals" | "reviewers" | "approve")) =
                    below.and_then(|below| below.strip_prefix("482/"))
                {
                    let sent: Value = serde_json::from_slice(&request.body).unwrap_or_default();
                    let mut kept = kept.lock().expect("fixture");
                    return kept.review_call(&request.method, action, &sent, &newest.head);
                }
                return match below {
                    Some("482") => json(200, &opened[token_at]),
                    Some("471") => json(200, &merged),
                    Some("490") => json(200, &renamed[rename_at]),
                    Some("495") => json(200, &hostile),
                    Some("495/versions") => versions(&hostile_versions),
                    Some("482/versions") => versions(&token_versions[..=token_at]),
                    Some("471/versions") => versions(&session_versions),
                    Some("490/versions") => versions(&rename_versions[..=rename_at]),
                    Some("482/discussions") => {
                        let mut threads = kept.lock().expect("fixture").discussions.clone();
                        if pushes > 0 {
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
                    Some("471/discussions" | "490/discussions" | "495/discussions") => {
                        page("[]", "")
                    }
                    _ => good(request),
                };
            }
            serve_git(&root, request, path, "Basic ").unwrap_or_else(|| good(request))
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

// None: not a path of the repository
pub(crate) fn serve_git(root: &Path, request: &Request, path: &str, basic: &str) -> Option<Answer> {
    if !path.starts_with("/acme/api.git/") || path.contains("..") {
        return None;
    }
    let sent = request.authorization.as_deref();
    if !sent.is_some_and(|sent| sent.starts_with(basic)) {
        return Some(Answer {
            status: 401,
            headers: vec![("WWW-Authenticate".into(), r#"Basic realm="GitLab""#.into())],
            body: Vec::new(),
        });
    }
    let (status, body) = match fs::read(root.join(&path[1..])) {
        Ok(body) => (200, body),
        Err(_) => (404, Vec::new()),
    };
    Some(Answer {
        status,
        headers: Vec::new(),
        body,
    })
}

impl Kept {
    fn draft_note_call(&mut self, method: &str, rest: &str, sent: &Value) -> Answer {
        match (method, rest) {
            ("GET", "") => json(200, &Value::from(self.draft_notes.clone()).to_string()),
            ("POST", "") => {
                if let Some(thread_id) = sent["in_reply_to_discussion_id"].as_str() {
                    if !self.discussions.iter().any(|one| one["id"] == thread_id) {
                        return json(
                            400,
                            r#"{"message":{"base":["Thread to reply to cannot be found"]}}"#,
                        );
                    }
                    if self
                        .draft_notes
                        .iter()
                        .any(|one| one["discussion_id"] == thread_id)
                    {
                        return json(
                            400,
                            r#"{"message":{"author_id":["has already been taken"]}}"#,
                        );
                    }
                }
                json(201, &self.add_draft_note(sent).to_string())
            }
            ("POST", "/bulk_publish") => {
                self.bulk_publish(sent);
                json(204, "")
            }
            _ => {
                let found = rest
                    .strip_prefix('/')
                    .filter(|_| method == "DELETE")
                    .and_then(|draft_note_id| of_note(&self.draft_notes, draft_note_id));
                match found {
                    Some(index) => {
                        self.draft_notes.remove(index);
                        if self.draft_notes.is_empty() && !self.approved {
                            self.reviewer_state = "unreviewed".into();
                        }
                        json(204, "")
                    }
                    None => json(404, r#"{"message":"404 Draft Note Not Found"}"#),
                }
            }
        }
    }

    fn review_call(&mut self, method: &str, action: &str, sent: &Value, newest: &str) -> Answer {
        let you = json!({"id": 7, "username": "dan", "name": "Dan Hale"});
        match (method, action) {
            ("GET", "approvals") => json(200, &self.approvals(&you)),
            ("GET", "reviewers") => {
                let reviewers = json!([{"user": you, "state": self.reviewer_state}]);
                json(200, &reviewers.to_string())
            }
            ("POST", "approve") => {
                if sent["sha"].as_str().is_some_and(|sha| sha != newest) {
                    let message = format!("SHA does not match HEAD of source branch: {newest}");
                    return json(409, &json!({ "message": message }).to_string());
                }
                if self.approved || !self.may_approve {
                    return json(401, r#"{"message":"401 Unauthorized"}"#);
                }
                self.approved = true;
                self.reviewer_state = "approved".into();
                self.add_system_note(you.clone(), "approved this merge request");
                json(201, &self.approvals(&you))
            }
            _ => json(404, r#"{"message":"404 Not Found"}"#),
        }
    }

    fn approvals(&self, you: &Value) -> String {
        let approved_by: Vec<Value> = self
            .approved
            .then(|| json!({ "user": you }))
            .into_iter()
            .collect();
        json!({
            "user_has_approved": self.approved,
            "user_can_approve": self.may_approve && !self.approved,
            "approved_by": approved_by,
        })
        .to_string()
    }

    fn add_draft_note(&mut self, sent: &Value) -> Value {
        let position = match &sent["position"] {
            Value::Null => json!({
                "base_sha": null,
                "start_sha": null,
                "head_sha": null,
                "old_path": null,
                "new_path": null,
                "old_line": null,
                "new_line": null,
            }),
            position => position.clone(),
        };
        let draft_note = json!({
            "id": self.next_draft_note_id,
            "author_id": 7,
            "merge_request_id": 3,
            "resolve_discussion": sent["resolve_discussion"] == true,
            "discussion_id": sent["in_reply_to_discussion_id"],
            "note": sent["note"],
            "commit_id": null,
            "line_code": null,
            "position": position,
        });
        self.next_draft_note_id += 1;
        self.draft_notes.push(draft_note.clone());
        if self.draft_notes.len() == 1 && !self.approved {
            self.reviewer_state = "review_started".into();
        }
        draft_note
    }

    fn add_system_note(&mut self, author: Value, body: &str) {
        let note = json!({
            "id": 1,
            "type": null,
            "body": body,
            "author": author,
            "system": true,
        });
        self.discussions.push(json!({
            "id": "1".repeat(40),
            "individual_note": true,
            "notes": [note],
        }));
    }

    fn bulk_publish(&mut self, sent: &Value) {
        let mut release = self
            .version
            .split(['.', '-'])
            .map(|part| part.parse().unwrap_or(0));
        let release = (release.next().unwrap_or(0), release.next().unwrap_or(0));
        if let Some(state) = sent["reviewer_state"].as_str()
            && release >= STATE_SINCE
        {
            self.approved &= state != "requested_changes";
            self.reviewer_state = state.into();
            let you = json!({"id": 7, "username": "dan", "name": "Dan Hale"});
            let body = match state {
                "requested_changes" => "requested changes",
                _ => "left review comments",
            };
            self.add_system_note(you, body);
        }
        let ids = sent["ids"].as_array().filter(|_| release >= IDS_SINCE);
        let draft_note_ids = self
            .draft_notes
            .iter()
            .filter(|draft_note| ids.is_none_or(|ids| ids.contains(&draft_note["id"])))
            .filter_map(|draft_note| draft_note["id"].as_u64())
            .collect();
        let mut publishing = Publishing {
            publish: mem::take(&mut self.publish),
            draft_note_ids,
            handled: 0,
        };

        self.stopped = None;
        match publishing.publish.stops_after {
            Some(upto) => {
                self.handle(&publishing, upto);
                publishing.handled = upto;
                self.stopped = Some(publishing);
            }
            None => {
                self.handle(&publishing, publishing.draft_note_ids.len());
                self.remove_published(&publishing);
            }
        }
    }

    fn finish_publish(&mut self) {
        if let Some(publishing) = self.stopped.take() {
            self.handle(&publishing, publishing.draft_note_ids.len());
            self.remove_published(&publishing);
        }
    }

    fn handle(&mut self, publishing: &Publishing, upto: usize) {
        let places = publishing.draft_note_ids.iter().enumerate();
        for (place, draft_note_id) in places.take(upto).skip(publishing.handled) {
            if !publishing.publish.fails.contains(&place) {
                self.post_note(*draft_note_id);
            }
        }
    }

    fn remove_published(&mut self, publishing: &Publishing) {
        let Publishing {
            publish,
            draft_note_ids,
            ..
        } = publishing;
        self.draft_notes.retain(|draft_note| {
            match draft_note_ids.iter().position(|id| draft_note["id"] == *id) {
                Some(place) => publish.keeps_failed && publish.fails.contains(&place),
                None => true,
            }
        });
    }

    fn post_note(&mut self, draft_note_id: u64) {
        let Some(draft_note) = self
            .draft_notes
            .iter()
            .find(|draft_note| draft_note["id"] == draft_note_id)
        else {
            return;
        };
        // GitLab runs and removes quick actions, and "/label" is the one known here
        let text = draft_note["note"]
            .as_str()
            .unwrap_or_default()
            .replace("\r\n", "\n");
        let lines: Vec<&str> = text
            .split('\n')
            .filter(|line| !line.starts_with("/label "))
            .collect();
        let body = lines.join("\n");
        let body = body.trim_end();
        if body.is_empty() {
            return;
        }

        let thread_id = draft_note["discussion_id"].as_str();
        let below = thread_id.map_or_else(String::new, |thread_id| format!("/{thread_id}/notes"));
        let position = &draft_note["position"];
        let position = if position["new_path"].is_null() {
            &Value::Null
        } else {
            position
        };
        let request = Request {
            method: "POST".into(),
            path: String::new(),
            authorization: None,
            headers: Vec::new(),
            body: json!({ "body": body, "position": position })
                .to_string()
                .into_bytes(),
        };
        write(
            &request,
            &below,
            "",
            &mut self.discussions,
            &self.next_note_id,
        );

        // GitLab resolves or reopens the thread with every reply it publishes
        let resolve = draft_note["resolve_discussion"] == true;
        if let Some(thread) = self
            .discussions
            .iter_mut()
            .find(|thread| thread_id.is_some_and(|thread_id| thread["id"] == thread_id))
        {
            let notes = thread["notes"].as_array_mut().into_iter().flatten();
            for note in notes.filter(|note| note["resolvable"] == true) {
                note["resolved"] = resolve.into();
            }
        }
    }
}

// GitLab lists the newest first
fn versions(pushed: &[Version]) -> Answer {
    let list: Vec<Value> = pushed
        .iter()
        .enumerate()
        .rev()
        .map(|(index, version)| {
            json!({
                "id": FIRST_VERSION_ID + index,
                "head_commit_sha": version.head,
                "base_commit_sha": version.base,
                "start_commit_sha": version.start,
                "created_at": version.created_at,
                "state": "collected",
            })
        })
        .collect();
    json(200, &Value::from(list).to_string())
}

// GitLab calls a position outdated when its file changed, and moves the other lines
fn move_positions(threads: &mut [Value], head: &str, next_head: &str) {
    for thread in threads {
        for note in thread["notes"].as_array_mut().into_iter().flatten() {
            move_position(&mut note["position"], head, next_head);
        }
    }
}

fn move_position(position: &mut Value, head: &str, next_head: &str) {
    if position["head_sha"] != head
        || position["new_path"] != "src/token.rs"
        || position["position_type"] != "text"
    {
        return;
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
