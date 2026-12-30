use std::path::{Path, PathBuf};
use std::sync::Arc;

use rever_model::{
    Account, Anchor, BrowserDraft, Commit, DiffRefs, Draft, DraftId, DraftInput, Effect, FileDiff,
    FileKind, FileStatus, Forge, ForgeCall, ForgeReply, ForgeWrite, GitJob, GitOutput, JobId,
    LineRef, LineSide, Load, MrInfo, MrState, Msg, Note, Outcome, PostCall, PostReply, PostState,
    Pushes, Remote, Repo, Review, SavedReview, Settings, Source, Spot, State, Submission,
    SubmitInput, Target, Thread, ThreadList, ThreadSource, UiMsg, Verdict, arrivals, update,
};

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
            url: "https://gitlab.com/acme/api.git".into(),
        }]
        .into(),
        branches: Arc::from([]),
    };
    update(state, Msg::Git(job_id, Ok(GitOutput::Repo(Arc::new(repo)))));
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

fn refs() -> DiffRefs {
    DiffRefs {
        base_sha: "b".repeat(40).into(),
        start_sha: "s".repeat(40).into(),
        head_sha: "h".repeat(40).into(),
    }
}

fn older() -> DiffRefs {
    DiffRefs {
        head_sha: "o".repeat(40).into(),
        ..refs()
    }
}

fn v2() -> DiffRefs {
    DiffRefs {
        head_sha: "n".repeat(40).into(),
        ..refs()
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

fn thread_id(digit: &str) -> Arc<str> {
    digit.repeat(40).into()
}

fn line_ref(line: u32) -> LineRef {
    LineRef {
        side: LineSide::New,
        line,
    }
}

fn on_line(path: &str, line: u32) -> Anchor {
    Anchor::Line {
        path: path.into(),
        start: line_ref(line),
        end: line_ref(line),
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

fn thread(digit: &str, spot: Spot, resolved: Option<bool>, notes: Vec<Note>) -> Arc<Thread> {
    Arc::new(Thread {
        thread_id: thread_id(digit),
        source: ThreadSource::Discussion,
        spot,
        resolved,
        can_resolve: resolved.is_some(),
        notes,
    })
}

fn new_thread(note_id: u64, spot: Spot, body: &str) -> Arc<Thread> {
    Arc::new(Thread {
        thread_id: format!("{note_id:040x}").into(),
        source: ThreadSource::Discussion,
        spot,
        resolved: Some(false),
        can_resolve: true,
        notes: vec![note(note_id, 7, body)],
    })
}

fn fixture_threads() -> Vec<Arc<Thread>> {
    let file = Anchor::File {
        path: "src/log.rs".into(),
    };
    vec![
        thread(
            "1",
            Spot::General,
            Some(false),
            vec![
                note(1126, 12, "Does this also fix the 401 spikes?"),
                note(1129, 9, "Yes. The new test reproduces it."),
            ],
        ),
        thread(
            "3",
            Spot::Diff(on_line("src/token.rs", 2)),
            Some(false),
            vec![
                note(1130, 7, "Should this retry more than once?"),
                note(1131, 9, "Once is enough for now."),
            ],
        ),
        thread(
            "4",
            Spot::Diff(on_line("src/log.rs", 1)),
            Some(true),
            vec![note(1132, 11, "Log the tenant too?")],
        ),
        thread(
            "5",
            Spot::Outdated(on_line("src/token.rs", 31)),
            Some(false),
            vec![
                note(1133, 7, "This returns true one second early."),
                note(1134, 9, "Fixed by comparing Instants."),
            ],
        ),
        thread(
            "6",
            Spot::General,
            None,
            vec![note(1135, 12, "Ask security before the merge.")],
        ),
        thread(
            "7",
            Spot::Diff(file),
            Some(false),
            vec![note(1136, 9, "New module.")],
        ),
    ]
}

fn list_of(threads: Vec<Arc<Thread>>) -> ThreadList {
    ThreadList {
        me: Some(7),
        threads: threads.into(),
    }
}

fn list() -> ThreadList {
    list_of(fixture_threads())
}

fn list_with_threads(extra: Vec<Arc<Thread>>) -> ThreadList {
    let mut threads = fixture_threads();
    threads.extend(extra);
    list_of(threads)
}

fn file(path: &str) -> Arc<FileDiff> {
    Arc::new(FileDiff {
        old_path: path.into(),
        new_path: path.into(),
        status: FileStatus::Modified,
        old_mode: 0o100644,
        new_mode: 0o100644,
        kind: FileKind::Text,
        added: 1,
        removed: 0,
        patch: format!("diff --git a/{path} b/{path}\n").into(),
        generated: false,
        full_context: true,
        blob: "b1".into(),
    })
}

fn opening() -> (State, JobId, JobId) {
    let mut state = State::default();
    settings(&mut state, &["https://gitlab.com"]);
    open_repo(&mut state);
    let (job_id, threads_id) = open_again(&mut state);
    (state, job_id, threads_id)
}

fn open_again(state: &mut State) -> (JobId, JobId) {
    let project_id = state.projects[0].project_id;
    let effects = ui(state, UiMsg::OpenMr(project_id, "!482".into()));
    let job_id = forge_calls(&effects).first().expect("an OpenMr call").0;
    let effects = update(
        state,
        Msg::Forge(
            job_id,
            Ok(ForgeReply::Opened(refs(), info(), Pushes::Unread)),
        ),
    );
    let threads_id = forge_calls(&effects).first().expect("a Threads call").0;
    (job_id, threads_id)
}

fn diff_arrives(state: &mut State, job_id: JobId) {
    update(
        state,
        Msg::Git(
            job_id,
            Ok(GitOutput::Review {
                files: Arc::from([file("src/log.rs"), file("src/token.rs")]),
                commits: Some(Arc::from([
                    Commit {
                        sha: "h".repeat(40).into(),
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
}

fn threads_arrive(state: &mut State, job_id: JobId, found: ThreadList) -> Vec<Effect> {
    update(state, Msg::Forge(job_id, Ok(ForgeReply::Threads(found))))
}

fn drafts_read(state: &mut State, on_disk: &[Draft]) -> Vec<Effect> {
    let review_id = review(state).review_id;
    let saved = SavedReview {
        drafts: on_disk.into(),
        ..SavedReview::default()
    };
    update(state, Msg::ReviewState(review_id, saved))
}

fn kept(on_disk: &[Draft]) -> State {
    let (mut state, job_id, threads_id) = opening();
    diff_arrives(&mut state, job_id);
    threads_arrive(&mut state, threads_id, list());
    drafts_read(&mut state, on_disk);
    state
}

fn stored(anchor: Anchor, body: &str, sent: Option<u64>) -> Draft {
    Draft {
        draft_id: DraftId::default(),
        anchor,
        quote: "".into(),
        body: body.into(),
        sent,
        at: None,
        outdated: false,
    }
}

fn three_drafts() -> Vec<Draft> {
    vec![
        stored(on_line("src/token.rs", 2), "Why?", None),
        stored(
            Anchor::Reply {
                thread_id: thread_id("4"),
            },
            "Later",
            None,
        ),
        stored(
            Anchor::Edit {
                thread_id: thread_id("3"),
                note_id: 1130,
            },
            "Better",
            None,
        ),
    ]
}

fn browser(body: &str) -> BrowserDraft {
    BrowserDraft {
        draft_note_id: 501,
        anchor: Anchor::General,
        body: body.into(),
        at: None,
    }
}

fn input(anchor: Anchor, body: &str) -> DraftInput {
    DraftInput {
        draft_id: None,
        anchor,
        quote: "".into(),
        body: body.into(),
        at: None,
    }
}

fn edit_input(draft: &Draft, body: &str) -> DraftInput {
    DraftInput {
        draft_id: Some(draft.draft_id),
        ..input(draft.anchor.clone(), body)
    }
}

fn post_now(state: &mut State, anchor: Anchor, body: &str) -> Vec<Effect> {
    let review_id = review(state).review_id;
    ui(state, UiMsg::PostNow(review_id, input(anchor, body)))
}

fn press(state: &mut State, draft: &Draft) -> Vec<Effect> {
    let review_id = review(state).review_id;
    ui(
        state,
        UiMsg::PostNow(review_id, edit_input(draft, &draft.body)),
    )
}

fn the_post(effects: &[Effect]) -> (JobId, PostCall, Vec<Draft>) {
    let posts: Vec<_> = effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Post(job_id, call, saved) => Some((*job_id, call.clone(), saved.to_vec())),
            _ => None,
        })
        .collect();
    assert_eq!(posts.len(), 1, "{effects:?}");
    posts.into_iter().next().expect("one post")
}

fn no_post(effects: &[Effect]) -> bool {
    !effects
        .iter()
        .any(|effect| matches!(effect, Effect::Post(..)))
}

fn posted(
    state: &mut State,
    job_id: JobId,
    outcome: Outcome,
    threads: Option<Result<ThreadList, String>>,
) -> Vec<Effect> {
    update(state, Msg::Posted(job_id, PostReply { outcome, threads }))
}

fn saves(state: &State, saved: &[Draft]) -> Effect {
    Effect::SaveDrafts(
        Path::new("/r").into(),
        review(state).history.clone(),
        saved.into(),
    )
}

fn post_states(state: &State) -> Vec<&PostState> {
    state.posts.values().map(|post| &post.state).collect()
}

fn notices(state: &State) -> Vec<String> {
    state
        .notices
        .iter()
        .map(|notice| notice.text.to_string())
        .collect()
}

fn drafts(state: &State) -> Vec<Draft> {
    review(state).drafts.to_vec()
}

fn marks(state: &State) -> Vec<Option<u64>> {
    drafts(state).iter().map(|draft| draft.sent).collect()
}

fn all_ids(state: &State) -> Vec<DraftId> {
    drafts(state).iter().map(|draft| draft.draft_id).collect()
}

fn submit(
    state: &mut State,
    draft_ids: Vec<DraftId>,
    browser_ids: Vec<u64>,
    summary: &str,
) -> Vec<Effect> {
    submit_as(state, draft_ids, browser_ids, summary, Verdict::Comment)
}

fn submit_as(
    state: &mut State,
    draft_ids: Vec<DraftId>,
    browser_ids: Vec<u64>,
    summary: &str,
    verdict: Verdict,
) -> Vec<Effect> {
    let review_id = review(state).review_id;
    ui(
        state,
        UiMsg::Submit(
            review_id,
            SubmitInput {
                draft_ids,
                browser: browser_ids,
                summary: summary.into(),
                verdict,
            },
        ),
    )
}

fn check_jobs(effects: &[Effect]) -> (JobId, JobId) {
    let calls = forge_calls(effects);
    let draft_notes = calls
        .iter()
        .find(|(_, call)| matches!(call, ForgeCall::DraftNotes { .. }))
        .expect("a DraftNotes call")
        .0;
    let threads = calls
        .iter()
        .find(|(_, call)| matches!(call, ForgeCall::Threads { .. }))
        .expect("a Threads call")
        .0;
    (draft_notes, threads)
}

fn check(state: &mut State) -> (JobId, JobId) {
    let review_id = review(state).review_id;
    let effects = ui(state, UiMsg::CheckSubmit(review_id));
    check_jobs(&effects)
}

fn checked(state: &mut State, browser_drafts: &[BrowserDraft]) {
    checked_with(state, browser_drafts, &[Verdict::Comment]);
}

fn checked_with(state: &mut State, browser_drafts: &[BrowserDraft], verdicts: &[Verdict]) {
    let (draft_notes, threads) = check(state);
    update(
        state,
        Msg::Forge(
            draft_notes,
            Ok(ForgeReply::DraftNotes {
                browser: browser_drafts.into(),
                lost: Arc::from([]),
                verdicts: verdicts.into(),
                posted: Arc::from([]),
            }),
        ),
    );
    threads_arrive(state, threads, list());
}

fn pending_threads(state: &State) -> JobId {
    match review(state).threads.load {
        Load::Loading { job_id } => job_id,
        _ => panic!("the threads are not loading"),
    }
}

fn move_jobs(effects: &[Effect]) -> Vec<(JobId, DiffRefs, Vec<Draft>)> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Git(
                job_id,
                GitJob::MoveDrafts {
                    repo,
                    to,
                    drafts: moved,
                },
            ) => {
                assert_eq!(&**repo, Path::new("/r"));
                Some((*job_id, to.clone(), moved.to_vec()))
            }
            _ => None,
        })
        .collect()
}

fn moves_name(effects: &[Effect], draft_id: DraftId) -> bool {
    move_jobs(effects)
        .iter()
        .any(|(_, _, moved)| moved.iter().any(|draft| draft.draft_id == draft_id))
}

fn outdated_nit() -> Draft {
    Draft {
        outdated: true,
        at: Some(older()),
        ..stored(on_line("src/token.rs", 2), "nit", Some(1130))
    }
}

fn nits() -> [Draft; 2] {
    [
        outdated_nit(),
        stored(on_line("src/log.rs", 1), "nit", None),
    ]
}

fn pair_state(on_disk: &[Draft], browser_drafts: &[BrowserDraft]) -> State {
    let mut state = kept(on_disk);
    checked(&mut state, browser_drafts);
    state
}

// AC 1
// GIVEN the loaded !482 and a draft "Why?" on src/token.rs new 2
// WHEN CheckSubmit
// THEN the forge calls are one ForgeCall::DraftNotes { number: 482, .. } with the review's drafts and one ForgeCall::Threads
// AND submission.load is Some(Load::Loading { .. })
// WHEN the DraftNotes call is answered with browser one draft 501 and lost empty
// THEN load == Some(Load::Ready) and browser holds it
// WHEN it is answered with Err("x")
// THEN load is Some(Load::Failed("x")) and there is no notice
#[test]
fn checking_asks_gitlab_for_the_browser_drafts() {
    let mut state = kept(&[stored(on_line("src/token.rs", 2), "Why?", None)]);
    let review_id = review(&state).review_id;

    let effects = ui(&mut state, UiMsg::CheckSubmit(review_id));

    let calls = forge_calls(&effects);
    assert_eq!(calls.len(), 2, "{effects:?}");
    let (draft_notes_id, sent) = calls
        .iter()
        .find_map(|(job_id, call)| match call {
            ForgeCall::DraftNotes {
                number: 482,
                drafts: sent,
                ..
            } => Some((*job_id, sent.clone())),
            _ => None,
        })
        .expect("a DraftNotes call");
    assert_eq!(*sent, *drafts(&state));
    assert!(
        calls
            .iter()
            .any(|(_, call)| matches!(call, ForgeCall::Threads { .. }))
    );
    assert!(matches!(state.submission.load, Some(Load::Loading { .. })));

    update(
        &mut state,
        Msg::Forge(
            draft_notes_id,
            Ok(ForgeReply::DraftNotes {
                browser: Arc::from([browser("From the browser")]),
                lost: Arc::from([]),
                verdicts: Arc::from([Verdict::Comment]),
                posted: Arc::from([]),
            }),
        ),
    );
    assert_eq!(state.submission.load, Some(Load::Ready));
    assert_eq!(*state.submission.browser, [browser("From the browser")]);

    let mut state = kept(&[]);
    let (draft_notes_id, _) = check(&mut state);
    update(&mut state, Msg::Forge(draft_notes_id, Err("x".into())));
    assert_eq!(state.submission.load, Some(Load::Failed("x".into())));
    assert!(notices(&state).is_empty());
}

// AC 2
// GIVEN checked, the browser draft 501, drafts "Why?" on src/token.rs new 2, "Later" as a reply to 4…, "Better" as Anchor::Edit
// WHEN Submit names all three, browser [501], summary " LGTM \n"
// THEN the only effect is one Effect::Post
// AND the write has the bodies ["LGTM", "Why?", "Later"], browser with the one entry, resolved [false, false, true]
// AND each of them has sent: Some(1136)
// AND the saved drafts are ["Why?", "Later", "Better", "LGTM"], "Better" without a mark
// AND review.message.text is ""
// AND submission.job_id is the job of the post
#[test]
fn submit_posts_one_review() {
    let mut state = kept(&three_drafts());
    checked(&mut state, &[browser("From the browser")]);
    let review_id = review(&state).review_id;
    ui(&mut state, UiMsg::SetMessage(review_id, " LGTM \n".into()));
    let ids = all_ids(&state);

    let effects = submit(&mut state, ids, vec![501], " LGTM \n");

    assert_eq!(effects.len(), 1, "{effects:?}");
    let (job_id, call, posted_drafts) = the_post(&effects);
    let ForgeWrite::Submit {
        drafts: review_drafts,
        browser: write_browser,
        ..
    } = call.write
    else {
        panic!("not a submit");
    };
    assert_eq!(
        review_drafts
            .iter()
            .map(|item| &*item.draft.body)
            .collect::<Vec<_>>(),
        ["LGTM", "Why?", "Later"]
    );
    assert_eq!(
        review_drafts
            .iter()
            .map(|item| item.resolved)
            .collect::<Vec<_>>(),
        [false, false, true]
    );
    assert!(
        review_drafts
            .iter()
            .all(|item| item.draft.sent == Some(1136))
    );
    assert_eq!(*write_browser, [browser("From the browser")]);

    let saved = drafts(&state);
    assert_eq!(
        saved.iter().map(|draft| &*draft.body).collect::<Vec<_>>(),
        ["Why?", "Later", "Better", "LGTM"]
    );
    assert_eq!(marks(&state), [Some(1136), Some(1136), None, Some(1136)]);
    assert_eq!(posted_drafts, saved);
    assert!(review(&state).message.text.is_empty());
    assert_eq!(state.submission.job_id, Some(job_id));
}

// AC 3
// GIVEN checked, the browser draft 501, and the drafts of AC 2
// WHEN Submit comes before the check, while the threads load, with a commit unchecked, twice in a row, or with nothing at all
// THEN there is no Effect::Post, no draft changed, and job_id as before
// WHEN CheckSubmit comes while a submit runs
// THEN there is no effect at all
#[test]
fn submit_waits_for_a_complete_check() {
    let fresh = || {
        let state = kept(&three_drafts());
        let ids = all_ids(&state);
        let before = drafts(&state);
        (state, ids, before)
    };

    let (mut state, ids, before) = fresh();
    let effects = submit(&mut state, ids, vec![501], "LGTM");
    assert!(no_post(&effects), "{effects:?}");
    assert_eq!(drafts(&state), before);
    assert_eq!(state.submission.job_id, None);

    let (mut state, ids, before) = fresh();
    let (draft_notes_id, _) = check(&mut state);
    update(
        &mut state,
        Msg::Forge(
            draft_notes_id,
            Ok(ForgeReply::DraftNotes {
                browser: Arc::from([browser("From the browser")]),
                lost: Arc::from([]),
                verdicts: Arc::from([Verdict::Comment]),
                posted: Arc::from([]),
            }),
        ),
    );
    let effects = submit(&mut state, ids, vec![501], "LGTM");
    assert!(no_post(&effects), "{effects:?}");
    assert_eq!(drafts(&state), before);
    assert_eq!(state.submission.job_id, None);

    let (mut state, ids, before) = fresh();
    checked(&mut state, &[browser("From the browser")]);
    let review_id = review(&state).review_id;
    ui(
        &mut state,
        UiMsg::CheckCommit(review_id, "h".repeat(40).into(), false),
    );
    let effects = submit(&mut state, ids, vec![501], "LGTM");
    assert!(no_post(&effects), "{effects:?}");
    assert_eq!(drafts(&state), before);
    assert_eq!(state.submission.job_id, None);

    let (mut state, _, before) = fresh();
    checked(&mut state, &[]);
    let effects = submit(&mut state, vec![], vec![], " \n");
    assert!(no_post(&effects), "{effects:?}");
    assert_eq!(drafts(&state), before);
    assert_eq!(state.submission.job_id, None);

    let (mut state, ids, _) = fresh();
    checked(&mut state, &[browser("From the browser")]);
    let (job_id, ..) = the_post(&submit(&mut state, ids.clone(), vec![501], "LGTM"));
    let sent = drafts(&state);
    let effects = submit(&mut state, ids, vec![501], "LGTM");
    assert!(no_post(&effects), "{effects:?}");
    assert_eq!(drafts(&state), sent);
    assert_eq!(state.submission.job_id, Some(job_id));
    let review_id = review(&state).review_id;
    let effects = ui(&mut state, UiMsg::CheckSubmit(review_id));
    assert!(effects.is_empty(), "{effects:?}");
}

// AC 3a
// GIVEN a submit of "Why?" on its way, the review left and opened again
// WHEN CheckSubmit comes, and then the submit ends with Refused("x"), or with Done(None)
// THEN the check does nothing, and the end asks for the draft notes
#[test]
fn a_submit_that_ends_after_a_return_checks_again() {
    for outcome in [Outcome::Refused("x".into()), Outcome::Done(None)] {
        let mut state = kept(&[stored(on_line("src/token.rs", 2), "Why?", None)]);
        checked(&mut state, &[]);
        let ids = all_ids(&state);
        let (job_id, ..) = the_post(&submit(&mut state, ids, vec![], ""));
        let on_disk = drafts(&state);
        let project_id = review(&state).project_id;
        ui(
            &mut state,
            UiMsg::OpenReview(project_id, Target::WorkingTree),
        );
        let (load_id, threads_id) = open_again(&mut state);
        diff_arrives(&mut state, load_id);
        threads_arrive(&mut state, threads_id, list());
        drafts_read(&mut state, &on_disk);
        let review_id = review(&state).review_id;
        assert_eq!(ui(&mut state, UiMsg::CheckSubmit(review_id)), []);
        assert_eq!(state.submission.load, None);

        let effects = posted(&mut state, job_id, outcome, None);

        check_jobs(&effects);
        assert!(matches!(state.submission.load, Some(Load::Loading { .. })));
    }
}

// AC 3b
// GIVEN checked, and "Why?" on its way by PostNow
// WHEN Submit names it and "And here?"
// THEN the submit carries "And here?" alone
#[test]
fn a_comment_on_its_way_does_not_go_twice() {
    let mut state = kept(&[
        stored(on_line("src/token.rs", 2), "Why?", None),
        stored(Anchor::General, "And here?", None),
    ]);
    checked(&mut state, &[]);
    let ids = all_ids(&state);
    let first = drafts(&state)[0].clone();
    the_post(&press(&mut state, &first));

    let (_, call, _) = the_post(&submit(&mut state, ids, vec![], ""));

    let ForgeWrite::Submit { drafts, .. } = &call.write else {
        panic!("a submit: {call:?}");
    };
    let bodies: Vec<_> = drafts.iter().map(|sent| &*sent.draft.body).collect();
    assert_eq!(bodies, ["And here?"]);
}

// AC 3c
// GIVEN a commit unchecked, and the check done after that
// WHEN Submit
// THEN there is no Effect::Post
#[test]
fn a_part_of_the_commits_is_not_submitted() {
    let mut state = kept(&[stored(Anchor::General, "Why?", None)]);
    let on_disk = drafts(&state);
    let review_id = review(&state).review_id;
    let effects = ui(
        &mut state,
        UiMsg::CheckCommit(review_id, "h".repeat(40).into(), false),
    );
    let job_id = effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Git(job_id, _) => Some(*job_id),
            _ => None,
        })
        .expect("a git job");
    diff_arrives(&mut state, job_id);
    drafts_read(&mut state, &on_disk);
    checked(&mut state, &[]);
    assert_eq!(state.submission.load, Some(Load::Ready));
    let ids = all_ids(&state);

    let effects = submit(&mut state, ids, vec![], "");

    assert!(no_post(&effects), "{effects:?}");
}

// AC 4
// GIVEN a submit of "Why?" on its way
// WHEN PostNow of the same, a list with that note, or a push arrives
// THEN no second post, the draft stays, MoveDrafts doesn't name it
// WHEN it then ends with Refused("x")
// THEN after the push one GitJob::MoveDrafts names it, without a push there is none
#[test]
fn a_draft_on_its_way_is_not_posted_or_moved() {
    let submitting = || {
        let mut state = kept(&[Draft {
            at: Some(refs()),
            ..stored(on_line("src/token.rs", 2), "Why?", None)
        }]);
        checked(&mut state, &[]);
        let draft = drafts(&state)[0].clone();
        let (job_id, ..) = the_post(&submit(&mut state, vec![draft.draft_id], vec![], ""));
        (state, job_id, draft)
    };

    let (mut state, job_id, draft) = submitting();
    let effects = press(&mut state, &draft);
    assert!(no_post(&effects), "{effects:?}");
    assert_eq!(drafts(&state).len(), 1);
    assert!(!moves_name(&effects, draft.draft_id));
    let effects = posted(&mut state, job_id, Outcome::Refused("x".into()), None);
    assert!(move_jobs(&effects).is_empty(), "{effects:?}");

    let (mut state, job_id, draft) = submitting();
    let review_id = review(&state).review_id;
    let effects = ui(&mut state, UiMsg::LoadThreads(review_id));
    let load_id = forge_calls(&effects).first().expect("a Threads call").0;
    let found = list_with_threads(vec![new_thread(
        2000,
        Spot::Diff(on_line("src/token.rs", 2)),
        "Why?",
    )]);
    let effects = threads_arrive(&mut state, load_id, found);
    assert!(no_post(&effects), "{effects:?}");
    assert_eq!(drafts(&state).len(), 1);
    assert!(!moves_name(&effects, draft.draft_id));
    let effects = posted(&mut state, job_id, Outcome::Refused("x".into()), None);
    assert!(move_jobs(&effects).is_empty(), "{effects:?}");

    let (mut state, job_id, draft) = submitting();
    let project_id = review(&state).project_id;
    let effects = ui(&mut state, UiMsg::OpenMr(project_id, "!482".into()));
    let open_id = forge_calls(&effects).first().expect("an OpenMr call").0;
    let effects = update(
        &mut state,
        Msg::Forge(
            open_id,
            Ok(ForgeReply::Opened(v2(), info(), Pushes::Unread)),
        ),
    );
    assert!(no_post(&effects), "{effects:?}");
    assert_eq!(drafts(&state).len(), 1);
    assert!(!moves_name(&effects, draft.draft_id));
    let effects = posted(&mut state, job_id, Outcome::Refused("x".into()), None);
    assert_eq!(move_jobs(&effects).len(), 1, "{effects:?}");
    assert!(moves_name(&effects, draft.draft_id));
}

// AC 5
// GIVEN a submit of two drafts and the browser draft of 1
// WHEN Done(None) with a list
// THEN no drafts, submission.browser is empty, posts is empty, one SaveDrafts with none, no notice, no problem
#[test]
fn done_clears_the_drafts_and_the_browser() {
    let mut state = kept(&[
        stored(on_line("src/token.rs", 2), "Why?", None),
        stored(Anchor::General, "And here?", None),
    ]);
    checked(&mut state, &[browser("From the browser")]);
    let ids = all_ids(&state);
    let (job_id, ..) = the_post(&submit(&mut state, ids, vec![501], ""));

    let effects = posted(&mut state, job_id, Outcome::Done(None), Some(Ok(list())));

    assert!(drafts(&state).is_empty());
    assert!(state.submission.browser.is_empty());
    assert!(state.posts.is_empty());
    assert_eq!(
        effects
            .iter()
            .filter(|effect| matches!(effect, Effect::SaveDrafts(..)))
            .count(),
        1,
        "{effects:?}"
    );
    assert!(effects.contains(&saves(&state, &[])), "{effects:?}");
    assert!(notices(&state).is_empty());
    assert_eq!(state.submission.problem, None);
}

// AC 6
// GIVEN a submit of "Why?" and "And here?"
// WHEN Unknown("x") with a list that has only the note of "Why?"
// THEN "And here?" stays with sent: Some(1136), submission.problem == Some("x"), the notice is "x", posts is empty, and the effects ask for the draft notes again
#[test]
fn unknown_keeps_what_the_list_lacks() {
    let mut state = kept(&[
        stored(on_line("src/token.rs", 2), "Why?", None),
        stored(Anchor::General, "And here?", None),
    ]);
    checked(&mut state, &[]);
    let ids = all_ids(&state);
    let (job_id, ..) = the_post(&submit(&mut state, ids, vec![], ""));
    let found = list_with_threads(vec![new_thread(
        2000,
        Spot::Diff(on_line("src/token.rs", 2)),
        "Why?",
    )]);

    let effects = posted(
        &mut state,
        job_id,
        Outcome::Unknown("x".into()),
        Some(Ok(found)),
    );

    let left = drafts(&state);
    assert_eq!(left.len(), 1);
    assert_eq!((&*left[0].body, left[0].sent), ("And here?", Some(1136)));
    assert_eq!(state.submission.problem, Some("x".into()));
    assert_eq!(notices(&state), ["x"]);
    assert!(state.posts.is_empty());
    assert!(
        forge_calls(&effects)
            .iter()
            .any(|(_, call)| matches!(call, ForgeCall::DraftNotes { .. })),
        "{effects:?}"
    );
}

// AC 7
// GIVEN a submit of "Why?" and "And here?"
// WHEN Refused("x")
// THEN the drafts keep sent: Some(1136), load is still Some(Load::Ready), and there is no Effect::Forge
// WHEN then a list has their notes
// THEN they are gone
// GIVEN the refusal
// WHEN Submit comes again
// THEN problem is None
// WHEN that is Done(None)
// THEN it still is
#[test]
fn refused_keeps_the_drafts_and_the_mark() {
    let submitted = || {
        let mut state = kept(&[
            stored(on_line("src/token.rs", 2), "Why?", None),
            stored(Anchor::General, "And here?", None),
        ]);
        checked(&mut state, &[]);
        let ids = all_ids(&state);
        (state, ids)
    };

    let (mut state, ids) = submitted();
    let (job_id, ..) = the_post(&submit(&mut state, ids, vec![], ""));

    let effects = posted(&mut state, job_id, Outcome::Refused("x".into()), None);

    assert_eq!(marks(&state), [Some(1136), Some(1136)]);
    assert_eq!(state.submission.load, Some(Load::Ready));
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::Forge(..))),
        "{effects:?}"
    );
    let review_id = review(&state).review_id;
    let effects = ui(&mut state, UiMsg::LoadThreads(review_id));
    let load_id = forge_calls(&effects).first().expect("a Threads call").0;
    threads_arrive(
        &mut state,
        load_id,
        list_with_threads(vec![
            new_thread(2000, Spot::Diff(on_line("src/token.rs", 2)), "Why?"),
            new_thread(2001, Spot::General, "And here?"),
        ]),
    );
    assert!(drafts(&state).is_empty());

    let (mut state, ids) = submitted();
    let (job_id, ..) = the_post(&submit(&mut state, ids.clone(), vec![], ""));
    posted(&mut state, job_id, Outcome::Refused("x".into()), None);
    assert_eq!(state.submission.problem, Some("x".into()));

    let effects = submit(&mut state, ids, vec![], "");
    assert_eq!(state.submission.problem, None);
    let (job_id, ..) = the_post(&effects);
    posted(&mut state, job_id, Outcome::Done(None), Some(Ok(list())));
    assert_eq!(state.submission.problem, None);
}

// AC 8
// GIVEN a submit
// WHEN Moved
// THEN one ForgeCall::Refresh { fetch: true, .. }, no ForgeCall::Threads, and problem and notice are "!482 has new commits and nothing was posted: check your comments, then submit again"
// WHEN Changed
// THEN they are "Your drafts on gitlab.com have changed and nothing was posted: check the list, then submit again"
// AND both lists are asked for
#[test]
fn moved_and_changed_say_what_happened() {
    let submitted = || {
        let mut state = kept(&[stored(on_line("src/token.rs", 2), "Why?", None)]);
        checked(&mut state, &[]);
        let ids = all_ids(&state);
        let (job_id, ..) = the_post(&submit(&mut state, ids, vec![], ""));
        (state, job_id)
    };

    let (mut state, job_id) = submitted();
    let effects = posted(&mut state, job_id, Outcome::Moved, None);
    let calls = forge_calls(&effects);
    assert_eq!(
        calls
            .iter()
            .filter(|(_, call)| matches!(call, ForgeCall::Refresh { fetch: true, .. }))
            .count(),
        1,
        "{effects:?}"
    );
    assert!(
        !calls
            .iter()
            .any(|(_, call)| matches!(call, ForgeCall::Threads { .. })),
        "{effects:?}"
    );
    assert_eq!(
        state.submission.problem,
        Some(
            "!482 has new commits and nothing was posted: check your comments, then submit again"
                .into()
        )
    );
    assert_eq!(
        notices(&state),
        ["!482 has new commits and nothing was posted: check your comments, then submit again"]
    );

    let (mut state, job_id) = submitted();
    let effects = posted(&mut state, job_id, Outcome::Changed, None);
    let calls = forge_calls(&effects);
    assert!(
        calls
            .iter()
            .any(|(_, call)| matches!(call, ForgeCall::DraftNotes { .. })),
        "{effects:?}"
    );
    assert!(
        calls
            .iter()
            .any(|(_, call)| matches!(call, ForgeCall::Threads { .. })),
        "{effects:?}"
    );
    assert_eq!(
        state.submission.problem,
        Some("Your drafts on gitlab.com have changed and nothing was posted: check the list, then submit again".into())
    );
    assert_eq!(
        notices(&state),
        [
            "Your drafts on gitlab.com have changed and nothing was posted: check the list, then submit again"
        ]
    );
}

// AC 9
// GIVEN a submit of two drafts, then the uncommitted changes opened
// WHEN Done(None)
// THEN two Effect::ForgetDraft
// WHEN Unknown("x")
// THEN the notice "!482: x" and submission == Submission::default()
// WHEN Moved
// THEN the notice is the text of 8, without "!482: " before it
// WHEN Missing(1, <"From the browser">)
// THEN one Effect::KeepDraft with that text
#[test]
fn a_left_submit_is_forgotten() {
    let left = || {
        let mut state = kept(&[
            stored(on_line("src/token.rs", 2), "Why?", None),
            stored(Anchor::General, "And here?", None),
        ]);
        checked(&mut state, &[]);
        let ids = all_ids(&state);
        let (job_id, ..) = the_post(&submit(&mut state, ids, vec![], ""));
        let project_id = review(&state).project_id;
        ui(
            &mut state,
            UiMsg::OpenReview(project_id, Target::WorkingTree),
        );
        (state, job_id)
    };

    let (mut state, job_id) = left();
    let effects = posted(&mut state, job_id, Outcome::Done(None), Some(Ok(list())));
    assert_eq!(
        effects
            .iter()
            .filter(|effect| matches!(effect, Effect::ForgetDraft(..)))
            .count(),
        2,
        "{effects:?}"
    );

    let (mut state, job_id) = left();
    posted(
        &mut state,
        job_id,
        Outcome::Unknown("x".into()),
        Some(Ok(list())),
    );
    assert_eq!(notices(&state), ["!482: x"]);
    assert_eq!(state.submission, Submission::default());

    let (mut state, job_id) = left();
    posted(&mut state, job_id, Outcome::Moved, None);
    assert_eq!(
        notices(&state),
        ["!482 has new commits and nothing was posted: check your comments, then submit again"]
    );

    let (mut state, job_id) = left();
    let effects = posted(
        &mut state,
        job_id,
        Outcome::Missing(1, Arc::from([browser("From the browser")])),
        Some(Ok(list())),
    );
    let keeps = effects
        .iter()
        .filter(|effect| {
            matches!(effect, Effect::KeepDraft(_, _, draft) if &*draft.body == "From the browser")
        })
        .count();
    assert_eq!(keeps, 1, "{effects:?}");
}

// AC 10
// GIVEN an outdated draft "Here" for src/token.rs new 2 and a current one "Here" on src/log.rs new 1, stored in this order, both with sent: Some(1136)
// WHEN the list has "Here" by me on src/log.rs new 1 only
// THEN the outdated one stays
// WHEN it also has one on src/token.rs new 9
// THEN both are gone
#[test]
fn an_outdated_draft_waits_for_its_own_note() {
    let outdated = Draft {
        outdated: true,
        at: Some(older()),
        ..stored(on_line("src/token.rs", 2), "Here", Some(1136))
    };
    let current = stored(on_line("src/log.rs", 1), "Here", Some(1136));
    let (mut state, job_id, threads_id) = opening();
    diff_arrives(&mut state, job_id);
    threads_arrive(
        &mut state,
        threads_id,
        list_with_threads(vec![new_thread(
            2000,
            Spot::Diff(on_line("src/log.rs", 1)),
            "Here",
        )]),
    );
    drafts_read(&mut state, &[outdated, current]);

    let left = drafts(&state);
    assert_eq!(left.len(), 1);
    assert!(left[0].outdated);
    assert_eq!(left[0].anchor, on_line("src/token.rs", 2));

    let review_id = review(&state).review_id;
    let effects = ui(&mut state, UiMsg::LoadThreads(review_id));
    let load_id = forge_calls(&effects).first().expect("a Threads call").0;
    threads_arrive(
        &mut state,
        load_id,
        list_with_threads(vec![
            new_thread(2000, Spot::Diff(on_line("src/log.rs", 1)), "Here"),
            new_thread(2001, Spot::Diff(on_line("src/token.rs", 9)), "Here"),
        ]),
    );
    assert!(drafts(&state).is_empty());
}

// AC 11
// GIVEN !482 with the message "LGTM"
// WHEN SetMessage(id, "LGTM!")
// THEN Effect::SaveMessage(_, Target::Mr { .. }, _)
// WHEN the review state is read again
// THEN review.message.text is "LGTM!"
#[test]
fn the_summary_is_saved_for_the_merge_request() {
    let mut state = kept(&[]);
    let review_id = review(&state).review_id;
    ui(&mut state, UiMsg::SetMessage(review_id, "LGTM".into()));

    let effects = ui(&mut state, UiMsg::SetMessage(review_id, "LGTM!".into()));

    let saved = effects
        .into_iter()
        .find_map(|effect| match effect {
            Effect::SaveMessage(_, Target::Mr { .. }, saved) => Some(saved),
            _ => None,
        })
        .expect("a SaveMessage for the merge request");
    let (mut state, ..) = opening();
    let review_id = review(&state).review_id;
    update(
        &mut state,
        Msg::ReviewState(
            review_id,
            SavedReview {
                message: saved,
                ..SavedReview::default()
            },
        ),
    );
    assert_eq!(&*review(&state).message.text, "LGTM!");
}

// AC 12
// GIVEN a failed submit with a summary
// THEN "LGTM" is a draft on Anchor::General and review.message.text is ""
// WHEN it is submitted again
// THEN it is sent once
#[test]
fn a_failed_summary_becomes_a_draft() {
    let mut state = kept(&[]);
    checked(&mut state, &[]);
    let review_id = review(&state).review_id;
    ui(&mut state, UiMsg::SetMessage(review_id, "LGTM".into()));
    let (job_id, ..) = the_post(&submit(&mut state, vec![], vec![], "LGTM"));
    posted(&mut state, job_id, Outcome::Refused("x".into()), None);

    let left = drafts(&state);
    assert_eq!(left.len(), 1);
    assert_eq!(
        (&left[0].anchor, &*left[0].body),
        (&Anchor::General, "LGTM")
    );
    assert!(review(&state).message.text.is_empty());

    let effects = submit(&mut state, vec![left[0].draft_id], vec![], "");
    let (_, call, _) = the_post(&effects);
    let ForgeWrite::Submit {
        drafts: write_drafts,
        ..
    } = call.write
    else {
        panic!("not a submit");
    };
    assert_eq!(
        write_drafts
            .iter()
            .map(|item| &*item.draft.body)
            .collect::<Vec<_>>(),
        ["LGTM"]
    );
}

// AC 13
// GIVEN a submit of "Why?" and the browser draft of 1
// WHEN Missing(1, <that one>) with a list that has the note of "Why?"
// THEN the drafts are ["From the browser"] with sent: None, saved, and problem and notice are "GitLab didn't take 1 comment: it is still in your list"
// WHEN Missing(2, <none>)
// THEN "GitLab didn't take 2 comments: they are still in your list"
#[test]
fn a_lost_browser_draft_comes_back() {
    let mut state = kept(&[stored(on_line("src/token.rs", 2), "Why?", None)]);
    checked(&mut state, &[browser("From the browser")]);
    let ids = all_ids(&state);
    let (job_id, ..) = the_post(&submit(&mut state, ids, vec![501], ""));
    let found = list_with_threads(vec![new_thread(
        2000,
        Spot::Diff(on_line("src/token.rs", 2)),
        "Why?",
    )]);

    let effects = posted(
        &mut state,
        job_id,
        Outcome::Missing(1, Arc::from([browser("From the browser")])),
        Some(Ok(found)),
    );

    let left = drafts(&state);
    assert_eq!(
        left,
        [Draft {
            draft_id: left[0].draft_id,
            anchor: Anchor::General,
            quote: "".into(),
            body: "From the browser".into(),
            sent: None,
            at: None,
            outdated: false,
        }]
    );
    assert!(effects.contains(&saves(&state, &left)), "{effects:?}");
    assert_eq!(
        state.submission.problem,
        Some("GitLab didn't take 1 comment: it is still in your list".into())
    );
    assert_eq!(
        notices(&state),
        ["GitLab didn't take 1 comment: it is still in your list"]
    );

    let mut state = kept(&[stored(on_line("src/token.rs", 2), "Why?", None)]);
    checked(&mut state, &[browser("From the browser")]);
    let ids = all_ids(&state);
    let (job_id, ..) = the_post(&submit(&mut state, ids, vec![501], ""));
    posted(
        &mut state,
        job_id,
        Outcome::Missing(2, Arc::from([])),
        Some(Ok(list())),
    );
    assert_eq!(
        state.submission.problem,
        Some("GitLab didn't take 2 comments: they are still in your list".into())
    );
    assert_eq!(
        notices(&state),
        ["GitLab didn't take 2 comments: they are still in your list"]
    );
}

// AC 13a
// GIVEN the check running
// WHEN it is answered with an empty browser and lost the browser draft of 1
// THEN the drafts are ["From the browser"] with sent: None, saved, load == Some(Load::Ready), problem and notice the first text of 13
// GIVEN PostNow of "Why?" on its way
// WHEN Missing(1, <"From the browser">) with the unchanged list
// THEN the drafts are ["Why?", "From the browser"], the post is Failed, the notice is the same text
#[test]
fn a_browser_draft_lost_while_checking_comes_back() {
    let mut state = kept(&[]);
    let (draft_notes_id, _) = check(&mut state);

    let effects = update(
        &mut state,
        Msg::Forge(
            draft_notes_id,
            Ok(ForgeReply::DraftNotes {
                browser: Arc::from([]),
                lost: Arc::from([browser("From the browser")]),
                verdicts: Arc::from([Verdict::Comment]),
                posted: Arc::from([]),
            }),
        ),
    );

    let left = drafts(&state);
    assert_eq!(
        left,
        [Draft {
            draft_id: left[0].draft_id,
            anchor: Anchor::General,
            quote: "".into(),
            body: "From the browser".into(),
            sent: None,
            at: None,
            outdated: false,
        }]
    );
    assert!(effects.contains(&saves(&state, &left)), "{effects:?}");
    assert_eq!(state.submission.load, Some(Load::Ready));
    assert_eq!(
        state.submission.problem,
        Some("GitLab didn't take 1 comment: it is still in your list".into())
    );
    assert_eq!(
        notices(&state),
        ["GitLab didn't take 1 comment: it is still in your list"]
    );

    let mut state = kept(&[]);
    let (job_id, ..) = the_post(&post_now(&mut state, on_line("src/token.rs", 2), "Why?"));
    posted(
        &mut state,
        job_id,
        Outcome::Missing(1, Arc::from([browser("From the browser")])),
        Some(Ok(list())),
    );
    assert_eq!(
        drafts(&state)
            .iter()
            .map(|draft| &*draft.body)
            .collect::<Vec<_>>(),
        ["Why?", "From the browser"]
    );
    assert_eq!(post_states(&state), [&PostState::Failed]);
    assert_eq!(
        notices(&state),
        ["GitLab didn't take 1 comment: it is still in your list"]
    );
}

// AC 14
// GIVEN two drafts "nit" on src/token.rs new 2 and src/log.rs new 1, both sent: Some(1136), and a list with one note "nit" by me, 2000, on src/log.rs new 1
// THEN [None, Some(2000)] and taken == [2000]
// WHEN taken holds 2000 before
// THEN [None, None]
#[test]
fn arrivals_take_one_note_per_draft() {
    let pair = [
        stored(on_line("src/token.rs", 2), "nit", Some(1136)),
        stored(on_line("src/log.rs", 1), "nit", Some(1136)),
    ];
    let found = list_with_threads(vec![new_thread(
        2000,
        Spot::Diff(on_line("src/log.rs", 1)),
        "nit",
    )]);

    let mut taken = Vec::new();
    assert_eq!(
        arrivals(Forge::GitLab, &pair, &found, &mut taken),
        [None, Some(2000)]
    );
    assert_eq!(taken, [2000]);

    // E19 AC 124: a note on the last line of a range isn't the note on the range
    let range = Anchor::Line {
        path: "src/log.rs".into(),
        start: LineRef {
            side: LineSide::Old,
            line: 1,
        },
        end: LineRef {
            side: LineSide::New,
            line: 1,
        },
    };
    let ranged = [stored(range, "nit", Some(1136))];
    assert_eq!(
        arrivals(Forge::GitLab, &ranged, &found, &mut Vec::new()),
        [None]
    );

    let mut taken = vec![2000];
    assert_eq!(
        arrivals(Forge::GitLab, &pair, &found, &mut taken),
        [None, None]
    );
}

// AC 14a
// GIVEN the stored draft "Why?" on src/token.rs new 2 with sent: Some(1130)
// WHEN PostNow comes with its id and the same text
// THEN the draft in ForgeWrite::Comment has sent: Some(1130), the saved one sent: Some(1136)
// WHEN Refused("x")
// THEN the draft has sent: Some(1130), saved
// WHEN then a list has its note 2000
// THEN the draft is gone
// GIVEN no account
// WHEN PostNow
// THEN no Effect::Post and sent: Some(1130)
// GIVEN a new comment
// THEN the draft in the write has sent: None, and after Refused the draft has None
// WHEN SaveDraft comes with the id and "Why?"
// THEN sent: Some(1130); with "Why not?" THEN None
#[test]
fn a_press_that_sends_nothing_keeps_the_mark() {
    let stored_why = || stored(on_line("src/token.rs", 2), "Why?", Some(1130));

    let mut state = kept(&[stored_why()]);
    let draft = drafts(&state)[0].clone();
    let (job_id, call, saved) = the_post(&press(&mut state, &draft));
    let ForgeWrite::Comment { draft: written, .. } = &call.write else {
        panic!("not a comment");
    };
    assert_eq!(written.sent, Some(1130));
    assert_eq!(saved[0].sent, Some(1136));

    let effects = posted(&mut state, job_id, Outcome::Refused("x".into()), None);
    assert_eq!(marks(&state), [Some(1130)]);
    assert!(
        effects.contains(&saves(&state, &drafts(&state))),
        "{effects:?}"
    );
    let review_id = review(&state).review_id;
    let effects = ui(&mut state, UiMsg::LoadThreads(review_id));
    let load_id = forge_calls(&effects).first().expect("a Threads call").0;
    threads_arrive(
        &mut state,
        load_id,
        list_with_threads(vec![new_thread(
            2000,
            Spot::Diff(on_line("src/token.rs", 2)),
            "Why?",
        )]),
    );
    assert!(drafts(&state).is_empty());

    let mut state = kept(&[stored_why()]);
    settings(&mut state, &[]);
    let draft = drafts(&state)[0].clone();
    let effects = press(&mut state, &draft);
    assert!(no_post(&effects), "{effects:?}");
    assert_eq!(marks(&state), [Some(1130)]);

    let mut state = kept(&[]);
    let effects = post_now(&mut state, on_line("src/token.rs", 2), "Why?");
    let (job_id, call, _) = the_post(&effects);
    let ForgeWrite::Comment { draft: written, .. } = &call.write else {
        panic!("not a comment");
    };
    assert_eq!(written.sent, None);
    posted(&mut state, job_id, Outcome::Refused("x".into()), None);
    assert_eq!(marks(&state), [None]);

    let mut state = kept(&[stored_why()]);
    let review_id = review(&state).review_id;
    let draft = drafts(&state)[0].clone();
    ui(
        &mut state,
        UiMsg::SaveDraft(review_id, edit_input(&draft, "Why?")),
    );
    assert_eq!(marks(&state), [Some(1130)]);
    ui(
        &mut state,
        UiMsg::SaveDraft(review_id, edit_input(&draft, "Why not?")),
    );
    assert_eq!(marks(&state), [None]);
}

// AC 14b
// GIVEN the stored draft "Why?" on src/token.rs new 2 with sent: Some(1130), outdated: true and an at
// WHEN DeleteDraft, then RestoreDraft with it
// THEN the drafts are that one draft, sent: Some(1130), at and outdated included, and saved
// WHEN a list has its note
// THEN it is gone
// GIVEN the same, and the loaded list already has its note before RestoreDraft comes
// THEN RestoreDraft leaves no draft, and the last SaveDrafts has none
#[test]
fn undo_keeps_the_mark() {
    let lost = Draft {
        outdated: true,
        at: Some(older()),
        ..stored(on_line("src/token.rs", 2), "Why?", Some(1130))
    };
    let found = list_with_threads(vec![new_thread(
        2000,
        Spot::Diff(on_line("src/token.rs", 2)),
        "Why?",
    )]);

    let mut state = kept(std::slice::from_ref(&lost));
    let review_id = review(&state).review_id;
    let draft = drafts(&state)[0].clone();
    ui(&mut state, UiMsg::DeleteDraft(review_id, draft.draft_id));
    let effects = ui(&mut state, UiMsg::RestoreDraft(review_id, draft.clone()));
    let restored = drafts(&state);
    assert_eq!(restored, std::slice::from_ref(&draft));
    assert!(effects.contains(&saves(&state, &restored)), "{effects:?}");
    let effects = ui(&mut state, UiMsg::LoadThreads(review_id));
    let load_id = forge_calls(&effects).first().expect("a Threads call").0;
    threads_arrive(&mut state, load_id, found.clone());
    assert!(drafts(&state).is_empty());

    let mut state = kept(&[lost]);
    let review_id = review(&state).review_id;
    let draft = drafts(&state)[0].clone();
    ui(&mut state, UiMsg::DeleteDraft(review_id, draft.draft_id));
    let effects = ui(&mut state, UiMsg::LoadThreads(review_id));
    let load_id = forge_calls(&effects).first().expect("a Threads call").0;
    threads_arrive(&mut state, load_id, found);
    let effects = ui(&mut state, UiMsg::RestoreDraft(review_id, draft));
    assert!(drafts(&state).is_empty());
    let last = effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::SaveDrafts(_, _, saved) => Some(saved),
            _ => None,
        })
        .next_back()
        .expect("a SaveDrafts");
    assert!(last.is_empty(), "{effects:?}");
}

// AC 14c
// GIVEN !482 with its diff and its drafts read and threads.found == None
// WHEN PostNow of a new "Why?" on src/token.rs new 2
// THEN the saved draft has sent: Some(0), the one in ForgeWrite::Comment sent: None
// WHEN Unknown("x") without a list, and then the threads arrive with the note 2000 "Why?" by 7 on src/token.rs new 2
// THEN no draft is left
// WHEN it is Refused("x") instead, and then the same list
// THEN the draft is there with sent: None
// GIVEN the stored draft "Why?" there with sent: Some(1130), and no list
// WHEN PostNow comes with its id
// THEN sent: Some(1130) in both
#[test]
fn a_comment_before_the_list_has_mark_zero() {
    let found = list_with_threads(vec![new_thread(
        2000,
        Spot::Diff(on_line("src/token.rs", 2)),
        "Why?",
    )]);
    let before_list = |on_disk: &[Draft]| {
        let (mut state, job_id, _) = opening();
        diff_arrives(&mut state, job_id);
        drafts_read(&mut state, on_disk);
        state
    };

    let mut state = before_list(&[]);
    let effects = post_now(&mut state, on_line("src/token.rs", 2), "Why?");
    let (job_id, call, saved) = the_post(&effects);
    assert_eq!(saved[0].sent, Some(0));
    let ForgeWrite::Comment { draft: written, .. } = &call.write else {
        panic!("not a comment");
    };
    assert_eq!(written.sent, None);
    posted(&mut state, job_id, Outcome::Unknown("x".into()), None);
    let threads = pending_threads(&state);
    threads_arrive(&mut state, threads, found.clone());
    assert!(drafts(&state).is_empty());

    let mut state = before_list(&[]);
    let (job_id, ..) = the_post(&post_now(&mut state, on_line("src/token.rs", 2), "Why?"));
    posted(&mut state, job_id, Outcome::Refused("x".into()), None);
    let threads = pending_threads(&state);
    threads_arrive(&mut state, threads, found);
    assert_eq!(marks(&state), [None]);

    let mut state = before_list(&[stored(on_line("src/token.rs", 2), "Why?", Some(1130))]);
    let draft = drafts(&state)[0].clone();
    let (_, call, saved) = the_post(&press(&mut state, &draft));
    let ForgeWrite::Comment { draft: written, .. } = &call.write else {
        panic!("not a comment");
    };
    assert_eq!(written.sent, Some(1130));
    assert_eq!(saved[0].sent, Some(1130));
}

// AC 14d
// GIVEN !482 at its newest version, checked, submission.browser empty, and two stored drafts: "nit" on src/token.rs new 2 with outdated: true, the at of an older version and sent: Some(1130), and "nit" on src/log.rs new 1 without a mark
// In (a) to (d) there is no Effect::Post, posts is empty, the notices are ["Two drafts say the same, and the one on token.rs:2 is outdated: change or delete one of them"], and the marks are still [Some(1130), None] (in (d) [Some(1130)])
// (a) WHEN Submit names both, with the summary "LGTM", THEN also submission.problem is that text, load is still Some(Load::Ready), job_id is None, and there is no third draft
// AND WHEN the second is saved as "nit!" and Submit comes again THEN one Effect::Post, and problem is None
// (b) WHEN PostNow of the first
// (c) WHEN PostNow of the second
// (d) GIVEN only the first draft and the checked browser draft "nit\n/label ~bug" (501, Anchor::General) WHEN Submit names both, and WHEN PostNow of the first
// (e) One Effect::Post each: PostNow of a new "Why?" on src/token.rs new 1 beside the pair; Submit of the two if neither is outdated; Submit of the first draft beside an Anchor::Edit draft "nit"; Submit of an outdated "/close" and the browser draft "/close"
#[test]
fn drafts_with_the_same_text_wait_for_each_other() {
    let text = "Two drafts say the same, and the one on token.rs:2 is outdated: change or delete one of them";

    let mut state = pair_state(&nits(), &[]);
    let review_id = review(&state).review_id;
    let ids = all_ids(&state);
    let effects = submit(&mut state, ids.clone(), vec![], "LGTM");
    assert!(no_post(&effects), "{effects:?}");
    assert_eq!(state.submission.problem, Some(text.into()));
    assert_eq!(state.submission.load, Some(Load::Ready));
    assert_eq!(state.submission.job_id, None);
    assert_eq!(drafts(&state).len(), 2);
    assert_eq!(marks(&state), [Some(1130), None]);
    assert_eq!(notices(&state), [text]);
    assert!(state.posts.is_empty());
    let log = drafts(&state)[1].clone();
    ui(
        &mut state,
        UiMsg::SaveDraft(review_id, edit_input(&log, "nit!")),
    );
    let effects = submit(&mut state, ids, vec![], "LGTM");
    the_post(&effects);
    assert_eq!(state.submission.problem, None);

    let mut state = pair_state(&nits(), &[]);
    let outdated = drafts(&state)[0].clone();
    let effects = press(&mut state, &outdated);
    assert!(no_post(&effects), "{effects:?}");
    assert!(state.posts.is_empty());
    assert_eq!(notices(&state), [text]);
    assert_eq!(marks(&state), [Some(1130), None]);

    let mut state = pair_state(&nits(), &[]);
    let log = drafts(&state)[1].clone();
    let effects = press(&mut state, &log);
    assert!(no_post(&effects), "{effects:?}");
    assert!(state.posts.is_empty());
    assert_eq!(notices(&state), [text]);
    assert_eq!(marks(&state), [Some(1130), None]);

    let mut state = pair_state(&[outdated_nit()], &[browser("nit\n/label ~bug")]);
    let ids = all_ids(&state);
    let effects = submit(&mut state, ids, vec![501], "");
    assert!(no_post(&effects), "{effects:?}");
    assert_eq!(state.submission.problem, Some(text.into()));
    assert!(state.posts.is_empty());
    assert_eq!(notices(&state), [text]);
    assert_eq!(marks(&state), [Some(1130)]);

    let mut state = pair_state(&[outdated_nit()], &[browser("nit\n/label ~bug")]);
    let outdated = drafts(&state)[0].clone();
    let effects = press(&mut state, &outdated);
    assert!(no_post(&effects), "{effects:?}");
    assert!(state.posts.is_empty());
    assert_eq!(notices(&state), [text]);
    assert_eq!(marks(&state), [Some(1130)]);

    let mut state = pair_state(&nits(), &[]);
    let effects = post_now(&mut state, on_line("src/token.rs", 1), "Why?");
    the_post(&effects);

    let mut state = pair_state(
        &[
            stored(on_line("src/token.rs", 2), "nit", None),
            stored(on_line("src/log.rs", 1), "nit", None),
        ],
        &[],
    );
    let ids = all_ids(&state);
    let effects = submit(&mut state, ids, vec![], "");
    the_post(&effects);

    let mut state = pair_state(
        &[
            outdated_nit(),
            stored(
                Anchor::Edit {
                    thread_id: thread_id("3"),
                    note_id: 1130,
                },
                "nit",
                None,
            ),
        ],
        &[],
    );
    let outdated_id = drafts(&state)[0].draft_id;
    let effects = submit(&mut state, vec![outdated_id], vec![], "");
    the_post(&effects);

    let close = Draft {
        outdated: true,
        at: Some(older()),
        ..stored(on_line("src/token.rs", 2), "/close", Some(1130))
    };
    let mut state = pair_state(&[close], &[browser("/close")]);
    let ids = all_ids(&state);
    let effects = submit(&mut state, ids, vec![501], "");
    the_post(&effects);
}

fn submitted_verdict(effects: &[Effect]) -> Verdict {
    let (_, call, _) = the_post(effects);
    let ForgeWrite::Submit { verdict, .. } = call.write else {
        panic!("not a submit");
    };
    verdict
}

// AC 55
// GIVEN checked with Comment and Approve offered, and no draft, browser draft or summary
// WHEN Submit comes with Comment, or with RequestChanges, which isn't offered
// THEN there is no Effect::Post
// WHEN it comes with Approve
// THEN one Effect::Post with no drafts, no browser drafts and verdict Approve
// AND RequestChanges, when offered, starts one too
#[test]
fn a_verdict_alone_starts_a_submit() {
    let mut state = kept(&[]);
    checked_with(&mut state, &[], &[Verdict::Comment, Verdict::Approve]);
    assert_eq!(
        *state.submission.verdicts,
        [Verdict::Comment, Verdict::Approve]
    );

    for verdict in [Verdict::Comment, Verdict::RequestChanges] {
        let effects = submit_as(&mut state, vec![], vec![], "", verdict);
        assert!(no_post(&effects), "{verdict:?}: {effects:?}");
        assert_eq!(state.submission.job_id, None);
    }

    let effects = submit_as(&mut state, vec![], vec![], "", Verdict::Approve);
    let (job_id, call, _) = the_post(&effects);
    let ForgeWrite::Submit {
        drafts: write_drafts,
        browser: write_browser,
        verdict,
    } = call.write
    else {
        panic!("not a submit");
    };
    assert!(write_drafts.is_empty());
    assert!(write_browser.is_empty());
    assert_eq!(verdict, Verdict::Approve);
    assert_eq!(state.submission.job_id, Some(job_id));

    let mut state = kept(&[]);
    checked_with(
        &mut state,
        &[],
        &[Verdict::Comment, Verdict::RequestChanges],
    );
    let effects = submit_as(&mut state, vec![], vec![], "", Verdict::RequestChanges);
    assert_eq!(submitted_verdict(&effects), Verdict::RequestChanges);
}

// AC 56
// GIVEN the draft "Why?" and only Comment offered
// WHEN Submit comes with Approve
// THEN the write has verdict Comment
// GIVEN Approve offered
// THEN it has Approve
#[test]
fn a_verdict_that_is_not_offered_counts_as_comment() {
    let cases: [(&[Verdict], Verdict); 2] = [
        (&[Verdict::Comment], Verdict::Comment),
        (&[Verdict::Comment, Verdict::Approve], Verdict::Approve),
    ];
    for (offered, sent) in cases {
        let mut state = kept(&[stored(on_line("src/token.rs", 2), "Why?", None)]);
        checked_with(&mut state, &[], offered);
        let ids = all_ids(&state);

        let effects = submit_as(&mut state, ids, vec![], "", Verdict::Approve);

        assert_eq!(submitted_verdict(&effects), sent);
    }
}

// AC 57
// GIVEN a submit of "Why?" and the browser draft of 1 with Approve
// WHEN Partly("x") with a list that has neither note
// THEN no drafts, submission.browser is empty, posts is empty, the drafts are saved as none
// AND problem and notice are "x"
#[test]
fn partly_settles_the_drafts_and_says_why() {
    let mut state = kept(&[stored(on_line("src/token.rs", 2), "Why?", None)]);
    let offered = [Verdict::Comment, Verdict::Approve];
    checked_with(&mut state, &[browser("From the browser")], &offered);
    let ids = all_ids(&state);
    let effects = submit_as(&mut state, ids, vec![501], "", Verdict::Approve);
    let (job_id, ..) = the_post(&effects);

    let effects = posted(
        &mut state,
        job_id,
        Outcome::Partly("x".into()),
        Some(Ok(list())),
    );

    assert!(drafts(&state).is_empty());
    assert!(state.submission.browser.is_empty());
    assert!(state.posts.is_empty());
    assert!(effects.contains(&saves(&state, &[])), "{effects:?}");
    assert_eq!(state.submission.problem, Some("x".into()));
    assert_eq!(notices(&state), ["x"]);
}

// AC 57
// GIVEN a submit of two drafts, then the uncommitted changes opened
// WHEN Partly("x")
// THEN two Effect::ForgetDraft and the notice "!482: x"
#[test]
fn a_left_submit_that_ends_partly_forgets_the_drafts() {
    let mut state = kept(&[
        stored(on_line("src/token.rs", 2), "Why?", None),
        stored(Anchor::General, "And here?", None),
    ]);
    checked_with(&mut state, &[], &[Verdict::Comment, Verdict::Approve]);
    let ids = all_ids(&state);
    let effects = submit_as(&mut state, ids, vec![], "", Verdict::Approve);
    let (job_id, ..) = the_post(&effects);
    let project_id = review(&state).project_id;
    ui(
        &mut state,
        UiMsg::OpenReview(project_id, Target::WorkingTree),
    );

    let effects = posted(
        &mut state,
        job_id,
        Outcome::Partly("x".into()),
        Some(Ok(list())),
    );

    let forgotten = effects
        .iter()
        .filter(|effect| matches!(effect, Effect::ForgetDraft(..)));
    assert_eq!(forgotten.count(), 2, "{effects:?}");
    assert_eq!(notices(&state), ["!482: x"]);
}
