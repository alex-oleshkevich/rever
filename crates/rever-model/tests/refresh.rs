use std::path::{Path, PathBuf};
use std::slice;
use std::sync::Arc;

use rever_model::{
    Account, Anchor, Commit, DiffRefs, Draft, DraftId, DraftInput, Effect, FileDiff, FileKind,
    FileStatus, FileText, Forge, ForgeCall, ForgeProject, ForgeReply, GitJob, GitOutput, JobId,
    LineRef, LineSide, Listing, Load, MrInfo, MrState, Msg, Note, Outcome, PostCall, PostReply,
    Pushes, Refresh, Remote, Repo, Review, ReviewId, SavedReview, Settings, Source, Spot, State,
    Target, Thread, ThreadList, ThreadSource, UiMsg, update,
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

fn settings(state: &mut State) {
    update(
        state,
        Msg::Settings(Ok(Settings {
            accounts: vec![account(GITLAB)],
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

fn review_id(state: &State) -> ReviewId {
    review(state).review_id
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

fn v2() -> DiffRefs {
    DiffRefs {
        head_sha: "n".repeat(40).into(),
        ..refs()
    }
}

fn version_target(diff_refs: &DiffRefs) -> Target {
    Target::Branch {
        base: diff_refs.base_sha.clone(),
        head: diff_refs.head_sha.clone(),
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

fn titled() -> MrInfo {
    MrInfo {
        title: "New title".into(),
        ..info()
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

fn thread(digit: &str, spot: Spot, notes: Vec<Note>) -> Arc<Thread> {
    Arc::new(Thread {
        thread_id: thread_id(digit),
        source: ThreadSource::Discussion,
        spot,
        resolved: Some(false),
        can_resolve: true,
        notes,
    })
}

fn threads() -> Vec<Arc<Thread>> {
    vec![
        thread("1", Spot::General, vec![note(1126, 12, "Spikes?")]),
        thread(
            "3",
            Spot::Diff(on_line("src/token.rs", 2)),
            vec![note(1130, 7, "Should this retry more than once?")],
        ),
        thread(
            "5",
            Spot::Outdated(on_line("src/token.rs", 31)),
            vec![note(1133, 7, "One second early.")],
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
    list_of(threads())
}

fn list_with(added: Arc<Thread>) -> ThreadList {
    let mut found = threads();
    found.push(added);
    list_of(found)
}

fn pushed_list() -> ThreadList {
    let mut found = threads();
    Arc::make_mut(&mut found[1]).spot = Spot::Diff(on_line("src/token.rs", 3));
    list_of(found)
}

fn file_at(path: &str, blob: &str) -> Arc<FileDiff> {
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
        blob: blob.into(),
    })
}

fn old_files() -> Arc<[Arc<FileDiff>]> {
    Arc::from([file_at("src/log.rs", "b1"), file_at("src/token.rs", "b1")])
}

fn new_files() -> Arc<[Arc<FileDiff>]> {
    Arc::from([file_at("src/log.rs", "b2"), file_at("src/token.rs", "b2")])
}

fn commit(sha: &str, subject: &str) -> Commit {
    Commit {
        sha: sha.repeat(40).into(),
        subject: subject.into(),
    }
}

fn old_commits() -> Arc<[Commit]> {
    Arc::from([
        commit("h", "Log every refresh"),
        commit("a", "Retry a failed refresh"),
    ])
}

fn new_commits() -> Arc<[Commit]> {
    Arc::from([
        commit("n", "Count the retries"),
        commit("h", "Log every refresh"),
        commit("a", "Retry a failed refresh"),
    ])
}

fn git_answers(
    state: &mut State,
    job_id: JobId,
    files: Arc<[Arc<FileDiff>]>,
    commits: Option<Arc<[Commit]>>,
) -> Vec<Effect> {
    update(
        state,
        Msg::Git(
            job_id,
            Ok(GitOutput::Review {
                files,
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

fn opening_at(diff_refs: DiffRefs) -> (State, JobId, JobId) {
    let mut state = State::default();
    settings(&mut state);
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

fn drafts_read(state: &mut State, drafts: &[Draft]) {
    let review_id = review_id(state);
    let saved = SavedReview {
        drafts: drafts.into(),
        ..SavedReview::default()
    };
    update(state, Msg::ReviewState(review_id, saved));
}

fn kept_at(diff_refs: DiffRefs, on_disk: &[Draft]) -> State {
    let (mut state, job_id, threads_id) = opening_at(diff_refs);
    git_answers(&mut state, job_id, old_files(), Some(old_commits()));
    update(
        &mut state,
        Msg::Forge(threads_id, Ok(ForgeReply::Threads(list()))),
    );
    drafts_read(&mut state, on_disk);
    state
}

fn loaded() -> State {
    kept_at(refs(), &[])
}

fn local() -> State {
    let mut state = State::default();
    settings(&mut state);
    open_repo(&mut state);
    let job_id = loading_job(&state);
    git_answers(&mut state, job_id, old_files(), Some(Arc::from([])));
    state
}

fn look(state: &mut State) -> Vec<Effect> {
    let review_id = review_id(state);
    ui(state, UiMsg::Look(review_id))
}

fn refresh(state: &mut State) -> Vec<Effect> {
    let review_id = review_id(state);
    ui(state, UiMsg::Refresh(review_id))
}

fn refresh_call(shown: DiffRefs, fetch: bool) -> ForgeCall {
    ForgeCall::Refresh {
        repo: Path::new("/r").into(),
        from: from(),
        number: 482,
        shown,
        fetch,
    }
}

fn the_call(effects: &[Effect], fetch: bool) -> JobId {
    let calls = forge_calls(effects);
    assert_eq!(calls.len(), 1, "{effects:?}");
    assert_eq!(calls[0].1, refresh_call(refs(), fetch));
    calls[0].0
}

fn answered(
    state: &mut State,
    job_id: JobId,
    diff_refs: DiffRefs,
    mr: MrInfo,
    found: Option<ThreadList>,
) -> Vec<Effect> {
    update(
        state,
        Msg::Forge(
            job_id,
            Ok(ForgeReply::Refreshed(diff_refs, mr, found, None)),
        ),
    )
}

fn load_jobs(effects: &[Effect]) -> Vec<(JobId, Target, bool)> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Git(
                job_id,
                GitJob::LoadReview {
                    repo,
                    target,
                    hide_whitespace,
                    ..
                },
            ) => {
                assert_eq!(&**repo, Path::new("/r"));
                Some((*job_id, target.clone(), *hide_whitespace))
            }
            _ => None,
        })
        .collect()
}

fn swapping(state: &mut State) -> (Vec<Effect>, JobId) {
    let job_id = the_call(&refresh(state), true);
    let effects = answered(state, job_id, v2(), info(), Some(pushed_list()));
    let load_id = load_jobs(&effects).first().expect("a load job").0;
    (effects, load_id)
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

fn post_now(state: &mut State, input: DraftInput) -> (JobId, PostCall) {
    let review_id = review_id(state);
    let effects = ui(state, UiMsg::PostNow(review_id, input));
    effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Post(job_id, call, _) => Some((*job_id, call.clone())),
            _ => None,
        })
        .expect("a post")
}

fn posted(state: &mut State, job_id: JobId) -> Vec<Effect> {
    let arrived = thread("2", Spot::General, vec![note(2000, 7, "Hi")]);
    let reply = PostReply {
        outcome: Outcome::Done(Some(2000)),
        threads: Some(Ok(list_with(arrived))),
    };
    update(state, Msg::Posted(job_id, reply))
}

fn move_jobs(effects: &[Effect]) -> Vec<(DiffRefs, Vec<Draft>)> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Git(_, GitJob::MoveDrafts { to, drafts, .. }) => {
                Some((to.clone(), drafts.to_vec()))
            }
            _ => None,
        })
        .collect()
}

fn notices(state: &State) -> Vec<String> {
    state
        .notices
        .iter()
        .map(|notice| notice.text.to_string())
        .collect()
}

fn on_token() -> Draft {
    Draft {
        draft_id: DraftId::default(),
        anchor: on_line("src/token.rs", 2),
        quote: "+a".into(),
        body: "Why?".into(),
        sent: None,
        at: Some(refs()),
        outdated: false,
    }
}

fn check_newest(state: &mut State) -> Vec<Effect> {
    let review_id = review_id(state);
    ui(
        state,
        UiMsg::CheckCommit(review_id, "h".repeat(40).into(), false),
    )
}

// AC 21
// GIVEN !482 loaded
// WHEN Look is sent
// THEN there is exactly one ForgeCall::Refresh for /r, acme/api, 482, shown V1, fetch false
// AND the state is Looking with its job
#[test]
fn a_look_asks_for_the_mr() {
    let mut state = loaded();

    let effects = look(&mut state);

    assert_eq!(effects.len(), 1, "{effects:?}");
    let job_id = the_call(&effects, false);
    assert_eq!(state.refresh, Refresh::Looking(job_id));
}

// AC 22
// GIVEN !482 with a look running
// WHEN Look is sent again
// THEN there is no effect
// GIVEN the uncommitted changes; !482 before Opened; !482 while its threads load
// WHEN Look is sent
// THEN there is no effect
#[test]
fn a_look_that_has_nothing_to_do_does_nothing() {
    let mut state = loaded();
    let job_id = the_call(&look(&mut state), false);

    let effects = look(&mut state);

    assert!(effects.is_empty(), "{effects:?}");
    assert_eq!(state.refresh, Refresh::Looking(job_id));

    let mut state = local();
    let effects = look(&mut state);
    assert!(effects.is_empty(), "{effects:?}");
    assert_eq!(state.refresh, Refresh::Idle);

    let mut state = State::default();
    settings(&mut state);
    open_repo(&mut state);
    let project_id = state.projects[0].project_id;
    ui(&mut state, UiMsg::OpenMr(project_id, "!482".into()));
    let effects = look(&mut state);
    assert!(effects.is_empty(), "{effects:?}");
    assert_eq!(state.refresh, Refresh::Idle);

    let (mut state, job_id, _) = opening_at(refs());
    git_answers(&mut state, job_id, old_files(), Some(old_commits()));
    let effects = look(&mut state);
    assert!(effects.is_empty(), "{effects:?}");
    assert_eq!(state.refresh, Refresh::Idle);
}

// AC 23
// GIVEN a look of !482
// WHEN it answers V1 with the same info and list
// THEN the review is the same Arc, there is no effect and the state is Idle
// WHEN the next one answers a list with one more note and the title "New title"
// THEN the threads and the MR are the new ones
#[test]
fn a_look_that_finds_nothing_changes_nothing() {
    let mut state = loaded();
    let before = review(&state);
    let job_id = the_call(&look(&mut state), false);

    let effects = answered(&mut state, job_id, refs(), info(), Some(list()));

    assert!(effects.is_empty(), "{effects:?}");
    assert!(Arc::ptr_eq(&before, &review(&state)));
    assert_eq!(state.refresh, Refresh::Idle);

    let job_id = the_call(&look(&mut state), false);
    let mut found = threads();
    Arc::make_mut(&mut found[0])
        .notes
        .push(note(1200, 9, "One more"));
    let found = list_of(found);

    answered(&mut state, job_id, refs(), titled(), Some(found.clone()));

    assert_eq!(review(&state).threads.found, Some(found));
    assert_eq!(review(&state).mr, Some(Arc::new(titled())));
    assert_eq!(state.refresh, Refresh::Idle);
}

// AC 24
// GIVEN a look of !482 at V1
// WHEN it answers V2 without a list
// THEN newer names the history, the review is the same Arc with V1 and there is no effect
// WHEN the next look answers V1
// THEN newer is None
#[test]
fn a_look_that_finds_a_push_only_notes_it() {
    let mut state = loaded();
    let before = review(&state);
    let job_id = the_call(&look(&mut state), false);

    let effects = answered(&mut state, job_id, v2(), info(), None);

    assert!(effects.is_empty(), "{effects:?}");
    assert_eq!(state.newer, Some(before.history.clone()));
    assert!(Arc::ptr_eq(&before, &review(&state)));
    assert_eq!(review(&state).diff_refs, Some(refs()));
    assert_eq!(state.refresh, Refresh::Idle);

    let job_id = the_call(&look(&mut state), false);
    answered(&mut state, job_id, refs(), info(), Some(list()));

    assert_eq!(state.newer, None);
}

// AC 25
// GIVEN a look of !482
// WHEN it answers Err("x")
// THEN the state is Idle, with no notice and the same review Arc
#[test]
fn a_failed_look_is_silent() {
    let mut state = loaded();
    let before = review(&state);
    let job_id = the_call(&look(&mut state), false);

    let effects = update(&mut state, Msg::Forge(job_id, Err("x".into())));

    assert!(effects.is_empty(), "{effects:?}");
    assert_eq!(state.refresh, Refresh::Idle);
    assert!(notices(&state).is_empty(), "{:?}", notices(&state));
    assert!(Arc::ptr_eq(&before, &review(&state)));
}

// AC 26
// GIVEN !482 loaded
// WHEN Refresh is sent
// THEN there is one call with fetch true and the state is Running with its job
// WHEN Refresh is sent again while it runs
// THEN there is no effect
// GIVEN a look running
// WHEN Refresh is sent
// THEN the look is cancelled and there is one new call
#[test]
fn a_refresh_fetches_and_takes_over_a_look() {
    let mut state = loaded();

    let job_id = the_call(&refresh(&mut state), true);

    assert_eq!(state.refresh, Refresh::Running(job_id));
    let effects = refresh(&mut state);
    assert!(effects.is_empty(), "{effects:?}");

    let mut state = loaded();
    let look_id = the_call(&look(&mut state), false);

    let effects = refresh(&mut state);

    assert_eq!(effects.len(), 2, "{effects:?}");
    assert!(effects.contains(&Effect::Cancel(look_id)), "{effects:?}");
    let job_id = the_call(&effects, true);
    assert_ne!(job_id, look_id);
    assert_eq!(state.refresh, Refresh::Running(job_id));
}

// AC 27
// GIVEN a refresh of !482
// WHEN it answers V1
// THEN the state is Done with its job, with no git job and no notice
#[test]
fn a_refresh_that_finds_nothing_is_done() {
    let mut state = loaded();
    let job_id = the_call(&refresh(&mut state), true);

    let effects = answered(&mut state, job_id, refs(), info(), Some(list()));

    assert_eq!(state.refresh, Refresh::Done(job_id));
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::Git(..))),
        "{effects:?}"
    );
    assert!(notices(&state).is_empty(), "{:?}", notices(&state));
}

// AC 28
// GIVEN a refresh of !482
// WHEN it answers V2 with a list whose thread 3 is on new 3 of src/token.rs
// THEN there is one LoadReview of the branch from b… to n…
// AND diff_refs, files, commits and threads stay the old ones until git answers
#[test]
fn the_new_version_waits_for_git() {
    let mut state = loaded();
    let before = review(&state);

    let (effects, load_id) = swapping(&mut state);

    assert_eq!(
        load_jobs(&effects),
        [(load_id, version_target(&v2()), false)]
    );
    let after = review(&state);
    assert_eq!(after.diff_refs, Some(refs()));
    assert_eq!(after.files, before.files);
    assert_eq!(after.commits, before.commits);
    assert_eq!(after.threads.found, before.threads.found);
    assert_eq!(state.refresh, Refresh::Running(load_id));
    assert_eq!(state.newer, Some(after.history.clone()));
}

// AC 29
// GIVEN the refresh of AC 28 with a draft at V1
// WHEN git answers
// THEN files, commits, diff_refs, threads are the new ones, newer is None and the state Idle
// AND the effects hold one MoveDrafts to V2 with the draft
#[test]
fn the_new_version_lands_in_one_update() {
    let mut state = kept_at(refs(), &[on_token()]);
    let draft = review(&state).drafts[0].clone();
    let (_, load_id) = swapping(&mut state);

    let effects = git_answers(&mut state, load_id, new_files(), Some(new_commits()));

    let after = review(&state);
    assert_eq!(after.files, new_files());
    assert_eq!(after.commits, new_commits());
    assert_eq!(after.diff_refs, Some(v2()));
    assert_eq!(after.threads.found, Some(pushed_list()));
    assert_eq!(state.newer, None);
    assert_eq!(state.refresh, Refresh::Idle);
    assert_eq!(move_jobs(&effects), [(v2(), vec![draft])]);
}

// AC 29a
// GIVEN !482 with the list of all files still loading, or loaded
// WHEN it is refreshed to V2 and git answers
// THEN the list of V1 is gone, and the running job is cancelled
#[test]
fn the_list_of_all_files_is_dropped_with_the_old_version() {
    for answered in [false, true] {
        let mut state = loaded();
        let review_id = review_id(&state);
        let effects = ui(&mut state, UiMsg::ListFiles(review_id));
        let list_id = effects
            .iter()
            .find_map(|effect| match effect {
                Effect::Git(job_id, GitJob::ListFiles { .. }) => Some(*job_id),
                _ => None,
            })
            .expect("a ListFiles job");
        if answered {
            let paths = GitOutput::Paths(Arc::from(["src/token.rs".into()]));
            update(&mut state, Msg::Git(list_id, Ok(paths)));
        }
        let (_, load_id) = swapping(&mut state);

        let effects = git_answers(&mut state, load_id, new_files(), Some(new_commits()));

        assert_eq!(review(&state).listing, Listing::Idle);
        assert_eq!(effects.contains(&Effect::Cancel(list_id)), !answered);
    }
}

// AC 30
// GIVEN !482 with the newest commit unchecked and src/token.rs open in the plain view
// WHEN it is refreshed to V2 and git answers
// THEN the target is the history
// AND there is one ReadFile whose target is the V2 branch
#[test]
fn a_narrowed_review_is_widened_and_the_open_file_read_again() {
    let mut state = loaded();
    let effects = check_newest(&mut state);
    let load_id = load_jobs(&effects).first().expect("a load job").0;
    git_answers(
        &mut state,
        load_id,
        Arc::from([file_at("src/token.rs", "b1")]),
        None,
    );
    let review_id = review_id(&state);
    let effects = ui(
        &mut state,
        UiMsg::OpenFile(review_id, "src/token.rs".into()),
    );
    let read_id = effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Git(job_id, GitJob::ReadFile { .. }) => Some(*job_id),
            _ => None,
        })
        .expect("a ReadFile job");
    let text = GitOutput::File(FileText::Text("x".into()));
    update(&mut state, Msg::Git(read_id, Ok(text)));
    let (_, load_id) = swapping(&mut state);

    let effects = git_answers(&mut state, load_id, new_files(), Some(new_commits()));

    assert_eq!(review(&state).target, review(&state).history);
    let reads: Vec<Target> = effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Git(_, GitJob::ReadFile { target, .. }) => Some(target.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(reads, [version_target(&v2())]);
}

// AC 31
// GIVEN a refresh to V2 waiting for git
// WHEN HideWhitespace(true) is sent
// THEN the first git job is cancelled and one LoadReview of V2 hides whitespace
// WHEN it is answered
// THEN V2 is shown and the refresh isn't Running
#[test]
fn a_reload_during_a_refresh_loads_the_new_version() {
    let mut state = loaded();
    let (_, first_id) = swapping(&mut state);

    let effects = ui(&mut state, UiMsg::HideWhitespace(true));

    assert!(effects.contains(&Effect::Cancel(first_id)), "{effects:?}");
    let jobs = load_jobs(&effects);
    assert_eq!(jobs.len(), 1, "{effects:?}");
    assert_eq!((&jobs[0].1, jobs[0].2), (&version_target(&v2()), true));

    git_answers(&mut state, jobs[0].0, new_files(), Some(new_commits()));

    assert_eq!(review(&state).diff_refs, Some(v2()));
    assert_eq!(review(&state).files, new_files());
    assert!(
        !matches!(state.refresh, Refresh::Running(_)),
        "{:?}",
        state.refresh
    );
}

// AC 32
// GIVEN a refresh of !482
// WHEN it answers Err("x")
// THEN there is the notice "x", the review is Ready with the same files
// GIVEN a refresh to V2 waiting for git
// WHEN git answers Err("y")
// THEN the load is Failed("y"), diff_refs is V1 and the state Idle
// AND the next HideWhitespace loads V1
#[test]
fn a_failed_refresh_keeps_the_old_version() {
    let mut state = loaded();
    let before = review(&state);
    let job_id = the_call(&refresh(&mut state), true);

    update(&mut state, Msg::Forge(job_id, Err("x".into())));

    assert_eq!(notices(&state), ["x"]);
    assert_eq!(review(&state).load, Load::Ready);
    assert_eq!(review(&state).files, before.files);
    assert_eq!(state.refresh, Refresh::Idle);

    let mut state = loaded();
    let (_, load_id) = swapping(&mut state);

    update(&mut state, Msg::Git(load_id, Err("y".into())));

    assert_eq!(review(&state).load, Load::Failed("y".into()));
    assert_eq!(review(&state).diff_refs, Some(refs()));
    assert_eq!(state.refresh, Refresh::Idle);

    let effects = ui(&mut state, UiMsg::HideWhitespace(true));

    let jobs = load_jobs(&effects);
    assert_eq!(jobs.len(), 1, "{effects:?}");
    assert_eq!(jobs[0].1, version_target(&refs()));
}

// AC 33
// GIVEN a post under way and a look; or a refresh
// WHEN the post is answered
// THEN the call is cancelled and sent again, and the old job's late answer changes nothing
// GIVEN a refresh to V2 waiting for git
// WHEN the post is answered
// THEN nothing is asked until git answers, then there is one Threads call with V2
#[test]
fn a_post_answered_meanwhile_asks_again() {
    for fetch in [false, true] {
        let ask = if fetch { UiMsg::Refresh } else { UiMsg::Look };
        let mut state = loaded();
        let (post_id, _) = post_now(&mut state, input(Anchor::General, "Hi"));
        let review_id = review_id(&state);
        let job_id = the_call(&ui(&mut state, ask(review_id)), fetch);

        let effects = posted(&mut state, post_id);

        assert!(effects.contains(&Effect::Cancel(job_id)), "{effects:?}");
        let new_id = the_call(&effects, fetch);
        assert_ne!(new_id, job_id);
        let expected = if fetch {
            Refresh::Running(new_id)
        } else {
            Refresh::Looking(new_id)
        };
        assert_eq!(state.refresh, expected);

        let before = review(&state);
        let effects = answered(&mut state, job_id, v2(), titled(), Some(list()));

        assert!(effects.is_empty(), "{fetch}: {effects:?}");
        assert!(Arc::ptr_eq(&before, &review(&state)));
        assert_eq!(state.newer, None);
        assert_eq!(state.refresh, expected);
    }

    let mut state = loaded();
    let (post_id, _) = post_now(&mut state, input(Anchor::General, "Hi"));
    let (_, load_id) = swapping(&mut state);

    let effects = posted(&mut state, post_id);

    assert!(forge_calls(&effects).is_empty(), "{effects:?}");
    assert!(!effects.contains(&Effect::Cancel(load_id)), "{effects:?}");

    let effects = git_answers(&mut state, load_id, new_files(), Some(new_commits()));

    let calls: Vec<ForgeCall> = forge_calls(&effects)
        .into_iter()
        .map(|(_, call)| call)
        .collect();
    let threads = ForgeCall::Threads {
        from: from(),
        number: 482,
        diff_refs: v2(),
    };
    assert_eq!(calls, slice::from_ref(&threads));
}

// AC 33a
// GIVEN !482 at V2 with a post of a comment written at V1, and a look running
// WHEN the post is answered
// THEN the look is cancelled, with one new look call and one Threads call with V2
// AND the late answer of the old look changes nothing
#[test]
fn a_post_on_an_old_version_asks_again_too() {
    let mut state = kept_at(v2(), &[]);
    let late = DraftInput {
        at: Some(refs()),
        ..input(on_line("src/token.rs", 2), "Why?")
    };
    let (post_id, call) = post_now(&mut state, late);
    assert_eq!(call.diff_refs, refs());
    let calls = forge_calls(&look(&mut state));
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].1, refresh_call(v2(), false));
    let job_id = calls[0].0;

    let effects = posted(&mut state, post_id);

    assert!(effects.contains(&Effect::Cancel(job_id)), "{effects:?}");
    let calls = forge_calls(&effects);
    assert_eq!(calls.len(), 2, "{effects:?}");
    let new_id = calls
        .iter()
        .find(|(_, call)| *call == refresh_call(v2(), false))
        .expect("a new look")
        .0;
    assert_ne!(new_id, job_id);
    let threads = ForgeCall::Threads {
        from: from(),
        number: 482,
        diff_refs: v2(),
    };
    assert!(calls.iter().any(|(_, call)| *call == threads), "{calls:?}");

    let before = review(&state);
    let effects = answered(&mut state, job_id, v2(), titled(), Some(list()));

    assert!(effects.is_empty(), "{effects:?}");
    assert!(Arc::ptr_eq(&before, &review(&state)));
    assert_eq!(state.refresh, Refresh::Looking(new_id));
}

// AC 33c
// GIVEN !482 with its threads loading again, then a refresh
// WHEN the refresh answers with a list of its own
// THEN that list is shown and the older load is cancelled
#[test]
fn a_refresh_ends_an_older_load_of_the_threads() {
    let mut state = loaded();
    let review_id = review_id(&state);
    let calls = forge_calls(&ui(&mut state, UiMsg::LoadThreads(review_id)));
    assert_eq!(calls.len(), 1);
    let threads_id = calls[0].0;
    let job_id = the_call(&refresh(&mut state), true);

    let effects = answered(&mut state, job_id, refs(), info(), Some(pushed_list()));

    assert!(effects.contains(&Effect::Cancel(threads_id)), "{effects:?}");
    assert_eq!(review(&state).threads.load, Load::Ready);
    assert_eq!(review(&state).threads.found, Some(pushed_list()));
}

// AC 33b
// GIVEN a refresh to V2 waiting for git
// WHEN the newest commit is unchecked, or git answers Err("y")
// THEN newer still names the history
#[test]
fn a_refresh_given_up_keeps_the_note() {
    let mut state = loaded();
    swapping(&mut state);

    check_newest(&mut state);

    assert_eq!(state.newer, Some(review(&state).history.clone()));

    let mut state = loaded();
    let (_, load_id) = swapping(&mut state);

    update(&mut state, Msg::Git(load_id, Err("y".into())));

    assert_eq!(state.newer, Some(review(&state).history.clone()));
}

// AC 34
// GIVEN a look or a refresh running
// WHEN a commit is unchecked, or another project opens
// THEN its job is cancelled
// AND the late answer changes nothing
#[test]
fn leaving_the_review_cancels_the_call() {
    let asks: [fn(ReviewId) -> UiMsg; 2] = [UiMsg::Look, UiMsg::Refresh];
    for ask in asks {
        for other_project in [false, true] {
            let mut state = loaded();
            let review_id = review_id(&state);
            let job_id = forge_calls(&ui(&mut state, ask(review_id)))[0].0;

            let effects = if other_project {
                let source = Source::Local {
                    path: PathBuf::from("/other"),
                };
                ui(&mut state, UiMsg::OpenProject(source))
            } else {
                check_newest(&mut state)
            };

            assert!(effects.contains(&Effect::Cancel(job_id)), "{effects:?}");
            let before: Vec<Arc<Review>> = state.reviews.values().cloned().collect();

            let effects = answered(&mut state, job_id, v2(), titled(), Some(pushed_list()));

            assert!(effects.is_empty(), "{effects:?}");
            let after: Vec<Arc<Review>> = state.reviews.values().cloned().collect();
            assert_eq!(before.len(), after.len());
            assert!(before.iter().zip(&after).all(|(a, b)| Arc::ptr_eq(a, b)));
            assert_eq!(state.refresh, Refresh::Idle);
            assert_eq!(state.newer, None);
        }
    }
}

// AC 35
// GIVEN the uncommitted changes
// WHEN Refresh finds the same files
// THEN the state is Done with the load's job
// WHEN it finds other files
// THEN the state is Idle
// WHEN HideWhitespace(true) comes while it runs
// THEN the state is Running with the new load, and not Running after its answer
#[test]
fn a_local_refresh_ends_done_or_idle() {
    let mut state = local();
    let effects = refresh(&mut state);
    let jobs = load_jobs(&effects);
    assert_eq!(jobs.len(), 1, "{effects:?}");
    let job_id = jobs[0].0;
    assert_eq!(state.refresh, Refresh::Running(job_id));

    git_answers(&mut state, job_id, old_files(), Some(Arc::from([])));

    assert_eq!(state.refresh, Refresh::Done(job_id));

    let job_id = load_jobs(&refresh(&mut state))[0].0;
    git_answers(&mut state, job_id, new_files(), Some(Arc::from([])));

    assert_eq!(state.refresh, Refresh::Idle);

    for files in [new_files(), old_files()] {
        let mut state = local();
        let job_id = load_jobs(&refresh(&mut state))[0].0;

        let effects = ui(&mut state, UiMsg::HideWhitespace(true));

        assert!(effects.contains(&Effect::Cancel(job_id)), "{effects:?}");
        let new_id = load_jobs(&effects)[0].0;
        assert_eq!(state.refresh, Refresh::Running(new_id));

        git_answers(&mut state, new_id, files, Some(Arc::from([])));

        assert!(
            !matches!(state.refresh, Refresh::Running(_)),
            "{:?}",
            state.refresh
        );
    }
}

// AC 35a
// GIVEN the uncommitted changes with src/token.rs open in the plain view
// WHEN Refresh is sent
// THEN there is one LoadReview and one ReadFile of src/token.rs
// GIVEN no file open
// WHEN Refresh is sent
// THEN there is only the LoadReview
#[test]
fn a_local_refresh_reads_the_open_file_again() {
    let mut state = local();
    let review_id = review_id(&state);
    let effects = ui(
        &mut state,
        UiMsg::OpenFile(review_id, "src/token.rs".into()),
    );
    let read_id = match &effects[..] {
        [Effect::Git(job_id, GitJob::ReadFile { .. })] => *job_id,
        _ => panic!("{effects:?}"),
    };
    let text = GitOutput::File(FileText::Text("x".into()));
    update(&mut state, Msg::Git(read_id, Ok(text)));

    let effects = refresh(&mut state);

    assert_eq!(load_jobs(&effects).len(), 1, "{effects:?}");
    let reads: Vec<&str> = effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Git(_, GitJob::ReadFile { path, .. }) => Some(&**path),
            _ => None,
        })
        .collect();
    assert_eq!(reads, ["src/token.rs"]);
    assert_eq!(effects.len(), 2, "{effects:?}");

    let mut state = local();

    let effects = refresh(&mut state);

    assert_eq!(load_jobs(&effects).len(), 1, "{effects:?}");
    assert_eq!(effects.len(), 1, "{effects:?}");
}
