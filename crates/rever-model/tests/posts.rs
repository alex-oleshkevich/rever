use std::path::{Path, PathBuf};
use std::slice;
use std::sync::Arc;

use rever_model::{
    Account, Anchor, Commit, DiffRefs, Draft, DraftId, DraftInput, Effect, FileDiff, FileKind,
    FileStatus, Forge, ForgeCall, ForgeProject, ForgeReply, ForgeWrite, GitJob, GitOutput, JobId,
    LineRef, LineSide, Load, MrInfo, MrState, Msg, Note, Outcome, Post, PostCall, PostReply,
    PostState, Pushes, Remote, Repo, Review, SavedReview, Settings, Source, Spot, State, Target,
    Thread, ThreadList, ThreadSource, UiMsg, comparable, outgoing, update,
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

fn list_with(thread: Arc<Thread>) -> ThreadList {
    let mut threads = fixture_threads();
    threads.push(thread);
    list_of(threads)
}

fn list_with_note(digit: &str, added: Note) -> ThreadList {
    let threads = fixture_threads()
        .into_iter()
        .map(|mut thread| {
            if thread.thread_id == thread_id(digit) {
                Arc::make_mut(&mut thread).notes.push(added.clone());
            }
            thread
        })
        .collect();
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

// !482 asked for and answered: the diff and the threads are both still on their way
fn opening() -> (State, JobId, JobId) {
    opening_at(refs())
}

fn opening_at(diff_refs: DiffRefs) -> (State, JobId, JobId) {
    let mut state = State::default();
    settings(&mut state, &[GITLAB]);
    open_repo(&mut state);
    let project_id = state.projects[0].project_id;
    let effects = ui(&mut state, UiMsg::OpenMr(project_id, "!482".into()));
    let job_id = forge_calls(&effects).first().expect("an OpenMr call").0;
    let effects = update(
        &mut state,
        Msg::Forge(
            job_id,
            Ok(ForgeReply::Opened(diff_refs, info(), Pushes::Unread)),
        ),
    );
    let threads_id = forge_calls(&effects).first().expect("a Threads call").0;
    (state, job_id, threads_id)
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

fn drafts_read(state: &mut State, drafts: &[Draft]) -> Vec<Effect> {
    let review_id = review(state).review_id;
    let saved = SavedReview {
        drafts: drafts.into(),
        ..SavedReview::default()
    };
    update(state, Msg::ReviewState(review_id, saved))
}

fn loaded_with(found: ThreadList) -> State {
    let (mut state, job_id, threads_id) = opening();
    diff_arrives(&mut state, job_id);
    threads_arrive(&mut state, threads_id, found);
    drafts_read(&mut state, &[]);
    state
}

fn loaded() -> State {
    loaded_with(list())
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

fn post_now(state: &mut State, anchor: Anchor, body: &str) -> Vec<Effect> {
    let review_id = review(state).review_id;
    ui(state, UiMsg::PostNow(review_id, input(anchor, body)))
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

fn saves(state: &State, drafts: &[Draft]) -> Effect {
    Effect::SaveDrafts(
        Path::new("/r").into(),
        review(state).history.clone(),
        drafts.into(),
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

// AC 32
// GIVEN "/merge", "a\n/close now", "/etc/hosts"
// THEN they go out as "\/merge", "a\n\/close now", "\/etc/hosts"
// AND " /merge", "a /merge", "/1", a fenced "/merge" and "\/merge" go out unchanged
// AND a suggestion on new 8 opens with ```suggestion, on new 8 to 10 with ```suggestion:-2+0
// AND "/close" after an indented fence, "/merge" in an unclosed fence, "/close" below <!--, "/merge" after CR and "/close" after ```a`b are escaped
// AND "/close" after a fence that >>> or $$ swallows, and "/close" and "/merge" after an unclosed fence, are escaped
#[test]
fn outgoing_text() {
    let sent = |start: u32, end: u32, body: &str| {
        outgoing(
            Forge::GitLab,
            &Draft {
                draft_id: DraftId(1),
                anchor: Anchor::Line {
                    path: "src/token.rs".into(),
                    start: line_ref(start),
                    end: line_ref(end),
                },
                quote: "".into(),
                body: body.into(),
                sent: None,
                at: None,
                outdated: false,
            },
        )
    };
    let cases = [
        ("/merge", "\\/merge"),
        ("a\n/close now", "a\n\\/close now"),
        ("/etc/hosts", "\\/etc/hosts"),
        (" /merge", " /merge"),
        ("a /merge", "a /merge"),
        ("/1", "/1"),
        ("```\n/merge\n```", "```\n/merge\n```"),
        ("\\/merge", "\\/merge"),
        (
            "- ```\n  code\n  ```\n\n/close",
            "- ```\n  code\n  ```\n\n\\/close",
        ),
        ("```\n/merge", "```\n\\/merge"),
        (
            "<!--\n```\n-->\n/close\n```",
            "<!--\n```\n-->\n\\/close\n```",
        ),
        ("a\r\n\r/merge", "a\n\\/merge"),
        ("```a`b\n/close", "```a`b\n\\/close"),
        ("```a`b\n/close\n```", "```a`b\n\\/close\n```"),
        (">>>\n```\n>>>\n/close\n```", ">>>\n```\n>>>\n\\/close\n```"),
        ("$$\n```\n$$\n/close\n```", "$$\n```\n$$\n\\/close\n```"),
        (
            "~~~\n/close\n```\n/merge\n```",
            "~~~\n\\/close\n```\n\\/merge\n```",
        ),
    ];

    for (body, expected) in cases {
        assert_eq!(sent(8, 8, body), expected, "{body:?}");
    }
    assert_eq!(
        sent(8, 8, "```suggestion\nlet a = 1;\n```"),
        "```suggestion\nlet a = 1;\n```"
    );
    assert_eq!(
        sent(8, 10, "```suggestion\nlet a = 1;\n```"),
        "```suggestion:-2+0\nlet a = 1;\n```"
    );
}

// AC 33
// GIVEN the fixture's threads and "Why?" on src/token.rs new 2
// WHEN PostNow is sent
// THEN the one effect is Post with the call, old_path src/token.rs, and one draft with sent 1136
// AND posts has one that is Running
// AND a blank text gives no effect
// AND with an empty list sent is 0, before any list it is Some(0)
// AND before the drafts are read from disk there is a draft and no Post
#[test]
fn a_comment_is_marked_and_sent() {
    let mut state = loaded();

    let effects = post_now(&mut state, on_line("src/token.rs", 2), "Why?");

    assert_eq!(effects.len(), 1, "{effects:?}");
    let (job_id, call, sent) = the_post(&effects);
    let draft = Draft {
        draft_id: sent[0].draft_id,
        anchor: on_line("src/token.rs", 2),
        quote: "".into(),
        body: "Why?".into(),
        sent: Some(1136),
        at: None,
        outdated: false,
    };
    assert_eq!(*sent, *slice::from_ref(&draft));
    let write = ForgeWrite::Comment {
        draft: Draft {
            sent: None,
            ..draft.clone()
        },
        old_path: Some("src/token.rs".into()),
        reply_to: None,
    };
    assert_eq!(
        call,
        PostCall {
            repo: Path::new("/r").into(),
            history: review(&state).history.clone(),
            from: from(),
            number: 482,
            diff_refs: refs(),
            write: write.clone(),
        }
    );
    assert_eq!(drafts(&state), [draft]);
    let posts: Vec<(&JobId, &Post)> = state.posts.iter().collect();
    let running = Post {
        repo: Path::new("/r").into(),
        history: review(&state).history.clone(),
        diff_refs: refs(),
        write,
        state: PostState::Running,
    };
    assert_eq!(posts, [(&job_id, &running)]);

    let mut state = loaded();
    let effects = post_now(&mut state, on_line("src/token.rs", 2), "  \n ");
    assert!(effects.is_empty(), "{effects:?}");
    assert!(drafts(&state).is_empty());
    assert!(state.posts.is_empty());

    let mut state = loaded_with(list_of(Vec::new()));
    let effects = post_now(&mut state, on_line("src/token.rs", 2), "Why?");
    assert_eq!(the_post(&effects).2[0].sent, Some(0));

    let (mut state, job_id, _) = opening();
    diff_arrives(&mut state, job_id);
    drafts_read(&mut state, &[]);
    let effects = post_now(&mut state, on_line("src/token.rs", 2), "Why?");
    assert_eq!(the_post(&effects).2[0].sent, Some(0));

    let (mut state, job_id, threads_id) = opening();
    diff_arrives(&mut state, job_id);
    threads_arrive(&mut state, threads_id, list());
    let effects = post_now(&mut state, on_line("src/token.rs", 2), "Why?");
    assert!(no_post(&effects), "{effects:?}");
    assert_eq!(drafts(&state).len(), 1);
    assert!(state.posts.is_empty());
}

// AC 34
// GIVEN "Why?" on new 2 on its way
// WHEN PostNow is sent with the same input
// THEN there is no effect, one draft and one post
#[test]
fn one_post_per_draft() {
    let mut state = loaded();
    post_now(&mut state, on_line("src/token.rs", 2), "Why?");

    let effects = post_now(&mut state, on_line("src/token.rs", 2), "Why?");

    assert!(effects.is_empty(), "{effects:?}");
    assert_eq!(drafts(&state).len(), 1);
    assert_eq!(state.posts.len(), 1);
}

// AC 35
// GIVEN "Why?" on new 2 on its way
// WHEN it is Done with note 2000 and a list that has it
// THEN the draft is gone, saved without it, posts is empty and the list is there
// WHEN it is Done and the list fails with "x"
// THEN the draft is gone, threads.load is Failed("x")
// AND the notice is "The comment is posted, but the comments couldn't be loaded: x"
#[test]
fn a_posted_comment_leaves_the_drafts() {
    let mut state = loaded();
    let (job_id, ..) = the_post(&post_now(&mut state, on_line("src/token.rs", 2), "Why?"));
    let found = list_with(new_thread(
        2000,
        Spot::Diff(on_line("src/token.rs", 2)),
        "Why?",
    ));

    let effects = posted(
        &mut state,
        job_id,
        Outcome::Done(Some(2000)),
        Some(Ok(found.clone())),
    );

    assert!(drafts(&state).is_empty());
    assert!(effects.contains(&saves(&state, &[])), "{effects:?}");
    assert!(state.posts.is_empty());
    assert_eq!(review(&state).threads.load, Load::Ready);
    assert_eq!(review(&state).threads.found, Some(found));

    let mut state = loaded();
    let (job_id, ..) = the_post(&post_now(&mut state, on_line("src/token.rs", 2), "Why?"));

    let effects = posted(
        &mut state,
        job_id,
        Outcome::Done(Some(2000)),
        Some(Err("x".into())),
    );

    assert!(drafts(&state).is_empty());
    assert!(effects.contains(&saves(&state, &[])), "{effects:?}");
    assert!(state.posts.is_empty());
    assert_eq!(review(&state).threads.load, Load::Failed("x".into()));
    assert_eq!(
        notices(&state),
        ["The comment is posted, but the comments couldn't be loaded: x"]
    );
}

// AC 36
// GIVEN "Why?" on new 2 on its way
// WHEN it is Refused("x"), without a list and with a list that has an equal note of yours
// THEN the draft is there without sent and saved so, the post is Failed, the notice is "x"
// WHEN DismissPost, then SaveDraft with "Why not?"
// THEN posts is empty and the draft has no sent
#[test]
fn a_refused_comment_stays() {
    let equal = list_with(new_thread(
        2000,
        Spot::Diff(on_line("src/token.rs", 2)),
        "Why?",
    ));
    for found in [None, Some(Ok(equal))] {
        let mut state = loaded();
        let (job_id, _, sent) = the_post(&post_now(&mut state, on_line("src/token.rs", 2), "Why?"));
        let draft = Draft {
            sent: None,
            ..sent[0].clone()
        };

        let effects = posted(&mut state, job_id, Outcome::Refused("x".into()), found);

        assert_eq!(*drafts(&state), *slice::from_ref(&draft));
        assert!(
            effects.contains(&saves(&state, std::slice::from_ref(&draft))),
            "{effects:?}"
        );
        assert_eq!(post_states(&state), [&PostState::Failed]);
        assert_eq!(notices(&state), ["x"]);

        let failed = *state.posts.keys().next().unwrap();
        ui(&mut state, UiMsg::DismissPost(failed));
        let review_id = review(&state).review_id;
        let edited = DraftInput {
            draft_id: Some(draft.draft_id),
            ..input(on_line("src/token.rs", 2), "Why not?")
        };
        ui(&mut state, UiMsg::SaveDraft(review_id, edited));

        assert!(state.posts.is_empty());
        assert_eq!(
            drafts(&state),
            [Draft {
                body: "Why not?".into(),
                ..draft
            }]
        );
    }
}

// AC 37
// GIVEN "Why?" on new 2 on its way
// WHEN it is Unknown("x") with a list that has the note
// THEN the draft is gone and there is no notice
// WHEN the list hasn't the note, or fails
// THEN the draft is there, the post is Failed and the notice is "x"
// AND SaveDraft with another text takes sent off
#[test]
fn the_list_answers_an_unknown_outcome() {
    let mut state = loaded();
    let (job_id, ..) = the_post(&post_now(&mut state, on_line("src/token.rs", 2), "Why?"));
    let found = list_with(new_thread(
        2000,
        Spot::Diff(on_line("src/token.rs", 2)),
        "Why?",
    ));

    posted(
        &mut state,
        job_id,
        Outcome::Unknown("x".into()),
        Some(Ok(found)),
    );

    assert!(drafts(&state).is_empty());
    assert!(state.posts.is_empty());
    assert!(notices(&state).is_empty());

    for found in [Ok(list()), Err("no list".to_string())] {
        let mut state = loaded();
        let (job_id, _, sent) = the_post(&post_now(&mut state, on_line("src/token.rs", 2), "Why?"));

        posted(
            &mut state,
            job_id,
            Outcome::Unknown("x".into()),
            Some(found),
        );

        assert_eq!(drafts(&state), sent);
        assert_eq!(post_states(&state), [&PostState::Failed]);
        assert_eq!(notices(&state), ["x"]);

        let review_id = review(&state).review_id;
        let edited = DraftInput {
            draft_id: Some(sent[0].draft_id),
            ..input(on_line("src/token.rs", 2), "Why not?")
        };
        ui(&mut state, UiMsg::SaveDraft(review_id, edited));

        assert_eq!(drafts(&state)[0].sent, None);
    }
}

// AC 38
// GIVEN a stored reply "/a" to 3… with sent 1136, and the list with "\/a" by me, id 1137, in 3…
// WHEN the threads arrive, then the review state, and the other way round
// THEN the draft is removed and SaveDrafts says so
// AND it is kept for the id 1136, the author 9, the note in 1…, a line draft on src/token.rs with the note on src/log.rs, me unknown and a draft without sent
// AND it is removed when the note ends in spaces and CR LF
#[test]
fn sent_drafts_are_settled_when_the_mr_opens() {
    let stored = |anchor: Anchor, sent: Option<u64>| Draft {
        draft_id: DraftId::default(),
        anchor,
        quote: "".into(),
        body: "/a".into(),
        sent,
        at: None,
        outdated: false,
    };
    let reply = stored(
        Anchor::Reply {
            thread_id: thread_id("3"),
        },
        Some(1136),
    );
    let on_token = stored(on_line("src/token.rs", 2), Some(1136));
    let answered = list_with_note("3", note(1137, 7, "\\/a"));
    let first_note_on =
        |path: &str| list_with(new_thread(1137, Spot::Diff(on_line(path, 2)), "\\/a"));
    let without_me = ThreadList {
        me: None,
        ..answered.clone()
    };
    let cases = [
        ("the answer", reply.clone(), answered.clone(), true),
        (
            "not above sent",
            reply.clone(),
            list_with_note("3", note(1136, 7, "\\/a")),
            false,
        ),
        (
            "another author",
            reply.clone(),
            list_with_note("3", note(1137, 9, "\\/a")),
            false,
        ),
        (
            "another thread",
            reply.clone(),
            list_with_note("1", note(1137, 7, "\\/a")),
            false,
        ),
        (
            "a line, the same path",
            on_token.clone(),
            first_note_on("src/token.rs"),
            true,
        ),
        (
            "a line, another path",
            on_token,
            first_note_on("src/log.rs"),
            false,
        ),
        (
            "trailing whitespace",
            reply.clone(),
            list_with_note("3", note(1137, 7, "\\/a  \r\n")),
            true,
        ),
        ("me unknown", reply.clone(), without_me, false),
        (
            "no sent",
            Draft {
                sent: None,
                ..reply.clone()
            },
            answered,
            false,
        ),
    ];

    for (case, draft, found, removed) in cases {
        for threads_first in [true, false] {
            let (mut state, job_id, threads_id) = opening();
            diff_arrives(&mut state, job_id);

            let effects = if threads_first {
                threads_arrive(&mut state, threads_id, found.clone());
                drafts_read(&mut state, std::slice::from_ref(&draft))
            } else {
                drafts_read(&mut state, std::slice::from_ref(&draft));
                threads_arrive(&mut state, threads_id, found.clone())
            };

            let left = drafts(&state);
            if removed {
                assert!(left.is_empty(), "{case}, threads first {threads_first}");
                assert!(effects.contains(&saves(&state, &[])), "{case}: {effects:?}");
            } else {
                assert_eq!(left.len(), 1, "{case}, threads first {threads_first}");
            }
        }
    }
}

// AC 39
// GIVEN a post on its way
// WHEN the uncommitted changes are opened
// THEN its job is not cancelled
// WHEN it is Refused("x")
// THEN the notice is "!482: x" and posts is empty
#[test]
fn leaving_does_not_stop_a_post() {
    let mut state = loaded();
    let (job_id, ..) = the_post(&post_now(&mut state, on_line("src/token.rs", 2), "Why?"));
    let project_id = review(&state).project_id;

    let effects = ui(
        &mut state,
        UiMsg::OpenReview(project_id, Target::WorkingTree),
    );

    assert!(!effects.contains(&Effect::Cancel(job_id)), "{effects:?}");
    assert!(state.posts.contains_key(&job_id));

    posted(&mut state, job_id, Outcome::Refused("x".into()), None);

    assert_eq!(notices(&state), ["!482: x"]);
    assert!(state.posts.is_empty());
}

// AC 40
// GIVEN a post on its way and LoadThreads running
// WHEN the post is Done with a list
// THEN the load is cancelled, threads.load is Ready with the posted list
// WHEN the post is Refused instead
// THEN nothing is cancelled and the threads still load
#[test]
fn a_newer_list_wins() {
    let running = || {
        let mut state = loaded();
        let (job_id, ..) = the_post(&post_now(&mut state, on_line("src/token.rs", 2), "Why?"));
        let review_id = review(&state).review_id;
        let effects = ui(&mut state, UiMsg::LoadThreads(review_id));
        let load_id = forge_calls(&effects).first().expect("a Threads call").0;
        (state, job_id, load_id)
    };
    let found = list_with(new_thread(
        2000,
        Spot::Diff(on_line("src/token.rs", 2)),
        "Why?",
    ));

    let (mut state, job_id, load_id) = running();
    let effects = posted(
        &mut state,
        job_id,
        Outcome::Done(Some(2000)),
        Some(Ok(found.clone())),
    );

    assert!(effects.contains(&Effect::Cancel(load_id)), "{effects:?}");
    assert_eq!(review(&state).threads.load, Load::Ready);
    assert_eq!(review(&state).threads.found, Some(found.clone()));
    threads_arrive(&mut state, load_id, list());
    assert_eq!(review(&state).threads.found, Some(found));

    let (mut state, job_id, load_id) = running();
    let effects = posted(&mut state, job_id, Outcome::Refused("x".into()), None);

    assert!(!effects.contains(&Effect::Cancel(load_id)), "{effects:?}");
    assert_eq!(
        review(&state).threads.load,
        Load::Loading { job_id: load_id }
    );
}

// AC 40a
// GIVEN "Why?" on new 2 on its way, then !482 opened again with another head_sha and its threads loaded
// WHEN the post is Done(2000) with a list read for the old version
// THEN the threads stay as they were and the draft is gone
// AND one effect is the call Threads with the new refs
#[test]
fn a_list_of_another_version_is_ignored() {
    let mut state = loaded();
    let (job_id, ..) = the_post(&post_now(&mut state, on_line("src/token.rs", 2), "Why?"));
    let project_id = review(&state).project_id;
    let effects = ui(&mut state, UiMsg::OpenMr(project_id, "!482".into()));
    let open_id = forge_calls(&effects).first().expect("an OpenMr call").0;
    let pushed = DiffRefs {
        head_sha: "n".repeat(40).into(),
        ..refs()
    };
    let effects = update(
        &mut state,
        Msg::Forge(
            open_id,
            Ok(ForgeReply::Opened(pushed.clone(), info(), Pushes::Unread)),
        ),
    );
    let threads_id = forge_calls(&effects).first().expect("a Threads call").0;
    diff_arrives(&mut state, open_id);
    let shown = list_with_note("1", note(1140, 9, "Rebased."));
    threads_arrive(&mut state, threads_id, shown.clone());
    let old = list_with(new_thread(
        2000,
        Spot::Diff(on_line("src/token.rs", 2)),
        "Why?",
    ));

    let effects = posted(&mut state, job_id, Outcome::Done(Some(2000)), Some(Ok(old)));

    assert_eq!(review(&state).threads.found, Some(shown));
    assert!(drafts(&state).is_empty());
    let calls: Vec<ForgeCall> = forge_calls(&effects)
        .into_iter()
        .map(|(_, call)| call)
        .collect();
    assert_eq!(
        calls,
        [ForgeCall::Threads {
            from: from(),
            number: 482,
            diff_refs: pushed,
        }]
    );
}

// AC 41
// GIVEN the loaded !482
// WHEN Resolve(3…, true) is sent twice
// THEN there is one Post with Resolve
// WHEN it is Refused("x")
// THEN the notice is "x", with no Failed post and no draft
#[test]
fn resolve_is_one_call() {
    let mut state = loaded();
    let review_id = review(&state).review_id;
    let resolve = || UiMsg::Resolve(review_id, thread_id("3"), true);

    let effects = ui(&mut state, resolve());
    let again = ui(&mut state, resolve());

    let (job_id, call, sent) = the_post(&effects);
    assert_eq!(
        call,
        PostCall {
            repo: Path::new("/r").into(),
            history: review(&state).history.clone(),
            from: from(),
            number: 482,
            diff_refs: refs(),
            write: ForgeWrite::Resolve {
                thread_id: thread_id("3"),
                on: true,
            },
        }
    );
    assert!(sent.is_empty());
    assert!(again.is_empty(), "{again:?}");

    posted(&mut state, job_id, Outcome::Refused("x".into()), None);

    assert_eq!(notices(&state), ["x"]);
    assert!(state.posts.is_empty());
    assert!(drafts(&state).is_empty());
}

// AC 42
// GIVEN !482 with its newest commit unchecked
// WHEN PostNow is sent on a line
// THEN there is a draft without sent and no Post
// WHEN PostNow is sent on a thread
// THEN there is a Post
// GIVEN settings without accounts
// WHEN PostNow is sent
// THEN there is a draft, no Post and the notice "No GitLab account for gitlab.com. Add it in Settings, Accounts"
#[test]
fn comment_now_needs_the_whole_mr() {
    let mut state = loaded();
    let review_id = review(&state).review_id;
    ui(
        &mut state,
        UiMsg::CheckCommit(review_id, "h".repeat(40).into(), false),
    );
    assert_ne!(review(&state).target, review(&state).history);

    let effects = post_now(&mut state, on_line("src/token.rs", 2), "Why?");

    assert!(no_post(&effects), "{effects:?}");
    assert_eq!(drafts(&state).len(), 1);
    assert_eq!(drafts(&state)[0].sent, None);
    assert!(state.posts.is_empty());

    let reply = Anchor::Reply {
        thread_id: thread_id("3"),
    };
    the_post(&post_now(&mut state, reply, "Yes"));

    let mut state = loaded();
    settings(&mut state, &[]);

    let effects = post_now(&mut state, on_line("src/token.rs", 2), "Why?");

    assert!(no_post(&effects), "{effects:?}");
    assert_eq!(drafts(&state).len(), 1);
    assert!(state.posts.is_empty());
    assert_eq!(
        notices(&state),
        ["No account for gitlab.com. Add it in Settings, Accounts"]
    );
}

// AC 42a
// GIVEN "Same here" on new 1 and new 2 of src/token.rs, both on their way, and a note that matches both
// WHEN the first is Done(2000), then the second Refused("x")
// THEN the second draft is there without sent
// WHEN rever quits before the second leaves and !482 opens again
// THEN the second is a pending draft
// WHEN rever quits before either is answered and !482 opens again
// THEN the one note settles one draft only
#[test]
fn one_note_settles_one_draft() {
    // outdated: the path alone places it, so the note fits both drafts
    let found = list_with(new_thread(
        2000,
        Spot::Outdated(on_line("src/token.rs", 1)),
        "Same here",
    ));
    let mut state = loaded();
    let (first, ..) = the_post(&post_now(
        &mut state,
        on_line("src/token.rs", 1),
        "Same here",
    ));
    let (second, _, both) = the_post(&post_now(
        &mut state,
        on_line("src/token.rs", 2),
        "Same here",
    ));
    assert_eq!(both.len(), 2);

    let effects = posted(
        &mut state,
        first,
        Outcome::Done(Some(2000)),
        Some(Ok(found.clone())),
    );

    let waiting = Draft {
        sent: Some(2000),
        ..both[1].clone()
    };
    assert_eq!(*drafts(&state), *slice::from_ref(&waiting));
    assert!(
        effects.contains(&saves(&state, std::slice::from_ref(&waiting))),
        "{effects:?}"
    );

    posted(&mut state, second, Outcome::Refused("x".into()), None);

    assert_eq!(
        drafts(&state),
        [Draft {
            sent: None,
            ..waiting.clone()
        }]
    );

    let reopened = |on_disk: &[Draft]| {
        let (mut state, job_id, threads_id) = opening();
        diff_arrives(&mut state, job_id);
        threads_arrive(&mut state, threads_id, found.clone());
        drafts_read(&mut state, on_disk);
        state
    };

    let state = reopened(std::slice::from_ref(&waiting));
    let left = drafts(&state);
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].anchor, on_line("src/token.rs", 2));
    assert!(state.posts.is_empty());

    let state = reopened(&both);
    assert_eq!(drafts(&state).len(), 1);
}

// AC 42b
// GIVEN 3… on the diff at new 2
// WHEN a newer list says it is outdated and has one more note, after LoadThreads and after a post
// THEN it is still on the diff at new 2, with the two notes and the new one
#[test]
fn threads_keep_their_place_after_a_push() {
    let added = note(1137, 9, "Once more?");
    let mut pushed = list_with_note("3", added);
    pushed.threads = pushed
        .threads
        .iter()
        .map(|thread| {
            let mut thread = Arc::clone(thread);
            if thread.thread_id == thread_id("3") {
                Arc::make_mut(&mut thread).spot = Spot::Outdated(on_line("src/token.rs", 2));
            }
            thread
        })
        .collect();
    let kept = |state: &State| {
        let found = review(state).threads.found.clone().expect("the threads");
        let thread = found
            .threads
            .iter()
            .find(|thread| thread.thread_id == thread_id("3"))
            .expect("3…")
            .clone();
        assert_eq!(thread.spot, Spot::Diff(on_line("src/token.rs", 2)));
        let notes: Vec<u64> = thread.notes.iter().map(|note| note.note_id).collect();
        assert_eq!(notes, [1130, 1131, 1137]);
    };

    let mut state = loaded();
    let review_id = review(&state).review_id;
    let effects = ui(&mut state, UiMsg::LoadThreads(review_id));
    let load_id = forge_calls(&effects).first().expect("a Threads call").0;
    threads_arrive(&mut state, load_id, pushed.clone());
    kept(&state);

    let mut state = loaded();
    let review_id = review(&state).review_id;
    let effects = ui(&mut state, UiMsg::Resolve(review_id, thread_id("3"), true));
    let (job_id, ..) = the_post(&effects);
    posted(&mut state, job_id, Outcome::Done(None), Some(Ok(pushed)));
    kept(&state);
}

// AC 56a
// GIVEN "Why?" on new 2 on its way and the uncommitted changes opened
// WHEN it is Done(2000) with a list where me is unknown
// THEN there is one ForgetDraft, for /r, the history of !482 and the draft of the call
// WHEN it is Refused("x") or Unknown("x") instead
// THEN there is no ForgetDraft
// WHEN it is Done(2000) while !482 is open and its drafts are read
// THEN there is no ForgetDraft
// WHEN it is Done(2000) while !482 is open again and its drafts are not read yet
// THEN there is one ForgetDraft
#[test]
fn a_left_comment_is_forgotten() {
    let found = ThreadList {
        me: None,
        ..list_with(new_thread(
            2000,
            Spot::Diff(on_line("src/token.rs", 2)),
            "Why?",
        ))
    };
    let answered = |outcome: Outcome, left: bool| {
        let mut state = loaded();
        let (job_id, call, _) = the_post(&post_now(&mut state, on_line("src/token.rs", 2), "Why?"));
        if left {
            let project_id = review(&state).project_id;
            ui(
                &mut state,
                UiMsg::OpenReview(project_id, Target::WorkingTree),
            );
        }
        let forgotten: Vec<Effect> = posted(&mut state, job_id, outcome, Some(Ok(found.clone())))
            .into_iter()
            .filter(|effect| matches!(effect, Effect::ForgetDraft(..)))
            .collect();
        (call, forgotten)
    };

    let (call, forgotten) = answered(Outcome::Done(Some(2000)), true);

    let ForgeWrite::Comment { draft, .. } = call.write else {
        panic!("not a comment");
    };
    assert_eq!(
        forgotten,
        [Effect::ForgetDraft(call.repo, call.history, draft)]
    );
    for outcome in [Outcome::Refused("x".into()), Outcome::Unknown("x".into())] {
        let (_, forgotten) = answered(outcome, true);
        assert!(forgotten.is_empty(), "{forgotten:?}");
    }
    let (_, forgotten) = answered(Outcome::Done(Some(2000)), false);
    assert!(forgotten.is_empty(), "{forgotten:?}");

    let mut state = loaded();
    let (job_id, ..) = the_post(&post_now(&mut state, on_line("src/token.rs", 2), "Why?"));
    let project_id = review(&state).project_id;
    for message in [
        UiMsg::OpenReview(project_id, Target::WorkingTree),
        UiMsg::OpenMr(project_id, "!482".into()),
    ] {
        ui(&mut state, message);
    }
    let effects = posted(
        &mut state,
        job_id,
        Outcome::Done(Some(2000)),
        Some(Ok(found)),
    );
    let forgotten = effects
        .iter()
        .filter(|effect| matches!(effect, Effect::ForgetDraft(..)))
        .count();
    assert_eq!(forgotten, 1);
}

// AC 56b
// GIVEN !482 picked again and not answered, so without diff_refs
// WHEN PostNow is sent on 3…
// THEN the draft is saved without sent, there is no Post and the notice is "!482 isn't loaded yet"
// WHEN Resolve(3…, true) is sent
// THEN there is no effect and the notice is "!482 isn't loaded yet"
#[test]
fn a_post_waits_for_the_mr() {
    let picked_again = || {
        let mut state = loaded();
        let project_id = review(&state).project_id;
        ui(&mut state, UiMsg::OpenMr(project_id, "!482".into()));
        assert_eq!(review(&state).diff_refs, None);
        state
    };
    let reply = Anchor::Reply {
        thread_id: thread_id("3"),
    };

    let mut state = picked_again();
    let effects = post_now(&mut state, reply.clone(), "Yes");

    let draft = Draft {
        draft_id: drafts(&state)[0].draft_id,
        anchor: reply,
        quote: "".into(),
        body: "Yes".into(),
        sent: None,
        at: None,
        outdated: false,
    };
    assert_eq!(*drafts(&state), *slice::from_ref(&draft));
    assert!(
        effects.contains(&saves(&state, slice::from_ref(&draft))),
        "{effects:?}"
    );
    assert!(no_post(&effects), "{effects:?}");
    assert!(state.posts.is_empty());
    assert_eq!(notices(&state), ["!482 isn't loaded yet"]);

    let mut state = picked_again();
    let review_id = review(&state).review_id;
    let effects = ui(&mut state, UiMsg::Resolve(review_id, thread_id("3"), true));

    assert!(effects.is_empty(), "{effects:?}");
    assert!(state.posts.is_empty());
    assert_eq!(notices(&state), ["!482 isn't loaded yet"]);
}

// AC 56c
// GIVEN "Why?" on new 2 answered Unknown("x"), so the notice is "x"
// WHEN PostNow is sent for that draft again
// THEN a Post starts and there is no notice
#[test]
fn a_new_post_clears_the_last_failure() {
    let mut state = loaded();
    let (job_id, _, sent) = the_post(&post_now(&mut state, on_line("src/token.rs", 2), "Why?"));
    posted(
        &mut state,
        job_id,
        Outcome::Unknown("x".into()),
        Some(Ok(list())),
    );
    assert_eq!(notices(&state), ["x"]);
    let review_id = review(&state).review_id;
    let again = DraftInput {
        draft_id: Some(sent[0].draft_id),
        ..input(on_line("src/token.rs", 2), "Why?")
    };

    let effects = ui(&mut state, UiMsg::PostNow(review_id, again));

    the_post(&effects);
    assert!(notices(&state).is_empty(), "{:?}", notices(&state));
}

fn edit_of_1130() -> Anchor {
    Anchor::Edit {
        thread_id: thread_id("3"),
        note_id: 1130,
    }
}

fn list_with_notes_of_3(change: impl Fn(&mut Vec<Note>)) -> ThreadList {
    let mut threads = fixture_threads();
    for thread in &mut threads {
        if thread.thread_id == thread_id("3") {
            change(&mut Arc::make_mut(thread).notes);
        }
    }
    list_of(threads)
}

// AC 59
// GIVEN the fixture's threads, where note 1130 of 3… is yours
// WHEN PostNow is sent with Edit of 1130 and "/close"
// THEN there is one Post with the edit and one draft with sent 1136
// WHEN it is Unknown("x") with a list where 1130 reads "Should this retry more than once?"
// THEN the draft is there, the post is Failed and the notice is "x"
// WHEN LoadThreads is answered with a list where 1130 reads "\/close"
// THEN the draft is gone and saved so
#[test]
fn an_edit_is_a_draft() {
    let mut state = loaded();

    let effects = post_now(&mut state, edit_of_1130(), "/close");

    let (job_id, call, sent) = the_post(&effects);
    let draft = Draft {
        draft_id: sent[0].draft_id,
        anchor: edit_of_1130(),
        quote: "".into(),
        body: "/close".into(),
        sent: Some(1136),
        at: None,
        outdated: false,
    };
    assert_eq!(*sent, *slice::from_ref(&draft));
    assert_eq!(
        call.write,
        ForgeWrite::Comment {
            draft: Draft {
                sent: None,
                ..draft.clone()
            },
            old_path: None,
            reply_to: None,
        }
    );

    posted(
        &mut state,
        job_id,
        Outcome::Unknown("x".into()),
        Some(Ok(list())),
    );

    assert_eq!(drafts(&state), [draft]);
    assert_eq!(post_states(&state), [&PostState::Failed]);
    assert_eq!(notices(&state), ["x"]);

    let review_id = review(&state).review_id;
    let effects = ui(&mut state, UiMsg::LoadThreads(review_id));
    let load_id = forge_calls(&effects).first().expect("a Threads call").0;
    let edited = list_with_notes_of_3(|notes| notes[0] = note(1130, 7, "\\/close"));
    let effects = threads_arrive(&mut state, load_id, edited);

    assert!(drafts(&state).is_empty());
    assert!(effects.contains(&saves(&state, &[])), "{effects:?}");
}

// AC 60
// GIVEN the fixture's threads
// WHEN DeleteNote of 1130 in 3… is sent twice
// THEN there is one Post with Delete and no draft
// WHEN it is Unknown("x") with a list without 1130
// THEN there is no notice and posts is empty
// WHEN it is Unknown("x") with a list that has 1130, or Refused("x")
// THEN the notice is "x", posts is empty and there is no draft
#[test]
fn a_delete_is_one_call() {
    let without = list_with_notes_of_3(|notes| notes.retain(|note| note.note_id != 1130));
    let cases = [
        (Outcome::Unknown("x".into()), Some(Ok(without)), Vec::new()),
        (Outcome::Unknown("x".into()), Some(Ok(list())), vec!["x"]),
        (Outcome::Refused("x".into()), None, vec!["x"]),
    ];

    for (outcome, found, said) in cases {
        let mut state = loaded();
        let review_id = review(&state).review_id;
        let delete = || UiMsg::DeleteNote(review_id, thread_id("3"), 1130);

        let effects = ui(&mut state, delete());
        let again = ui(&mut state, delete());

        let (job_id, call, sent) = the_post(&effects);
        assert_eq!(
            call,
            PostCall {
                repo: Path::new("/r").into(),
                history: review(&state).history.clone(),
                from: from(),
                number: 482,
                diff_refs: refs(),
                write: ForgeWrite::Delete {
                    thread_id: thread_id("3"),
                    note_id: 1130,
                },
            }
        );
        assert!(sent.is_empty());
        assert!(no_post(&again), "{again:?}");

        posted(&mut state, job_id, outcome.clone(), found);

        assert_eq!(notices(&state), said, "{outcome:?}");
        assert!(state.posts.is_empty(), "{outcome:?}");
        assert!(drafts(&state).is_empty());
    }
}

// AC 59
// GIVEN a stored edit of 1130 to "Twice?" with sent 1136
// WHEN the list has 1130 unchanged and your reply 1200 "Twice?" in 3…
// THEN the edit stays a draft
// WHEN LoadThreads is answered with a list where 1130 reads "Twice?"
// THEN the draft is gone
#[test]
fn an_edit_arrives_only_in_its_note() {
    let draft = Draft {
        draft_id: DraftId::default(),
        anchor: edit_of_1130(),
        quote: "Should this retry more than once?".into(),
        body: "Twice?".into(),
        sent: Some(1136),
        at: None,
        outdated: false,
    };
    let replied = list_with_notes_of_3(|notes| notes.push(note(1200, 7, "Twice?")));
    let edited = list_with_notes_of_3(|notes| notes[0] = note(1130, 7, "Twice?"));
    let (mut state, job_id, threads_id) = opening();
    diff_arrives(&mut state, job_id);
    drafts_read(&mut state, slice::from_ref(&draft));

    threads_arrive(&mut state, threads_id, replied);

    let kept = drafts(&state);
    assert_eq!(kept.len(), 1);
    assert_eq!((&kept[0].anchor, &*kept[0].body), (&draft.anchor, "Twice?"));

    let review_id = review(&state).review_id;
    let effects = ui(&mut state, UiMsg::LoadThreads(review_id));
    let load_id = forge_calls(&effects).first().expect("a Threads call").0;
    threads_arrive(&mut state, load_id, edited);

    assert!(drafts(&state).is_empty());
}

// AC 60
// GIVEN DeleteNote of 1130 on its way
// WHEN the uncommitted changes are opened, or !482 is opened again with another head_sha
// AND it is Unknown("x") with a list without 1130
// THEN there is no notice and posts is empty
// WHEN the list still has 1130
// THEN the notice is "!482: x" for the review that was left, "x" for the one opened again
#[test]
fn a_delete_is_looked_up_after_the_mr_moved_on() {
    let left: fn(&mut State) = |state| {
        let project_id = review(state).project_id;
        ui(state, UiMsg::OpenReview(project_id, Target::WorkingTree));
    };
    let pushed: fn(&mut State) = |state| {
        let project_id = review(state).project_id;
        let effects = ui(state, UiMsg::OpenMr(project_id, "!482".into()));
        let open_id = forge_calls(&effects).first().expect("an OpenMr call").0;
        let refs = DiffRefs {
            head_sha: "n".repeat(40).into(),
            ..refs()
        };
        let effects = update(
            state,
            Msg::Forge(
                open_id,
                Ok(ForgeReply::Opened(refs, info(), Pushes::Unread)),
            ),
        );
        let threads_id = forge_calls(&effects).first().expect("a Threads call").0;
        diff_arrives(state, open_id);
        threads_arrive(state, threads_id, list());
    };
    let without = list_with_notes_of_3(|notes| notes.retain(|note| note.note_id != 1130));

    for (moved_on, said) in [(left, "!482: x"), (pushed, "x")] {
        for (found, expected) in [(without.clone(), Vec::new()), (list(), vec![said])] {
            let mut state = loaded();
            let review_id = review(&state).review_id;
            let effects = ui(
                &mut state,
                UiMsg::DeleteNote(review_id, thread_id("3"), 1130),
            );
            let (job_id, ..) = the_post(&effects);
            moved_on(&mut state);

            posted(
                &mut state,
                job_id,
                Outcome::Unknown("x".into()),
                Some(Ok(found)),
            );

            assert_eq!(notices(&state), expected, "{said}");
            assert!(state.posts.is_empty());
        }
    }
}

// AC 60a
// GIVEN an edit of 1130 to "Twice?" on its way
// WHEN it is Done and the list fails with "x"
// THEN the draft is gone
// AND the notice is "The comment is saved, but the comments couldn't be loaded: x"
// GIVEN a delete of 1130 on its way
// WHEN the same happens
// THEN the notice is "The comment is deleted, but the comments couldn't be loaded: x"
#[test]
fn a_change_whose_list_failed_says_so() {
    let mut state = loaded();
    let (job_id, ..) = the_post(&post_now(&mut state, edit_of_1130(), "Twice?"));

    posted(
        &mut state,
        job_id,
        Outcome::Done(None),
        Some(Err("x".into())),
    );

    assert!(drafts(&state).is_empty());
    assert!(state.posts.is_empty());
    assert_eq!(
        notices(&state),
        ["The comment is saved, but the comments couldn't be loaded: x"]
    );

    let mut state = loaded();
    let review_id = review(&state).review_id;
    let effects = ui(
        &mut state,
        UiMsg::DeleteNote(review_id, thread_id("3"), 1130),
    );
    let (job_id, ..) = the_post(&effects);

    posted(
        &mut state,
        job_id,
        Outcome::Done(None),
        Some(Err("x".into())),
    );

    assert!(state.posts.is_empty());
    assert_eq!(
        notices(&state),
        ["The comment is deleted, but the comments couldn't be loaded: x"]
    );
}

fn v2() -> DiffRefs {
    DiffRefs {
        head_sha: "n".repeat(40).into(),
        ..refs()
    }
}

fn written(anchor: Anchor, body: &str, at: Option<DiffRefs>) -> Draft {
    Draft {
        draft_id: DraftId::default(),
        anchor,
        quote: "+a".into(),
        body: body.into(),
        sent: None,
        at,
        outdated: false,
    }
}

fn on_token() -> Draft {
    written(on_line("src/token.rs", 2), "Why?", Some(refs()))
}

fn kept_at(diff_refs: DiffRefs, on_disk: &[Draft]) -> State {
    let (mut state, job_id, threads_id) = opening_at(diff_refs);
    diff_arrives(&mut state, job_id);
    threads_arrive(&mut state, threads_id, list());
    drafts_read(&mut state, on_disk);
    state
}

fn opened_again(state: &mut State, diff_refs: DiffRefs) -> (Vec<Effect>, JobId) {
    let project_id = review(state).project_id;
    let effects = ui(state, UiMsg::OpenMr(project_id, "!482".into()));
    let open_id = forge_calls(&effects).first().expect("an OpenMr call").0;
    let effects = update(
        state,
        Msg::Forge(
            open_id,
            Ok(ForgeReply::Opened(diff_refs, info(), Pushes::Unread)),
        ),
    );
    let threads_id = forge_calls(&effects).first().expect("a Threads call").0;
    (effects, threads_id)
}

fn move_jobs(effects: &[Effect]) -> Vec<(JobId, DiffRefs, Vec<Draft>)> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Git(job_id, GitJob::MoveDrafts { repo, to, drafts }) => {
                assert_eq!(&**repo, Path::new("/r"));
                Some((*job_id, to.clone(), drafts.to_vec()))
            }
            _ => None,
        })
        .collect()
}

fn the_move(effects: &[Effect], to: DiffRefs, sent: &[Draft]) -> JobId {
    let mut jobs = move_jobs(effects);
    assert_eq!(jobs.len(), 1, "{effects:?}");
    let (job_id, found_to, found) = jobs.remove(0);
    assert_eq!((found_to, &found[..]), (to, sent));
    job_id
}

fn moved(
    state: &mut State,
    job_id: JobId,
    to: DiffRefs,
    moves: Vec<(Draft, Option<Anchor>)>,
) -> Vec<Effect> {
    update(state, Msg::Git(job_id, Ok(GitOutput::Moved { to, moves })))
}

// AC 3
// GIVEN !482 at V1 with a draft on src/token.rs new 2 at V1, one there without a version
//       and a general one
// WHEN it is opened again and answered with V2
// THEN there is one MoveDrafts for /r to V2 with the first draft
// WHEN it is answered with V1 instead
// THEN there is none
#[test]
fn a_push_moves_the_drafts_of_the_old_version() {
    let on_disk = [
        on_token(),
        written(on_line("src/token.rs", 2), "Again?", None),
        written(Anchor::General, "Thanks", None),
    ];
    let mut state = kept_at(refs(), &on_disk);
    let first = drafts(&state)[0].clone();

    let (effects, _) = opened_again(&mut state, v2());

    the_move(&effects, v2(), &[first]);

    let mut state = kept_at(refs(), &on_disk);
    let (effects, _) = opened_again(&mut state, refs());

    assert!(move_jobs(&effects).is_empty(), "{effects:?}");
}

// AC 4
// GIVEN !482 answered with V2 and its drafts not read yet
// WHEN the drafts of AC 3 arrive with ReviewState
// THEN there is the same one MoveDrafts
#[test]
fn drafts_read_after_the_push_are_moved() {
    let (mut state, ..) = opening_at(v2());

    let effects = drafts_read(
        &mut state,
        &[
            on_token(),
            written(on_line("src/token.rs", 2), "Again?", None),
            written(Anchor::General, "Thanks", None),
        ],
    );

    the_move(&effects, v2(), &drafts(&state)[..1]);
}

// AC 5
// GIVEN the MoveDrafts to V2 for the draft on new 2
// WHEN the answer is new 3
// THEN the draft is on new 3 at V2, not outdated, with its id, quote and body, and saved once
// WHEN the answer is None
// THEN anchor and version stay, it is outdated and saved once
// WHEN git answers Err("x")
// THEN nothing changes, with no effect and no notice
#[test]
fn an_answer_moves_the_draft_or_marks_it() {
    let asked = || {
        let mut state = kept_at(refs(), &[on_token()]);
        let draft = drafts(&state)[0].clone();
        let (effects, _) = opened_again(&mut state, v2());
        let job_id = the_move(&effects, v2(), slice::from_ref(&draft));
        (state, job_id, draft)
    };
    let cases = [Some(on_line("src/token.rs", 3)), None];

    for found in cases {
        let (mut state, job_id, draft) = asked();
        let expected = match &found {
            Some(anchor) => Draft {
                anchor: anchor.clone(),
                at: Some(v2()),
                ..draft.clone()
            },
            None => Draft {
                outdated: true,
                ..draft.clone()
            },
        };

        let effects = moved(&mut state, job_id, v2(), vec![(draft, found)]);

        assert_eq!(*drafts(&state), *slice::from_ref(&expected));
        assert_eq!(effects, [saves(&state, slice::from_ref(&expected))]);
    }

    let (mut state, job_id, draft) = asked();

    let effects = update(&mut state, Msg::Git(job_id, Err("x".into())));

    assert_eq!(drafts(&state), [draft]);
    assert!(effects.is_empty(), "{effects:?}");
    assert!(notices(&state).is_empty(), "{:?}", notices(&state));
}

// AC 5a
// GIVEN an outdated draft on new 2 at V1
// WHEN !482 is opened again and answered with V1
// THEN there is one MoveDrafts to V1 with it
// WHEN the answer is new 2
// THEN it is not outdated
#[test]
fn an_outdated_draft_is_looked_for_again() {
    let lost = Draft {
        outdated: true,
        ..on_token()
    };
    let mut state = kept_at(refs(), &[lost]);
    let draft = drafts(&state)[0].clone();

    let (effects, _) = opened_again(&mut state, refs());

    let job_id = the_move(&effects, refs(), slice::from_ref(&draft));

    let found = Some(on_line("src/token.rs", 2));
    moved(&mut state, job_id, refs(), vec![(draft.clone(), found)]);

    assert_eq!(
        drafts(&state),
        [Draft {
            outdated: false,
            ..draft
        }]
    );
}

// AC 6
// GIVEN the MoveDrafts to V2 for the draft on new 2, not answered
// WHEN its text is changed to "Why not?" and the answer is new 3
// THEN the new text is on new 3
// WHEN it is deleted and the answer comes
// THEN there is no draft and no effect
// WHEN !482 is opened again and answered with V3, and the answer to V2 comes
// THEN nothing changes
// AND the answer of the job to V3 moves it to new 4
// GIVEN two MoveDrafts to V2 for the draft, the first answered with new 3
// WHEN the second is answered None
// THEN the draft stays on new 3, not outdated
#[test]
fn an_answer_for_a_draft_that_changed_is_dropped() {
    let asked = || {
        let mut state = kept_at(refs(), &[on_token()]);
        let draft = drafts(&state)[0].clone();
        let (effects, _) = opened_again(&mut state, v2());
        let job_id = the_move(&effects, v2(), slice::from_ref(&draft));
        (state, job_id, draft)
    };
    let new_three = |draft: &Draft| vec![(draft.clone(), Some(on_line("src/token.rs", 3)))];

    let (mut state, job_id, draft) = asked();
    let review_id = review(&state).review_id;
    let edited = DraftInput {
        draft_id: Some(draft.draft_id),
        ..input(draft.anchor.clone(), "Why not?")
    };
    ui(&mut state, UiMsg::SaveDraft(review_id, edited));
    moved(&mut state, job_id, v2(), new_three(&draft));

    let found = drafts(&state);
    assert_eq!(
        (&*found[0].body, &found[0].anchor),
        ("Why not?", &on_line("src/token.rs", 3))
    );

    let (mut state, job_id, draft) = asked();
    let review_id = review(&state).review_id;
    ui(&mut state, UiMsg::DeleteDraft(review_id, draft.draft_id));

    let effects = moved(&mut state, job_id, v2(), new_three(&draft));

    assert!(drafts(&state).is_empty());
    assert!(effects.is_empty(), "{effects:?}");

    let (mut state, job_id, draft) = asked();
    let v3 = DiffRefs {
        head_sha: "m".repeat(40).into(),
        ..refs()
    };
    let (effects, _) = opened_again(&mut state, v3.clone());
    let newer_id = the_move(&effects, v3.clone(), slice::from_ref(&draft));

    let effects = moved(&mut state, job_id, v2(), new_three(&draft));

    assert_eq!(drafts(&state), slice::from_ref(&draft));
    assert!(effects.is_empty(), "{effects:?}");

    let found = Some(on_line("src/token.rs", 4));
    moved(&mut state, newer_id, v3.clone(), vec![(draft, found)]);

    let found = drafts(&state);
    assert_eq!(
        (&found[0].anchor, &found[0].at),
        (&on_line("src/token.rs", 4), &Some(v3))
    );

    let (mut state, first_id, draft) = asked();
    let (effects, _) = opened_again(&mut state, v2());
    let second_id = the_move(&effects, v2(), slice::from_ref(&draft));
    moved(&mut state, first_id, v2(), new_three(&draft));
    let kept = drafts(&state);

    let effects = moved(&mut state, second_id, v2(), vec![(draft, None)]);

    assert_eq!(drafts(&state), kept);
    assert_eq!(kept[0].anchor, on_line("src/token.rs", 3));
    assert!(!kept[0].outdated);
    assert!(effects.is_empty(), "{effects:?}");
}

// AC 7
// GIVEN the draft on new 2 at V1 on its way as a post
// WHEN V2 opens, and the post is Refused("x")
// THEN there is no MoveDrafts
// WHEN DismissPost comes
// THEN there is one with the draft
// GIVEN drafts on src/token.rs and src/log.rs with a MoveDrafts to V2 under way
// WHEN a post of the first starts and the answer comes
// THEN the first stays as it is, and the other has moved
#[test]
fn a_draft_on_its_way_is_not_moved() {
    let mut state = kept_at(refs(), &[on_token()]);
    let review_id = review(&state).review_id;
    let again = |draft: &Draft| DraftInput {
        draft_id: Some(draft.draft_id),
        ..input(draft.anchor.clone(), &draft.body)
    };
    let message = UiMsg::PostNow(review_id, again(&drafts(&state)[0]));
    let (job_id, ..) = the_post(&ui(&mut state, message));

    let (effects, _) = opened_again(&mut state, v2());
    assert!(move_jobs(&effects).is_empty(), "{effects:?}");
    let effects = posted(&mut state, job_id, Outcome::Refused("x".into()), None);
    assert!(move_jobs(&effects).is_empty(), "{effects:?}");

    let effects = ui(&mut state, UiMsg::DismissPost(job_id));

    the_move(&effects, v2(), &drafts(&state));

    let other = written(on_line("src/log.rs", 1), "And here?", Some(refs()));
    let mut state = kept_at(refs(), &[on_token(), other]);
    let sent = drafts(&state);
    let (effects, _) = opened_again(&mut state, v2());
    let move_id = the_move(&effects, v2(), &sent);
    let review_id = review(&state).review_id;
    the_post(&ui(&mut state, UiMsg::PostNow(review_id, again(&sent[0]))));

    let moves = vec![
        (sent[0].clone(), Some(on_line("src/token.rs", 3))),
        (sent[1].clone(), Some(on_line("src/log.rs", 2))),
    ];
    moved(&mut state, move_id, v2(), moves);

    let found = drafts(&state);
    assert_eq!(
        (&found[0].anchor, &found[0].at, found[0].outdated),
        (&sent[0].anchor, &sent[0].at, false)
    );
    assert_eq!(
        (&found[1].anchor, &found[1].at),
        (&on_line("src/log.rs", 2), &Some(v2()))
    );
}

// AC 8
// GIVEN the draft "Why?" on new 2 at V1 with sent 1136
// AND the list of V2 has your note 2000 "Why?" on new 3
// WHEN the answer moves the draft to new 3
// THEN there is no draft, and that is saved
#[test]
fn a_moved_draft_is_found_in_the_list() {
    let lost_answer = Draft {
        sent: Some(1136),
        ..on_token()
    };
    let mut state = kept_at(refs(), &[lost_answer]);
    let draft = drafts(&state)[0].clone();
    let (effects, threads_id) = opened_again(&mut state, v2());
    let job_id = the_move(&effects, v2(), slice::from_ref(&draft));
    let arrived = new_thread(2000, Spot::Diff(on_line("src/token.rs", 3)), "Why?");
    threads_arrive(&mut state, threads_id, list_with(arrived));
    assert_eq!(drafts(&state), slice::from_ref(&draft));

    let found = Some(on_line("src/token.rs", 3));
    let effects = moved(&mut state, job_id, v2(), vec![(draft, found)]);

    assert!(drafts(&state).is_empty());
    assert!(effects.contains(&saves(&state, &[])), "{effects:?}");
}

// AC 9
// GIVEN an outdated draft on new 2 at V1 with sent 1136
// WHEN SaveDraft comes with its id, src/log.rs new 9, the quote "x", no version and "new"
// THEN the draft has the body "new" and no sent, all else as before
#[test]
fn an_edit_keeps_the_place_of_the_draft() {
    let lost = Draft {
        sent: Some(1136),
        outdated: true,
        ..on_token()
    };
    let mut state = kept_at(refs(), &[lost]);
    let draft = drafts(&state)[0].clone();
    let review_id = review(&state).review_id;
    let edited = DraftInput {
        draft_id: Some(draft.draft_id),
        quote: "x".into(),
        ..input(on_line("src/log.rs", 9), "new")
    };

    ui(&mut state, UiMsg::SaveDraft(review_id, edited));

    assert_eq!(
        drafts(&state),
        [Draft {
            body: "new".into(),
            sent: None,
            ..draft
        }]
    );
}

// AC 10
// GIVEN !482 at V2
// WHEN PostNow is sent with a new comment written at V1
// THEN the call has V1
// WHEN it is sent with the id of an outdated draft of V1
// THEN the call has V1
// WHEN it is sent with a new comment without a version
// THEN the call has V2
#[test]
fn a_comment_is_posted_on_its_own_version() {
    let lost = Draft {
        outdated: true,
        ..on_token()
    };
    let version_of = |state: &mut State, input: DraftInput| {
        let review_id = review(state).review_id;
        let effects = ui(state, UiMsg::PostNow(review_id, input));
        the_post(&effects).1.diff_refs
    };

    let mut state = kept_at(v2(), &[]);
    let written_before = DraftInput {
        at: Some(refs()),
        ..input(on_line("src/token.rs", 2), "Why?")
    };
    assert_eq!(version_of(&mut state, written_before), refs());

    let mut state = kept_at(v2(), &[lost]);
    let known = DraftInput {
        draft_id: Some(drafts(&state)[0].draft_id),
        ..input(on_line("src/token.rs", 2), "Why?")
    };
    assert_eq!(version_of(&mut state, known), refs());

    let mut state = kept_at(v2(), &[]);
    let new = input(on_line("src/token.rs", 2), "Why?");
    assert_eq!(version_of(&mut state, new), v2());
}

// AC 10a
// GIVEN !482 at V2 whose threads still load, and an outdated draft of V1 on its way
// WHEN its post is Done(2000) with a list read for V1
// THEN the running load is cancelled and one new call Threads has V2
// WHEN the cancelled load answers all the same
// THEN no threads are shown
#[test]
fn a_comment_on_an_old_version_is_read_again() {
    let (mut state, job_id, threads_id) = opening_at(v2());
    diff_arrives(&mut state, job_id);
    drafts_read(
        &mut state,
        &[Draft {
            outdated: true,
            ..on_token()
        }],
    );
    let known = DraftInput {
        draft_id: Some(drafts(&state)[0].draft_id),
        ..input(on_line("src/token.rs", 2), "Why?")
    };
    let review_id = review(&state).review_id;
    let effects = ui(&mut state, UiMsg::PostNow(review_id, known));
    let (post_id, call, _) = the_post(&effects);
    assert_eq!(call.diff_refs, refs());

    let done = Outcome::Done(Some(2000));
    let effects = posted(&mut state, post_id, done, Some(Ok(list())));

    assert!(effects.contains(&Effect::Cancel(threads_id)), "{effects:?}");
    let calls = forge_calls(&effects);
    assert_eq!(calls.len(), 1, "{effects:?}");
    assert_eq!(
        calls[0].1,
        ForgeCall::Threads {
            from: from(),
            number: 482,
            diff_refs: v2(),
        }
    );

    threads_arrive(&mut state, threads_id, list());

    assert_eq!(review(&state).threads.found, None);
}

// AC 11
// GIVEN !482 at V2
// WHEN SaveDraft comes with a new comment written at V1
// THEN the draft keeps V1
// AND the effects are SaveDrafts and MoveDrafts to V2 with it
#[test]
fn a_draft_saved_late_is_moved() {
    let mut state = kept_at(v2(), &[]);
    let review_id = review(&state).review_id;
    let late = DraftInput {
        at: Some(refs()),
        ..input(on_line("src/token.rs", 2), "Why?")
    };

    let effects = ui(&mut state, UiMsg::SaveDraft(review_id, late));

    let kept = drafts(&state);
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].at, Some(refs()));
    assert_eq!(effects.len(), 2, "{effects:?}");
    assert!(effects.contains(&saves(&state, &kept)), "{effects:?}");
    the_move(&effects, v2(), &kept);
}

// AC 30b
// GIVEN two texts of command lines only, which GitLab may keep as they are
// THEN they compare as different, and each as equal to itself with other line ends
#[test]
fn texts_of_command_lines_only_differ() {
    let gitlab = |text| comparable(Forge::GitLab, text);
    assert_ne!(gitlab("/usr/bin is gone"), gitlab("/etc is gone"));
    assert_eq!(gitlab("/a\r\n/b\r\n"), gitlab("/a\n/b"));
}
