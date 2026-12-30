#![cfg(unix)]

use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
    time::Duration,
};

use rever_core::{
    Anchor, Commit, Core, CoreConfig, DiffRefs, DraftInput, FileDiff, LineRef, LineSide, Load,
    ProjectId, Rebase, Refresh, Review, ReviewId, Setting, Source, SshConfig, State, Stored,
    SubmitInput, Target, UiMsg, Verdict,
};
use rever_testkit::{FakeGitLab, FakeSsh, MrOrigin, Request, build_mr_origin, fake_ssh, own_git};
use serde_json::Value;
use tempfile::TempDir;
use tokio::time::{sleep, timeout};

const WAIT_SECS: u64 = 60;
const POLL_MILLIS: u64 = 10;
const GATHER_MILLIS: u64 = 50;
const HOST: &str = "devbox";
const TOKEN: &str = "glpat-e19secret";
const BASIC: &str = "b2F1dGgyOmdscGF0LWUxOXNlY3JldA==";
const AWAY: &str = "ssh: connect to host devbox port 22: Connection refused";
const OFFLINE: &str =
    "Couldn't reach devbox: ssh: connect to host devbox port 22: Connection refused";
const OLD_GIT: &str = "2.39.5";
const REPLAY_GIT: &str = "2.41.0";

#[derive(Clone, Copy)]
enum Forge {
    GitLab,
    GitHub,
}

impl Forge {
    fn serve(self, origin: &MrOrigin) -> FakeGitLab {
        match self {
            Forge::GitLab => FakeGitLab::start(origin.answer(TOKEN)),
            Forge::GitHub => FakeGitLab::start(origin.github_answer(TOKEN)),
        }
    }

    fn setting(self) -> &'static str {
        match self {
            Forge::GitLab => "",
            Forge::GitHub => "forge = \"github\"\n",
        }
    }

    fn number(self, number: u64) -> String {
        match self {
            Forge::GitLab => format!("!{number}"),
            Forge::GitHub => format!("#{number}"),
        }
    }
}

// the same commits every time: the fixture's dates and authors are fixed
fn fixture() -> (TempDir, MrOrigin) {
    let dir = TempDir::new().unwrap();
    let origin = build_mr_origin(dir.path());
    (dir, origin)
}

fn script(path: &Path, body: &str) {
    let mut child = Command::new("sh")
        .arg("-c")
        .arg(r#"cat > "$1" && chmod 755 "$1""#)
        .arg("sh")
        .arg(path)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(format!("#!/bin/sh\n{body}\n").as_bytes())
        .unwrap();
    assert!(child.wait().unwrap().success());
}

struct Session {
    _dir: TempDir,
    root: PathBuf,
    ssh: FakeSsh,
    repo: PathBuf,
    core: Core,
    project: ProjectId,
    forge: Forge,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.core.shutdown();
    }
}

impl Session {
    // the origin's repository as a folder of this computer
    async fn here(forge: Forge, origin: &MrOrigin, server: &FakeGitLab) -> Session {
        let source = Source::Local {
            path: origin.repo.clone(),
        };
        Session::start(forge, origin, server, source, None).await
    }

    // the same kind of repository through ssh; its git reaches the origin as a folder
    async fn there(forge: Forge, origin: &MrOrigin, server: &FakeGitLab) -> Session {
        Session::there_with(forge, origin, server, None).await
    }

    async fn there_with(
        forge: Forge,
        origin: &MrOrigin,
        server: &FakeGitLab,
        git_version: Option<&str>,
    ) -> Session {
        let source = Source::Ssh {
            host: HOST.into(),
            path: origin.repo.to_str().unwrap().into(),
        };
        Session::start(forge, origin, server, source, git_version).await
    }

    async fn start(
        forge: Forge,
        origin: &MrOrigin,
        server: &FakeGitLab,
        source: Source,
        git_version: Option<&str>,
    ) -> Session {
        // macOS's own temp folder is too long for a control socket
        let dir = TempDir::new_in("/tmp").unwrap();
        let root = dir.path().canonicalize().unwrap();
        let ssh = fake_ssh(&root.join("bin"), &root.join("server"));
        own_git(&root.join("bin"));
        own_git(&root.join("tools"));
        if let Some(version) = git_version {
            ssh.set("git-version", version);
        }
        // a remote of the forge's host, and a `core.sshCommand` in the repository's own config
        // that leads to the folder; `insteadOf` would show the folder in `git remote -v`
        origin.use_ssh();
        let url = &server.url;
        fs::create_dir_all(root.join("config")).unwrap();
        fs::write(
            root.join("config/settings.toml"),
            format!("[[accounts]]\nurl = \"{url}\"\n{}", forge.setting()),
        )
        .unwrap();
        fs::create_dir_all(root.join("state")).unwrap();
        fs::write(
            root.join("state/tokens.json"),
            format!("{{\"{url}\":\"{TOKEN}\"}}"),
        )
        .unwrap();
        let core = Core::start(CoreConfig {
            config_dir: root.join("config"),
            state_dir: root.join("state"),
            search_path: Some(root.join("bin").into()),
            home_dir: None,
            visual: None,
            editor: None,
            keyring: None,
            ssh: SshConfig {
                gather: Duration::from_millis(GATHER_MILLIS),
                ..SshConfig::default()
            },
        })
        .unwrap();
        let mut session = Session {
            _dir: dir,
            root,
            ssh,
            repo: origin.repo.clone(),
            core,
            project: ProjectId(0),
            forge,
        };
        session.core.send(UiMsg::OpenProject(source));
        let state = session
            .wait_for(|state| {
                current_review(state).is_some_and(|review| {
                    review.target == Target::WorkingTree
                        && review.load == Load::Ready
                        && review.stored == Stored::Loaded
                })
            })
            .await;
        session.project = state.active_project_id.unwrap();
        session
    }

    async fn wait_for(&self, condition: impl Fn(&State) -> bool) -> Arc<State> {
        let mut receiver = self.core.state();
        let found = timeout(
            Duration::from_secs(WAIT_SECS),
            receiver.wait_for(|state| condition(state)),
        )
        .await;
        let Ok(state) = found else {
            panic!("not in time: {:?}", self.state());
        };
        let state = state.unwrap();
        Arc::clone(&state)
    }

    async fn until(&self, condition: impl Fn() -> bool) {
        timeout(Duration::from_secs(WAIT_SECS), async {
            while !condition() {
                sleep(Duration::from_millis(POLL_MILLIS)).await;
            }
        })
        .await
        .expect("in time");
    }

    fn state(&self) -> Arc<State> {
        Arc::clone(&self.core.state().borrow())
    }

    fn review(&self) -> Arc<Review> {
        Arc::clone(current_review(&self.state()).unwrap())
    }

    // the MR with its threads, or its failed load
    async fn open_mr(&self, number: u64) -> Arc<Review> {
        self.core
            .send(UiMsg::OpenMr(self.project, self.forge.number(number)));
        let state = self
            .wait_for(|state| {
                current_review(state).is_some_and(|review| {
                    matches!(&review.target, Target::Mr { number: found, .. } if *found == number)
                        && (matches!(review.load, Load::Failed(_)) || loaded(review))
                })
            })
            .await;
        Arc::clone(current_review(&state).unwrap())
    }

    async fn ready_mr(&self, number: u64) -> Arc<Review> {
        let review = self.open_mr(number).await;
        assert_eq!(review.load, Load::Ready);
        review
    }

    async fn refresh_to(&self, head: &str) -> Arc<Review> {
        self.core.send(UiMsg::Refresh(self.review().review_id));
        let state = self
            .wait_for(|state| {
                !matches!(state.refresh, Refresh::Looking(_) | Refresh::Running(_))
                    && current_review(state).is_some_and(|review| {
                        review
                            .diff_refs
                            .as_ref()
                            .is_some_and(|refs| &*refs.head_sha == head)
                            && loaded(review)
                    })
            })
            .await;
        Arc::clone(current_review(&state).unwrap())
    }

    async fn compare(&self, from: u32, to: u32, rebase: Rebase) -> Arc<Review> {
        // the list of pushes can come after the MR itself
        let state = self
            .wait_for(|state| {
                current_review(state).is_some_and(|review| {
                    review
                        .past
                        .pushes
                        .list()
                        .iter()
                        .any(|push| push.number == to)
                })
            })
            .await;
        let review = Arc::clone(current_review(&state).unwrap());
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
        let state = self
            .wait_for(|state| {
                current_review(state).is_some_and(|review| {
                    review.review_id != before && !matches!(review.load, Load::Loading { .. })
                })
            })
            .await;
        Arc::clone(current_review(&state).unwrap())
    }

    async fn keep(&self, review_id: ReviewId, anchor: Anchor, body: &str) {
        let at = self.review().diff_refs.clone();
        let input = DraftInput {
            draft_id: None,
            anchor,
            quote: "".into(),
            body: body.into(),
            at,
        };
        self.core.send(UiMsg::SaveDraft(review_id, input));
        self.wait_for(|state| {
            current_review(state)
                .is_some_and(|review| review.drafts.iter().any(|draft| &*draft.body == body))
        })
        .await;
    }

    // posted: the server saw the comment and no post is left
    async fn post(&self, server: &FakeGitLab, anchor: Anchor, body: &str) -> Value {
        let since = server.requests().len();
        let review = self.review();
        let input = DraftInput {
            draft_id: None,
            anchor,
            quote: "".into(),
            body: body.into(),
            at: review.diff_refs.clone(),
        };
        self.core.send(UiMsg::PostNow(review.review_id, input));
        let sent = || {
            server.requests()[since..]
                .iter()
                .find(|request| request.method == "POST" && request.path.contains("/discussions"))
                .map(json_of)
        };
        self.until(|| sent().is_some()).await;
        self.wait_for(|state| {
            state.posts.is_empty()
                && current_review(state).is_some_and(|review| {
                    review.drafts.is_empty() && !matches!(review.threads.load, Load::Loading { .. })
                })
        })
        .await;
        sent().unwrap()
    }

    async fn submit(&self, verdict: Verdict) {
        let review_id = self.review().review_id;
        self.core.send(UiMsg::CheckSubmit(review_id));
        // while the threads load again after a comment, nothing is submitted
        self.wait_for(|state| {
            state.submission.load == Some(Load::Ready)
                && current_review(state).is_some_and(|review| loaded(review))
        })
        .await;
        let input = SubmitInput {
            draft_ids: self.review().drafts.iter().map(|d| d.draft_id).collect(),
            browser: Vec::new(),
            summary: "".into(),
            verdict,
        };
        self.core.send(UiMsg::Submit(review_id, input));
        self.wait_for(|state| {
            state
                .submission
                .job_id
                .is_some_and(|job_id| !state.posts.contains_key(&job_id))
                && current_review(state).is_some_and(|review| review.drafts.is_empty())
        })
        .await;
    }

    fn git(&self, args: &[&str]) -> String {
        let mut command = Command::new(self.root.join("tools/git"));
        for (name, _) in env::vars_os() {
            if name.as_encoded_bytes().starts_with(b"GIT_") {
                command.env_remove(name);
            }
        }
        let output = command.current_dir(&self.repo).args(args).output().unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim_end().into()
    }

    fn refs(&self) -> Vec<String> {
        self.git(&["for-each-ref", "--format=%(refname) %(objectname)"])
            .lines()
            .map(str::to_string)
            .collect()
    }
}

fn json_of(request: &Request) -> Value {
    serde_json::from_slice(&request.body).expect("a JSON body")
}

fn current_review(state: &State) -> Option<&Arc<Review>> {
    state
        .reviews
        .values()
        .find(|review| Some(review.project_id) == state.active_project_id)
}

fn loaded(review: &Review) -> bool {
    review.load == Load::Ready
        && review.stored == Stored::Loaded
        && review.threads.load == Load::Ready
        && review.threads.found.is_some()
}

type Shown = (
    Arc<[Arc<FileDiff>]>,
    Arc<[Commit]>,
    Option<DiffRefs>,
    String,
);

fn shown(review: &Review) -> Shown {
    assert_eq!(review.load, Load::Ready);
    assert!(!review.files.is_empty());
    (
        review.files.clone(),
        review.commits.clone(),
        review.diff_refs.clone(),
        format!("{:?}", review.threads.found),
    )
}

async fn assert_the_mr_of_a_folder(forge: Forge) {
    let (_here_dir, here_origin) = fixture();
    let (_there_dir, there_origin) = fixture();
    let server = forge.serve(&here_origin);
    let here = Session::here(forge, &here_origin, &server).await;
    let there = Session::there(forge, &there_origin, &server).await;

    let expected = shown(&*here.ready_mr(482).await);
    let found = shown(&*there.ready_mr(482).await);

    assert_eq!(found, expected);
    assert!(there.ssh.git_log().contains("fetch"), "not fetched there");
}

// E19 AC 80: a GitLab MR of a server's repository.
// GIVEN an ssh project whose remote is on GitLab, and an account here
// WHEN !482 is opened
// THEN its files, commits and threads are those of the same MR in a folder project
#[tokio::test]
async fn a_gitlab_mr_opens_as_in_a_folder() {
    assert_the_mr_of_a_folder(Forge::GitLab).await;
}

// E19 AC 81: and a GitHub pull request.
// GIVEN the same with GitHub
// WHEN #482 is opened
// THEN its files, commits and threads are those of the folder project
#[tokio::test]
async fn a_github_pull_request_opens_as_in_a_folder() {
    assert_the_mr_of_a_folder(Forge::GitHub).await;
}

// E19 AC 82: the token stays on this computer.
// GIVEN the token glpat-e19secret
// WHEN an MR is opened, refreshed, two pushes are compared, a comment and a submit are sent
// THEN no script, argument or environment of any ssh holds it, nor the server's git log or config
#[tokio::test]
async fn the_token_stays_here_through_a_whole_review() {
    let (_dir, origin) = fixture();
    let server = Forge::GitLab.serve(&origin);
    origin.push();
    let session = Session::there(Forge::GitLab, &origin, &server).await;

    session.ready_mr(482).await;
    origin.push();
    session.refresh_to(&origin.third_head).await;
    let compared = session.compare(1, 2, Rebase::Hidden).await;
    assert_eq!(compared.load, Load::Ready);
    session.ready_mr(482).await;
    session.post(&server, Anchor::General, "Posted now").await;
    let review_id = session.review().review_id;
    session.keep(review_id, Anchor::General, "Submitted").await;
    session.submit(Verdict::Comment).await;

    let runs = session.ssh.runs();
    assert!(!runs.is_empty());
    let config = fs::read_to_string(origin.repo.join(".git/config")).unwrap();
    let mut texts = vec![session.ssh.git_log(), config];
    for run in runs {
        texts.extend([run.script, run.args.join(" "), run.env]);
    }
    for text in texts {
        assert!(!text.contains(TOKEN), "{text}");
        assert!(!text.contains(BASIC), "{text}");
        assert!(!text.contains("REVER_TOKEN"), "{text}");
    }
    assert!(
        !fs::read_to_string(session.root.join("bin/log"))
            .unwrap_or_default()
            .lines()
            .any(|line| line.split_whitespace().any(|word| word == "fetch")),
        "fetched here"
    );
}

// E19 AC 82: the fetch keeps the server's own way to its forge.
// GIVEN GIT_SSH_COMMAND set in the server's environment
// WHEN an MR is opened
// THEN the fetch runs it
// AND a read doesn't see it
#[tokio::test]
async fn a_fetch_there_sees_the_servers_git_ssh_command() {
    let (_dir, origin) = fixture();
    let server = Forge::GitLab.serve(&origin);
    let session = Session::there(Forge::GitLab, &origin, &server).await;
    let marker = session.root.join("ssh-command-ran");
    let folder = session.root.join("server-ssh");
    fs::create_dir_all(&folder).unwrap();
    // named ssh, so that git gives it ssh's own arguments
    let command = folder.join("ssh");
    script(
        &command,
        &format!(
            "for last; do :; done\ntouch '{}'\ncd '{}' && eval \"$last\"",
            marker.display(),
            origin.root.display()
        ),
    );
    session
        .ssh
        .set("env", &format!("GIT_SSH_COMMAND={}", command.display()));
    let seen = session.root.join("read-env");
    script(
        &session.ssh.git_dir().join("before-diff"),
        &format!("env >> '{}'", seen.display()),
    );

    session.ready_mr(482).await;

    assert!(marker.exists(), "the fetch didn't use it");
    let seen = fs::read_to_string(seen).unwrap();
    assert!(!seen.contains("GIT_SSH_COMMAND"), "{seen}");
}

// E19 AC 83: the server's git may not read the forge.
// GIVEN a fetch on the server that ends with 128 and says one of git's refusals
// WHEN an MR is opened
// THEN the review fails with the text that names the forge, the server and the project
// AND the list of MRs still shows
#[tokio::test]
async fn a_server_that_cannot_read_the_project_is_said() {
    for said in [
        "fatal: could not read Username for 'https://forge.invalid': terminal prompts disabled",
        "fatal: could not read Password for 'https://forge.invalid': terminal prompts disabled",
        "git@forge.invalid: Permission denied (publickey).",
        "Host key verification failed.",
        "fatal: unable to access 'https://forge.invalid/r/': The requested URL returned error: 403",
        "fatal: unable to access 'https://forge.invalid/r/': The requested URL returned error: 404",
    ] {
        let (_dir, origin) = fixture();
        let server = Forge::GitLab.serve(&origin);
        let session = Session::there(Forge::GitLab, &origin, &server).await;
        let forge_host = server.url.trim_start_matches("http://");
        let message = session.root.join("message");
        fs::write(&message, format!("{said}\n")).unwrap();
        script(
            &session.ssh.git_dir().join("before-fetch"),
            &format!("cat '{}' >&2\nexit 128", message.display()),
        );

        let review = session.open_mr(482).await;

        let expected = format!(
            "{forge_host} doesn't let {HOST} read acme/api: set up git's access there, then retry"
        );
        assert_eq!(
            review.load,
            Load::Failed(expected.as_str().into()),
            "{said}"
        );
        session.core.send(UiMsg::ListMrs(session.project));
        let state = session
            .wait_for(|state| {
                state
                    .mr_lists
                    .get(&session.project)
                    .is_some_and(|list| !matches!(list.load, Load::Loading { .. }))
            })
            .await;
        assert_eq!(state.mr_lists[&session.project].load, Load::Ready, "{said}");
    }
}

// E19 AC 84: the author pushes.
// GIVEN !482 open with a draft on a line, here and there
// WHEN the author pushes and Refresh is sent
// THEN the new version shows, with the drafts on their lines as in a folder project
#[tokio::test]
async fn a_refresh_moves_the_drafts_as_in_a_folder() {
    let (_here_dir, here_origin) = fixture();
    let (_there_dir, there_origin) = fixture();
    let mut results = Vec::new();

    for (origin, ssh) in [(&here_origin, false), (&there_origin, true)] {
        let server = Forge::GitLab.serve(origin);
        let session = if ssh {
            Session::there(Forge::GitLab, origin, &server).await
        } else {
            Session::here(Forge::GitLab, origin, &server).await
        };
        let review_id = session.ready_mr(482).await.review_id;
        let line = LineRef {
            side: LineSide::New,
            line: 2,
        };
        let anchor = Anchor::Line {
            path: "src/token.rs".into(),
            start: line,
            end: line,
        };
        session.keep(review_id, anchor, "Why once?").await;
        origin.push();

        let review = session.refresh_to(&origin.next_head).await;

        let drafts: Vec<(Anchor, Arc<str>)> = review
            .drafts
            .iter()
            .map(|draft| (draft.anchor.clone(), draft.body.clone()))
            .collect();
        let (files, commits, diff_refs, _) = shown(&review);
        results.push((files, commits, diff_refs, drafts));
    }

    assert_eq!(results[1].3.len(), 1);
    assert_eq!(results[1], results[0]);
}

// E19 AC 85: comparing pushes over a rebase needs git 2.41 there.
// GIVEN two pushes of !482 on different bases, and git 2.39.5 on the server
// WHEN they are compared without the rebase's changes
// THEN the text is that devbox has git 2.39.5 and needs 2.41
// AND the comparison with them still loads
#[tokio::test]
async fn an_old_git_there_cannot_replay() {
    let (_dir, origin) = fixture();
    let server = Forge::GitLab.serve(&origin);
    origin.push();
    origin.push();
    let session = Session::there_with(Forge::GitLab, &origin, &server, Some(OLD_GIT)).await;
    session.ready_mr(482).await;

    let review = session.compare(1, 3, Rebase::Hidden).await;

    let text = format!("{HOST} has git {OLD_GIT}; comparing these pushes needs 2.41 or newer");
    assert_eq!(review.load, Load::Failed(text.as_str().into()));
    assert!(!session.ssh.git_log().contains("merge-tree"));

    session.ready_mr(482).await;
    let review = session.compare(1, 3, Rebase::Shown).await;
    assert_eq!(review.load, Load::Ready);
}

// E19 AC 85: with git 2.41 there the comparison is the one of a folder.
// GIVEN the same pushes, and git 2.41 on the server
// WHEN they are compared without the rebase's changes
// THEN the files are those of a folder project
#[tokio::test]
async fn git_2_41_there_compares_over_a_rebase() {
    let (_here_dir, here_origin) = fixture();
    let (_there_dir, there_origin) = fixture();
    let mut results = Vec::new();

    for (origin, ssh) in [(&here_origin, false), (&there_origin, true)] {
        let server = Forge::GitLab.serve(origin);
        origin.push();
        origin.push();
        let session = if ssh {
            Session::there_with(Forge::GitLab, origin, &server, Some(REPLAY_GIT)).await
        } else {
            Session::here(Forge::GitLab, origin, &server).await
        };
        session.ready_mr(482).await;

        let review = session.compare(1, 3, Rebase::Hidden).await;

        assert_eq!(review.load, Load::Ready, "ssh: {ssh}");
        results.push((review.files.clone(), review.target.clone()));
    }

    assert_eq!(results[1], results[0]);
}

// E19 AC 86: the server's own fetch configuration moves none of its refs.
// GIVEN remote.origin.fetch=+refs/*:refs/* in the server's config
// WHEN an MR is opened
// THEN only refs/rever/mr/482/head is new there
#[tokio::test]
async fn a_fetch_there_adds_only_revers_ref() {
    let (_dir, origin) = fixture();
    let server = Forge::GitLab.serve(&origin);
    let session = Session::there(Forge::GitLab, &origin, &server).await;
    session.git(&["config", "remote.origin.fetch", "+refs/*:refs/*"]);
    let before = session.refs();

    session.ready_mr(482).await;

    let after = session.refs();
    for line in &before {
        assert!(after.contains(line), "{line} moved: {after:?}");
    }
    let new: Vec<&String> = after.iter().filter(|line| !before.contains(line)).collect();
    assert_eq!(new, [&format!("refs/rever/mr/482/head {}", origin.head)]);
    let log = session.ssh.git_log();
    let fetches: Vec<&str> = log.lines().filter(|line| line.contains("fetch")).collect();
    assert!(!fetches.is_empty());
    for line in fetches {
        assert!(
            line.split_whitespace().any(|word| word == "origin"),
            "{line}"
        );
        assert!(!line.contains("acme/api"), "{line}");
    }
}

// E19 AC 87: the remote is found again by what it leads to.
// GIVEN the remote renamed on the server since the project opened
// WHEN an MR is opened
// THEN it opens
#[tokio::test]
async fn a_renamed_remote_still_opens_the_mr() {
    let (_dir, origin) = fixture();
    let server = Forge::GitLab.serve(&origin);
    let session = Session::there(Forge::GitLab, &origin, &server).await;
    session.git(&["remote", "rename", "origin", "company"]);

    let review = session.ready_mr(482).await;

    assert!(!review.files.is_empty());
}

// E19 AC 87a: the remote is gone.
// GIVEN the remote removed on the server since the project opened
// WHEN an MR is opened
// THEN the review fails with the text that names the project and the server
#[tokio::test]
async fn a_removed_remote_is_said() {
    let (_dir, origin) = fixture();
    let server = Forge::GitLab.serve(&origin);
    let session = Session::there(Forge::GitLab, &origin, &server).await;
    session.git(&["remote", "remove", "origin"]);

    let review = session.open_mr(482).await;

    let text = format!(
        "acme/api isn't a remote of this repository on {HOST} any more: reopen the project"
    );
    assert_eq!(review.load, Load::Failed(text.as_str().into()));
}

// E19 AC 88: a comment's place is the same from a server.
// GIVEN !490, here and there
// WHEN a comment is posted on a changed, a moved and an unchanged line
// THEN each body is that of the folder project
#[tokio::test]
async fn comments_have_the_positions_of_a_folder() {
    let (_here_dir, here_origin) = fixture();
    let (_there_dir, there_origin) = fixture();
    let mut results = Vec::new();

    for (origin, ssh) in [(&here_origin, false), (&there_origin, true)] {
        let server = Forge::GitLab.serve(origin);
        let session = if ssh {
            Session::there(Forge::GitLab, origin, &server).await
        } else {
            Session::here(Forge::GitLab, origin, &server).await
        };
        session.ready_mr(490).await;
        let mut bodies = Vec::new();
        // added, moved down by the added lines, and on the same number as before
        for line in [6, 10, 14] {
            let line = LineRef {
                side: LineSide::New,
                line,
            };
            let anchor = Anchor::Line {
                path: "src/http.rs".into(),
                start: line,
                end: line,
            };
            bodies.push(session.post(&server, anchor, "Here").await);
        }
        results.push(bodies);
    }

    assert_eq!(results[1], results[0]);
}

impl Session {
    // the server goes away, then a toggle of hide whitespace reloads what is shown
    async fn toggle_while_away(&self) -> Arc<Review> {
        self.ssh.fail(255, AWAY);
        self.core
            .send(UiMsg::SetSetting(Setting::HideWhitespace(true)));
        let state = self
            .wait_for(|state| {
                current_review(state).is_some_and(|review| {
                    review.offline.is_some() && !matches!(review.load, Load::Loading { .. })
                })
            })
            .await;
        Arc::clone(current_review(&state).unwrap())
    }

    async fn refresh_when_back(&self) -> Arc<Review> {
        self.ssh.unset("fail");
        self.core.send(UiMsg::Refresh(self.review().review_id));
        let state = self
            .wait_for(|state| {
                !matches!(state.refresh, Refresh::Looking(_) | Refresh::Running(_))
                    && current_review(state).is_some_and(|review| {
                        review.offline.is_none() && review.load == Load::Ready
                    })
            })
            .await;
        Arc::clone(current_review(&state).unwrap())
    }
}

// E19 AC 103: an MR that went offline without a new version comes back.
// GIVEN a server's MR, offline after a toggle of hide whitespace
// WHEN the server is back and Refresh is sent, with the same version at the forge
// THEN the review reloads and offline is gone
#[tokio::test]
async fn an_offline_mr_comes_back_with_the_same_version() {
    let (_dir, origin) = fixture();
    let server = Forge::GitLab.serve(&origin);
    let session = Session::there(Forge::GitLab, &origin, &server).await;
    let before = session.ready_mr(482).await;

    let offline = session.toggle_while_away().await;

    assert_eq!(offline.offline.as_deref(), Some(OFFLINE));
    assert_eq!(offline.load, Load::Ready);
    assert_eq!(offline.files, before.files);
    let runs = session.ssh.runs().len();

    let review = session.refresh_when_back().await;

    assert!(session.ssh.runs().len() > runs);
    assert_eq!(review.diff_refs, before.diff_refs);
    assert!(!review.files.is_empty());
}

// E19 AC 104: and so does a comparison of two pushes.
// GIVEN two pushes of a server's MR compared and shown
// WHEN hide whitespace is toggled while the server is away
// THEN the comparison stays, with offline
// WHEN the server is back and Refresh is sent
// THEN offline is gone and no refresh is left running
#[tokio::test]
async fn an_offline_comparison_comes_back() {
    let (_dir, origin) = fixture();
    let server = Forge::GitLab.serve(&origin);
    origin.push();
    let session = Session::there(Forge::GitLab, &origin, &server).await;
    session.ready_mr(482).await;
    let before = session.compare(1, 2, Rebase::Hidden).await;
    assert_eq!(before.load, Load::Ready);

    let offline = session.toggle_while_away().await;

    assert_eq!(offline.offline.as_deref(), Some(OFFLINE));
    assert_eq!(offline.load, Load::Ready);
    assert_eq!(offline.target, before.target);
    assert_eq!(offline.files, before.files);

    let review = session.refresh_when_back().await;

    assert_eq!(review.target, before.target);
    assert!(!review.files.is_empty());
}

impl Session {
    // a Refresh that reaches the forge and not the server, to its end
    async fn refresh_while_away(&self, server: &FakeGitLab) -> Arc<Review> {
        let (asked, runs) = (server.requests().len(), self.ssh.runs().len());
        self.core.send(UiMsg::Refresh(self.review().review_id));
        self.until(|| {
            let state = self.state();
            let now = self.ssh.runs();
            server.requests().len() > asked
                && now.len() > runs
                && now.iter().all(|run| run.ended)
                && !matches!(state.refresh, Refresh::Looking(_) | Refresh::Running(_))
                && current_review(&state)
                    .is_some_and(|review| !matches!(review.load, Load::Loading { .. }))
        })
        .await;
        self.review()
    }
}

// E19 AC 107: a comparison that stays offline, try after try.
// GIVEN an offline comparison of two pushes of a server's MR
// WHEN Refresh is sent twice with the server still away
// THEN each time it ends Ready with offline and the refresh idle
// WHEN the server is back and Refresh is sent
// THEN it loads
#[tokio::test]
async fn an_offline_comparison_is_refreshed_while_still_away() {
    let (_dir, origin) = fixture();
    let server = Forge::GitLab.serve(&origin);
    origin.push();
    let session = Session::there(Forge::GitLab, &origin, &server).await;
    session.ready_mr(482).await;
    let before = session.compare(1, 2, Rebase::Hidden).await;
    session.toggle_while_away().await;

    for _ in 0..2 {
        let review = session.refresh_while_away(&server).await;

        assert_eq!(review.load, Load::Ready);
        assert_eq!(review.offline.as_deref(), Some(OFFLINE));
        assert_eq!(review.files, before.files);
        assert_eq!(session.state().refresh, Refresh::Idle);
    }

    let review = session.refresh_when_back().await;

    assert_eq!(review.target, before.target);
    assert!(!review.files.is_empty());
}

// E19 AC 109: one Refresh brings an offline MR to what the author pushed meanwhile.
// GIVEN an offline MR, and the author pushed
// WHEN the server is back and Refresh is sent once
// THEN the new version shows
#[tokio::test]
async fn one_refresh_brings_an_offline_mr_up_to_date() {
    let (_dir, origin) = fixture();
    let server = Forge::GitLab.serve(&origin);
    let session = Session::there(Forge::GitLab, &origin, &server).await;
    session.ready_mr(482).await;
    session.toggle_while_away().await;
    origin.push();
    session.ssh.unset("fail");

    let review = session.refresh_to(&origin.next_head).await;

    assert_eq!(review.offline, None);
    assert_eq!(review.commits[0].subject.as_ref(), "Count the retries");
}
