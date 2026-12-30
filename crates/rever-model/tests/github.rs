use std::path::{Path, PathBuf};
use std::slice;
use std::sync::Arc;

use rever_model::{
    Account, Anchor, DiffRefs, Draft, DraftId, DraftInput, Effect, Forge, ForgeCall, ForgeProject,
    ForgeReply, ForgeWrite, GitJob, GitOutput, JobId, LineRef, LineSide, Load, MrInfo, MrState,
    Msg, Note, Outcome, PostCall, PostReply, PostState, Pushes, Remote, Repo, Review, SavedReview,
    Settings, Source, Spot, State, SubmitInput, Target, Thread, ThreadList, ThreadSource, UiMsg,
    Verdict, about_account, highest, outgoing, reads_as_mr, update,
};

const GITHUB: &str = "https://github.com";
const REMOTE: &str = "https://github.com/acme/api.git";
const SSH_REMOTE: &str = "git@github.com:acme/api.git";
const GITLAB: &str = "https://gitlab.com";
const GITLAB_REMOTE: &str = "https://gitlab.com/acme/api.git";

fn ui(state: &mut State, msg: UiMsg) -> Vec<Effect> {
    update(state, Msg::Ui(msg))
}

fn account() -> Account {
    Account {
        url: GITHUB.into(),
        forge: Forge::GitHub,
        ca: None,
    }
}

fn gitlab_account() -> Account {
    Account {
        url: GITLAB.into(),
        forge: Forge::GitLab,
        ca: None,
    }
}

// a ready project with one remote; `connected` adds the GitHub account first
fn ready(remote: &str, connected: bool) -> State {
    ready_with(remote, connected.then(account))
}

fn ready_with(remote: &str, account: Option<Account>) -> State {
    let mut state = State::default();
    if let Some(account) = account {
        update(
            &mut state,
            Msg::Settings(Ok(Settings {
                accounts: vec![account],
                ..Settings::default()
            })),
        );
    }
    let effects = ui(
        &mut state,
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
            url: remote.into(),
        }]
        .into(),
        branches: Arc::from([]),
    };
    update(
        &mut state,
        Msg::Git(job_id, Ok(GitOutput::Repo(Arc::new(repo)))),
    );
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

fn mr_482() -> Target {
    Target::Mr {
        forge: Forge::GitHub,
        project: "github.com/acme/api".into(),
        number: 482,
    }
}

fn sha(digit: &str) -> Arc<str> {
    digit.repeat(40).into()
}

// GitHub's merge base is both the base and the start
fn refs() -> DiffRefs {
    DiffRefs {
        base_sha: sha("b"),
        start_sha: sha("b"),
        head_sha: sha("c"),
    }
}

fn info() -> MrInfo {
    MrInfo {
        title: "Fix token refresh race".into(),
        state: MrState::Open,
        author: "devbot".into(),
        description: "".into(),
        project_url: "https://github.com/acme/api".into(),
    }
}

fn threads() -> ThreadList {
    ThreadList {
        me: Some(7),
        threads: Arc::from([]),
    }
}

// #482 asked for and not answered
fn asked() -> (State, JobId) {
    let mut state = ready(REMOTE, true);
    let effects = open_mr(&mut state, "#482");
    let job_id = forge_calls(&effects).first().expect("an OpenMr call").0;
    (state, job_id)
}

// #482 with its diff, its empty threads and its saved state read
fn loaded() -> State {
    loaded_with(threads(), &[])
}

fn loaded_with(found: ThreadList, drafts: &[Draft]) -> State {
    let (state, job_id) = asked();
    answered_open(state, job_id, Ok(found), drafts)
}

// the pull request, its diff, its threads or their failure, and the saved drafts
fn answered_open(
    mut state: State,
    job_id: JobId,
    found: Result<ThreadList, String>,
    drafts: &[Draft],
) -> State {
    let effects = update(
        &mut state,
        Msg::Forge(
            job_id,
            Ok(ForgeReply::Opened(
                refs(),
                info(),
                Pushes::Listed([].into()),
            )),
        ),
    );
    let threads_id = forge_calls(&effects).first().expect("a Threads call").0;
    update(
        &mut state,
        Msg::Git(
            job_id,
            Ok(GitOutput::Review {
                files: Arc::from([]),
                commits: Some(Arc::from([])),
                staging: None,
            }),
        ),
    );
    update(
        &mut state,
        Msg::Forge(threads_id, found.map(ForgeReply::Threads)),
    );
    let review_id = review(&state).review_id;
    let saved = SavedReview {
        drafts: drafts.into(),
        ..SavedReview::default()
    };
    update(&mut state, Msg::ReviewState(review_id, saved));
    state
}

fn comment() -> DraftInput {
    let line = LineRef {
        side: LineSide::New,
        line: 1,
    };
    DraftInput {
        draft_id: None,
        anchor: Anchor::Line {
            path: "src/log.rs".into(),
            start: line,
            end: line,
        },
        quote: "".into(),
        body: "Why?".into(),
        at: None,
    }
}

fn post_now(state: &mut State) -> Vec<Effect> {
    let review_id = review(state).review_id;
    ui(state, UiMsg::PostNow(review_id, comment()))
}

fn posted(state: &mut State, job_id: JobId, outcome: Outcome) -> Vec<Effect> {
    let reply = PostReply {
        outcome,
        threads: None,
    };
    update(state, Msg::Posted(job_id, reply))
}

fn post_job(effects: &[Effect]) -> JobId {
    effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Post(job_id, ..) => Some(*job_id),
            _ => None,
        })
        .expect("a post")
}

// one draft saved and submitted, after the check of GitHub's pending drafts
fn submitted() -> (State, JobId) {
    let mut state = loaded();
    let review_id = review(&state).review_id;
    ui(&mut state, UiMsg::SaveDraft(review_id, comment()));
    let effects = check_and_submit(&mut state);
    let job_id = post_job(&effects);
    (state, job_id)
}

fn check_and_submit(state: &mut State) -> Vec<Effect> {
    let review_id = review(state).review_id;
    let effects = ui(state, UiMsg::CheckSubmit(review_id));
    let calls = forge_calls(&effects);
    let draft_notes = calls
        .iter()
        .find(|(_, call)| matches!(call, ForgeCall::DraftNotes { .. }))
        .expect("a DraftNotes call")
        .0;
    let threads_id = calls
        .iter()
        .find(|(_, call)| matches!(call, ForgeCall::Threads { .. }))
        .expect("a Threads call")
        .0;
    update(
        state,
        Msg::Forge(
            draft_notes,
            Ok(ForgeReply::DraftNotes {
                browser: Arc::from([]),
                lost: Arc::from([]),
                verdicts: Arc::from([Verdict::Comment]),
                posted: Arc::from([]),
            }),
        ),
    );
    update(
        state,
        Msg::Forge(threads_id, Ok(ForgeReply::Threads(threads()))),
    );
    let draft_ids = review(state)
        .drafts
        .iter()
        .map(|draft| draft.draft_id)
        .collect();
    ui(
        state,
        UiMsg::Submit(
            review_id,
            SubmitInput {
                draft_ids,
                browser: Vec::new(),
                summary: "".into(),
                verdict: Verdict::Comment,
            },
        ),
    )
}

fn leave(state: &mut State) -> Vec<Effect> {
    let project_id = review(state).project_id;
    ui(state, UiMsg::OpenReview(project_id, Target::WorkingTree))
}

fn notices(state: &State) -> Vec<String> {
    state
        .notices
        .iter()
        .map(|notice| notice.text.to_string())
        .collect()
}

// E29 AC 40: a pull request is read from its address, #N or !N.
// GIVEN GitHub addresses, "#482" and "!482", and addresses that name no pull request
// WHEN reads_as_mr reads each
// THEN the addresses with /pull/N, "#482" and "!482" read as one
// AND /pulls/, pull/0, pull/x, /pulls and ftp:// don't
#[test]
fn pull_request_addresses_are_read() {
    for text in [
        "https://github.com/acme/api/pull/482",
        "https://github.com/acme/api/pull/482/files",
        "https://github.com/acme/api/pull/482#discussion_r1",
        "https://github.com/acme/api/pull/482?w=1",
        "#482",
        "!482",
        "https://github.com/wei/pull/pull/5",
    ] {
        assert!(reads_as_mr(text), "{text}");
    }
    for text in [
        "https://github.com/acme/api/pulls/482",
        "https://github.com/acme/api/pull/0",
        "https://github.com/acme/api/pull/x",
        "https://github.com/acme/api/pulls",
        "ftp://github.com/acme/api/pull/1",
    ] {
        assert!(!reads_as_mr(text), "{text}");
    }
}

// E29 AC 41: each form opens pull request #482 of the project.
// GIVEN a GitHub account and the remote https://github.com/acme/api.git
// WHEN each address of AC 40 that names acme/api, or "#482", is opened
// THEN the review's target is pull request 482 of github.com/acme/api on GitHub
// AND with the remote https://github.com/wei/pull.git, https://github.com/wei/pull/pull/5 is 5 of wei/pull
#[test]
fn a_github_address_opens_the_pull_request() {
    for text in [
        "https://github.com/acme/api/pull/482",
        "https://github.com/acme/api/pull/482/files",
        "https://github.com/acme/api/pull/482#discussion_r1",
        "https://github.com/acme/api/pull/482?w=1",
        "#482",
        "!482",
    ] {
        let mut state = ready(REMOTE, true);

        open_mr(&mut state, text);

        assert_eq!(review(&state).target, mr_482(), "{text}");
    }

    // E19 AC 123: GitHub has no groups, so this is no project of it
    let mut state = ready("https://github.com/acme/group/api.git", true);
    let effects = open_mr(&mut state, "#482");
    assert!(forge_calls(&effects).is_empty(), "{effects:?}");

    let mut state = ready("https://github.com/wei/pull.git", true);
    open_mr(&mut state, "https://github.com/wei/pull/pull/5");
    assert_eq!(
        review(&state).target,
        Target::Mr {
            forge: Forge::GitHub,
            project: "github.com/wei/pull".into(),
            number: 5,
        }
    );
}

// E29 AC 42: a pull request opens from an ssh remote.
// GIVEN a GitHub account and the remote git@github.com:acme/api.git
// WHEN "#482" is opened
// THEN the review's target is pull request 482 of github.com/acme/api on GitHub
// AND the forge call reads it over ssh from that remote
#[test]
fn a_github_ssh_remote_opens_the_pull_request() {
    let mut state = ready(SSH_REMOTE, true);

    let effects = open_mr(&mut state, "#482");

    assert_eq!(review(&state).target, mr_482());
    let calls: Vec<ForgeCall> = forge_calls(&effects)
        .into_iter()
        .map(|(_, call)| call)
        .collect();
    assert_eq!(
        calls,
        vec![ForgeCall::OpenMr {
            repo: Path::new("/r").into(),
            from: ForgeProject {
                account: account(),
                project: "acme/api".into(),
                ssh: Some(SSH_REMOTE.into()),
            },
            number: 482,
        }]
    );
}

// E29 AC 43: without an account the notice says how to add one.
// GIVEN the remote https://github.com/acme/api.git and no account
// WHEN "#482" is opened
// THEN the notice is "No account for github.com. Add it in Settings, Accounts"
// AND it is about the account
#[test]
fn a_github_remote_without_an_account_says_why() {
    let mut state = ready(REMOTE, false);

    let effects = open_mr(&mut state, "#482");

    assert!(effects.is_empty(), "{effects:?}");
    let text = "No account for github.com. Add it in Settings, Accounts";
    assert_eq!(notices(&state), [text]);
    assert!(about_account(text));
}

// E29 AC 44: checkout texts name the pull request with #.
// GIVEN a loaded GitHub review
// WHEN the checkout stays at 1e09bd4, or fails with "x"
// THEN the notice is "The checkout of #482 has your changes, so it stays at 1e09bd4"
// AND "Couldn't check out #482: x"
#[test]
fn github_checkout_texts() {
    let checkout = |state: &mut State| {
        let review_id = review(state).review_id;
        let effects = ui(
            state,
            UiMsg::OpenInEditor(review_id, "src/log.rs".into(), 3),
        );
        match effects.as_slice() {
            [Effect::Git(job_id, GitJob::CheckOut { .. })] => *job_id,
            _ => panic!("not one checkout: {effects:?}"),
        }
    };

    let mut state = loaded();
    let job_id = checkout(&mut state);
    let stays_at = format!("1e09bd4{}", "0".repeat(33));
    update(
        &mut state,
        Msg::Git(
            job_id,
            Ok(GitOutput::CheckedOut {
                folder: Path::new("/w").into(),
                stays_at: Some(stays_at.into()),
            }),
        ),
    );
    assert_eq!(
        notices(&state),
        ["The checkout of #482 has your changes, so it stays at 1e09bd4"]
    );

    let mut state = loaded();
    let job_id = checkout(&mut state);
    update(&mut state, Msg::Git(job_id, Err("x".into())));
    assert_eq!(notices(&state), ["Couldn't check out #482: x"]);
}

// E29 AC 44: a comment on a pull request that isn't loaded says so with #.
// GIVEN "#482" asked for and not answered
// WHEN a comment is posted now
// THEN the notice is "#482 isn't loaded yet"
#[test]
fn a_github_comment_waits_for_the_pull_request() {
    let (mut state, _) = asked();

    post_now(&mut state);

    assert_eq!(notices(&state), ["#482 isn't loaded yet"]);
}

// E29 AC 44: a failure after you left the pull request names it with #.
// GIVEN a comment on its way, or a submit on its way, and the uncommitted changes opened
// WHEN it fails with "x"
// THEN the notice is "#482: x"
#[test]
fn a_github_failure_after_leaving_is_said() {
    let mut state = loaded();
    let job_id = post_job(&post_now(&mut state));
    leave(&mut state);
    posted(&mut state, job_id, Outcome::Refused("x".into()));
    assert_eq!(notices(&state), ["#482: x"]);

    let (mut state, job_id) = submitted();
    leave(&mut state);
    posted(&mut state, job_id, Outcome::Unknown("x".into()));
    assert_eq!(notices(&state), ["#482: x"]);
}

// E29 AC 44: a submit that finds a new head names the pull request with #.
// GIVEN a submit of a GitHub review on its way
// WHEN it finds new commits
// THEN the problem and the notice are "#482 has new commits and nothing was posted: check your comments, then submit again"
#[test]
fn a_github_submit_with_new_commits_is_said() {
    let (mut state, job_id) = submitted();

    posted(&mut state, job_id, Outcome::Moved);

    let text =
        "#482 has new commits and nothing was posted: check your comments, then submit again";
    assert_eq!(state.submission.problem.as_deref(), Some(text));
    assert_eq!(notices(&state), [text]);
}

// E29 AC 45: leaving a pull request removes its checkout.
// GIVEN a loaded GitHub review
// WHEN another target opens
// THEN one LeaveMr for "/r", GitHub and 482
#[test]
fn leaving_a_pull_request_removes_its_checkout() {
    let mut state = loaded();

    let effects = leave(&mut state);

    let left: Vec<&Effect> = effects
        .iter()
        .filter(|effect| matches!(effect, Effect::LeaveMr(..)))
        .collect();
    assert_eq!(
        left,
        [&Effect::LeaveMr(Path::new("/r").into(), Forge::GitHub, 482)]
    );
}

fn line_ref(side: LineSide, line: u32) -> LineRef {
    LineRef { side, line }
}

fn lines(path: &str, start: u32, end: u32) -> Anchor {
    Anchor::Line {
        path: path.into(),
        start: line_ref(LineSide::New, start),
        end: line_ref(LineSide::New, end),
    }
}

fn on_new(path: &str, line: u32) -> Anchor {
    lines(path, line, line)
}

fn on_file(path: &str) -> Anchor {
    Anchor::File { path: path.into() }
}

fn reply_on(thread_id: &str) -> Anchor {
    Anchor::Reply {
        thread_id: thread_id.into(),
    }
}

fn note(note_id: u64, author_id: u64, body: &str) -> Note {
    Note {
        note_id,
        author_id,
        author: "someone".into(),
        internal: false,
        shown: body.into(),
        body: body.into(),
    }
}

fn thread(
    thread_id: &str,
    source: ThreadSource,
    spot: Spot,
    resolved: Option<bool>,
    can_resolve: bool,
    notes: Vec<Note>,
) -> Arc<Thread> {
    Arc::new(Thread {
        thread_id: thread_id.into(),
        source,
        spot,
        resolved,
        can_resolve,
        notes,
    })
}

// a comment of the conversation or a review's summary
fn general(thread_id: &str, source: ThreadSource, added: Note) -> Arc<Thread> {
    thread(thread_id, source, Spot::General, None, false, vec![added])
}

fn inline(thread_id: &str, spot: Spot, notes: Vec<Note>) -> Arc<Thread> {
    thread(
        thread_id,
        ThreadSource::Review,
        spot,
        Some(false),
        true,
        notes,
    )
}

// the threads of the fixture's #482, without the pending one
fn github_threads() -> Vec<Arc<Thread>> {
    vec![
        general(
            "comment-3101",
            ThreadSource::Conversation,
            note(
                3101,
                12,
                "Does this also fix the 401 spikes we saw on Monday?",
            ),
        ),
        general(
            "review-4101",
            ThreadSource::Summary,
            note(4101, 11, "Two questions below."),
        ),
        general(
            "comment-3102",
            ThreadSource::Conversation,
            note(3102, 7, "Yes. The new test reproduces it."),
        ),
        inline(
            "PRRT_1",
            Spot::Diff(on_new("src/token.rs", 2)),
            vec![
                note(2101, 7, "Should this retry more than once?"),
                note(2102, 0, "Once is enough for now."),
            ],
        ),
        thread(
            "PRRT_2",
            ThreadSource::Review,
            Spot::Diff(on_new("src/log.rs", 1)),
            Some(true),
            true,
            vec![note(2103, 11, "Log the tenant too?")],
        ),
        inline(
            "PRRT_3",
            Spot::Outdated(on_new("src/token.rs", 31)),
            vec![
                note(2104, 7, "This returns true one second early."),
                note(2105, 0, "Fixed by comparing Instants."),
            ],
        ),
        thread(
            "PRRT_4",
            ThreadSource::Review,
            Spot::Diff(on_file("src/log.rs")),
            Some(false),
            false,
            vec![note(2106, 0, "New module.")],
        ),
    ]
}

fn list_of(threads: Vec<Arc<Thread>>) -> ThreadList {
    ThreadList {
        me: Some(7),
        threads: threads.into(),
    }
}

fn github_list() -> ThreadList {
    list_of(github_threads())
}

fn list_plus(added: Vec<Arc<Thread>>) -> ThreadList {
    let mut threads = github_threads();
    threads.extend(added);
    list_of(threads)
}

fn own_comment(note_id: u64, body: &str) -> Arc<Thread> {
    let thread_id = format!("comment-{note_id}");
    general(
        &thread_id,
        ThreadSource::Conversation,
        note(note_id, 7, body),
    )
}

fn own_thread(note_id: u64, line: u32, body: &str) -> Arc<Thread> {
    let thread_id = format!("PRRT_{note_id}");
    let spot = Spot::Diff(on_new("src/token.rs", line));
    inline(&thread_id, spot, vec![note(note_id, 7, body)])
}

fn stored(anchor: Anchor, body: &str) -> Draft {
    Draft {
        draft_id: DraftId(1),
        anchor,
        quote: "".into(),
        body: body.into(),
        sent: None,
        at: None,
        outdated: false,
    }
}

fn drafts(state: &State) -> Vec<Draft> {
    review(state).drafts.to_vec()
}

fn marks(state: &State) -> Vec<(String, Option<u64>)> {
    drafts(state)
        .into_iter()
        .map(|draft| (draft.body.to_string(), draft.sent))
        .collect()
}

fn post(state: &mut State, anchor: Anchor, body: &str) -> Vec<Effect> {
    let review_id = review(state).review_id;
    let input = DraftInput {
        anchor,
        body: body.into(),
        ..comment()
    };
    ui(state, UiMsg::PostNow(review_id, input))
}

fn press(state: &mut State, draft: &Draft) -> Vec<Effect> {
    let review_id = review(state).review_id;
    let input = DraftInput {
        draft_id: Some(draft.draft_id),
        anchor: draft.anchor.clone(),
        quote: draft.quote.clone(),
        body: draft.body.clone(),
        at: None,
    };
    ui(state, UiMsg::PostNow(review_id, input))
}

fn the_post(effects: &[Effect]) -> (JobId, PostCall, Vec<Draft>) {
    let posts: Vec<_> = effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Post(job_id, call, drafts) => Some((*job_id, call.clone(), drafts.to_vec())),
            _ => None,
        })
        .collect();
    assert_eq!(posts.len(), 1, "{effects:?}");
    posts.into_iter().next().unwrap()
}

fn has_post(effects: &[Effect]) -> bool {
    effects
        .iter()
        .any(|effect| matches!(effect, Effect::Post(..)))
}

fn reply_to(call: &PostCall) -> Option<u64> {
    let ForgeWrite::Comment { reply_to, .. } = &call.write else {
        panic!("not a comment: {:?}", call.write);
    };
    *reply_to
}

fn read_back(
    state: &mut State,
    job_id: JobId,
    outcome: Outcome,
    threads: Result<ThreadList, String>,
) -> Vec<Effect> {
    let reply = PostReply {
        outcome,
        threads: Some(threads),
    };
    update(state, Msg::Posted(job_id, reply))
}

// E29 AC 70: each row of ids has its own newest one.
// GIVEN the threads of the fixture's #482, and GitLab's with note 1126 on the MR and 1136 on a file
// WHEN highest is asked for a comment on the pull request, a line, a file and a reply to PRRT_1
// THEN it is 3102 for the first and 2106 for the others
// AND on GitLab it is 1136 for all four
// AND 0 for an empty list
#[test]
fn each_row_of_ids_has_its_highest() {
    let anchors = [
        Anchor::General,
        on_new("src/token.rs", 2),
        on_file("src/log.rs"),
        reply_on("PRRT_1"),
    ];
    let found = github_list();
    let highest_of = |found: &ThreadList| {
        anchors
            .iter()
            .map(|anchor| highest(found, anchor))
            .collect::<Vec<_>>()
    };
    assert_eq!(highest_of(&found), [3102, 2106, 2106, 2106]);

    let discussion = |note_id: u64, spot: Spot| {
        thread(
            &note_id.to_string(),
            ThreadSource::Discussion,
            spot,
            Some(false),
            true,
            vec![note(note_id, 12, "x")],
        )
    };
    let gitlab = list_of(vec![
        discussion(1126, Spot::General),
        discussion(1136, Spot::Diff(on_file("src/log.rs"))),
    ]);
    assert_eq!(highest_of(&gitlab), [1136; 4]);

    assert_eq!(highest_of(&list_of(Vec::new())), [0; 4]);
}

// E29 AC 71: a reply names the thread's first comment, and each draft gets the mark of its row.
// GIVEN #482 with the threads of the fixture
// WHEN "Why?" is posted on new 2 of src/token.rs, on the pull request, to PRRT_1 and to PRRT_9
// THEN reply_to is None, None, 2101 and None
// AND the saved draft has sent 2106, 3102, 2106 and 2106
#[test]
fn a_reply_names_the_first_comment() {
    let cases = [
        (on_new("src/token.rs", 2), None, 2106),
        (Anchor::General, None, 3102),
        (reply_on("PRRT_1"), Some(2101), 2106),
        (reply_on("PRRT_9"), None, 2106),
    ];

    for (anchor, first, mark) in cases {
        let mut state = loaded_with(github_list(), &[]);

        let effects = post(&mut state, anchor.clone(), "Why?");

        let (_, call, sent) = the_post(&effects);
        assert_eq!(reply_to(&call), first, "{anchor:?}");
        assert_eq!(sent.len(), 1, "{anchor:?}");
        assert_eq!(sent[0].sent, Some(mark), "{anchor:?}");
        assert_eq!(marks(&state), [("Why?".into(), Some(mark))], "{anchor:?}");
    }
}

// E29 AC 71a: a new comment waits for the comments on GitHub, not on GitLab.
// GIVEN #482 and !482 whose comments never loaded, each with a saved reply "Why?" to PRRT_1
// WHEN it is posted now, on GitHub also "Why?" on the pull request
// THEN on GitHub there is no Post and posts is empty, the draft stays without a mark
// AND the only notice is "The comments of #482 aren't loaded yet"
// AND on GitHub an edit of a comment is posted, since it adds none
// AND on GitLab a Post starts, with reply_to None
#[test]
fn a_comment_before_the_comments_waits() {
    let draft = stored(reply_on("PRRT_1"), "Why?");
    let never_loaded = |remote: &str, account: Account, query: &str, draft: &Draft| {
        let mut state = ready_with(remote, Some(account));
        let effects = open_mr(&mut state, query);
        let job_id = forge_calls(&effects).first().expect("an OpenMr call").0;
        let state = answered_open(state, job_id, Err("x".into()), slice::from_ref(draft));
        assert_eq!(review(&state).threads.found, None);
        assert_eq!(review(&state).threads.load, Load::Failed("x".into()));
        state
    };

    for draft in [&draft, &stored(Anchor::General, "Why?")] {
        let mut state = never_loaded(REMOTE, account(), "#482", draft);
        let kept = drafts(&state)[0].clone();
        let effects = press(&mut state, &kept);

        assert!(!has_post(&effects), "{effects:?}");
        assert!(state.posts.is_empty());
        assert_eq!(drafts(&state), slice::from_ref(&kept));
        assert_eq!(kept.sent, None);
        assert_eq!(notices(&state), ["The comments of #482 aren't loaded yet"]);
    }

    let edit = Anchor::Edit {
        thread_id: "PRRT_1".into(),
        note_id: 2101,
    };
    let mut state = never_loaded(REMOTE, account(), "#482", &stored(edit, "Why not?"));
    let kept = drafts(&state)[0].clone();
    the_post(&press(&mut state, &kept));

    let mut state = never_loaded(GITLAB_REMOTE, gitlab_account(), "!482", &draft);
    let kept = drafts(&state)[0].clone();
    let effects = press(&mut state, &kept);

    let (_, call, _) = the_post(&effects);
    assert_eq!(reply_to(&call), None);
}

// E29 AC 72: a comment whose answer was lost is found in its own row of ids.
// GIVEN "Why?" on new 2 on its way, or "/retest" on the pull request
// WHEN it is Unknown("x") with a list that also has it, 2201 on the line or 3201 in the conversation
// THEN there is no draft, posts is empty and there is no notice
#[test]
fn a_lost_answer_is_found_in_its_row() {
    let cases = [
        (
            on_new("src/token.rs", 2),
            "Why?",
            own_thread(2201, 2, "Why?"),
        ),
        (Anchor::General, "/retest", own_comment(3201, "/retest")),
    ];

    for (anchor, body, arrived) in cases {
        let mut state = loaded_with(github_list(), &[]);
        let (job_id, ..) = the_post(&post(&mut state, anchor.clone(), body));

        read_back(
            &mut state,
            job_id,
            Outcome::Unknown("x".into()),
            Ok(list_plus(vec![arrived])),
        );

        assert!(drafts(&state).is_empty(), "{anchor:?}");
        assert!(state.posts.is_empty(), "{anchor:?}");
        assert!(notices(&state).is_empty(), "{:?}", notices(&state));
    }
}

// "One" on the pull request and "Two" on new 2, both on their way
fn two_on_their_way() -> (State, JobId, JobId) {
    let mut state = loaded_with(github_list(), &[]);
    let (one, ..) = the_post(&post(&mut state, Anchor::General, "One"));
    let (two, ..) = the_post(&post(&mut state, on_new("src/token.rs", 2), "Two"));
    (state, one, two)
}

// E29 AC 73: a posted comment doesn't raise the mark of another row.
// GIVEN "One" on the pull request and "Two" on new 2, both on their way
// WHEN "One" is Done(3201) with a list that has it
// THEN "Two" keeps sent 2106
// WHEN it is Unknown("x") with the list that has it as 2201
// THEN there is no draft and no notice
#[test]
fn a_conversation_id_does_not_raise_a_line_mark() {
    let (mut state, one, two) = two_on_their_way();

    read_back(
        &mut state,
        one,
        Outcome::Done(Some(3201)),
        Ok(list_plus(vec![own_comment(3201, "One")])),
    );

    assert_eq!(marks(&state), [("Two".into(), Some(2106))]);

    read_back(
        &mut state,
        two,
        Outcome::Unknown("x".into()),
        Ok(list_plus(vec![
            own_comment(3201, "One"),
            own_thread(2201, 2, "Two"),
        ])),
    );

    assert!(drafts(&state).is_empty());
    assert!(notices(&state).is_empty(), "{:?}", notices(&state));
}

// E29 AC 74: without a list, the answer's id raises no mark of another row.
// GIVEN the two comments of AC 73
// WHEN "One" is Done(3201) and the list can't be read
// THEN "Two" keeps sent 2106
#[test]
fn an_answer_of_another_row_raises_nothing() {
    let (mut state, one, _) = two_on_their_way();

    read_back(&mut state, one, Outcome::Done(Some(3201)), Err("x".into()));

    assert_eq!(marks(&state), [("Two".into(), Some(2106))]);
}

// E29 AC 74a: an edit adds no id, so its answer raises no mark.
// GIVEN an edit of 3102, a comment of the conversation, and "Two" on new 2, both on their way
// WHEN the edit is Done(3102) and the list can't be read
// THEN "Two" keeps sent 2106
#[test]
fn the_answer_to_an_edit_raises_nothing() {
    let mut state = loaded_with(github_list(), &[]);
    let edit = Anchor::Edit {
        thread_id: "comment-3102".into(),
        note_id: 3102,
    };
    let (job_id, ..) = the_post(&post(&mut state, edit, "Yes, it does."));
    the_post(&post(&mut state, on_new("src/token.rs", 2), "Two"));

    read_back(
        &mut state,
        job_id,
        Outcome::Done(Some(3102)),
        Err("x".into()),
    );

    assert_eq!(marks(&state), [("Two".into(), Some(2106))]);
}

// E29 AC 75: the answer's id raises the mark of a comment in the same row.
// GIVEN "One" on new 1 and "Two" on new 2, both on their way
// WHEN "One" is Done(2201) and the list can't be read
// THEN "Two" has sent 2201
#[test]
fn an_answer_of_the_same_row_raises_the_mark() {
    let mut state = loaded_with(github_list(), &[]);
    let (one, ..) = the_post(&post(&mut state, on_new("src/token.rs", 1), "One"));
    the_post(&post(&mut state, on_new("src/token.rs", 2), "Two"));

    read_back(&mut state, one, Outcome::Done(Some(2201)), Err("x".into()));

    assert_eq!(marks(&state), [("Two".into(), Some(2201))]);
}

// E29 AC 76: a review's summary is not the comment that was sent.
// GIVEN "LGTM" on the pull request on its way
// WHEN it is Unknown("x") with a list that has a summary 4201 by you that says "LGTM"
// THEN the draft stays, the post is Failed and the notice is "x"
#[test]
fn a_summary_is_no_arrival() {
    let mut state = loaded_with(github_list(), &[]);
    let (job_id, ..) = the_post(&post(&mut state, Anchor::General, "LGTM"));
    let summary = general("review-4201", ThreadSource::Summary, note(4201, 7, "LGTM"));

    read_back(
        &mut state,
        job_id,
        Outcome::Unknown("x".into()),
        Ok(list_plus(vec![summary])),
    );

    assert_eq!(marks(&state).len(), 1);
    let states: Vec<PostState> = state.posts.values().map(|post| post.state).collect();
    assert_eq!(states, [PostState::Failed]);
    assert_eq!(notices(&state), ["x"]);
}

// E29 AC 77: GitHub gets the text as written, without carriage returns.
// GIVEN "/merge", "a" and "/close" on two lines, and a suggestion on new 8 to 10
// WHEN each is prepared for GitHub
// THEN they are "/merge", "a\n/close" and the suggestion unchanged
#[test]
fn github_gets_the_text_as_written() {
    let sent = |start: u32, end: u32, body: &str| {
        outgoing(
            Forge::GitHub,
            &stored(lines("src/token.rs", start, end), body),
        )
    };
    let suggestion = "```suggestion\nlet a = 1;\n```";

    assert_eq!(sent(8, 8, "/merge"), "/merge");
    assert_eq!(sent(8, 8, "a\r\n/close"), "a\n/close");
    assert_eq!(sent(8, 10, suggestion), suggestion);
}

// E29 AC 78: fenced command lines tell two drafts apart on GitHub.
// GIVEN an outdated draft with "/a" in a fence, and a draft with "/b" in a fence on another line
// WHEN the second is posted now
// THEN on GitHub a Post starts
// AND on GitLab there is none, and the notice starts with "Two drafts say the same"
#[test]
fn github_compares_whole_texts() {
    let outdated = Draft {
        at: Some(DiffRefs {
            head_sha: sha("a"),
            ..refs()
        }),
        outdated: true,
        ..stored(on_new("src/token.rs", 2), "```\n/a\n```")
    };
    let other = stored(on_new("src/log.rs", 1), "```\n/b\n```");
    let saved = [outdated, other];
    let second = |state: &State| drafts(state)[1].clone();

    let mut state = loaded_with(github_list(), &saved);
    let draft = second(&state);
    let effects = press(&mut state, &draft);

    the_post(&effects);

    let mut state = ready_with(GITLAB_REMOTE, Some(gitlab_account()));
    let effects = open_mr(&mut state, "!482");
    let job_id = forge_calls(&effects).first().expect("an OpenMr call").0;
    let mut state = answered_open(state, job_id, Ok(threads()), &saved);
    let draft = second(&state);
    let effects = press(&mut state, &draft);

    assert!(!has_post(&effects), "{effects:?}");
    let said = notices(&state);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].starts_with("Two drafts say the same"), "{said:?}");
}

// E29 AC 79: a submit marks each draft with the newest id of its row.
// GIVEN #482 with a draft on new 2 and one on the pull request, the popover ready
// AND one on src/log.rs with the mark 2104 of an earlier try
// WHEN it is submitted
// THEN in the call and in the saved drafts sent is 2106, 3102 and still 2104
#[test]
fn a_submit_marks_each_row() {
    let line = on_new("src/token.rs", 2);
    let saved = [
        stored(line.clone(), "On the line"),
        stored(Anchor::General, "On the pull request"),
        Draft {
            sent: Some(2104),
            ..stored(on_new("src/log.rs", 1), "Again")
        },
    ];
    let mut state = loaded_with(github_list(), &saved);
    let review_id = review(&state).review_id;
    let effects = ui(&mut state, UiMsg::CheckSubmit(review_id));
    let calls = forge_calls(&effects);
    let draft_notes = calls
        .iter()
        .find(|(_, call)| matches!(call, ForgeCall::DraftNotes { .. }))
        .expect("a DraftNotes call")
        .0;
    let threads_id = calls
        .iter()
        .find(|(_, call)| matches!(call, ForgeCall::Threads { .. }))
        .expect("a Threads call")
        .0;
    update(
        &mut state,
        Msg::Forge(
            draft_notes,
            Ok(ForgeReply::DraftNotes {
                browser: Arc::from([]),
                lost: Arc::from([]),
                verdicts: Arc::from([Verdict::Comment]),
                posted: Arc::from([]),
            }),
        ),
    );
    update(
        &mut state,
        Msg::Forge(threads_id, Ok(ForgeReply::Threads(github_list()))),
    );
    let draft_ids = drafts(&state).iter().map(|draft| draft.draft_id).collect();

    let effects = ui(
        &mut state,
        UiMsg::Submit(
            review_id,
            SubmitInput {
                draft_ids,
                browser: Vec::new(),
                summary: "".into(),
                verdict: Verdict::Comment,
            },
        ),
    );

    let (_, call, _) = the_post(&effects);
    let ForgeWrite::Submit { drafts: sent, .. } = &call.write else {
        panic!("not a submit: {:?}", call.write);
    };
    let called: Vec<(Anchor, Option<u64>)> = sent
        .iter()
        .map(|sent| (sent.draft.anchor.clone(), sent.draft.sent))
        .collect();
    let expected = [
        (line, Some(2106)),
        (Anchor::General, Some(3102)),
        (on_new("src/log.rs", 1), Some(2104)),
    ];
    assert_eq!(called, expected);
    let kept: Vec<(Anchor, Option<u64>)> = drafts(&state)
        .into_iter()
        .map(|draft| (draft.anchor, draft.sent))
        .collect();
    assert_eq!(kept, expected);
}

// the popover opens: the ids of the DraftNotes call and of the Threads call
fn check_popover(state: &mut State) -> (JobId, JobId) {
    let review_id = review(state).review_id;
    let calls = forge_calls(&ui(state, UiMsg::CheckSubmit(review_id)));
    let draft_notes = calls
        .iter()
        .find(|(_, call)| matches!(call, ForgeCall::DraftNotes { .. }))
        .expect("a DraftNotes call")
        .0;
    let threads_id = calls
        .iter()
        .find(|(_, call)| matches!(call, ForgeCall::Threads { .. }))
        .expect("a Threads call")
        .0;
    (draft_notes, threads_id)
}

fn read_drafts(state: &mut State, job_id: JobId, posted: Vec<Draft>) -> Vec<Effect> {
    let reply = ForgeReply::DraftNotes {
        browser: Arc::from([]),
        lost: Arc::from([]),
        verdicts: Arc::from([Verdict::Comment]),
        posted: posted.into(),
    };
    update(state, Msg::Forge(job_id, Ok(reply)))
}

fn bodies(drafts: &[Draft]) -> Vec<&str> {
    drafts.iter().map(|draft| &*draft.body).collect()
}

// E29 AC 133: an outdated draft has no place in a GitHub review, and does in a GitLab one.
// GIVEN #482 with a draft and an outdated one, the popover ready
// WHEN Submit names both
// THEN the call carries the first, and the second stays
// AND on GitLab the call carries both
#[test]
fn a_github_submit_leaves_outdated_drafts_out() {
    let older = DiffRefs {
        head_sha: sha("a"),
        ..refs()
    };
    let saved = [
        stored(on_new("src/token.rs", 2), "Why?"),
        Draft {
            at: Some(older),
            outdated: true,
            ..stored(on_new("src/token.rs", 1), "Old")
        },
    ];
    let mut gitlab = ready_with(GITLAB_REMOTE, Some(gitlab_account()));
    let job_id = forge_calls(&open_mr(&mut gitlab, "!482"))
        .first()
        .expect("an OpenMr call")
        .0;
    let gitlab = answered_open(gitlab, job_id, Ok(threads()), &saved);
    let cases = [
        (loaded_with(github_list(), &saved), &["Why?"][..]),
        (gitlab, &["Why?", "Old"][..]),
    ];

    for (mut state, carried) in cases {
        let (draft_notes, threads_id) = check_popover(&mut state);
        read_drafts(&mut state, draft_notes, Vec::new());
        update(
            &mut state,
            Msg::Forge(threads_id, Ok(ForgeReply::Threads(threads()))),
        );
        let review_id = review(&state).review_id;
        let input = SubmitInput {
            draft_ids: drafts(&state).iter().map(|draft| draft.draft_id).collect(),
            browser: Vec::new(),
            summary: "".into(),
            verdict: Verdict::Comment,
        };

        let effects = ui(&mut state, UiMsg::Submit(review_id, input));

        let (_, call, _) = the_post(&effects);
        let ForgeWrite::Submit { drafts: sent, .. } = &call.write else {
            panic!("not a submit: {:?}", call.write);
        };
        let sent: Vec<&str> = sent.iter().map(|sent| &*sent.draft.body).collect();
        assert_eq!(sent, carried);
        assert_eq!(bodies(&drafts(&state)), ["Why?", "Old"]);
    }
}

// E29 AC 134: what the last submit posted goes, unless you edited it meanwhile.
// GIVEN three drafts that were sent, one that wasn't, and a check on its way
// AND the second is edited meanwhile
// WHEN DraftNotes comes with all in posted, as they were, but the third, which has the first's line
// THEN the first is gone and saved so, the second stays with its new text, and so do the others
// AND there is no notice and submission.load is Ready
// Superseded by E19 AC 118: the saved drafts are followed by one more check, and that ends Ready
#[test]
fn posted_drafts_go_with_the_check() {
    let sent = |anchor, body| Draft {
        sent: Some(2106),
        ..stored(anchor, body)
    };
    let saved = [
        sent(on_new("src/token.rs", 2), "Why?"),
        sent(on_new("src/log.rs", 1), "Twice?"),
        sent(on_new("src/token.rs", 2), "And how?"),
        stored(reply_on("PRRT_1"), "Done"),
    ];
    let mut state = loaded_with(github_list(), &saved);
    let (draft_notes, _) = check_popover(&mut state);
    let mut as_sent = drafts(&state);
    as_sent.remove(2);
    let review_id = review(&state).review_id;
    let edit = DraftInput {
        draft_id: Some(as_sent[1].draft_id),
        anchor: as_sent[1].anchor.clone(),
        quote: "".into(),
        body: "Once?".into(),
        at: None,
    };
    ui(&mut state, UiMsg::SaveDraft(review_id, edit));

    let effects = read_drafts(&mut state, draft_notes, as_sent);

    assert_eq!(bodies(&drafts(&state)), ["Once?", "And how?", "Done"]);
    let written = effects
        .iter()
        .find_map(|effect| match effect {
            Effect::SaveDrafts(_, _, drafts) => Some(bodies(drafts)),
            _ => None,
        })
        .expect("the drafts are saved");
    assert_eq!(written, ["Once?", "And how?", "Done"]);
    assert!(notices(&state).is_empty(), "{:?}", notices(&state));
    let Some(Load::Loading { job_id }) = state.submission.load else {
        panic!("no second check: {:?}", state.submission.load);
    };
    let asked = forge_calls(&effects);
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(asked[0].0, job_id);
    assert!(matches!(asked[0].1, ForgeCall::DraftNotes { .. }));

    assert!(read_drafts(&mut state, job_id, Vec::new()).is_empty());

    assert_eq!(state.submission.load, Some(Load::Ready));
}

// E29 AC 150: the text of a failed submit goes when it is no longer true.
// GIVEN a submit that ended with Unknown("x")
// WHEN you open the popover again
// THEN the problem and the notice are gone
// WHEN instead the check after the submit finds the drafts posted
// THEN they are gone too
#[test]
fn a_submit_that_did_arrive_is_no_problem() {
    let (mut state, job_id) = submitted();
    posted(&mut state, job_id, Outcome::Unknown("x".into()));
    assert_eq!(state.submission.problem, Some("x".into()));
    assert_eq!(notices(&state), ["x"]);

    let review_id = review(&state).review_id;
    ui(&mut state, UiMsg::CheckSubmit(review_id));

    assert_eq!(state.submission.problem, None);
    assert!(notices(&state).is_empty(), "{:?}", notices(&state));

    let (mut state, job_id) = submitted();
    let effects = posted(&mut state, job_id, Outcome::Unknown("x".into()));
    let (draft_notes, _) = forge_calls(&effects)
        .into_iter()
        .find(|(_, call)| matches!(call, ForgeCall::DraftNotes { .. }))
        .expect("a DraftNotes call");
    let as_sent = drafts(&state);

    read_drafts(&mut state, draft_notes, as_sent);

    assert_eq!(state.submission.problem, None);
    assert!(notices(&state).is_empty(), "{:?}", notices(&state));
}

// E19 AC 115: a review waits until its drafts are on their lines of the shown version.
// GIVEN #482 with a saved draft on line 1 of an older version, whose new line isn't known yet
// WHEN it is checked and submitted
// THEN nothing is posted
// WHEN the draft is found on line 3
// THEN a submit posts it there
#[test]
fn a_submit_waits_for_the_new_lines() {
    let older = DiffRefs {
        head_sha: sha("a"),
        ..refs()
    };
    let on = |line| {
        let at = LineRef {
            side: LineSide::New,
            line,
        };
        Anchor::Line {
            path: "src/log.rs".into(),
            start: at,
            end: at,
        }
    };
    let draft = Draft {
        draft_id: DraftId(1),
        anchor: on(1),
        quote: "".into(),
        body: "Why?".into(),
        sent: None,
        at: Some(older),
        outdated: false,
    };
    let mut state = loaded_with(threads(), slice::from_ref(&draft));

    let effects = check_and_submit(&mut state);

    let sent = effects
        .iter()
        .any(|effect| matches!(effect, Effect::Post(..)));
    assert!(!sent, "{effects:?}");

    let waiting = review(&state).drafts[0].clone();
    let moved = GitOutput::Moved {
        to: refs(),
        moves: vec![(waiting, Some(on(3)))],
    };
    update(&mut state, Msg::Git(JobId(999), Ok(moved)));
    let effects = check_and_submit(&mut state);

    let posted = effects.iter().find_map(|effect| match effect {
        Effect::Post(_, call, _) => Some(call.write.clone()),
        _ => None,
    });
    let Some(ForgeWrite::Submit { drafts, .. }) = posted else {
        panic!("no submit: {effects:?}");
    };
    assert_eq!(drafts[0].draft.anchor, on(3));
}

// E19 AC 124: a new comment that says the same as a posted one waits until the file is saved.
// GIVEN a check on its way, and a draft without a mark
// WHEN DraftNotes comes with a posted draft that only the file still has
// THEN the drafts are saved again and one more check runs
// WHEN that one still finds it
// THEN they are saved again and submission.load is Failed, so nothing can be submitted
// WHEN checked again and nothing is posted
// THEN it is Ready
#[test]
fn a_posted_draft_left_in_the_file_holds_the_submit() {
    let mut state = loaded_with(github_list(), &[stored(on_new("src/token.rs", 2), "Why?")]);
    let (draft_notes, threads_id) = check_popover(&mut state);
    update(
        &mut state,
        Msg::Forge(threads_id, Ok(ForgeReply::Threads(github_list()))),
    );
    let in_the_file = Draft {
        sent: Some(2106),
        ..drafts(&state)[0].clone()
    };

    let effects = read_drafts(&mut state, draft_notes, vec![in_the_file.clone()]);

    assert!(
        matches!(&effects[0], Effect::SaveDrafts(_, _, saved) if bodies(saved) == ["Why?"]),
        "{effects:?}"
    );
    let asked = forge_calls(&effects);
    assert_eq!(asked.len(), 1, "{asked:?}");

    let effects = read_drafts(&mut state, asked[0].0, vec![in_the_file]);

    assert_eq!(bodies(&drafts(&state)), ["Why?"]);
    assert!(
        matches!(&*effects, [Effect::SaveDrafts(_, _, saved)] if bodies(saved) == ["Why?"]),
        "{effects:?}"
    );
    assert!(matches!(state.submission.load, Some(Load::Failed(_))));

    let (draft_notes, _) = check_popover(&mut state);
    read_drafts(&mut state, draft_notes, Vec::new());

    assert_eq!(state.submission.load, Some(Load::Ready));
}
