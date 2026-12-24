use std::fs;
use std::path::{Path, PathBuf};

use crate::gitlab::{Answer, Request, good, json};
#[cfg(unix)]
use crate::repo::script;
use crate::repo::{Git, init};

pub struct MrOrigin {
    pub root: PathBuf,
    pub repo: PathBuf,
    pub base: String,
    pub head: String,
    pub merged_head: String,
    start: String,
}

pub fn build_mr_origin(dir: &Path) -> MrOrigin {
    let dir = std::path::absolute(dir).expect("absolute fixture dir");
    let (root, repo, home) = (dir.join("root"), dir.join("repo"), dir.join("home"));
    let (bare, work) = (root.join("acme/api.git"), dir.join("work"));
    let bare_arg = bare.display().to_string();

    let g = init(&work, &home);
    g.write("src/token.rs", "pub fn refresh() {}\n");
    g.write("src/limit.rs", "pub const LIMIT: u32 = 3;\n");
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
    origin.git(&["update-server-info"]);

    MrOrigin {
        root,
        repo,
        base,
        head,
        merged_head,
        start,
    }
}

impl MrOrigin {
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
        let mr = |iid: u64, state: &str, head: &str| {
            format!(
                r#"{{"iid":{iid},"state":"{state}","diff_refs":{{"base_sha":"{}","start_sha":"{}","head_sha":"{head}"}}}}"#,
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
        let opened = mr(482, "opened", &self.head);
        let merged = mr(471, "merged", &self.merged_head);

        move |request: &Request| {
            let (path, query) = request
                .path
                .split_once('?')
                .unwrap_or((request.path.as_str(), ""));
            let sent = request.authorization.as_deref();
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
                return match path.strip_prefix("/api/v4/projects/acme%2Fapi/merge_requests/") {
                    Some("482") => json(200, &opened),
                    Some("471") => json(200, &merged),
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

    fn git(&self, args: &[&str]) {
        let home = self.repo.with_file_name("home");
        Git {
            dir: &self.repo,
            home: &home,
        }
        .git(args);
    }
}
