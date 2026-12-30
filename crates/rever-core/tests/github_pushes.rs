#![cfg(unix)]

use std::{fs, path::Path, sync::Arc, time::Duration};

use rever_core::{
    Core, CoreConfig, DiffRefs, FileStatus, Load, ProjectId, Push, Pushes, Rebase, Refresh, Review,
    ReviewId, Source, State, Stored, Target, UiMsg,
};
use rever_testkit::{Answer, FakeGitLab, MrOrigin, Request, build_mr_origin, own_git};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::time::timeout;

const WAIT_SECS: u64 = 90;
const PUSHED_AFTER_OPENING: u32 = 35;
const SHOWN_PUSHES: u32 = 30;
const TOKEN: &str = "ghp_e29secret";
const PULL: &str = "/api/v3/repos/acme/api/pulls/482";
const COMPARE: &str = "/api/v3/repos/acme/api/compare/";
const ACTIVITY: &str = "/api/v3/repos/acme/api/activity?ref=refs%2Fheads%2Fretry&per_page=100";
const ANY_ACTIVITY: &str = "/api/v3/repos/acme/api/activity";
const GRAPHQL: &str = "/api/graphql";

struct Session {
    server: FakeGitLab,
    sandbox: TempDir,
    core: Core,
    project: ProjectId,
}

impl Session {
    async fn start(origin: &MrOrigin, server: FakeGitLab) -> Session {
        Session::start_in(origin, server, false).await
    }

    async fn over_ssh(origin: &MrOrigin, server: FakeGitLab) -> Session {
        Session::start_in(origin, server, true).await
    }

    async fn start_in(origin: &MrOrigin, server: FakeGitLab, ssh: bool) -> Session {
        let sandbox = TempDir::new().unwrap();
        own_git(&sandbox.path().join("bin"));
        own_git(&sandbox.path().join("tools"));
        if ssh {
            origin.use_ssh();
        } else {
            origin.set_origin(&format!("{}/acme/api.git", server.url));
        }
        account(sandbox.path(), &server.url);
        let core = Core::start(config(sandbox.path())).unwrap();
        let state = open(&core, &origin.repo).await;
        Session {
            server,
            sandbox,
            core,
            project: state.active_project_id.unwrap(),
        }
    }

    fn host(&self) -> &str {
        self.server.url.trim_start_matches("http://")
    }

    fn state(&self) -> Arc<State> {
        self.core.state().borrow().clone()
    }

    fn mark(&self) -> usize {
        self.server.requests().len()
    }

    fn api_since(&self, since: usize) -> Vec<String> {
        self.server.requests()[since..]
            .iter()
            .filter(|request| request.path.starts_with("/api/"))
            .map(|request| request.path.clone())
            .collect()
    }

    fn api(&self) -> Vec<String> {
        self.api_since(0)
    }

    fn activity_requests(&self) -> Vec<String> {
        let mut paths = self.api();
        paths.retain(|path| path.contains("/activity"));
        paths
    }

    // the pushes are compared all at once, so in no order
    fn compare_requests(&self) -> Vec<String> {
        let mut paths = self.api();
        paths.retain(|path| path.starts_with(COMPARE));
        paths.sort();
        paths
    }

    fn fetches(&self) -> Vec<String> {
        fs::read_to_string(self.sandbox.path().join("bin/log"))
            .unwrap()
            .lines()
            .filter(|line| line.split_whitespace().any(|word| word == "fetch"))
            .map(str::to_string)
            .collect()
    }

    // waits for the diff, the drafts, the pushes and the comments
    async fn open_mr(&self, number: u64) -> Arc<Review> {
        self.core
            .send(UiMsg::OpenMr(self.project, format!("#{number}")));
        let state = wait_for(&self.core, |state| {
            current_review(state).is_some_and(|review| {
                matches!(review.target, Target::Mr { number: found, .. } if found == number)
                    && (matches!(review.load, Load::Failed(_))
                        || review.load == Load::Ready
                            && review.stored == Stored::Loaded
                            && review.past.pushes != Pushes::Unread
                            && match review.threads.load {
                                Load::Ready => review.threads.found.is_some(),
                                Load::Failed(_) => true,
                                Load::Loading { .. } => false,
                            })
            })
        })
        .await;
        let review = current_review(&state).unwrap();
        assert_eq!(review.load, Load::Ready);
        review.clone()
    }

    async fn look(&self, review_id: ReviewId) {
        let hide = !self.state().hide_viewed;
        self.core.send(UiMsg::Look(review_id));
        self.core.send(UiMsg::HideViewed(hide));
        wait_for(&self.core, |state| {
            state.hide_viewed == hide
                && state.refresh == Refresh::Idle
                && current_review(state).is_some_and(|review| review.threads.load == Load::Ready)
        })
        .await;
    }

    async fn refresh(&self, review_id: ReviewId) {
        self.core.send(UiMsg::Refresh(review_id));
        wait_for(&self.core, |state| {
            matches!(state.refresh, Refresh::Done(_))
                && current_review(state).is_some_and(|review| {
                    review.load == Load::Ready && review.threads.load == Load::Ready
                })
        })
        .await;
    }

    async fn compare(&self, from: u32, to: u32, rebase: Rebase) -> Arc<Review> {
        let state = self.state();
        let review = current_review(&state).unwrap();
        let push = |number: u32| {
            review
                .past
                .pushes
                .list()
                .iter()
                .find(|push| push.number == number)
                .cloned()
                .expect("the push")
        };
        let target = Target::Pushes {
            from: push(from),
            to: push(to),
            rebase,
        };
        let before = review.review_id;
        self.core.send(UiMsg::OpenReview(self.project, target));
        let state = wait_for(&self.core, |state| {
            current_review(state).is_some_and(|review| {
                review.review_id != before && !matches!(review.load, Load::Loading { .. })
            })
        })
        .await;
        current_review(&state).unwrap().clone()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.core.shutdown();
    }
}

// the fixture after `pushes` pushes
fn fixture(pushes: usize) -> (TempDir, MrOrigin) {
    let dir = TempDir::new().unwrap();
    let origin = build_mr_origin(dir.path());
    for _ in 0..pushes {
        origin.push();
    }
    (dir, origin)
}

fn config(sandbox: &Path) -> CoreConfig {
    CoreConfig {
        config_dir: sandbox.join("config"),
        state_dir: sandbox.join("state"),
        search_path: Some(sandbox.join("bin").into()),
        home_dir: None,
        visual: None,
        editor: None,
        keyring: None,
        ssh: rever_core::SshConfig::default(),
    }
}

fn account(sandbox: &Path, url: &str) {
    fs::create_dir_all(sandbox.join("config")).unwrap();
    fs::write(
        sandbox.join("config/settings.toml"),
        format!("[[accounts]]\nurl = \"{url}\"\nforge = \"github\"\n"),
    )
    .unwrap();
    fs::create_dir_all(sandbox.join("state")).unwrap();
    fs::write(
        sandbox.join("state/tokens.json"),
        format!("{{\"{url}\":\"{TOKEN}\"}}"),
    )
    .unwrap();
}

async fn wait_for(core: &Core, condition: impl Fn(&State) -> bool) -> Arc<State> {
    let mut receiver = core.state();
    let state = timeout(
        Duration::from_secs(WAIT_SECS),
        receiver.wait_for(|state| condition(state)),
    )
    .await
    .expect("in time")
    .unwrap();
    Arc::clone(&state)
}

async fn open(core: &Core, repo: &Path) -> Arc<State> {
    core.send(UiMsg::OpenProject(Source::Local {
        path: repo.to_path_buf(),
    }));
    wait_for(core, |state| {
        current_review(state).is_some_and(|review| {
            review.target == Target::WorkingTree
                && review.load == Load::Ready
                && review.stored == Stored::Loaded
        })
    })
    .await
}

fn current_review(state: &State) -> Option<&Arc<Review>> {
    state
        .reviews
        .values()
        .find(|review| Some(review.project_id) == state.active_project_id)
}

fn reply(status: u16, body: &str) -> Answer {
    Answer {
        status,
        headers: vec![("Content-Type".into(), "application/json".into())],
        body: body.into(),
    }
}

// the fixture, with the answers that `replace` gives instead of its own
fn server(
    origin: &MrOrigin,
    replace: impl Fn(&Request) -> Option<Answer> + Send + Sync + 'static,
) -> FakeGitLab {
    let answer = origin.github_answer(TOKEN);
    FakeGitLab::start(move |request| replace(request).unwrap_or_else(|| answer(request)))
}

fn fixture_server(origin: &MrOrigin) -> FakeGitLab {
    FakeGitLab::start(origin.github_answer(TOKEN))
}

// the fixture with `list` as the activity of every branch
fn activity_answered(origin: &MrOrigin, list: Vec<Value>) -> FakeGitLab {
    let body = Value::from(list).to_string();
    server(origin, move |request| {
        request
            .path
            .starts_with(ANY_ACTIVITY)
            .then(|| reply(200, &body))
    })
}

fn entry(after: &str, kind: &str, at: &str) -> Value {
    json!({"after": after, "activity_type": kind, "timestamp": at})
}

// page 2 of the comparison of the target branch with `head`
fn compare_path(origin: &MrOrigin, head: &str) -> String {
    format!("{COMPARE}{}...{head}?per_page=1&page=2", origin.start)
}

fn compare_paths(origin: &MrOrigin, heads: &[&str]) -> Vec<String> {
    let mut paths: Vec<String> = heads
        .iter()
        .map(|head| compare_path(origin, head))
        .collect();
    paths.sort();
    paths
}

fn push(number: u32, at: &str, base: &str, head: &str) -> Push {
    Push {
        number,
        at: at.into(),
        diff_refs: DiffRefs {
            base_sha: base.into(),
            start_sha: base.into(),
            head_sha: head.into(),
        },
    }
}

fn listed(review: &Review) -> Vec<Push> {
    assert!(
        matches!(review.past.pushes, Pushes::Listed(_)),
        "{:?}",
        review.past.pushes
    );
    review.past.pushes.list().to_vec()
}

fn numbered(review: &Review) -> Vec<(u32, String)> {
    listed(review)
        .iter()
        .map(|push| (push.number, push.diff_refs.head_sha.to_string()))
        .collect()
}

// the pushes of the fixture after two of them, by number and head
fn three_pushes(origin: &MrOrigin) -> [(u32, String); 3] {
    [
        (3, origin.third_head.clone()),
        (2, origin.next_head.clone()),
        (1, origin.head.clone()),
    ]
}

fn changed(review: &Review) -> Vec<(FileStatus, &str, &str)> {
    review
        .files
        .iter()
        .map(|file| (file.status, &*file.old_path, &*file.new_path))
        .collect()
}

fn modified(path: &str) -> (FileStatus, &str, &str) {
    (FileStatus::Modified, path, path)
}

fn conflicted(review: &Review) -> bool {
    match &review.target {
        Target::Pushes { rebase, .. } => *rebase == Rebase::Conflicts,
        target => panic!("not a comparison: {target:?}"),
    }
}

// E29 AC 140: the pushes come with the pull request.
// GIVEN #482 after two pushes
// WHEN it opens
// THEN the pushes are 3, 2, 1 with their times, merge bases and heads
// AND one request asked for the activity of acme/api's branch retry
// AND two compares besides that of opening asked for the merge bases of 2 and 1
// AND a look sends none of the three, a refresh the same three again
#[tokio::test]
async fn a_pull_request_opens_with_its_pushes() {
    let (_dir, origin) = fixture(2);
    let s = Session::start(&origin, fixture_server(&origin)).await;

    let review = s.open_mr(482).await;

    assert_eq!(
        listed(&review),
        [
            push(3, "2026-01-13 08:00", &origin.start, &origin.third_head),
            push(2, "2026-01-07 14:05", &origin.base, &origin.next_head),
            push(1, "2026-01-04 09:30", &origin.base, &origin.head),
        ]
    );
    assert_eq!(s.activity_requests(), [ACTIVITY]);
    assert_eq!(
        s.compare_requests(),
        compare_paths(
            &origin,
            &[&origin.third_head, &origin.next_head, &origin.head]
        )
    );

    let of_the_pushes = [
        ACTIVITY.to_string(),
        compare_path(&origin, &origin.next_head),
        compare_path(&origin, &origin.head),
    ];
    let asked_since = |since: usize| {
        let mut paths = s.api_since(since);
        paths.retain(|path| of_the_pushes.contains(path));
        paths.sort();
        paths
    };
    let since = s.mark();
    s.look(review.review_id).await;
    assert_eq!(asked_since(since), Vec::<String>::new());

    let since = s.mark();
    s.refresh(review.review_id).await;
    let mut again = of_the_pushes.to_vec();
    again.sort();
    assert_eq!(asked_since(since), again);
}

// E29 AC 141: a pull request that was never pushed to has one push, and nothing to compare.
// GIVEN #482, never pushed
// WHEN it opens
// THEN there is one push
// AND the only compare is that of opening
#[tokio::test]
async fn one_push_asks_for_no_merge_base() {
    let (_dir, origin) = fixture(0);
    let s = Session::start(&origin, fixture_server(&origin)).await;

    let review = s.open_mr(482).await;

    assert_eq!(
        listed(&review),
        [push(1, "2026-01-04 09:30", &origin.base, &origin.head)]
    );
    assert_eq!(s.compare_requests(), [compare_path(&origin, &origin.head)]);
}

// E29 AC 142: what is newer than the head and what deletes the branch are no pushes.
// GIVEN an activity that starts with an entry after another SHA and one after 40 zeros
// AND another deletion of the branch between two pushes
// AND the head once more, from a branch that was deleted and restored
// AND an entry whose `after` is a refspec
// WHEN #482 opens
// THEN neither is listed, and the numbers are 3, 2, 1
#[tokio::test]
async fn newer_entries_and_deletions_are_no_pushes() {
    let (_dir, origin) = fixture(2);
    let gone = "0".repeat(40);
    let server = activity_answered(
        &origin,
        vec![
            entry(&origin.fourth_head, "push", "2026-01-17T08:00:00Z"),
            entry(&gone, "branch_deletion", "2026-01-16T08:00:00Z"),
            entry(
                &origin.third_head,
                "branch_creation",
                "2026-01-15T08:00:00Z",
            ),
            entry(&gone, "branch_deletion", "2026-01-14T08:00:00Z"),
            entry(&origin.third_head, "force_push", "2026-01-13T08:00:00Z"),
            entry(&gone, "branch_deletion", "2026-01-10T08:00:00Z"),
            entry("+refs/heads/*:refs/heads/*", "push", "2026-01-09T08:00:00Z"),
            entry(&origin.next_head, "push", "2026-01-07T14:05:00Z"),
            entry(&origin.head, "push", "2026-01-04T09:30:00Z"),
            entry(
                &origin.merged_head,
                "branch_creation",
                "2026-01-03T09:00:00Z",
            ),
        ],
    );
    let s = Session::start(&origin, server).await;

    let review = s.open_mr(482).await;

    assert_eq!(numbered(&review), three_pushes(&origin));
    assert_eq!(
        s.compare_requests(),
        compare_paths(
            &origin,
            &[&origin.third_head, &origin.next_head, &origin.head]
        )
    );
}

// E29 AC 143: without the head, or without the fork, there are no pushes.
// GIVEN an activity that doesn't have the head of #482; #471, whose fork is gone
// WHEN each opens
// THEN the list of pushes is empty
// AND for #471 no activity is asked for
#[tokio::test]
async fn an_activity_without_the_head_lists_nothing() {
    let (_dir, origin) = fixture(0);
    let server = activity_answered(
        &origin,
        vec![
            entry(&origin.next_head, "push", "2026-01-07T14:05:00Z"),
            entry(
                &origin.merged_head,
                "branch_creation",
                "2026-01-03T09:00:00Z",
            ),
        ],
    );
    let s = Session::start(&origin, server).await;

    let review = s.open_mr(482).await;

    assert_eq!(review.past.pushes, Pushes::Listed([].into()));
    assert_eq!(s.compare_requests(), [compare_path(&origin, &origin.head)]);
    drop(s);

    let (_dir, origin) = fixture(0);
    let s = Session::start(&origin, fixture_server(&origin)).await;

    let review = s.open_mr(471).await;

    assert_eq!(review.past.pushes, Pushes::Listed([].into()));
    assert_eq!(s.activity_requests(), Vec::<String>::new());
}

// E29 AC 144: the newest 30 pushes are shown, with their numbers.
// GIVEN 35 pushes after the opening, all with their own SHAs
// WHEN #482 opens
// THEN the numbers are 36 to 7
// AND 29 compares besides that of opening asked for the merge bases
#[tokio::test]
async fn the_newest_thirty_pushes_are_shown() {
    let (_dir, origin) = fixture(0);
    let newest = PUSHED_AFTER_OPENING + 1;
    let head_of = |number: u32| match number == newest {
        true => origin.head.clone(),
        false => format!("{number:040x}"),
    };
    // number 1 is the head of the opening, number 2 the first push after it
    let mut list: Vec<Value> = (2..=newest)
        .rev()
        .map(|number| {
            let at = format!("2026-01-05T10:{number:02}:00Z");
            entry(&head_of(number), "push", &at)
        })
        .collect();
    list.push(entry(&head_of(1), "push", "2026-01-04T09:30:00Z"));
    list.push(entry(
        &origin.merged_head,
        "branch_creation",
        "2026-01-03T09:00:00Z",
    ));
    let s = Session::start(&origin, activity_answered(&origin, list)).await;

    let review = s.open_mr(482).await;

    let oldest_shown = newest - SHOWN_PUSHES + 1;
    let shown: Vec<(u32, String)> = (oldest_shown..=newest)
        .rev()
        .map(|number| (number, head_of(number)))
        .collect();
    assert_eq!(numbered(&review), shown);
    let heads: Vec<&str> = shown.iter().map(|(_, head)| head.as_str()).collect();
    assert_eq!(s.compare_requests(), compare_paths(&origin, &heads));
}

// E29 AC 145: pushes that can't be read don't stop the pull request.
// GIVEN the activity answers 404, 503, a fine-grained token's 403 or {}
// AND a compare of a push answers 502, or a merge base that is an option of git's
// WHEN #482 opens
// THEN its files are there without a notice, and the pushes failed with the reason
#[tokio::test]
async fn a_failed_list_of_pushes_keeps_the_pull_request() {
    let denied = r#"{"message":"Resource not accessible by personal access token"}"#;
    let cases = [
        (false, 404, "", "HOST doesn't list the pushes of acme/api"),
        (false, 503, "", "HOST answered with error 503"),
        (
            false,
            403,
            denied,
            "The token lacks a permission: rever needs Contents: Read",
        ),
        (false, 200, "{}", "HOST doesn't answer like GitHub"),
        (true, 502, "", "HOST answered with error 502"),
        (
            true,
            200,
            r#"{"merge_base_commit":{"sha":"--upload-pack=x"}}"#,
            "HOST doesn't answer like GitHub",
        ),
    ];

    for (compare, status, body, text) in cases {
        let (_dir, origin) = fixture(2);
        let broken = match compare {
            true => format!("{COMPARE}{}...{}", origin.start, origin.next_head),
            false => ANY_ACTIVITY.to_string(),
        };
        let server = server(&origin, move |request| {
            request
                .path
                .starts_with(&broken)
                .then(|| reply(status, body))
        });
        let s = Session::start(&origin, server).await;

        let review = s.open_mr(482).await;

        let expected = text.replace("HOST", s.host());
        assert_eq!(review.past.pushes, Pushes::Failed(expected.as_str().into()));
        assert_eq!(
            changed(&review),
            [
                (FileStatus::Added, "src/log.rs", "src/log.rs"),
                modified("src/token.rs")
            ],
            "{text}"
        );
        assert!(s.state().notices.is_empty(), "{:?}", s.state().notices);
    }
}

// E29 AC 145: a commit that is gone leaves its push out, and the others keep their numbers.
// GIVEN #482 after two pushes, and 404 from the compare of push 2
// WHEN it opens
// THEN pushes 3 and 1 are listed, without a notice
#[tokio::test]
async fn a_push_whose_commit_is_gone_is_left_out() {
    let (_dir, origin) = fixture(2);
    let broken = format!("{COMPARE}{}...{}", origin.start, origin.next_head);
    let server = server(&origin, move |request| {
        request
            .path
            .starts_with(&broken)
            .then(|| reply(404, r#"{"message":"Not Found"}"#))
    });
    let s = Session::start(&origin, server).await;

    let review = s.open_mr(482).await;

    assert_eq!(
        numbered(&review),
        [(3, origin.third_head.clone()), (1, origin.head.clone())]
    );
    assert!(s.state().notices.is_empty(), "{:?}", s.state().notices);
}

// E29 AC 146: the branch and the repository of a pull request can't change the request.
// GIVEN head.ref "a&per_page=1#x/ü"; head.repo.full_name "../evil" and "acme/api?x=1"
// WHEN #482 opens
// THEN the branch is one encoded value of the query
// AND for the two repositories nothing is sent, and the pushes failed
#[tokio::test]
async fn a_hostile_branch_or_repository_stays_out_of_the_request() {
    const ENCODED: &str = "/api/v3/repos/acme/api/activity\
        ?ref=refs%2Fheads%2Fa%26per_page%3D1%23x%2F%C3%BC&per_page=100";
    let cases = [
        ("a&per_page=1#x/ü", "acme/api"),
        ("retry", "../evil"),
        ("retry", "acme/api?x=1"),
    ];

    for (branch, repository) in cases {
        let (_dir, origin) = fixture(0);
        let answer = json!({
            "number": 482,
            "title": "Fix token refresh race",
            "body": "Only one caller refreshes now.",
            "state": "open",
            "merged": false,
            "draft": false,
            "user": {"login": "devbot"},
            "created_at": "2026-01-04T12:00:00Z",
            "head": {"sha": origin.head, "ref": branch, "repo": {"full_name": repository}},
            "base": {"sha": origin.start},
        })
        .to_string();
        let server = server(&origin, move |request| {
            (request.path == PULL).then(|| reply(200, &answer))
        });
        let s = Session::start(&origin, server).await;

        let review = s.open_mr(482).await;

        if repository == "acme/api" {
            assert_eq!(s.activity_requests(), [ENCODED]);
        } else {
            assert_eq!(
                s.api(),
                [
                    PULL.to_string(),
                    compare_path(&origin, &origin.head),
                    GRAPHQL.to_string(),
                ],
                "{repository}"
            );
            let text = format!("{} doesn't answer like GitHub", s.host());
            assert_eq!(review.past.pushes, Pushes::Failed(text.as_str().into()));
        }
    }
}

// E29 AC 147: two pushes compare as two versions of GitLab do.
// GIVEN #482 after three pushes
// WHEN 1 to 2, 1 to 3, 2 to 3 and 3 to 4 are compared with the rebase changes hidden
// THEN the files are those of the fixture's table, and only 3 to 4 conflicts
// AND the fetches name the old commits without ":refs/"
#[tokio::test]
async fn pushes_of_a_pull_request_are_compared() {
    let (_dir, origin) = fixture(3);
    let s = Session::start(&origin, fixture_server(&origin)).await;
    s.open_mr(482).await;
    let before = s.fetches().len();
    let both = vec![modified("src/log.rs"), modified("src/token.rs")];
    let cases = [
        (1, 2, both.clone(), false),
        (1, 3, both, false),
        (2, 3, vec![modified("src/log.rs")], false),
        (3, 4, vec![modified("src/token.rs")], true),
    ];

    for (from, to, files, conflicts) in cases {
        let review = s.compare(from, to, Rebase::Hidden).await;

        assert_eq!(review.load, Load::Ready, "{from} to {to}");
        assert_eq!(changed(&review), files, "{from} to {to}");
        assert_eq!(conflicted(&review), conflicts, "{from} to {to}");
        if (from, to) == (1, 2) {
            let fetches = s.fetches();
            assert_eq!(fetches.len(), before + 1, "{fetches:?}");
            let fetch = fetches.last().unwrap();
            assert!(fetch.contains(&origin.head), "{fetch}");
            assert!(fetch.contains(&origin.next_head), "{fetch}");
        }
        if (from, to) == (2, 3) {
            let patch = &review.files[0].patch;
            for line in [
                "-pub fn refreshed() { log(); }",
                "+pub fn refreshed() { log_all(); }",
            ] {
                assert!(patch.lines().any(|found| found == line), "{patch}");
            }
        }
    }

    for fetch in &s.fetches()[before..] {
        assert!(!fetch.contains(":refs/"), "{fetch}");
    }
}

// E29 AC 148: commits that GitHub no longer has are said.
// GIVEN origin over ssh, #482 after two pushes and the first commits forgotten
// WHEN 1 and 2 are compared
// THEN the load fails with "HOST no longer has the commits of #482"
#[tokio::test]
async fn forgotten_pushes_of_a_pull_request_are_said() {
    let (_dir, origin) = fixture(2);
    origin.forget_first_versions();
    let s = Session::over_ssh(&origin, fixture_server(&origin)).await;
    s.open_mr(482).await;

    let review = s.compare(1, 2, Rebase::Hidden).await;

    let text = format!("{} no longer has the commits of #482", s.host());
    assert_eq!(review.load, Load::Failed(text.as_str().into()));
}
