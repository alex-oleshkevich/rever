use std::path::{Path, PathBuf};
use std::sync::Arc;

use rever_model::{
    Account, Anchor, Commit, DiffRefs, Draft, DraftInput, Effect, Forge, ForgeCall, ForgeProject,
    ForgeReply, GitJob, GitOutput, JobId, LineRef, LineSide, Listing, Load, Mr, MrGroups, MrInfo,
    MrState, Msg, NoticeSource, Part, ProjectId, Pushes, Remote, Repo, Review, SavedReview,
    Settings, Source, State, Target, ThreadList, UiMsg, reads_as_mr, update,
};

const GITLAB: &str = "https://gitlab.com";
const REMOTE: &str = "https://gitlab.com/acme/api.git";

type Remotes<'a> = &'a [(&'a str, &'a str)];

fn ui(state: &mut State, msg: UiMsg) -> Vec<Effect> {
    update(state, Msg::Ui(msg))
}

fn account(url: &str) -> Account {
    Account {
        url: url.into(),
        forge: Forge::GitLab,
        ca: None,
    }
}

fn settings(state: &mut State, accounts: &[&str]) {
    update(
        state,
        Msg::Settings(Ok(Settings {
            accounts: accounts.iter().map(|url| account(url)).collect(),
            ..Settings::default()
        })),
    );
}

fn open_repo(state: &mut State, remotes: Remotes) {
    let effects = ui(
        state,
        UiMsg::OpenProject(Source::Local {
            path: PathBuf::from("/r"),
        }),
    );
    let job_id = effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Git(job_id, GitJob::OpenRepo { .. }) => Some(*job_id),
            _ => None,
        })
        .expect("a job that opens the repository");
    let repo = Repo {
        path: Path::new("/r").into(),
        name: "~/r".into(),
        head: Some("refs/heads/feature".into()),
        dirty: true,
        base: Some("refs/remotes/origin/main".into()),
        remotes: remotes
            .iter()
            .map(|(name, url)| Remote {
                name: (*name).into(),
                url: (*url).into(),
            })
            .collect(),
        branches: Arc::from([]),
    };
    update(state, Msg::Git(job_id, Ok(GitOutput::Repo(Arc::new(repo)))));
}

fn ready(accounts: &[&str], remotes: Remotes) -> State {
    let mut state = State::default();
    settings(&mut state, accounts);
    open_repo(&mut state, remotes);
    state
}

fn project_id(state: &State) -> ProjectId {
    state.projects[0].project_id
}

fn open_mr(state: &mut State, text: &str) -> Vec<Effect> {
    let project_id = project_id(state);
    ui(state, UiMsg::OpenMr(project_id, text.into()))
}

fn review(state: &State) -> Arc<Review> {
    state.reviews.values().next().cloned().expect("a review")
}

fn forge_calls(effects: &[Effect]) -> Vec<(JobId, ForgeCall)> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Forge(job_id, call) => Some((*job_id, call.clone())),
            _ => None,
        })
        .collect()
}

fn git_jobs(effects: &[Effect]) -> Vec<GitJob> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Git(_, job) => Some(job.clone()),
            _ => None,
        })
        .collect()
}

fn call(account_url: &str, project: &str, ssh: Option<&str>, number: u64) -> ForgeCall {
    ForgeCall::OpenMr {
        repo: Path::new("/r").into(),
        from: ForgeProject {
            account: account(account_url),
            project: project.into(),
            ssh: ssh.map(Into::into),
        },
        number,
    }
}

fn mr() -> Target {
    Target::Mr {
        forge: Forge::GitLab,
        project: "gitlab.com/acme/api".into(),
        number: 482,
    }
}

fn refs() -> DiffRefs {
    DiffRefs {
        base_sha: "b".repeat(40).into(),
        start_sha: "s".repeat(40).into(),
        head_sha: "h".repeat(40).into(),
    }
}

fn branch() -> Target {
    Target::Branch {
        base: refs().base_sha,
        head: refs().head_sha,
    }
}

fn load_review(target: Target, hide_whitespace: bool) -> GitJob {
    GitJob::LoadReview {
        repo: Path::new("/r").into(),
        target,
        hide_whitespace,
        collapse_generated: true,
        expanded: Arc::from([]),
        part: Part::All,
    }
}

fn asked() -> (State, JobId) {
    let mut state = ready(&[GITLAB], &[("origin", REMOTE)]);
    let effects = open_mr(&mut state, "!482");
    let calls = forge_calls(&effects);
    assert_eq!(calls.len(), 1, "{effects:?}");
    (state, calls[0].0)
}

fn info() -> MrInfo {
    MrInfo {
        title: "Fix token refresh race".into(),
        state: MrState::Open,
        author: "devbot".into(),
        description: "".into(),
        project_url: "https://gitlab.com/acme/api".into(),
    }
}

// the effects of the MR's answer; the threads it asks for arrive at once
fn answered(state: &mut State, job_id: JobId) -> Vec<Effect> {
    let mut effects = update(
        state,
        Msg::Forge(
            job_id,
            Ok(ForgeReply::Opened(refs(), info(), Pushes::Unread)),
        ),
    );
    let asked = effects
        .iter()
        .position(|effect| matches!(effect, Effect::Forge(_, ForgeCall::Threads { .. })));
    if let Some(Effect::Forge(threads_id, _)) = asked.map(|index| effects.remove(index)) {
        let found = ForgeReply::Threads(ThreadList::default());
        update(state, Msg::Forge(threads_id, Ok(found)));
    }
    effects
}

// !482 with 2 commits, the newest first, and a saved draft
fn loaded_with_a_draft() -> (State, Arc<str>, Arc<str>) {
    let (mut state, job_id) = asked();
    let newest: Arc<str> = "h".repeat(40).into();
    let older: Arc<str> = "a".repeat(40).into();
    answered(&mut state, job_id);
    update(
        &mut state,
        Msg::Git(
            job_id,
            Ok(GitOutput::Review {
                files: Arc::from([]),
                commits: Some(Arc::from([
                    Commit {
                        sha: newest.clone(),
                        subject: "Log every refresh".into(),
                    },
                    Commit {
                        sha: older.clone(),
                        subject: "Retry a failed refresh".into(),
                    },
                ])),
                staging: None,
            }),
        ),
    );
    let review_id = review(&state).review_id;
    update(
        &mut state,
        Msg::ReviewState(review_id, SavedReview::default()),
    );
    ui(
        &mut state,
        UiMsg::SaveDraft(
            review_id,
            DraftInput {
                draft_id: None,
                anchor: Anchor::Line {
                    path: "src/log.rs".into(),
                    start: LineRef {
                        side: LineSide::New,
                        line: 1,
                    },
                    end: LineRef {
                        side: LineSide::New,
                        line: 1,
                    },
                },
                quote: "+pub fn refreshed() {}".into(),
                body: "Why?".into(),
                at: None,
            },
        ),
    );
    let drafts: Arc<[Draft]> = review(&state).drafts.clone();
    assert_eq!(drafts.len(), 1);
    (state, newest, older)
}

fn narrowed() -> (State, Arc<[Draft]>) {
    let (mut state, newest, _) = loaded_with_a_draft();
    let old = review(&state);
    ui(&mut state, UiMsg::CheckCommit(old.review_id, newest, false));
    assert_ne!(review(&state).target, mr());
    (state, old.drafts.clone())
}

fn notices(state: &State) -> Vec<(NoticeSource, String)> {
    state
        .notices
        .iter()
        .map(|notice| (notice.source, notice.text.to_string()))
        .collect()
}

// GIVEN one account and one remote origin
// AND https://gitlab.com with https://gitlab.com/acme/api.git, https://GitLab.com/acme/api/,
//     git@gitlab.com:acme/api.git, git@gitlab.com:/acme/api.git and ssh://git@gitlab.com:2222/acme/api
// AND the accounts gitlab.com and https://gitlab.com/ with the first
// AND https://h.example/git with https://h.example/git/a/b/c.git
// WHEN the user opens !482
// THEN the call asks for acme/api, for the last a/b/c
// AND from.ssh is the remote's URL for the three ssh ones, else None
// AND from.account is the account
#[test]
fn remotes_match_accounts() {
    let cases = [
        (GITLAB, REMOTE, "acme/api", false),
        (GITLAB, "https://GitLab.com/acme/api/", "acme/api", false),
        (GITLAB, "git@gitlab.com:acme/api.git", "acme/api", true),
        (GITLAB, "git@gitlab.com:/acme/api.git", "acme/api", true),
        (
            GITLAB,
            "ssh://git@gitlab.com:2222/acme/api",
            "acme/api",
            true,
        ),
        ("gitlab.com", REMOTE, "acme/api", false),
        ("https://gitlab.com/", REMOTE, "acme/api", false),
        (
            "https://h.example/git",
            "https://h.example/git/a/b/c.git",
            "a/b/c",
            false,
        ),
    ];

    for (account_url, remote, project, ssh) in cases {
        let mut state = ready(&[account_url], &[("origin", remote)]);

        let effects = open_mr(&mut state, "!482");

        let calls: Vec<ForgeCall> = forge_calls(&effects)
            .into_iter()
            .map(|(_, call)| call)
            .collect();
        assert_eq!(
            calls,
            vec![call(account_url, project, ssh.then_some(remote), 482)],
            "{account_url} {remote}"
        );
    }
}

// GIVEN the account https://gitlab.com
// AND one of the remotes https://gitlab.com.evil.example/acme/api, https://github.com/acme/api,
//     https://h.example:8443/acme/api, git@gitlab-work:acme/api.git, /srv/api.git, C:\src\api, none
// WHEN the user opens !482
// THEN there is no effect and the reviews are unchanged
// AND one Action notice names gitlab.com.evil.example, github.com or h.example:8443
// AND the ssh notice names gitlab-work
// AND the last three say there is no remote to find merge requests in
// AND https://gitlab.com/acme/../api gives no effects either
#[test]
fn a_number_without_an_account_says_why() {
    let no_remote =
        "This repository has no remote to find merge requests in. Add one, then reopen the project";
    let cases: [(Remotes, &str); 7] = [
        (
            &[("origin", "https://gitlab.com.evil.example/acme/api")],
            "No account for gitlab.com.evil.example. Add it in Settings, Accounts",
        ),
        (
            &[("origin", "https://github.com/acme/api")],
            "No account for github.com. Add it in Settings, Accounts",
        ),
        (
            &[("origin", "https://h.example:8443/acme/api")],
            "No account for h.example:8443. Add it in Settings, Accounts",
        ),
        (
            &[("origin", "git@gitlab-work:acme/api.git")],
            "No account for gitlab-work. Add it in Settings, Accounts. \
             For an ssh alias, add an https remote with the server's real name, then reopen the project",
        ),
        (&[("origin", "/srv/api.git")], no_remote),
        (&[("origin", r"C:\src\api")], no_remote),
        (&[], no_remote),
    ];

    for (remotes, text) in cases {
        let mut state = ready(&[GITLAB], remotes);
        let reviews = state.reviews.clone();

        let effects = open_mr(&mut state, "!482");

        assert!(effects.is_empty(), "{remotes:?}: {effects:?}");
        assert_eq!(state.reviews, reviews, "{remotes:?}");
        assert_eq!(
            notices(&state),
            [(NoticeSource::Action, text.to_string())],
            "{remotes:?}"
        );
    }

    let mut state = ready(&[GITLAB], &[("origin", "https://gitlab.com/acme/../api")]);
    let effects = open_mr(&mut state, "!482");
    assert!(effects.is_empty(), "{effects:?}");
}

// GIVEN the remotes fork (dan/api), origin (alex/api) and upstream (acme/api), in this order
// WHEN the user opens !482, then without upstream, then without origin too
// THEN the calls ask for acme/api, alex/api and dan/api
// AND with all three, https://gitlab.com/dan/api/-/merge_requests/7 asks dan/api for 7
#[test]
fn upstream_comes_first() {
    let fork = ("fork", "https://gitlab.com/dan/api");
    let origin = ("origin", "https://gitlab.com/alex/api");
    let upstream = ("upstream", "https://gitlab.com/acme/api");
    let url = "https://gitlab.com/dan/api/-/merge_requests/7";
    let cases: [(Remotes, &str, &str, u64); 4] = [
        (&[fork, origin, upstream], "!482", "acme/api", 482),
        (&[fork, origin], "!482", "alex/api", 482),
        (&[fork], "!482", "dan/api", 482),
        (&[fork, origin, upstream], url, "dan/api", 7),
    ];

    for (remotes, text, project, number) in cases {
        let mut state = ready(&[GITLAB], remotes);

        let effects = open_mr(&mut state, text);

        let calls: Vec<ForgeCall> = forge_calls(&effects)
            .into_iter()
            .map(|(_, call)| call)
            .collect();
        assert_eq!(
            calls,
            vec![call(GITLAB, project, None, number)],
            "{remotes:?} {text}"
        );
    }
}

// GIVEN !482, " #482 ", an MR URL, the same with /diffs, ?tab=x, #note_1, and without /-
// AND 482, !0, !4a, !, #99999999999999999999 and the project's URL
// WHEN each is asked whether it reads as an MR
// THEN the first group does
// AND the second does not
#[test]
fn typed_references_are_read() {
    let read = [
        "!482",
        " #482 ",
        "https://gitlab.com/acme/api/-/merge_requests/482",
        "https://gitlab.com/acme/api/-/merge_requests/482/diffs",
        "https://gitlab.com/acme/api/-/merge_requests/482?tab=x",
        "https://gitlab.com/acme/api/-/merge_requests/482#note_1",
        "https://gitlab.com/acme/api/merge_requests/482",
    ];
    let not_read = [
        "482",
        "!0",
        "!4a",
        "!",
        "#99999999999999999999",
        "https://gitlab.com/acme/api",
    ];

    for text in read {
        assert!(reads_as_mr(text), "{text}");
    }
    for text in not_read {
        assert!(!reads_as_mr(text), "{text}");
    }
}

// GIVEN a ready project with the remote https://gitlab.com/acme/api.git
// WHEN the user opens !482
// THEN there is one Forge effect for number 482 and no Git effect
// AND the review is loading with that job
// AND its target and history are the MR !482 of gitlab.com/acme/api
// AND it has no diff_refs
// AND LoadReviewState carries that target
#[test]
fn opening_asks_the_forge() {
    let mut state = ready(&[GITLAB], &[("origin", REMOTE)]);

    let effects = open_mr(&mut state, "!482");

    let calls = forge_calls(&effects);
    assert_eq!(calls.len(), 1, "{effects:?}");
    let (job_id, asked) = calls[0].clone();
    assert_eq!(asked, call(GITLAB, "acme/api", None, 482));
    assert!(git_jobs(&effects).is_empty(), "{effects:?}");
    let review = review(&state);
    assert_eq!(review.load, Load::Loading { job_id });
    assert_eq!(review.target, mr());
    assert_eq!(review.history, mr());
    assert_eq!(review.diff_refs, None);
    assert!(
        effects.contains(&Effect::LoadReviewState(
            review.review_id,
            Path::new("/r").into(),
            mr()
        )),
        "{effects:?}"
    );
}

// GIVEN !482 asked for
// WHEN the forge answers with the base "b".repeat(40) and the head "h".repeat(40)
// THEN diff_refs holds them
// AND the one effect loads the branch from that base to that head with the same job
// AND the review is still loading with it
#[test]
fn the_answer_loads_the_diff_with_the_same_job() {
    let (mut state, job_id) = asked();

    let effects = answered(&mut state, job_id);

    assert_eq!(review(&state).diff_refs, Some(refs()));
    assert_eq!(
        effects,
        vec![Effect::Git(job_id, load_review(branch(), false))]
    );
    assert_eq!(review(&state).load, Load::Loading { job_id });
}

// GIVEN !482 asked for
// WHEN the user opens the uncommitted changes and then the answer arrives
// THEN opening them cancels the job
// AND the answer gives no effects and leaves the reviews as they were
#[test]
fn a_late_answer_changes_nothing() {
    let (mut state, job_id) = asked();
    let project_id = project_id(&state);

    let opened = ui(
        &mut state,
        UiMsg::OpenReview(project_id, Target::WorkingTree),
    );
    let reviews = state.reviews.clone();
    let effects = answered(&mut state, job_id);

    assert!(opened.contains(&Effect::Cancel(job_id)), "{opened:?}");
    assert!(effects.is_empty(), "{effects:?}");
    assert_eq!(state.reviews, reviews);
}

// GIVEN !482 asked for
// WHEN the forge fails with "x"
// THEN the review failed with "x" and there is no notice
// WHEN the same target is opened again
// THEN there is one new Forge effect
// WHEN settings without accounts arrive and it is opened once more
// THEN there is no effect and the review is unchanged
// AND the notice says there is no GitLab account for gitlab.com
#[test]
fn a_failure_is_shown_and_retried() {
    let (mut state, job_id) = asked();
    let project_id = project_id(&state);

    update(&mut state, Msg::Forge(job_id, Err("x".into())));

    assert_eq!(review(&state).load, Load::Failed("x".into()));
    assert!(state.notices.is_empty());

    let effects = ui(&mut state, UiMsg::OpenReview(project_id, mr()));

    assert_eq!(forge_calls(&effects).len(), 1, "{effects:?}");

    settings(&mut state, &[]);
    let before = review(&state);
    let effects = ui(&mut state, UiMsg::OpenReview(project_id, mr()));

    assert!(effects.is_empty(), "{effects:?}");
    assert_eq!(review(&state), before);
    assert_eq!(
        notices(&state),
        [(
            NoticeSource::Action,
            "No account for gitlab.com. Add it in Settings, Accounts".to_string()
        )]
    );
}

// GIVEN the account https://gitlab.com and the only remote https://github.com/acme/api
// WHEN https://gitlab.com/other/api/-/merge_requests/1 is opened
// THEN the notice says there is no remote with the address gitlab.com/other/api
// WHEN https://git.example/a/b/-/merge_requests/1 is opened
// THEN the notice says there is no GitLab account for git.example
// AND neither gives an effect or changes the reviews
// WHEN a remote on gitlab.com is there and !482 is opened
// THEN the notice is gone
#[test]
fn a_url_that_cannot_open_says_why() {
    let github = ("origin", "https://github.com/acme/api");
    let mut state = ready(&[GITLAB], &[github]);
    let reviews = state.reviews.clone();
    let cases = [
        (
            "https://gitlab.com/other/api/-/merge_requests/1",
            "This repository has no remote with the address gitlab.com/other/api",
        ),
        (
            "https://git.example/a/b/-/merge_requests/1",
            "No account for git.example. Add it in Settings, Accounts",
        ),
    ];

    for (url, text) in cases {
        let effects = open_mr(&mut state, url);

        assert!(effects.is_empty(), "{url}: {effects:?}");
        assert_eq!(state.reviews, reviews, "{url}");
        assert_eq!(
            notices(&state),
            [(NoticeSource::Action, text.to_string())],
            "{url}"
        );
    }

    open_repo(&mut state, &[github, ("gitlab", REMOTE)]);
    open_mr(&mut state, "!482");

    assert!(state.notices.is_empty(), "{:?}", state.notices);
}

// GIVEN !482 asked for
// WHEN whitespace is hidden, the files are listed and src/log.rs is opened
// THEN there is no effect at all
// AND the listing is idle and no file is open
// WHEN the answer arrives
// THEN LoadReview hides whitespace
#[test]
fn nothing_runs_before_the_answer() {
    let (mut state, job_id) = asked();
    let review_id = review(&state).review_id;

    for msg in [
        UiMsg::HideWhitespace(true),
        UiMsg::ListFiles(review_id),
        UiMsg::OpenFile(review_id, "src/log.rs".into()),
    ] {
        let effects = ui(&mut state, msg);

        assert!(effects.is_empty(), "{effects:?}");
    }

    assert_eq!(review(&state).listing, Listing::Idle);
    assert_eq!(review(&state).open_file, None);
    assert_eq!(
        answered(&mut state, job_id),
        vec![Effect::Git(job_id, load_review(branch(), true))]
    );
}

// GIVEN the MR loaded with 2 commits and a saved draft
// WHEN the newest commit is unchecked
// THEN git loads the older commit
// WHEN it is checked again
// THEN git loads the branch of the answer and the target is the MR again
// WHEN the MR is opened again
// THEN the forge is asked once
// AND diff_refs is kept in the first two
// AND the draft is there each time
#[test]
fn commits_narrow_an_mr_without_asking_again() {
    let (mut state, newest, older) = loaded_with_a_draft();
    let project_id = project_id(&state);
    let review_id = review(&state).review_id;
    let drafts = review(&state).drafts.clone();

    let effects = ui(
        &mut state,
        UiMsg::CheckCommit(review_id, newest.clone(), false),
    );

    assert_eq!(
        git_jobs(&effects),
        vec![load_review(Target::Commit { sha: older }, false)]
    );
    assert!(forge_calls(&effects).is_empty(), "{effects:?}");
    assert_eq!(review(&state).diff_refs, Some(refs()));
    assert_eq!(review(&state).drafts, drafts);

    let review_id = review(&state).review_id;
    let effects = ui(&mut state, UiMsg::CheckCommit(review_id, newest, true));

    assert_eq!(git_jobs(&effects), vec![load_review(branch(), false)]);
    assert!(forge_calls(&effects).is_empty(), "{effects:?}");
    assert_eq!(review(&state).target, mr());
    assert_eq!(review(&state).diff_refs, Some(refs()));
    assert_eq!(review(&state).drafts, drafts);

    let effects = ui(&mut state, UiMsg::OpenReview(project_id, mr()));

    assert_eq!(forge_calls(&effects).len(), 1, "{effects:?}");
    assert!(git_jobs(&effects).is_empty(), "{effects:?}");
    assert_eq!(review(&state).drafts, drafts);
}

// AC 53
// GIVEN the MR loaded with 2 commits and a draft, and the newest commit unchecked
// WHEN the user opens !482
// THEN the forge is asked once and git nothing
// AND target and history are the MR, without diff_refs
// AND the draft is there
#[test]
fn the_typed_number_asks_again() {
    let (mut state, drafts) = narrowed();

    let effects = open_mr(&mut state, "!482");

    assert_eq!(forge_calls(&effects).len(), 1, "{effects:?}");
    assert!(git_jobs(&effects).is_empty(), "{effects:?}");
    let review = review(&state);
    assert_eq!(review.target, mr());
    assert_eq!(review.history, mr());
    assert_eq!(review.diff_refs, None);
    assert_eq!(review.drafts, drafts);
}

// AC 54
// GIVEN the MR loaded with 2 commits and a draft, and the newest commit unchecked
// AND the account is removed
// WHEN the whole MR is opened again
// THEN git loads the branch of the answer
// AND the forge is not asked and there is no notice
#[test]
fn the_whole_mr_needs_no_account() {
    let (mut state, drafts) = narrowed();
    settings(&mut state, &[]);
    let project_id = project_id(&state);

    let effects = ui(&mut state, UiMsg::OpenReview(project_id, mr()));

    assert_eq!(git_jobs(&effects), vec![load_review(branch(), false)]);
    assert!(forge_calls(&effects).is_empty(), "{effects:?}");
    assert!(notices(&state).is_empty());
    assert_eq!(review(&state).target, mr());
    assert_eq!(review(&state).drafts, drafts);
}

fn list_mrs(state: &mut State, project_id: ProjectId) -> Vec<Effect> {
    ui(state, UiMsg::ListMrs(project_id))
}

fn list_call() -> ForgeCall {
    ForgeCall::ListMrs {
        from: ForgeProject {
            account: account(GITLAB),
            project: "acme/api".into(),
            ssh: None,
        },
    }
}

fn groups(number: u64) -> MrGroups {
    MrGroups {
        review_requested: vec![Mr {
            number,
            title: "Fix token refresh race".into(),
            author: "devbot".into(),
        }],
        mine: Vec::new(),
        open: Vec::new(),
        more: false,
    }
}

fn answer_list(state: &mut State, job_id: JobId, reply: Result<MrGroups, String>) {
    update(state, Msg::Forge(job_id, reply.map(ForgeReply::Mrs)));
}

// (state, project, the job of the first ListMrs)
fn listing() -> (State, ProjectId, JobId) {
    let mut state = ready(&[GITLAB], &[("origin", REMOTE)]);
    let project_id = project_id(&state);
    let effects = list_mrs(&mut state, project_id);
    let calls = forge_calls(&effects);
    assert_eq!(calls.len(), 1, "{effects:?}");
    (state, project_id, calls[0].0)
}

// AC 37
// GIVEN a ready project a with the remote https://gitlab.com/acme/api.git
// WHEN ListMrs(a) is sent twice
// THEN there is one effect, Forge(job, ListMrs) for acme/api
// WHEN project b becomes active and the answer arrives
// THEN the groups are in mr_lists[a], Ready
// WHEN ListMrs(a) is sent again
// THEN there is one new effect
// AND the groups are still there while Loading
#[test]
fn the_list_loads_once() {
    let mut state = ready(&[GITLAB], &[("origin", REMOTE)]);
    let a = project_id(&state);

    let first = list_mrs(&mut state, a);
    let second = list_mrs(&mut state, a);

    let calls = forge_calls(&first);
    assert_eq!(calls.len(), 1, "{first:?}");
    assert_eq!(first.len(), 1, "{first:?}");
    let (job_id, call) = calls[0].clone();
    assert_eq!(call, list_call());
    assert!(second.is_empty(), "{second:?}");

    ui(
        &mut state,
        UiMsg::OpenProject(Source::Local {
            path: PathBuf::from("/s"),
        }),
    );
    assert_ne!(state.active_project_id, Some(a));
    answer_list(&mut state, job_id, Ok(groups(482)));

    assert_eq!(state.mr_lists[&a].load, Load::Ready);
    assert_eq!(state.mr_lists[&a].groups.as_deref(), Some(&groups(482)));

    let again = list_mrs(&mut state, a);

    assert_eq!(again.len(), 1, "{again:?}");
    assert_eq!(forge_calls(&again).len(), 1, "{again:?}");
    assert!(matches!(state.mr_lists[&a].load, Load::Loading { .. }));
    assert_eq!(state.mr_lists[&a].groups.as_deref(), Some(&groups(482)));
}

// AC 38
// GIVEN a list of !482
// WHEN a refresh fails with "x"
// THEN the list is Failed("x") with the old groups
// WHEN the next refresh answers with !475
// THEN it is Ready with !475
#[test]
fn a_failed_refresh_keeps_the_list() {
    let (mut state, a, job_id) = listing();
    answer_list(&mut state, job_id, Ok(groups(482)));

    let job_id = forge_calls(&list_mrs(&mut state, a))[0].0;
    answer_list(&mut state, job_id, Err("x".into()));

    assert_eq!(state.mr_lists[&a].load, Load::Failed("x".into()));
    assert_eq!(state.mr_lists[&a].groups.as_deref(), Some(&groups(482)));

    let job_id = forge_calls(&list_mrs(&mut state, a))[0].0;
    answer_list(&mut state, job_id, Ok(groups(475)));

    assert_eq!(state.mr_lists[&a].load, Load::Ready);
    assert_eq!(state.mr_lists[&a].groups.as_deref(), Some(&groups(475)));
}

// AC 39
// GIVEN a ready project and no account
// WHEN ListMrs is sent
// THEN there is no effect and mr_lists is empty
// GIVEN a list, then settings without accounts
// WHEN ListMrs is sent
// THEN there is no effect and mr_lists is empty
#[test]
fn without_an_account_nothing_is_listed() {
    let mut state = ready(&[], &[("origin", REMOTE)]);
    let a = project_id(&state);

    let effects = list_mrs(&mut state, a);

    assert!(effects.is_empty(), "{effects:?}");
    assert!(state.mr_lists.is_empty());

    let (mut state, a, job_id) = listing();
    answer_list(&mut state, job_id, Ok(groups(482)));
    settings(&mut state, &[]);

    let effects = list_mrs(&mut state, a);

    assert!(effects.is_empty(), "{effects:?}");
    assert!(state.mr_lists.is_empty());
}

// AC 60
// GIVEN a list of acme/api, and the project opened again with the remote https://gitlab.com/acme/web.git
// WHEN ListMrs is sent
// THEN there is one effect, for acme/web, and the old groups are gone
// GIVEN acme/web still loads, and the project is opened again with the first remote
// WHEN ListMrs is sent and the answer for acme/web arrives
// THEN there is one effect, for acme/api, and it is still Loading without groups
#[test]
fn a_changed_remote_starts_a_new_list() {
    let (mut state, a, job_id) = listing();
    answer_list(&mut state, job_id, Ok(groups(482)));
    let listed_project = |effects: &[Effect]| match forge_calls(effects).as_slice() {
        [(job_id, ForgeCall::ListMrs { from })] => (*job_id, from.project.to_string()),
        calls => panic!("{calls:?}"),
    };

    open_repo(&mut state, &[("origin", "https://gitlab.com/acme/web.git")]);
    let (web_job, project) = listed_project(&list_mrs(&mut state, a));
    assert_eq!(project, "acme/web");
    assert_eq!(state.mr_lists[&a].groups, None);

    open_repo(&mut state, &[("origin", REMOTE)]);
    let (_, project) = listed_project(&list_mrs(&mut state, a));
    assert_eq!(project, "acme/api");
    answer_list(&mut state, web_job, Ok(groups(7)));
    assert!(matches!(state.mr_lists[&a].load, Load::Loading { .. }));
    assert_eq!(state.mr_lists[&a].groups, None);
}
