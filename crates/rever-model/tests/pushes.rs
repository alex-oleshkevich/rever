use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rever_model::{
    Account, Anchor, Commit, DiffRefs, Draft, DraftId, DraftInput, Effect, FileDiff, FileKind,
    FileStatus, Forge, ForgeCall, ForgeReply, GitJob, GitOutput, JobId, LineRef, LineSide, Load,
    MrInfo, MrState, Msg, Note, Outcome, Past, PostReply, Push, Pushes, Rebase, Refresh, Remote,
    Repo, Review, ReviewId, SavedReview, Settings, Since, Source, Spot, State, SubmitInput, Target,
    Thread, ThreadList, ThreadSource, UiMsg, Verdict, commit_span, compare, first_new_push,
    new_target, update,
};

const GITLAB: &str = "https://gitlab.com";

type Write = fn(ReviewId) -> UiMsg;

fn ui(state: &mut State, msg: UiMsg) -> Vec<Effect> {
    update(state, Msg::Ui(msg))
}

fn sha(digit: &str) -> Arc<str> {
    digit.repeat(40).into()
}

fn refs() -> DiffRefs {
    DiffRefs {
        base_sha: sha("b"),
        start_sha: sha("s"),
        head_sha: sha("h"),
    }
}

fn v2() -> DiffRefs {
    DiffRefs {
        head_sha: sha("n"),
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

fn list() -> ThreadList {
    ThreadList {
        me: Some(7),
        threads: vec![Arc::new(Thread {
            thread_id: sha("3"),
            source: ThreadSource::Discussion,
            spot: Spot::Diff(Anchor::Line {
                path: "src/token.rs".into(),
                start: LineRef {
                    side: LineSide::New,
                    line: 2,
                },
                end: LineRef {
                    side: LineSide::New,
                    line: 2,
                },
            }),
            resolved: Some(false),
            can_resolve: true,
            notes: vec![Note {
                note_id: 1130,
                author_id: 7,
                author: "dan".into(),
                internal: false,
                shown: "Should this retry more than once?".into(),
                body: "Should this retry more than once?".into(),
            }],
        })]
        .into(),
    }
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

fn commit(digit: &str) -> Commit {
    Commit {
        sha: sha(digit),
        subject: format!("Commit {digit}").into(),
    }
}

fn two_commits() -> Arc<[Commit]> {
    Arc::from([commit("h"), commit("a")])
}

fn four_commits() -> Arc<[Commit]> {
    Arc::from([commit("4"), commit("3"), commit("2"), commit("1")])
}

fn review(state: &State) -> Arc<Review> {
    state.reviews.values().next().cloned().expect("a review")
}

fn review_id(state: &State) -> ReviewId {
    review(state).review_id
}

fn notices(state: &State) -> Vec<String> {
    state
        .notices
        .iter()
        .map(|notice| notice.text.to_string())
        .collect()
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

fn forge_calls(effects: &[Effect]) -> Vec<(JobId, ForgeCall)> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Forge(job_id, call) => Some((*job_id, call.clone())),
            _ => None,
        })
        .collect()
}

fn open_mr(state: &mut State) -> JobId {
    let project_id = state.projects[0].project_id;
    let effects = ui(state, UiMsg::OpenMr(project_id, "!482".into()));
    forge_calls(&effects).first().expect("an OpenMr call").0
}

fn asking() -> (State, JobId) {
    let mut state = State::default();
    update(
        &mut state,
        Msg::Settings(Ok(Settings {
            accounts: vec![Account {
                url: GITLAB.into(),
                forge: Forge::GitLab,
                ca: None,
            }],
            ..Settings::default()
        })),
    );
    open_repo(&mut state);
    let job_id = open_mr(&mut state);
    (state, job_id)
}

fn opened_with(state: &mut State, job_id: JobId, pushes: Pushes) -> Vec<Effect> {
    update(
        state,
        Msg::Forge(job_id, Ok(ForgeReply::Opened(refs(), info(), pushes))),
    )
}

fn opened(state: &mut State, job_id: JobId) -> Vec<Effect> {
    opened_with(state, job_id, Pushes::Unread)
}

fn git_answers(state: &mut State, job_id: JobId, commits: Option<Arc<[Commit]>>) -> Vec<Effect> {
    update(
        state,
        Msg::Git(
            job_id,
            Ok(GitOutput::Review {
                files: Arc::from([file("src/log.rs"), file("src/token.rs")]),
                commits,
                staging: None,
            }),
        ),
    )
}

fn loading_job(state: &State) -> JobId {
    match review(state).load {
        Load::Loading { job_id } => job_id,
        ref load => panic!("the review isn't loading: {load:?}"),
    }
}

fn arrives(state: &mut State, job_id: JobId, commits: Arc<[Commit]>) {
    let effects = opened(state, job_id);
    let threads_id = forge_calls(&effects).first().expect("a Threads call").0;
    git_answers(state, job_id, Some(commits));
    update(
        state,
        Msg::Forge(threads_id, Ok(ForgeReply::Threads(list()))),
    );
}

fn unread_with(commits: Arc<[Commit]>) -> State {
    let (mut state, job_id) = asking();
    arrives(&mut state, job_id, commits);
    state
}

fn read(state: &mut State, drafts: &[Draft], reviewed: Option<&str>) -> Vec<Effect> {
    let review_id = review_id(state);
    let saved = SavedReview {
        drafts: drafts.into(),
        reviewed: reviewed.map(sha),
        ..SavedReview::default()
    };
    update(state, Msg::ReviewState(review_id, saved))
}

fn draft() -> Draft {
    Draft {
        draft_id: DraftId::default(),
        anchor: Anchor::General,
        quote: "".into(),
        body: "Why?".into(),
        sent: None,
        at: None,
        outdated: false,
    }
}

fn loaded(drafts: &[Draft]) -> State {
    let mut state = unread_with(two_commits());
    read(&mut state, drafts, None);
    state
}

fn check(state: &mut State) {
    let review_id = review_id(state);
    let effects = ui(state, UiMsg::CheckSubmit(review_id));
    for (job_id, call) in forge_calls(&effects) {
        let reply = match call {
            ForgeCall::DraftNotes { .. } => ForgeReply::DraftNotes {
                browser: Arc::from([]),
                lost: Arc::from([]),
                verdicts: Arc::from([Verdict::Comment, Verdict::Approve]),
                posted: Arc::from([]),
            },
            ForgeCall::Threads { .. } => ForgeReply::Threads(list()),
            call => panic!("unexpected call: {call:?}"),
        };
        update(state, Msg::Forge(job_id, Ok(reply)));
    }
}

fn the_post(effects: &[Effect]) -> JobId {
    let posts: Vec<_> = effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Post(job_id, ..) => Some(*job_id),
            _ => None,
        })
        .collect();
    assert_eq!(posts.len(), 1, "{effects:?}");
    posts[0]
}

fn submit(state: &mut State, verdict: Verdict) -> JobId {
    check(state);
    let review = review(state);
    let input = SubmitInput {
        draft_ids: review.drafts.iter().map(|draft| draft.draft_id).collect(),
        browser: Vec::new(),
        summary: "".into(),
        verdict,
    };
    the_post(&ui(state, UiMsg::Submit(review.review_id, input)))
}

fn submitting() -> (State, JobId) {
    let mut state = loaded(&[draft()]);
    let job_id = submit(&mut state, Verdict::Comment);
    (state, job_id)
}

fn posted(state: &mut State, job_id: JobId, outcome: Outcome) -> Vec<Effect> {
    let reply = PostReply {
        outcome,
        threads: Some(Ok(list())),
    };
    update(state, Msg::Posted(job_id, reply))
}

fn saved_reviewed(effects: &[Effect]) -> Vec<(PathBuf, u64, String)> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::SaveReviewed(repo, Target::Mr { number, .. }, head) => {
                Some((repo.to_path_buf(), *number, head.to_string()))
            }
            Effect::SaveReviewed(..) => panic!("not for a merge request: {effect:?}"),
            _ => None,
        })
        .collect()
}

fn head_saved() -> Vec<(PathBuf, u64, String)> {
    vec![(PathBuf::from("/r"), 482, "h".repeat(40))]
}

fn find_new(effects: &[Effect]) -> Vec<(JobId, PathBuf, Arc<str>, DiffRefs)> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Git(job_id, GitJob::FindNew { repo, reviewed, to }) => {
                Some((*job_id, repo.to_path_buf(), reviewed.clone(), to.clone()))
            }
            _ => None,
        })
        .collect()
}

fn only_find_new(effects: &[Effect], reviewed: &str, to: DiffRefs) -> JobId {
    let found = find_new(effects);
    assert_eq!(found.len(), 1, "{effects:?}");
    let (job_id, repo, named, version) = found[0].clone();
    assert_eq!(repo, Path::new("/r"));
    assert_eq!(named, sha(reviewed));
    assert_eq!(version, to);
    job_id
}

fn since(new: &[&str], rewritten: bool) -> Since {
    Since {
        new: Arc::new(new.iter().map(|digit| sha(digit)).collect::<BTreeSet<_>>()),
        rewritten,
    }
}

fn answer_new(state: &mut State, job_id: JobId, to: DiffRefs, found: Since) {
    update(
        state,
        Msg::Git(
            job_id,
            Ok(GitOutput::New {
                reviewed: sha("a"),
                to,
                since: found,
            }),
        ),
    );
}

fn move_to_v2(state: &mut State) -> Vec<Effect> {
    let review_id = review_id(state);
    let effects = ui(state, UiMsg::Refresh(review_id));
    let job_id = forge_calls(&effects)
        .iter()
        .find(|(_, call)| matches!(call, ForgeCall::Refresh { .. }))
        .expect("a Refresh call")
        .0;
    let mut effects = update(
        state,
        Msg::Forge(
            job_id,
            Ok(ForgeReply::Refreshed(v2(), info(), Some(list()), None)),
        ),
    );
    let load_id = effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Git(job_id, GitJob::LoadReview { .. }) => Some(*job_id),
            _ => None,
        })
        .expect("a load job");
    let commits: Arc<[Commit]> = Arc::from([commit("n"), commit("h"), commit("a")]);
    effects.extend(git_answers(state, load_id, Some(commits)));
    assert_eq!(review(state).diff_refs, Some(v2()));
    effects
}

// AC 1: a submit that ends well saves the head it was for
// GIVEN !482 at refs() with a submit of one draft on its way
// WHEN it ends with Done(None)
// THEN one SaveReviewed for "/r", !482 and "h" forty times
// AND past.reviewed is that head, and there is no FindNew
// AND the same with Partly("x"), and with a submit of Approve without a draft
#[test]
fn a_submit_that_ends_well_saves_the_head() {
    let ends = [
        (vec![draft()], Verdict::Comment, Outcome::Done(None)),
        (vec![draft()], Verdict::Comment, Outcome::Partly("x".into())),
        (Vec::new(), Verdict::Approve, Outcome::Done(None)),
    ];
    for (drafts, verdict, outcome) in ends {
        let case = format!("{verdict:?} {outcome:?}");
        let mut state = loaded(&drafts);
        let job_id = submit(&mut state, verdict);

        let effects = posted(&mut state, job_id, outcome);

        assert_eq!(saved_reviewed(&effects), head_saved(), "{case}");
        assert_eq!(review(&state).past.reviewed, Some(sha("h")), "{case}");
        assert_eq!(find_new(&effects), [], "{case}");
    }
}

// AC 2: nothing else counts as a review
// GIVEN the same submit
// WHEN it ends with Refused("x"), Unknown("x"), Changed, Moved or Missing(1, [])
// THEN no SaveReviewed and past.reviewed is None
// AND the same for a PostNow, a Resolve and a DeleteNote that end with Done
#[test]
fn no_other_end_saves_the_head() {
    let ends = [
        Outcome::Refused("x".into()),
        Outcome::Unknown("x".into()),
        Outcome::Changed,
        Outcome::Moved,
        Outcome::Missing(1, Arc::from([])),
    ];
    for outcome in ends {
        let case = format!("{outcome:?}");
        let (mut state, job_id) = submitting();

        let effects = posted(&mut state, job_id, outcome);

        assert_eq!(saved_reviewed(&effects), [], "{case}");
        assert_eq!(review(&state).past.reviewed, None, "{case}");
    }

    let writes: [(&str, Write, Outcome); 3] = [
        (
            "PostNow",
            |review_id| {
                let input = DraftInput {
                    draft_id: None,
                    anchor: Anchor::General,
                    quote: "".into(),
                    body: "Now".into(),
                    at: None,
                };
                UiMsg::PostNow(review_id, input)
            },
            Outcome::Done(Some(2000)),
        ),
        (
            "Resolve",
            |review_id| UiMsg::Resolve(review_id, sha("3"), true),
            Outcome::Done(None),
        ),
        (
            "DeleteNote",
            |review_id| UiMsg::DeleteNote(review_id, sha("3"), 1130),
            Outcome::Done(None),
        ),
    ];
    for (case, write, outcome) in writes {
        let mut state = loaded(&[]);
        let review_id = review_id(&state);
        let job_id = the_post(&ui(&mut state, write(review_id)));

        let effects = posted(&mut state, job_id, outcome);

        assert_eq!(saved_reviewed(&effects), [], "{case}");
        assert_eq!(review(&state).past.reviewed, None, "{case}");
    }
}

// AC 3: a submit that ends after the review was left is saved all the same
// GIVEN the submit, then the uncommitted changes opened
// WHEN Done(None) comes
// THEN one SaveReviewed for !482
// AND the open review's past is the default
#[test]
fn a_submit_that_ends_after_the_review_was_left_is_saved() {
    let (mut state, job_id) = submitting();
    let project_id = state.projects[0].project_id;
    ui(
        &mut state,
        UiMsg::OpenReview(project_id, Target::WorkingTree),
    );

    let effects = posted(&mut state, job_id, Outcome::Done(None));

    assert_eq!(saved_reviewed(&effects), head_saved());
    assert_eq!(review(&state).target, Target::WorkingTree);
    assert_eq!(review(&state).past, Past::default());
}

// AC 4: a push while the submit runs: the submitted version is saved
// GIVEN the MR moved to v2() by a refresh while a submit for refs() runs
// WHEN Done(None) comes
// THEN the saved head is "h" forty times
// AND there is one FindNew of "h" forty times against v2()
#[test]
fn a_push_during_the_submit_saves_the_submitted_head() {
    let (mut state, job_id) = submitting();
    move_to_v2(&mut state);

    let effects = posted(&mut state, job_id, Outcome::Done(None));

    assert_eq!(saved_reviewed(&effects), head_saved());
    assert_eq!(review(&state).past.reviewed, Some(sha("h")));
    only_find_new(&effects, "h", v2());
}

// AC 5: the reviewed head is looked up whichever comes first, the MR or the review's file
// GIVEN Opened(refs()) and the review's file with reviewed "a" forty times, in either order
// THEN exactly one FindNew of "/r", "a" forty times and refs()
// AND none with reviewed None, or "h" forty times
#[test]
fn the_new_commits_are_looked_up_in_either_order() {
    for reviewed in [Some("a"), None, Some("h")] {
        for file_first in [true, false] {
            let case = format!("{reviewed:?}, the file first: {file_first}");
            let (mut state, job_id) = asking();

            let effects = if file_first {
                let mut effects = read(&mut state, &[], reviewed);
                effects.extend(opened(&mut state, job_id));
                effects
            } else {
                let mut effects = opened(&mut state, job_id);
                effects.extend(read(&mut state, &[], reviewed));
                effects
            };

            if reviewed == Some("a") {
                only_find_new(&effects, "a", refs());
            } else {
                assert_eq!(find_new(&effects), [], "{case}");
            }
        }
    }
}

// AC 6: the file read late doesn't undo the submit
// GIVEN a submit on its way, and !482 left and opened again
// AND the submit ended before the review's file is read
// WHEN the file brings reviewed "a" forty times
// THEN past.reviewed stays "h" forty times
#[test]
fn a_late_file_keeps_the_head_of_the_submit() {
    let (mut state, job_id) = submitting();
    let project_id = state.projects[0].project_id;
    ui(
        &mut state,
        UiMsg::OpenReview(project_id, Target::WorkingTree),
    );
    let open_id = open_mr(&mut state);
    arrives(&mut state, open_id, two_commits());
    posted(&mut state, job_id, Outcome::Done(None));
    assert_eq!(review(&state).past.reviewed, Some(sha("h")));

    read(&mut state, &[], Some("a"));

    assert_eq!(review(&state).past.reviewed, Some(sha("h")));
}

// AC 7: an answer for an older version is dropped
// GIVEN FindNew for refs() on its way
// WHEN the MR moves to v2() and the old answer comes
// THEN past.since is the default
// WHEN the answer for v2() comes
// THEN it is taken
#[test]
fn an_answer_for_an_older_version_is_dropped() {
    let mut state = unread_with(two_commits());
    let old_id = only_find_new(&read(&mut state, &[], Some("a")), "a", refs());
    let new_id = only_find_new(&move_to_v2(&mut state), "a", v2());

    answer_new(&mut state, old_id, refs(), since(&["h"], true));

    assert_eq!(review(&state).past.since, Since::default());

    answer_new(&mut state, new_id, v2(), since(&["n"], false));

    assert_eq!(review(&state).past.since, since(&["n"], false));
}

// AC 7b: the dots of the old version leave with it
// GIVEN past.since of refs() is known
// WHEN the MR moves to v2() and git hasn't answered yet
// THEN past.since is the default
#[test]
fn a_new_version_starts_without_the_old_dots() {
    let mut state = unread_with(two_commits());
    let job_id = only_find_new(&read(&mut state, &[], Some("a")), "a", refs());
    answer_new(&mut state, job_id, refs(), since(&["h"], true));
    assert_eq!(review(&state).past.since, since(&["h"], true));

    move_to_v2(&mut state);

    assert_eq!(review(&state).past.since, Since::default());
}

// AC 7a: an answer for the head reviewed before a submit is dropped
// GIVEN FindNew for "a" at refs() on its way
// WHEN a submit at refs() ends well and then the answer comes
// THEN past.since is the default
#[test]
fn an_answer_for_an_older_review_is_dropped() {
    let mut state = unread_with(two_commits());
    let job_id = only_find_new(&read(&mut state, &[draft()], Some("a")), "a", refs());
    let post_id = submit(&mut state, Verdict::Comment);
    posted(&mut state, post_id, Outcome::Done(None));
    assert_eq!(review(&state).past.reviewed, Some(sha("h")));

    answer_new(&mut state, job_id, refs(), since(&["h"], false));

    assert_eq!(review(&state).past.since, Since::default());
}

// AC 8: which commits "since last review" checks
// GIVEN commits 4, 3, 2, 1, newest first
// THEN new {4, 3} is the range 3 to 4, {4} is commit 4
// AND all four is the history, and {4, 1} is the history
// AND {} is None, {} rewritten is the history, {4} rewritten is the history
#[test]
fn the_new_commits_pick_the_target() {
    let state = unread_with(four_commits());
    let history = review(&state).history.clone();
    let range = Target::Range {
        from: sha("3"),
        to: sha("4"),
    };
    let cases: [(&[&str], bool, Option<Target>); 7] = [
        (&["4", "3"], false, Some(range)),
        (&["4"], false, Some(Target::Commit { sha: sha("4") })),
        (&["4", "3", "2", "1"], false, Some(history.clone())),
        (&["4", "1"], false, Some(history.clone())),
        (&[], false, None),
        (&[], true, Some(history.clone())),
        (&["4"], true, Some(history.clone())),
    ];

    for (new, rewritten, target) in cases {
        let mut shown = (*review(&state)).clone();
        shown.past.since = since(new, rewritten);

        assert_eq!(new_target(&shown), target, "{new:?} {rewritten}");
    }
}

// AC 9: checking commits keeps what is new
// GIVEN since.new {4}
// WHEN a commit is unchecked, then all are shown again
// THEN past is the same and there is no FindNew
#[test]
fn checking_commits_keeps_what_is_new() {
    let mut state = unread_with(four_commits());
    let job_id = only_find_new(&read(&mut state, &[], Some("a")), "a", refs());
    answer_new(&mut state, job_id, refs(), since(&["4"], false));
    let past = review(&state).past.clone();
    assert_eq!(past.since, since(&["4"], false));
    let history = review(&state).history.clone();
    let project_id = state.projects[0].project_id;

    let unchecked = UiMsg::CheckCommit(review_id(&state), sha("1"), false);
    let mut effects = ui(&mut state, unchecked);
    let job_id = loading_job(&state);
    effects.extend(git_answers(&mut state, job_id, None));

    assert_ne!(review(&state).target, history);
    assert_eq!(review(&state).past, past);

    effects.extend(ui(
        &mut state,
        UiMsg::OpenReview(project_id, history.clone()),
    ));
    let job_id = loading_job(&state);
    effects.extend(git_answers(&mut state, job_id, Some(four_commits())));

    assert_eq!(review(&state).target, history);
    assert_eq!(review(&state).past, past);
    assert_eq!(find_new(&effects), []);
}

// AC 10: a failed look for new commits is silent
// GIVEN !482 with a reviewed head
// WHEN FindNew answers Err("x")
// THEN no notice, past.since is the default, and the diff stays
#[test]
fn a_failed_look_for_new_commits_is_silent() {
    let mut state = unread_with(two_commits());
    let job_id = only_find_new(&read(&mut state, &[], Some("a")), "a", refs());
    let files = review(&state).files.clone();

    update(&mut state, Msg::Git(job_id, Err("x".into())));

    assert_eq!(notices(&state), Vec::<String>::new());
    assert_eq!(review(&state).past.since, Since::default());
    assert_eq!(review(&state).files, files);
    assert_eq!(review(&state).load, Load::Ready);
}

fn push(number: u32, head: &str) -> Push {
    Push {
        number,
        at: "".into(),
        diff_refs: DiffRefs {
            head_sha: sha(head),
            ..refs()
        },
    }
}

fn listed(numbers: &[u32]) -> Pushes {
    let pushes: Vec<Push> = numbers
        .iter()
        .map(|number| push(*number, &number.to_string()))
        .collect();
    Pushes::Listed(pushes.into())
}

fn one_and_three(rebase: Rebase) -> Target {
    Target::Pushes {
        from: push(1, "1"),
        to: push(3, "3"),
        rebase,
    }
}

fn with_pushes(drafts: &[Draft]) -> State {
    let (mut state, job_id) = asking();
    let effects = opened_with(&mut state, job_id, listed(&[3, 2, 1]));
    let threads_id = forge_calls(&effects).first().expect("a Threads call").0;
    git_answers(&mut state, job_id, Some(two_commits()));
    update(
        &mut state,
        Msg::Forge(threads_id, Ok(ForgeReply::Threads(list()))),
    );
    read(&mut state, drafts, Some("a"));
    state
}

fn open_target(state: &mut State, target: Target) -> Vec<Effect> {
    let project_id = state.projects[0].project_id;
    ui(state, UiMsg::OpenReview(project_id, target))
}

fn fetch_pushes(effects: &[Effect]) -> Vec<(JobId, u64, [Arc<str>; 2])> {
    forge_calls(effects)
        .into_iter()
        .filter_map(|(job_id, call)| match call {
            ForgeCall::FetchPushes { number, heads, .. } => Some((job_id, number, heads)),
            _ => None,
        })
        .collect()
}

fn the_fetch(effects: &[Effect]) -> JobId {
    let found = fetch_pushes(effects);
    assert_eq!(found.len(), 1, "{effects:?}");
    found[0].0
}

fn loads(effects: &[Effect]) -> Vec<(JobId, Target, bool)> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Git(
                job_id,
                GitJob::LoadReview {
                    target,
                    hide_whitespace,
                    ..
                },
            ) => Some((*job_id, target.clone(), *hide_whitespace)),
            _ => None,
        })
        .collect()
}

fn fetched(state: &mut State, job_id: JobId) -> Vec<Effect> {
    update(state, Msg::Forge(job_id, Ok(ForgeReply::Fetched)))
}

fn compared_files() -> Arc<[Arc<FileDiff>]> {
    Arc::from([file("src/token.rs")])
}

fn compared(state: &mut State, job_id: JobId, conflicts: bool) {
    update(
        state,
        Msg::Git(
            job_id,
            Ok(GitOutput::Compared {
                files: compared_files(),
                conflicts,
            }),
        ),
    );
}

fn compare_to(state: &mut State, target: Target, conflicts: bool) {
    let job_id = the_fetch(&open_target(state, target));
    fetched(state, job_id);
    compared(state, job_id, conflicts);
    assert_eq!(review(state).load, Load::Ready);
}

fn comparing(drafts: &[Draft]) -> State {
    let mut state = with_pushes(drafts);
    compare_to(&mut state, one_and_three(Rebase::Hidden), false);
    state
}

fn refresh(state: &mut State) -> JobId {
    let review_id = review_id(state);
    let effects = ui(state, UiMsg::Refresh(review_id));
    forge_calls(&effects)
        .iter()
        .find(|(_, call)| matches!(call, ForgeCall::Refresh { .. }))
        .expect("a Refresh call")
        .0
}

fn refreshed(state: &mut State, to: DiffRefs, pushes: Pushes) -> Vec<Effect> {
    let job_id = refresh(state);
    let reply = ForgeReply::Refreshed(to, info(), Some(list()), Some(pushes));
    update(state, Msg::Forge(job_id, Ok(reply)))
}

// AC 23: the lower number is the older side
// GIVEN pushes 1 and 3
// THEN compare(3, 1) and compare(1, 3) are both from 1 to 3 with Hidden
#[test]
fn the_older_push_is_compared_from() {
    let (first, third) = (push(1, "1"), push(3, "3"));

    assert_eq!(compare(&third, &first), one_and_three(Rebase::Hidden));
    assert_eq!(compare(&first, &third), one_and_three(Rebase::Hidden));
}

// AC 24: a comparison keeps what belongs to the MR and fetches the pushes first
// GIVEN !482 with commits, drafts, threads and past
// WHEN OpenReview of pushes 1 to 3, Hidden
// THEN one effect loads: FetchPushes for !482 with the heads of 1 and 3
// AND history, commits, drafts, threads, diff_refs and past are the old ones
// AND commit_span and shown_version() are None
#[test]
fn opening_a_comparison_fetches_the_pushes() {
    let mut state = with_pushes(&[draft()]);
    let old = review(&state);

    let effects = open_target(&mut state, one_and_three(Rebase::Hidden));

    let calls = fetch_pushes(&effects);
    assert_eq!(calls.len(), 1, "{effects:?}");
    assert_eq!((calls[0].1, &calls[0].2), (482, &[sha("1"), sha("3")]));
    assert_eq!(forge_calls(&effects).len(), 1, "{effects:?}");
    assert_eq!(loads(&effects), []);

    let new = review(&state);
    assert_eq!(new.target, one_and_three(Rebase::Hidden));
    assert_eq!(new.history, old.history);
    assert_eq!(new.commits, old.commits);
    assert_eq!(new.drafts, old.drafts);
    assert_eq!(new.threads.found, old.threads.found);
    assert_eq!(new.diff_refs, Some(refs()));
    assert_eq!(new.past, old.past);
    assert_eq!(new.past.pushes, listed(&[3, 2, 1]));
    assert_eq!(commit_span(&new), None);
    assert_eq!(new.shown_version(), None);
}

// AC 25: the diff starts once the commits have arrived
// GIVEN a comparison of 1 and 3 being fetched
// WHEN Fetched comes
// THEN one LoadReview of that target with the same job
// WHEN HideWhitespace(true) came before it
// THEN the first job is cancelled and a new FetchPushes goes out
// AND its LoadReview hides whitespace, and the first job's late answer changes nothing
#[test]
fn the_comparison_loads_after_the_fetch() {
    let mut state = with_pushes(&[]);
    let job_id = the_fetch(&open_target(&mut state, one_and_three(Rebase::Hidden)));

    let effects = fetched(&mut state, job_id);

    assert_eq!(
        loads(&effects),
        [(job_id, one_and_three(Rebase::Hidden), false)]
    );

    let mut state = with_pushes(&[]);
    let first_id = the_fetch(&open_target(&mut state, one_and_three(Rebase::Hidden)));

    let effects = ui(&mut state, UiMsg::HideWhitespace(true));

    assert!(effects.contains(&Effect::Cancel(first_id)), "{effects:?}");
    assert_eq!(loads(&effects), []);
    let second_id = the_fetch(&effects);
    assert_ne!(second_id, first_id);

    let before = review(&state);
    assert_eq!(fetched(&mut state, first_id), []);
    assert_eq!(review(&state), before);

    let effects = fetched(&mut state, second_id);
    assert_eq!(
        loads(&effects),
        [(second_id, one_and_three(Rebase::Hidden), true)]
    );
}

// AC 26: a conflict is remembered in the target
// GIVEN the LoadReview of 1 to 3 on its way
// WHEN Compared comes without conflicts
// THEN Ready with the files and Hidden
// WHEN it comes with conflicts
// THEN the target is Conflicts and history is unchanged
// AND the next reload keeps Conflicts
#[test]
fn a_conflict_stays_in_the_target() {
    let state = comparing(&[]);
    assert_eq!(review(&state).files, compared_files());
    assert_eq!(review(&state).target, one_and_three(Rebase::Hidden));

    let mut state = with_pushes(&[]);
    let history = review(&state).history.clone();
    compare_to(&mut state, one_and_three(Rebase::Hidden), true);

    assert_eq!(review(&state).files, compared_files());
    assert_eq!(review(&state).target, one_and_three(Rebase::Conflicts));
    assert_eq!(review(&state).history, history);

    let job_id = the_fetch(&ui(&mut state, UiMsg::HideWhitespace(true)));
    let effects = fetched(&mut state, job_id);
    assert_eq!(
        loads(&effects),
        [(job_id, one_and_three(Rebase::Conflicts), true)]
    );
}

// AC 27: a failed fetch can be left or retried
// GIVEN a comparison of 1 and 3 being fetched
// WHEN the fetch fails with "x"
// THEN the load is Failed("x")
// AND OpenReview(history) loads the MR without a FetchPushes
// WHEN the same comparison is opened again instead
// THEN diff_refs is kept and a later Refresh sends its call
#[test]
fn a_failed_fetch_can_be_left_or_retried() {
    let failing = || {
        let mut state = with_pushes(&[]);
        let job_id = the_fetch(&open_target(&mut state, one_and_three(Rebase::Hidden)));
        update(&mut state, Msg::Forge(job_id, Err("x".into())));
        assert_eq!(review(&state).load, Load::Failed("x".into()));
        state
    };

    let mut state = failing();
    let history = review(&state).history.clone();
    let effects = open_target(&mut state, history);
    assert_eq!(fetch_pushes(&effects), []);
    let targets: Vec<Target> = loads(&effects).into_iter().map(|load| load.1).collect();
    let version = Target::Branch {
        base: sha("b"),
        head: sha("h"),
    };
    assert_eq!(targets, [version]);

    let mut state = failing();
    the_fetch(&open_target(&mut state, one_and_three(Rebase::Hidden)));
    assert_eq!(review(&state).diff_refs, Some(refs()));
    refresh(&mut state);
}

// E29 AC 149: an empty list doesn't take away the pushes
// GIVEN 3, 2 and 1 listed
// WHEN a refresh brings an empty list
// THEN the list is still there
#[test]
fn an_empty_list_keeps_the_pushes() {
    let mut state = with_pushes(&[]);

    refreshed(&mut state, refs(), listed(&[]));

    assert_eq!(review(&state).past.pushes, listed(&[3, 2, 1]));
}

// AC 28: a refresh brings the new list of pushes
// GIVEN 1 and 3 compared
// WHEN a refresh brings the same version and a list
// THEN the target stays and the list is the new one
// AND a failed list leaves the old one
// WHEN it brings v2()
// THEN after git's answer the target is the history and the list is the new one
// AND one FindNew goes out
#[test]
fn a_refresh_brings_the_pushes() {
    let mut state = comparing(&[]);

    refreshed(&mut state, refs(), listed(&[4, 3, 2, 1]));

    assert_eq!(review(&state).target, one_and_three(Rebase::Hidden));
    assert_eq!(review(&state).past.pushes, listed(&[4, 3, 2, 1]));

    refreshed(&mut state, refs(), Pushes::Failed("x".into()));

    assert_eq!(review(&state).past.pushes, listed(&[4, 3, 2, 1]));

    let mut state = comparing(&[]);
    let history = review(&state).history.clone();
    let effects = refreshed(&mut state, v2(), listed(&[4, 3, 2, 1]));
    let load_id = loads(&effects).first().expect("a load job").0;
    let commits: Arc<[Commit]> = Arc::from([commit("n"), commit("h"), commit("a")]);

    let effects = git_answers(&mut state, load_id, Some(commits));

    assert_eq!(review(&state).target, history);
    assert_eq!(review(&state).past.pushes, listed(&[4, 3, 2, 1]));
    only_find_new(&effects, "a", v2());
}

// AC 29: a new version is loaded without fetching the pushes first
// GIVEN a Refresh on its way while 1 and 3 are compared, loaded or still being fetched
// WHEN v2() arrives
// THEN the job is a LoadReview of v2(), and no FetchPushes
#[test]
fn a_new_version_replaces_the_comparison() {
    let mut fetching = with_pushes(&[]);
    open_target(&mut fetching, one_and_three(Rebase::Hidden));
    for mut state in [comparing(&[]), fetching] {
        let effects = refreshed(&mut state, v2(), listed(&[3, 2, 1]));

        assert_eq!(fetch_pushes(&effects), []);
        let targets: Vec<Target> = loads(&effects).into_iter().map(|load| load.1).collect();
        let version = Target::Branch {
            base: v2().base_sha,
            head: v2().head_sha,
        };
        assert_eq!(targets, [version]);
    }
}

// AC 30: the first push since the review
// GIVEN pushes 3, 2, 1
// THEN a review of 1's head gives 2, of 3's head, an unknown head or none gives nothing
// AND with 1 and 2 on the reviewed head it gives 3
#[test]
fn the_first_new_push_follows_the_reviewed_one() {
    let past = |reviewed: Option<&str>, pushes: Pushes| Past {
        reviewed: reviewed.map(sha),
        pushes,
        ..Past::default()
    };
    let cases = [
        (Some("1"), Some(2)),
        (Some("3"), None),
        (Some("f"), None),
        (None, None),
    ];
    for (reviewed, first) in cases {
        let found = first_new_push(&past(reviewed, listed(&[3, 2, 1])));
        assert_eq!(found, first, "{reviewed:?}");
    }

    let shared = Pushes::Listed(Arc::from([push(3, "3"), push(2, "1"), push(1, "1")]));
    assert_eq!(first_new_push(&past(Some("1"), shared)), Some(3));
}

// AC 31: comments while comparing
// GIVEN 1 and 3 compared
// WHEN Submit
// THEN there is no Effect::Post
#[test]
fn a_comparison_is_not_submitted() {
    let mut state = comparing(&[draft()]);
    check(&mut state);
    assert_eq!(state.submission.load, Some(Load::Ready));
    let review = review(&state);
    let input = SubmitInput {
        draft_ids: review.drafts.iter().map(|draft| draft.draft_id).collect(),
        browser: Vec::new(),
        summary: "LGTM".into(),
        verdict: Verdict::Comment,
    };

    let effects = ui(&mut state, UiMsg::Submit(review.review_id, input));

    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::Post(..))),
        "{effects:?}"
    );
}

// AC 31: a new draft gets the version of the newer push
// GIVEN 1 and a newer push compared
// WHEN SaveDraft with a new line or a file
// THEN its at is the newer push's diff_refs
// AND one MoveDrafts goes out only if that isn't the MR's version
// AND a range that touches an old line has no at
#[test]
fn a_draft_on_a_comparison_belongs_to_the_newer_push() {
    let at = |side, line| LineRef { side, line };
    let lines = |start, end| Anchor::Line {
        path: "src/token.rs".into(),
        start,
        end,
    };
    let new_line = lines(at(LineSide::New, 2), at(LineSide::New, 2));
    let whole_file = Anchor::File {
        path: "src/token.rs".into(),
    };
    let from_old = lines(at(LineSide::Old, 1), at(LineSide::New, 2));
    let cases = [
        ("3", new_line.clone(), true, 1),
        ("3", whole_file, true, 1),
        ("h", new_line, true, 0),
        ("3", from_old, false, 0),
    ];

    for (head, anchor, versioned, moves) in cases {
        let case = format!("{head} {anchor:?}");
        let newer = push(3, head);
        let mut state = with_pushes(&[]);
        compare_to(&mut state, compare(&push(1, "1"), &newer), false);
        let input = DraftInput {
            draft_id: None,
            anchor,
            quote: "".into(),
            body: "Here".into(),
            at: None,
        };

        let review_id = review_id(&state);
        let effects = ui(&mut state, UiMsg::SaveDraft(review_id, input));

        let version = versioned.then(|| newer.diff_refs.clone());
        assert_eq!(review(&state).drafts[0].at, version, "{case}");
        let moved: Vec<&DiffRefs> = effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::Git(_, GitJob::MoveDrafts { to, .. }) => Some(to),
                _ => None,
            })
            .collect();
        assert_eq!(moved.len(), moves, "{case}: {effects:?}");
        assert!(moved.iter().all(|to| **to == refs()), "{case}");
    }
}

// E19 AC 107: a comparison that stays offline, try after try.
// GIVEN an offline comparison of pushes 1 and 3
// WHEN Refresh is sent twice with the server still away
// THEN each time the forge is asked, the fetch fails, and it ends Ready, offline, the refresh Idle
// WHEN the server is back and Refresh is sent
// THEN it loads, offline is gone and no refresh is running
#[test]
fn an_offline_comparison_can_be_refreshed_again() {
    const AWAY: &str = "Couldn't reach devbox: the connection was lost";
    let away = |state: &mut State, job_id: JobId| {
        update(state, Msg::Forge(job_id, Err(AWAY.into())));
        assert_eq!(review(state).load, Load::Ready);
        assert_eq!(review(state).offline.as_deref(), Some(AWAY));
        assert_eq!(review(state).files, compared_files());
        // E19 AC 114
        assert!(!state.hide_whitespace);
        assert_eq!(state.refresh, Refresh::Idle);
    };
    let mut state = comparing(&[]);
    let fetch_id = the_fetch(&ui(&mut state, UiMsg::HideWhitespace(true)));
    away(&mut state, fetch_id);

    for _ in 0..2 {
        let effects = refreshed(&mut state, refs(), listed(&[3, 2, 1]));
        let fetch_id = the_fetch(&effects);
        away(&mut state, fetch_id);
    }

    let effects = refreshed(&mut state, refs(), listed(&[3, 2, 1]));
    let load_id = the_fetch(&effects);
    let jobs = loads(&fetched(&mut state, load_id));
    assert_eq!(jobs.len(), 1);
    compared(&mut state, jobs[0].0, false);

    assert_eq!(review(&state).load, Load::Ready);
    assert_eq!(review(&state).offline, None);
    assert!(
        !matches!(state.refresh, Refresh::Running(_)),
        "{:?}",
        state.refresh
    );
}
