#[cfg(unix)]
use std::fs;
#[cfg(unix)]
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard};

use serde_json::{Value, json};

use crate::gitlab::{Answer, Request, json};
use crate::mr::{MrOrigin, serve_git};
#[cfg(unix)]
use crate::repo::script;

const FIRST_REVIEW_COMMENT_ID: u64 = 2201;
const FIRST_ISSUE_COMMENT_ID: u64 = 3201;
const FIRST_SUMMARY_ID: u64 = 4201;
const BROWSER_COMMENT_ID: u64 = 2301;
const SENT_AT: &str = "2026-01-08T10:00:00Z";
const OPENED_AT: &str = "2026-01-04T12:00:00Z";

pub fn good_github(request: &Request) -> Answer {
    match request.path.as_str() {
        "/api/v3/user" => {
            let mut answer = json(200, r#"{"login":"dan","id":7}"#);
            answer
                .headers
                .push(("X-OAuth-Scopes".into(), "repo, read:org".into()));
            answer
        }
        "/api/v3/meta" => json(200, r#"{"installed_version":"3.21.0"}"#),
        _ => json(404, ""),
    }
}

#[cfg(unix)]
pub fn fake_gh(dir: &Path, body: &str) -> PathBuf {
    fs::create_dir_all(dir).expect("create gh bin dir");
    script(dir, "gh", &format!("#!/bin/sh\n{body}\n"));
    dir.to_path_buf()
}

impl MrOrigin {
    pub fn github_answer(
        &self,
        token: &str,
    ) -> impl Fn(&Request) -> Answer + Send + Sync + 'static + use<> {
        let bearer = format!("Bearer {token}");
        let basic = format!(
            "Basic {}",
            base64(format!("x-access-token:{token}").as_bytes())
        );
        let root = self.root.clone();
        let pushed = Arc::clone(&self.pushed);
        let (base, start) = (self.base.clone(), self.start.clone());
        // the head of #482 after no, one, two and three pushes, and the merge base of each
        let heads = [
            self.head.clone(),
            self.next_head.clone(),
            self.third_head.clone(),
            self.fourth_head.clone(),
        ];
        let merge_bases = [
            self.base.clone(),
            self.base.clone(),
            self.start.clone(),
            self.fourth_base.clone(),
        ];
        let merged_head = self.merged_head.clone();
        let list = list();
        let talk = Mutex::new(Talk::new(&self.head));

        move |request: &Request| {
            let head = &heads[0];
            let (path, query) = request
                .path
                .split_once('?')
                .unwrap_or((request.path.as_str(), ""));
            if request.method == "POST" && path == "/push" {
                pushed.fetch_add(1, Ordering::SeqCst);
                return json(200, "{}");
            }
            if request.method == "POST" && path == "/pending" {
                locked(&talk).switch_pending(head);
                return json(200, "{}");
            }
            // what the Submit button of the browser does
            if request.method == "POST" && path == "/submit" {
                locked(&talk).publish("COMMENT", "");
                return json(200, "{}");
            }
            if !path.starts_with("/api/") {
                return serve_git(&root, request, path, &basic)
                    .unwrap_or_else(|| good_github(request));
            }
            if request.authorization.as_deref() != Some(bearer.as_str()) {
                return json(401, r#"{"message":"Bad credentials"}"#);
            }
            let pushes = pushed.load(Ordering::SeqCst).min(heads.len() - 1);
            let newest = &heads[pushes];
            if request.method == "POST" && path == "/api/graphql" {
                let sent: Value = serde_json::from_slice(&request.body).unwrap_or_default();
                let query = sent["query"].as_str().unwrap_or_default();
                let variables = &sent["variables"];
                let thread_id = &variables["id"];
                if let Some(answer) = locked(&talk).review_mutation(query, variables) {
                    return answer;
                }
                // the first name is part of the second
                return if query.contains("unresolveReviewThread") {
                    locked(&talk).resolve("unresolveReviewThread", thread_id, false)
                } else if query.contains("resolveReviewThread") {
                    locked(&talk).resolve("resolveReviewThread", thread_id, true)
                } else if query.contains("viewerDidAuthor") {
                    match variables["number"].as_u64() {
                        Some(471) => locked(&talk).pull_request(471, "MERGED", true, &merged_head),
                        _ => locked(&talk).pull_request(482, "OPEN", false, newest),
                    }
                } else if query.contains("reviewThreads") {
                    locked(&talk).threads(newest, head)
                } else if query.contains("node(") && !query.contains("PullRequestReviewThread") {
                    locked(&talk).review_state()
                } else {
                    json(200, &list)
                };
            }
            let repo_path = path.strip_prefix("/api/v3/repos/acme/api/");
            if request.method != "GET"
                && let Some(rest) = repo_path
            {
                return locked(&talk).write(&request.method, rest, &request.body);
            }
            match repo_path {
                Some("pulls/482") => {
                    let title = "Fix token refresh race";
                    json(200, &pull(482, title, "open", "devbot", newest, &start))
                }
                Some("pulls/471") => {
                    let title = "Drop legacy session store";
                    json(
                        200,
                        &pull(471, title, "closed", "dan", &merged_head, &start),
                    )
                }
                Some(range) if range.starts_with("compare/") => {
                    let pushed_head = heads.iter().position(|head| range.ends_with(head.as_str()));
                    let base = pushed_head.map_or(&base, |at| &merge_bases[at]);
                    let merge_base = json!({ "merge_base_commit": { "sha": base } });
                    json(200, &merge_base.to_string())
                }
                Some("activity") if query == "ref=refs%2Fheads%2Fretry&per_page=100" => {
                    activity(&heads[..=pushes], &merged_head)
                }
                _ => good_github(request),
            }
        }
    }
}

struct Talk {
    threads: Vec<ReviewThread>,
    comments: Vec<Value>,
    reviews: Vec<Value>,
    next_review_comment_id: u64,
    next_issue_comment_id: u64,
    next_summary_id: u64,
    pending: Option<Pending>,
    submitted: Option<Submitted>,
}

// your review that isn't submitted yet; its node id is always `PRR_1`
struct Pending {
    pull_request: String,
    commit: String,
    comments: Vec<Value>,
}

// the review that was submitted last, with the comments it was submitted with
struct Submitted {
    state: &'static str,
    body: String,
    comments: Vec<Value>,
}

struct ReviewThread {
    // the commit its lines were written on
    commit: String,
    // GraphQL's fields without `comments`
    node: Value,
    comments: Vec<Value>,
}

fn locked(talk: &Mutex<Talk>) -> MutexGuard<'_, Talk> {
    talk.lock().expect("fixture")
}

fn who(login: &str) -> Value {
    match login {
        "dan" => json!({ "login": login, "databaseId": 7 }),
        "priya" => json!({ "login": login, "databaseId": 11 }),
        "sam" => json!({ "login": login, "databaseId": 12 }),
        _ => json!({ "login": login }),
    }
}

fn review_comment(note_id: u64, author: &str, body: &str, state: &str) -> Value {
    json!({
        "fullDatabaseId": note_id.to_string(),
        "body": body,
        "state": state,
        "author": who(author),
    })
}

fn timed(note_id: u64, author: &str, field: &str, at: &str, body: &str) -> Value {
    let mut node = json!({
        "fullDatabaseId": note_id.to_string(),
        "body": body,
        "author": who(author),
    });
    node[field] = at.into();
    node
}

fn page(nodes: &[Value]) -> Value {
    json!({ "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": nodes })
}

impl Talk {
    fn new(head: &str) -> Talk {
        let thread = |thread_id: &str, path: &str, line: Option<u32>, comments: Vec<Value>| {
            let node = json!({
                "id": thread_id,
                "isResolved": false,
                "isOutdated": false,
                "viewerCanResolve": true,
                "viewerCanUnresolve": false,
                "path": path,
                "subjectType": "LINE",
                "diffSide": "RIGHT",
                "startDiffSide": null,
                "line": line,
                "startLine": null,
                "originalLine": line,
                "originalStartLine": null,
            });
            ReviewThread {
                commit: head.into(),
                node,
                comments,
            }
        };
        let said = |note_id, author, body| review_comment(note_id, author, body, "SUBMITTED");
        let asked = vec![
            said(2101, "dan", "Should this retry more than once?"),
            said(2102, "devbot", "Once is enough for now."),
        ];
        let mut threads = vec![
            thread("PRRT_1", "src/token.rs", Some(2), asked),
            thread(
                "PRRT_2",
                "src/log.rs",
                Some(1),
                vec![said(2103, "priya", "Log the tenant too?")],
            ),
            thread(
                "PRRT_3",
                "src/token.rs",
                None,
                vec![
                    said(2104, "dan", "This returns true one second early."),
                    said(2105, "devbot", "Fixed by comparing Instants."),
                ],
            ),
            thread(
                "PRRT_4",
                "src/log.rs",
                None,
                vec![said(2106, "devbot", "New module.")],
            ),
            thread(
                "PRRT_5",
                "src/token.rs",
                Some(1),
                vec![review_comment(2107, "dan", "Rename this?", "PENDING")],
            ),
        ];
        threads[1].node["isResolved"] = true.into();
        threads[1].node["viewerCanResolve"] = false.into();
        threads[1].node["viewerCanUnresolve"] = true.into();
        threads[2].node["isOutdated"] = true.into();
        threads[2].node["originalLine"] = 31.into();
        threads[3].node["subjectType"] = "FILE".into();
        threads[3].node["viewerCanResolve"] = false.into();

        let comment = |note_id, author, at, body| timed(note_id, author, "createdAt", at, body);
        let review = |note_id, author, at, body| timed(note_id, author, "submittedAt", at, body);
        Talk {
            threads,
            comments: vec![
                comment(
                    3101,
                    "sam",
                    "2026-01-04T10:00:00Z",
                    "Does this also fix the 401 spikes we saw on Monday?",
                ),
                comment(
                    3102,
                    "dan",
                    "2026-01-06T10:00:00Z",
                    "Yes. The new test reproduces it.",
                ),
            ],
            reviews: vec![
                review(
                    4101,
                    "priya",
                    "2026-01-05T10:00:00Z",
                    "Two questions below.",
                ),
                review(4102, "priya", "2026-01-07T10:00:00Z", ""),
            ],
            next_review_comment_id: FIRST_REVIEW_COMMENT_ID,
            next_issue_comment_id: FIRST_ISSUE_COMMENT_ID,
            next_summary_id: FIRST_SUMMARY_ID,
            pending: None,
            submitted: None,
        }
    }

    // after a push a line of src/token.rs is one further down, and a line of src/log.rs is gone
    fn threads(&self, newest: &str, first_head: &str) -> Answer {
        let threads: Vec<Value> = self
            .threads
            .iter()
            .map(|thread| {
                let mut node = thread.node.clone();
                let moves = newest != first_head
                    && thread.commit == first_head
                    && node["subjectType"] == "LINE"
                    && node["isOutdated"] == false;
                if moves && node["path"] == "src/token.rs" {
                    for field in ["line", "startLine"] {
                        if let Some(line) = node[field].as_u64() {
                            node[field] = (line + 1).into();
                        }
                    }
                } else if moves && node["path"] == "src/log.rs" {
                    node["isOutdated"] = true.into();
                    node["line"] = Value::Null;
                    node["startLine"] = Value::Null;
                }
                node["comments"] = page(&thread.comments);
                node
            })
            .collect();
        let answer = json!({ "data": {
            "viewer": { "databaseId": 7 },
            "repository": { "pullRequest": {
                "headRefOid": newest,
                "reviewThreads": page(&threads),
                "comments": page(&self.comments),
                "reviews": page(&self.reviews),
            } },
        } });
        json(200, &answer.to_string())
    }

    fn resolve(&mut self, mutation: &str, thread_id: &Value, on: bool) -> Answer {
        let found = self
            .threads
            .iter_mut()
            .find(|thread| thread.node["id"] == *thread_id);
        let mut answer = json!({ "data": {} });
        match found {
            Some(thread) => {
                if thread.node["isResolved"] != on {
                    let can_resolve = thread.node["viewerCanResolve"].take();
                    let can_unresolve = thread.node["viewerCanUnresolve"].take();
                    thread.node["viewerCanResolve"] = can_unresolve;
                    thread.node["viewerCanUnresolve"] = can_resolve;
                    thread.node["isResolved"] = on.into();
                }
                answer["data"][mutation] = json!({ "thread": { "id": thread_id } });
            }
            None => {
                answer["data"][mutation] = Value::Null;
                answer["errors"] =
                    json!([{ "type": "NOT_FOUND", "message": "Could not resolve to a node" }]);
            }
        }
        json(200, &answer.to_string())
    }

    fn write(&mut self, method: &str, path: &str, body: &[u8]) -> Answer {
        let sent: Value = serde_json::from_slice(body).unwrap_or_default();
        let parts: Vec<&str> = path.split('/').collect();
        match (method, parts.as_slice()) {
            ("POST", ["pulls", "482", "comments", ..]) if self.pending.is_some() => json(
                422,
                r#"{"message":"Validation Failed","errors":[{"resource":"PullRequestReview","code":"custom","field":"user_id","message":"user_id can only have one pending review per pull request"}]}"#,
            ),
            ("POST", ["pulls", "482", "comments"]) => self.new_thread(&sent),
            ("POST", ["pulls", "482", "comments", first, "replies"]) => self.reply(first, &sent),
            ("POST", ["issues", "482", "comments"]) => self.new_comment(&sent),
            ("PATCH" | "DELETE", ["pulls", "comments", note_id]) => {
                let removes = method == "DELETE";
                let found = self
                    .threads
                    .iter_mut()
                    .any(|thread| change(&mut thread.comments, note_id, removes, &sent["body"]));
                self.threads.retain(|thread| !thread.comments.is_empty());
                changed(found, note_id, removes)
            }
            ("PATCH" | "DELETE", ["issues", "comments", note_id]) => {
                let removes = method == "DELETE";
                let found = change(&mut self.comments, note_id, removes, &sent["body"]);
                changed(found, note_id, removes)
            }
            _ => not_found(),
        }
    }

    fn new_thread(&mut self, sent: &Value) -> Answer {
        let note_id = self.next_review_comment_id;
        self.next_review_comment_id += 1;
        self.add_thread(note_id, sent);
        created(note_id)
    }

    fn add_thread(&mut self, note_id: u64, sent: &Value) {
        let subject = match sent["subject_type"] == "file" {
            true => "FILE",
            false => "LINE",
        };
        let node = json!({
            "id": format!("PRRT_{note_id}"),
            "isResolved": false,
            "isOutdated": false,
            "viewerCanResolve": true,
            "viewerCanUnresolve": false,
            "path": sent["path"],
            "subjectType": subject,
            "diffSide": sent["side"].as_str().unwrap_or("RIGHT"),
            "startDiffSide": sent["start_side"],
            "line": sent["line"],
            "startLine": sent["start_line"],
            "originalLine": sent["line"],
            "originalStartLine": sent["start_line"],
        });
        let body = sent["body"].as_str().unwrap_or_default();
        self.threads.push(ReviewThread {
            commit: sent["commit_id"].as_str().unwrap_or_default().into(),
            node,
            comments: vec![review_comment(note_id, "dan", body, "SUBMITTED")],
        });
    }

    // GitHub takes a reply below the thread's first comment only
    fn reply(&mut self, first: &str, sent: &Value) -> Answer {
        let note_id = self.next_review_comment_id;
        let found = self.threads.iter_mut().find(|thread| {
            thread
                .comments
                .first()
                .is_some_and(|comment| comment["fullDatabaseId"] == first)
        });
        let Some(thread) = found else {
            return not_found();
        };
        let body = sent["body"].as_str().unwrap_or_default();
        thread
            .comments
            .push(review_comment(note_id, "dan", body, "SUBMITTED"));
        self.next_review_comment_id += 1;
        created(note_id)
    }

    fn new_comment(&mut self, sent: &Value) -> Answer {
        let note_id = self.next_issue_comment_id;
        self.next_issue_comment_id += 1;
        let body = sent["body"].as_str().unwrap_or_default();
        self.comments
            .push(timed(note_id, "dan", "createdAt", SENT_AT, body));
        created(note_id)
    }

    fn switch_pending(&mut self, head: &str) {
        if self.pending.take().is_some() {
            return;
        }
        let comment = json!({
            "id": format!("PRRC_{BROWSER_COMMENT_ID}"),
            "fullDatabaseId": BROWSER_COMMENT_ID.to_string(),
            "body": "From the browser",
            "path": "src/log.rs",
            "line": 1,
            "startLine": null,
            "side": "RIGHT",
            "startSide": null,
            "subject": "LINE",
            "replyTo": null,
        });
        self.pending = Some(Pending {
            pull_request: "PR_482".into(),
            commit: head.into(),
            comments: vec![comment],
        });
    }

    fn pull_request(&self, number: u64, state: &str, did_author: bool, head: &str) -> Answer {
        let pull_request = format!("PR_{number}");
        let reviews: Vec<Value> = self
            .pending
            .iter()
            .filter(|pending| pending.pull_request == pull_request)
            .map(
                |pending| json!({ "id": "PRR_1", "body": "", "comments": page(&pending.comments) }),
            )
            .collect();
        graphql(json!({ "repository": { "pullRequest": {
            "id": pull_request,
            "state": state,
            "viewerDidAuthor": did_author,
            "headRefOid": head,
            "reviews": { "nodes": reviews },
        } } }))
    }

    fn review_state(&self) -> Answer {
        let (state, body, comments) = match (&self.pending, &self.submitted) {
            (Some(pending), _) => ("PENDING", "", &pending.comments),
            (None, Some(review)) => (review.state, review.body.as_str(), &review.comments),
            (None, None) => return unknown_node("node"),
        };
        let ids: Vec<Value> = comments
            .iter()
            .map(|comment| json!({ "fullDatabaseId": comment["fullDatabaseId"] }))
            .collect();
        graphql(json!({ "node": { "state": state, "body": body, "comments": page(&ids) } }))
    }

    // None: not a mutation of a review. The names contain each other, so the `(` is matched too
    fn review_mutation(&mut self, query: &str, variables: &Value) -> Option<Answer> {
        let is = |name: &str| query.contains(&format!("{name}("));
        let answer = if is("addPullRequestReview") {
            self.add_review(variables)
        } else if is("addPullRequestReviewThread") {
            self.add_pending(variables, None)
        } else if is("addPullRequestReviewThreadReply") {
            self.add_pending(variables, variables["thread"].as_str())
        } else if is("submitPullRequestReview") {
            self.submit_review(variables)
        } else if is("deletePullRequestReviewComment") {
            self.delete_pending_comment(&variables["id"])
        } else if is("deletePullRequestReview") {
            self.delete_review(&variables["id"])
        } else {
            return None;
        };
        Some(answer)
    }

    fn add_review(&mut self, variables: &Value) -> Answer {
        if self.pending.is_some() {
            let message = "User can only have one pending review per pull request";
            return refused("addPullRequestReview", "UNPROCESSABLE", message);
        }
        self.pending = Some(Pending {
            pull_request: variables["id"].as_str().unwrap_or_default().into(),
            commit: variables["commit"].as_str().unwrap_or_default().into(),
            comments: Vec::new(),
        });
        graphql(json!({ "addPullRequestReview": { "pullRequestReview": { "id": "PRR_1" } } }))
    }

    // a thread of its own, or a reply in `thread_id`
    fn add_pending(&mut self, variables: &Value, thread_id: Option<&str>) -> Answer {
        let mutation = match thread_id {
            Some(_) => "addPullRequestReviewThreadReply",
            None => "addPullRequestReviewThread",
        };
        let note_id = self.next_review_comment_id;
        let mut comment = json!({
            "id": format!("PRRC_{note_id}"),
            "fullDatabaseId": note_id.to_string(),
            "body": variables["body"],
            "path": variables["path"],
            "line": variables["line"],
            "startLine": variables["startLine"],
            "side": variables["side"],
            "startSide": variables["startSide"],
            "subject": variables["subject"],
            "replyTo": null,
        });
        if let Some(thread_id) = thread_id {
            let found = self
                .threads
                .iter()
                .find(|thread| thread.node["id"] == thread_id);
            let Some(thread) = found else {
                return unknown_node(mutation);
            };
            comment["path"] = thread.node["path"].clone();
            comment["line"] = thread.node["line"].clone();
            comment["replyTo"] = json!({ "fullDatabaseId": thread.comments[0]["fullDatabaseId"] });
            comment["thread"] = thread_id.into();
        }
        let Some(pending) = &mut self.pending else {
            return unknown_node(mutation);
        };
        pending.comments.push(comment);
        self.next_review_comment_id += 1;

        let added = json!({ "fullDatabaseId": note_id.to_string() });
        match thread_id {
            Some(_) => graphql(json!({ mutation: { "comment": added } })),
            None => {
                graphql(json!({ mutation: { "thread": { "comments": { "nodes": [added] } } } }))
            }
        }
    }

    fn submit_review(&mut self, variables: &Value) -> Answer {
        let Some(pending) = &self.pending else {
            return unknown_node("submitPullRequestReview");
        };
        let event = variables["event"].as_str().unwrap_or_default();
        // #471 is dan's own
        if event == "APPROVE" && pending.pull_request == "PR_471" {
            let message = "Can not approve your own pull request";
            return refused("submitPullRequestReview", "UNPROCESSABLE", message);
        }
        let state = self.publish(event, variables["body"].as_str().unwrap_or_default());
        graphql(json!({ "submitPullRequestReview": { "pullRequestReview": { "state": state } } }))
    }

    // every pending comment becomes public, as the REST writes make them
    fn publish(&mut self, event: &str, body: &str) -> &'static str {
        let state = match event {
            "APPROVE" => "APPROVED",
            "REQUEST_CHANGES" => "CHANGES_REQUESTED",
            _ => "COMMENTED",
        };
        let Some(pending) = self.pending.take() else {
            return state;
        };
        for comment in &pending.comments {
            let note_id = comment["fullDatabaseId"]
                .as_str()
                .and_then(|note_id| note_id.parse().ok())
                .unwrap_or_default();
            let said = comment["body"].as_str().unwrap_or_default();
            if let Some(thread_id) = comment["thread"].as_str() {
                let found = self
                    .threads
                    .iter_mut()
                    .find(|thread| thread.node["id"] == thread_id);
                if let Some(thread) = found {
                    thread
                        .comments
                        .push(review_comment(note_id, "dan", said, "SUBMITTED"));
                }
                continue;
            }
            let subject_type = (comment["subject"] == "FILE").then_some("file");
            let sent = json!({
                "body": said,
                "path": comment["path"],
                "line": comment["line"],
                "side": comment["side"],
                "start_line": comment["startLine"],
                "start_side": comment["startSide"],
                "subject_type": subject_type,
                "commit_id": pending.commit,
            });
            self.add_thread(note_id, &sent);
        }
        if !body.trim().is_empty() {
            let summary = timed(self.next_summary_id, "dan", "submittedAt", SENT_AT, body);
            self.reviews.push(summary);
            self.next_summary_id += 1;
        }
        self.submitted = Some(Submitted {
            state,
            body: body.into(),
            comments: pending.comments,
        });
        state
    }

    // deleting the last comment leaves the review
    fn delete_pending_comment(&mut self, node_id: &Value) -> Answer {
        let mutation = "deletePullRequestReviewComment";
        let Some(pending) = &mut self.pending else {
            return unknown_node(mutation);
        };
        let before = pending.comments.len();
        pending.comments.retain(|comment| comment["id"] != *node_id);
        if pending.comments.len() == before {
            return unknown_node(mutation);
        }
        graphql(json!({ mutation: { "clientMutationId": null } }))
    }

    fn delete_review(&mut self, node_id: &Value) -> Answer {
        let mutation = "deletePullRequestReview";
        if *node_id != "PRR_1" {
            return unknown_node(mutation);
        }
        if self.pending.take().is_some() {
            return graphql(json!({ mutation: { "clientMutationId": null } }));
        }
        if self.submitted.is_none() {
            return unknown_node(mutation);
        }
        let message = "Can not delete a non-pending pull request review";
        refused(mutation, "UNPROCESSABLE", message)
    }
}

fn graphql(data: Value) -> Answer {
    json(200, &json!({ "data": data }).to_string())
}

// GraphQL says 200 to a failure too
fn refused(field: &str, kind: &str, message: &str) -> Answer {
    let answer = json!({
        "data": { field: null },
        "errors": [{ "type": kind, "message": message }],
    });
    json(200, &answer.to_string())
}

fn unknown_node(field: &str) -> Answer {
    refused(field, "NOT_FOUND", "Could not resolve to a node")
}

fn change(comments: &mut Vec<Value>, note_id: &str, removes: bool, body: &Value) -> bool {
    let Some(index) = comments
        .iter()
        .position(|comment| comment["fullDatabaseId"] == note_id)
    else {
        return false;
    };
    if removes {
        comments.remove(index);
    } else {
        comments[index]["body"] = body.clone();
    }
    true
}

fn created(note_id: u64) -> Answer {
    json(201, &json!({ "id": note_id }).to_string())
}

fn changed(found: bool, note_id: &str, removed: bool) -> Answer {
    match (found, removed) {
        (false, _) => not_found(),
        (true, true) => json(204, ""),
        (true, false) => json(200, &format!(r#"{{"id":{note_id}}}"#)),
    }
}

fn not_found() -> Answer {
    json(404, r#"{"message":"Not Found"}"#)
}

// GitHub lists the newest first; `before` is where the branch was created
fn activity(heads: &[String], before: &str) -> Answer {
    let pushed = [
        ("push", "2026-01-04T09:30:00Z"),
        ("push", "2026-01-07T14:05:00Z"),
        ("force_push", "2026-01-13T08:00:00Z"),
        ("force_push", "2026-01-15T08:00:00Z"),
    ];
    let entry = |from: &str, after: &str, kind: &str, at: &str| {
        json!({
            "before": from,
            "after": after,
            "ref": "refs/heads/retry",
            "timestamp": at,
            "activity_type": kind,
        })
    };
    let mut from = before;
    let mut list = vec![entry(
        &"0".repeat(40),
        before,
        "branch_creation",
        "2026-01-03T09:00:00Z",
    )];
    for (head, (kind, at)) in heads.iter().zip(pushed) {
        list.push(entry(from, head, kind, at));
        from = head;
    }
    list.reverse();
    json(200, &Value::from(list).to_string())
}

// a closed pull request is a merged one here
fn pull(number: u64, title: &str, state: &str, author: &str, head: &str, base: &str) -> String {
    // the fork of #471 is gone
    let (branch, repository) = match number {
        482 => ("retry", json!({ "full_name": "acme/api" })),
        _ => ("legacy", Value::Null),
    };
    json!({
        "number": number,
        "title": title,
        "body": "Concurrent requests could each refresh the token.",
        "state": state,
        "merged": state == "closed",
        "draft": false,
        "user": { "login": author },
        "created_at": OPENED_AT,
        "head": { "sha": head, "ref": branch, "repo": repository },
        "base": { "sha": base },
    })
    .to_string()
}

fn list() -> String {
    let node = |number: u64, title: &str, author: &str| json!({ "number": number, "title": title, "author": { "login": author } });
    let first = node(482, "Fix token refresh race", "devbot");
    let second = node(475, "Cache the tenant lookup", "dan");
    let third = node(468, "Document the retry limits", "priya");
    json!({ "data": {
        "requested": { "nodes": [first] },
        "mine": { "nodes": [second] },
        "repository": { "pullRequests": { "nodes": [first, second, third] } },
    } })
    .to_string()
}

// what git sends with a credential; the workspace has no base64 crate
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::new();
    for chunk in bytes.chunks(3) {
        let word = chunk.iter().enumerate().fold(0, |word, (at, &byte)| {
            word | u32::from(byte) << (16 - 8 * at)
        });
        for place in 0..4 {
            text.push(if place <= chunk.len() {
                char::from(ALPHABET[(word >> (18 - 6 * place)) as usize & 63])
            } else {
                '='
            });
        }
    }
    text
}
