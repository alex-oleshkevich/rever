use std::path::{Path, PathBuf};
use std::sync::Arc;

use rever_model::{
    Account, Commit, DiffRefs, Effect, Forge, ForgeCall, ForgeProject, ForgeReply, GitJob,
    GitOutput, JobId, Load, MrInfo, MrState, Msg, Note, Part, Pushes, Remote, Repo, Review,
    Settings, Source, Spot, State, Target, Thread, ThreadList, ThreadSource, Threads, UiMsg,
    link_url, update,
};

const GITLAB: &str = "https://gitlab.com";
const REMOTE: &str = "https://gitlab.com/acme/api.git";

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

fn open_repo(state: &mut State) {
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
        remotes: [Remote {
            name: "origin".into(),
            url: REMOTE.into(),
        }]
        .into(),
        branches: Arc::from([]),
    };
    update(state, Msg::Git(job_id, Ok(GitOutput::Repo(Arc::new(repo)))));
}

fn ready() -> State {
    let mut state = State::default();
    settings(&mut state, &[GITLAB]);
    open_repo(&mut state);
    state
}

fn open_mr(state: &mut State, text: &str) -> Vec<Effect> {
    let project_id = state.projects[0].project_id;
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

fn from() -> ForgeProject {
    ForgeProject {
        account: account(GITLAB),
        project: "acme/api".into(),
        ssh: None,
    }
}

fn refs() -> DiffRefs {
    DiffRefs {
        base_sha: "b".repeat(40).into(),
        start_sha: "s".repeat(40).into(),
        head_sha: "h".repeat(40).into(),
    }
}

fn threads_call() -> ForgeCall {
    ForgeCall::Threads {
        from: from(),
        number: 482,
        diff_refs: refs(),
    }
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

fn list() -> ThreadList {
    let thread = Thread {
        thread_id: "1".repeat(40).into(),
        source: ThreadSource::Discussion,
        spot: Spot::General,
        resolved: Some(false),
        can_resolve: true,
        notes: vec![Note {
            note_id: 1126,
            author_id: 12,
            author: "Sam Ito".into(),
            internal: false,
            shown: "Does this also fix the 401 spikes we saw on Monday?".into(),
            body: "Does this also fix the 401 spikes we saw on Monday?".into(),
        }],
    };
    ThreadList {
        me: Some(7),
        threads: [Arc::new(thread)].into(),
    }
}

fn asked() -> (State, JobId) {
    let mut state = ready();
    let effects = open_mr(&mut state, "!482");
    let calls = forge_calls(&effects);
    assert_eq!(calls.len(), 1, "{effects:?}");
    (state, calls[0].0)
}

fn opened(state: &mut State, job_id: JobId) -> Vec<Effect> {
    update(
        state,
        Msg::Forge(
            job_id,
            Ok(ForgeReply::Opened(refs(), info(), Pushes::Unread)),
        ),
    )
}

fn threads_answer(state: &mut State, job_id: JobId) -> Vec<Effect> {
    update(state, Msg::Forge(job_id, Ok(ForgeReply::Threads(list()))))
}

fn loading_threads() -> (State, JobId, JobId) {
    let (mut state, job_id) = asked();
    let effects = opened(&mut state, job_id);
    let calls = forge_calls(&effects);
    assert_eq!(calls.len(), 1, "{effects:?}");
    (state, job_id, calls[0].0)
}

fn diff_arrives(state: &mut State, job_id: JobId) -> Arc<str> {
    let newest: Arc<str> = "h".repeat(40).into();
    update(
        state,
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
                        sha: "a".repeat(40).into(),
                        subject: "Retry a failed refresh".into(),
                    },
                ])),
                staging: None,
            }),
        ),
    );
    newest
}

fn loaded() -> (State, Arc<str>) {
    let (mut state, job_id, threads_id) = loading_threads();
    threads_answer(&mut state, threads_id);
    let newest = diff_arrives(&mut state, job_id);
    (state, newest)
}

// AC 1
// GIVEN !482 asked for with OpenMr
// WHEN the forge answers with the refs and the MR's info
// THEN the effects are exactly the git load under the MR's job, then a Threads call for acme/api, 482 and the refs
// AND the Threads call has a new job id
// AND mr is the info
// AND threads.load is loading with that job
#[test]
fn the_answer_asks_for_the_threads() {
    let (mut state, job_id) = asked();

    let effects = opened(&mut state, job_id);

    let threads_id = forge_calls(&effects).first().expect("a Threads call").0;
    let load = GitJob::LoadReview {
        repo: Path::new("/r").into(),
        target: Target::Branch {
            base: refs().base_sha,
            head: refs().head_sha,
        },
        hide_whitespace: false,
        collapse_generated: true,
        expanded: Arc::from([]),
        part: Part::All,
    };
    assert_eq!(
        effects,
        vec![
            Effect::Git(job_id, load),
            Effect::Forge(threads_id, threads_call())
        ]
    );
    assert_ne!(threads_id, job_id);
    let review = review(&state);
    assert_eq!(review.mr, Some(Arc::new(info())));
    assert_eq!(review.threads.load, Load::Loading { job_id: threads_id });
}

// AC 2
// GIVEN !482's threads loading
// WHEN the list arrives
// THEN threads.load is Ready with the list
// WHEN the same answer arrives again
// THEN nothing changes
// WHEN a second load fails with "x"
// THEN threads.load is Failed("x") and the list is still there
// AND the review's load stays loading with the MR's job all the time
#[test]
fn threads_arrive() {
    let (mut state, job_id, threads_id) = loading_threads();
    let diff = Load::Loading { job_id };

    threads_answer(&mut state, threads_id);

    assert_eq!(review(&state).threads.load, Load::Ready);
    assert_eq!(review(&state).threads.found, Some(list()));
    assert_eq!(review(&state).load, diff);

    let reviews = state.reviews.clone();
    let effects = threads_answer(&mut state, threads_id);

    assert!(effects.is_empty(), "{effects:?}");
    assert_eq!(state.reviews, reviews);
    assert_eq!(review(&state).load, diff);

    let review_id = review(&state).review_id;
    let effects = ui(&mut state, UiMsg::LoadThreads(review_id));
    let second = forge_calls(&effects).first().expect("a Threads call").0;
    update(&mut state, Msg::Forge(second, Err("x".into())));

    assert_eq!(review(&state).threads.load, Load::Failed("x".into()));
    assert_eq!(review(&state).threads.found, Some(list()));
    assert_eq!(review(&state).load, diff);
}

// AC 3
// GIVEN !482 answered and its threads loaded
// WHEN LoadThreads is sent twice
// THEN there is one Forge effect
// GIVEN !482 asked for and not answered
// WHEN LoadThreads is sent
// THEN there is no effect
// GIVEN the uncommitted changes
// WHEN LoadThreads is sent
// THEN there is no effect
// GIVEN !482 answered, then settings without accounts
// WHEN LoadThreads is sent
// THEN there is no effect
// AND threads.load is Failed("No GitLab account for gitlab.com. Add it in Settings, Accounts")
#[test]
fn retry_asks_once() {
    let (mut state, _) = loaded();
    let review_id = review(&state).review_id;
    let mut effects = ui(&mut state, UiMsg::LoadThreads(review_id));
    effects.extend(ui(&mut state, UiMsg::LoadThreads(review_id)));
    let calls: Vec<ForgeCall> = forge_calls(&effects)
        .into_iter()
        .map(|(_, call)| call)
        .collect();
    assert_eq!(calls, vec![threads_call()]);

    let (mut state, _) = asked();
    let review_id = review(&state).review_id;
    let effects = ui(&mut state, UiMsg::LoadThreads(review_id));
    assert!(effects.is_empty(), "{effects:?}");

    let mut state = ready();
    assert_eq!(review(&state).target, Target::WorkingTree);
    let review_id = review(&state).review_id;
    let effects = ui(&mut state, UiMsg::LoadThreads(review_id));
    assert!(effects.is_empty(), "{effects:?}");

    let (mut state, _) = loaded();
    settings(&mut state, &[]);
    let review_id = review(&state).review_id;
    let effects = ui(&mut state, UiMsg::LoadThreads(review_id));
    assert!(effects.is_empty(), "{effects:?}");
    assert_eq!(
        review(&state).threads.load,
        Load::Failed("No account for gitlab.com. Add it in Settings, Accounts".into())
    );
}

// AC 4
// GIVEN !482 with 2 commits and its threads loaded
// WHEN the newest commit is unchecked
// THEN mr and the threads in threads.found are the same Arcs
// AND there is no Forge effect
// GIVEN the same while the threads load
// WHEN the newest commit is unchecked
// THEN mr is the same Arc
// AND the old job is cancelled
// AND there is one new Threads call, and threads.load is loading with it
#[test]
fn narrowing_keeps_the_threads() {
    let (mut state, newest) = loaded();
    let old = review(&state);

    let effects = ui(&mut state, UiMsg::CheckCommit(old.review_id, newest, false));

    let narrowed = review(&state);
    assert_ne!(narrowed.target, old.target);
    assert!(Arc::ptr_eq(
        old.mr.as_ref().unwrap(),
        narrowed.mr.as_ref().unwrap()
    ));
    assert!(Arc::ptr_eq(
        &old.threads.found.as_ref().unwrap().threads,
        &narrowed.threads.found.as_ref().unwrap().threads
    ));
    assert!(forge_calls(&effects).is_empty(), "{effects:?}");

    let (mut state, job_id, threads_id) = loading_threads();
    let newest = diff_arrives(&mut state, job_id);
    let old = review(&state);

    let effects = ui(&mut state, UiMsg::CheckCommit(old.review_id, newest, false));

    let narrowed = review(&state);
    assert!(Arc::ptr_eq(
        old.mr.as_ref().unwrap(),
        narrowed.mr.as_ref().unwrap()
    ));
    assert!(effects.contains(&Effect::Cancel(threads_id)), "{effects:?}");
    let calls = forge_calls(&effects);
    assert_eq!(calls.len(), 1, "{effects:?}");
    let (again, call) = calls[0].clone();
    assert_eq!(call, threads_call());
    assert_ne!(again, threads_id);
    assert_eq!(narrowed.threads.load, Load::Loading { job_id: again });
}

// AC 5
// GIVEN !482 loaded with its threads
// WHEN OpenMr("!482") is sent again
// THEN there is one Forge effect, an OpenMr call
// AND the title and the threads stay
// WHEN the forge answers
// THEN there is one Forge effect, a Threads call
#[test]
fn the_same_mr_asks_again() {
    let (mut state, _) = loaded();

    let effects = open_mr(&mut state, "!482");

    let calls = forge_calls(&effects);
    assert_eq!(calls.len(), 1, "{effects:?}");
    let (job_id, call) = calls[0].clone();
    assert_eq!(
        call,
        ForgeCall::OpenMr {
            repo: Path::new("/r").into(),
            from: from(),
            number: 482,
        }
    );
    assert_eq!(review(&state).mr, Some(Arc::new(info())));
    assert_eq!(review(&state).threads.found, Some(list()));

    let effects = opened(&mut state, job_id);

    let calls: Vec<ForgeCall> = forge_calls(&effects)
        .into_iter()
        .map(|(_, call)| call)
        .collect();
    assert_eq!(calls, vec![threads_call()]);
}

// AC 6
// GIVEN !482's threads loading
// WHEN the uncommitted changes are opened
// THEN the threads' job is cancelled
// AND mr is None and threads is Threads::default()
// WHEN the late answer arrives
// THEN mr is None and threads is Threads::default() still
#[test]
fn leaving_cancels_the_threads() {
    let (mut state, _, threads_id) = loading_threads();
    let project_id = review(&state).project_id;

    let effects = ui(
        &mut state,
        UiMsg::OpenReview(project_id, Target::WorkingTree),
    );

    assert!(effects.contains(&Effect::Cancel(threads_id)), "{effects:?}");
    assert_eq!(review(&state).mr, None);
    assert_eq!(review(&state).threads, Threads::default());

    let effects = threads_answer(&mut state, threads_id);

    assert!(effects.is_empty(), "{effects:?}");
    assert_eq!(review(&state).mr, None);
    assert_eq!(review(&state).threads, Threads::default());
}

// AC 7
// GIVEN the project https://gitlab.com/acme/api
// WHEN link_url is asked about https://x.example/a and HTTP://x.example/a
// THEN they stay as they are
// AND /uploads/ab/c.png is https://gitlab.com/acme/api/uploads/ab/c.png
// AND /acme/web/-/issues/3 is https://gitlab.com/acme/web/-/issues/3
// AND //x.example/a, docs/a.md, #top, mailto:a@b.example, javascript:alert(1), file:///etc/passwd, an empty one, a URL with U+202E and one with a space are None
#[test]
fn links_are_resolved() {
    let cases = [
        ("https://x.example/a", Some("https://x.example/a")),
        ("HTTP://x.example/a", Some("HTTP://x.example/a")),
        (
            "/uploads/ab/c.png",
            Some("https://gitlab.com/acme/api/uploads/ab/c.png"),
        ),
        (
            "/acme/web/-/issues/3",
            Some("https://gitlab.com/acme/web/-/issues/3"),
        ),
        ("//x.example/a", None),
        ("docs/a.md", None),
        ("#top", None),
        ("mailto:a@b.example", None),
        ("javascript:alert(1)", None),
        ("file:///etc/passwd", None),
        ("", None),
        ("https://x.example/\u{202e}", None),
        ("https://x.example/a b", None),
        // E19 AC 123
        ("https://x.example/a>b", None),
        ("https://x.example/<a", None),
        ("https://x.example/a`b", None),
    ];

    for (url, link) in cases {
        assert_eq!(
            link_url("https://gitlab.com/acme/api", url).as_deref(),
            link,
            "{url:?}"
        );
    }
}
