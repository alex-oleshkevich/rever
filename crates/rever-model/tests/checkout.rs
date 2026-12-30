use std::path::{Path, PathBuf};
use std::sync::Arc;

use rever_model::{
    Account, Commit, DiffRefs, Effect, FileDiff, FileKind, FileStatus, Forge, ForgeCall,
    ForgeReply, GitJob, GitOutput, JobId, MrInfo, MrState, Msg, Push, Pushes, Rebase, Remote, Repo,
    Review, ReviewId, Settings, Source, State, Target, ThreadList, UiMsg, about_account, update,
};

const GITLAB: &str = "https://gitlab.com";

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

fn threads() -> ThreadList {
    ThreadList {
        me: Some(7),
        threads: Arc::from([]),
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
    let project_id = state.projects[0].project_id;
    let effects = ui(&mut state, UiMsg::OpenMr(project_id, "!482".into()));
    let job_id = forge_calls(&effects).first().expect("an OpenMr call").0;
    (state, job_id)
}

fn git_answers(state: &mut State, job_id: JobId, commits: Arc<[Commit]>) {
    update(
        state,
        Msg::Git(
            job_id,
            Ok(GitOutput::Review {
                files: Arc::from([file("src/log.rs"), file("src/token.rs")]),
                commits: Some(commits),
                staging: None,
            }),
        ),
    );
}

fn opened_with(pushes: Pushes) -> State {
    let (mut state, job_id) = asking();
    let effects = update(
        &mut state,
        Msg::Forge(job_id, Ok(ForgeReply::Opened(refs(), info(), pushes))),
    );
    let threads_id = forge_calls(&effects).first().expect("a Threads call").0;
    git_answers(&mut state, job_id, Arc::from([commit("h"), commit("a")]));
    update(
        &mut state,
        Msg::Forge(threads_id, Ok(ForgeReply::Threads(threads()))),
    );
    state
}

fn opened() -> State {
    opened_with(Pushes::Unread)
}

fn open_in_editor(state: &mut State, path: &str, line: u32) -> Vec<Effect> {
    let review_id = review_id(state);
    ui(state, UiMsg::OpenInEditor(review_id, path.into(), line))
}

fn the_checkout(effects: &[Effect]) -> (JobId, Arc<str>) {
    match effects {
        [Effect::Git(job_id, GitJob::CheckOut { repo, number, sha })] => {
            assert_eq!(&**repo, Path::new("/r"));
            assert_eq!(*number, 482);
            (*job_id, sha.clone())
        }
        _ => panic!("not one checkout: {effects:?}"),
    }
}

fn checked_out(state: &mut State, job_id: JobId, stays_at: Option<Arc<str>>) -> Vec<Effect> {
    update(
        state,
        Msg::Git(
            job_id,
            Ok(GitOutput::CheckedOut {
                folder: Path::new("/w").into(),
                stays_at,
            }),
        ),
    )
}

fn editor(repo: &str, path: &str, line: u32) -> Effect {
    Effect::OpenInEditor(Path::new(repo).into(), path.into(), line)
}

fn open_target(state: &mut State, target: Target) -> Vec<Effect> {
    let project_id = state.projects[0].project_id;
    ui(state, UiMsg::OpenReview(project_id, target))
}

fn check_commit(state: &mut State, checked: bool) -> Vec<Effect> {
    let review_id = review_id(state);
    ui(state, UiMsg::CheckCommit(review_id, sha("h"), checked))
}

fn branch(head: &str) -> Target {
    Target::Branch {
        base: "refs/remotes/origin/main".into(),
        head: head.into(),
    }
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

fn compare_pushes(state: &mut State) -> Vec<Effect> {
    let target = Target::Pushes {
        from: push(1, "1"),
        to: push(3, "3"),
        rebase: Rebase::Hidden,
    };
    let mut effects = open_target(state, target);
    let job_id = forge_calls(&effects)
        .iter()
        .find(|(_, call)| matches!(call, ForgeCall::FetchPushes { .. }))
        .expect("a FetchPushes call")
        .0;
    effects.extend(update(state, Msg::Forge(job_id, Ok(ForgeReply::Fetched))));
    effects.extend(update(
        state,
        Msg::Git(
            job_id,
            Ok(GitOutput::Compared {
                files: Arc::from([file("src/token.rs")]),
                conflicts: false,
            }),
        ),
    ));
    effects
}

fn with_pushes() -> State {
    opened_with(Pushes::Listed(
        vec![push(3, "3"), push(2, "2"), push(1, "1")].into(),
    ))
}

// The MR's refresh call, then its answer: returns the load job that waits for git.
fn refresh_to_v2(state: &mut State) -> (Vec<Effect>, JobId) {
    let review_id = review_id(state);
    let mut effects = ui(state, UiMsg::Refresh(review_id));
    let job_id = forge_calls(&effects)
        .iter()
        .find(|(_, call)| matches!(call, ForgeCall::Refresh { .. }))
        .expect("a Refresh call")
        .0;
    effects.extend(update(
        state,
        Msg::Forge(
            job_id,
            Ok(ForgeReply::Refreshed(v2(), info(), Some(threads()), None)),
        ),
    ));
    let load_id = effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Git(job_id, GitJob::LoadReview { .. }) => Some(*job_id),
            _ => None,
        })
        .expect("a load job");
    (effects, load_id)
}

fn left(effects: &[Effect]) -> Vec<Effect> {
    effects
        .iter()
        .filter(|effect| matches!(effect, Effect::LeaveMr(..)))
        .cloned()
        .collect()
}

// AC 1
// GIVEN !482 at refs()
// WHEN OpenInEditor("src/log.rs", 3)
// THEN the only effect is CheckOut of "/r", 482 and "h" forty times
// WHEN CheckedOut { folder: "/w", stays_at: None } comes
// THEN the only effect is OpenInEditor("/w/src/log.rs", 3)
// AND there is no notice and opening is None
#[test]
fn an_mr_checks_out_before_the_editor() {
    let mut state = opened();

    let (job_id, head) = the_checkout(&open_in_editor(&mut state, "src/log.rs", 3));
    assert_eq!(head, sha("h"));

    let effects = checked_out(&mut state, job_id, None);
    assert_eq!(effects, [editor("/w", "src/log.rs", 3)]);
    assert_eq!(notices(&state), Vec::<String>::new());
    assert!(state.opening.is_none());
}

// AC 2
// GIVEN the checkout of AC 1 on its way
// WHEN OpenInEditor("src/token.rs", 1)
// THEN no effect
// WHEN the answer comes
// THEN only /w/src/token.rs at 1 opens
#[test]
fn the_last_file_opens() {
    let mut state = opened();
    let (job_id, _) = the_checkout(&open_in_editor(&mut state, "src/log.rs", 3));

    assert_eq!(open_in_editor(&mut state, "src/token.rs", 1), []);

    let effects = checked_out(&mut state, job_id, None);
    assert_eq!(effects, [editor("/w", "src/token.rs", 1)]);
}

// AC 3
// GIVEN the checkout of AC 1 on its way
// WHEN Err("x") comes
// THEN no effect and the notice "Couldn't check out !482: x"
#[test]
fn a_failed_checkout_is_said() {
    let mut state = opened();
    let (job_id, _) = the_checkout(&open_in_editor(&mut state, "src/log.rs", 3));

    let effects = update(&mut state, Msg::Git(job_id, Err("x".into())));

    assert_eq!(effects, []);
    assert_eq!(notices(&state), ["Couldn't check out !482: x"]);
}

// AC 4
// GIVEN the checkout of AC 1
// WHEN the answer has stays_at Some("a" forty times)
// THEN the file opens
// AND the notice is "The checkout of !482 has your changes, so it stays at aaaaaaa"
#[test]
fn a_checkout_that_stays_is_said() {
    let mut state = opened();
    let (job_id, _) = the_checkout(&open_in_editor(&mut state, "src/log.rs", 3));

    let effects = checked_out(&mut state, job_id, Some(sha("a")));

    assert_eq!(effects, [editor("/w", "src/log.rs", 3)]);
    assert_eq!(
        notices(&state),
        ["The checkout of !482 has your changes, so it stays at aaaaaaa"]
    );
}

// AC 5
// GIVEN !482 refreshing to v2()
// WHEN OpenInEditor while the refresh loads
// THEN sha is "h" forty times
// GIVEN the MR moved to v2()
// WHEN OpenInEditor
// THEN sha is "n" forty times
#[test]
fn the_checkout_is_of_the_version_on_screen() {
    let mut state = opened();
    refresh_to_v2(&mut state);

    let (_, head) = the_checkout(&open_in_editor(&mut state, "src/log.rs", 3));
    assert_eq!(head, sha("h"));

    let mut state = opened();
    let (_, load_id) = refresh_to_v2(&mut state);
    git_answers(
        &mut state,
        load_id,
        Arc::from([commit("n"), commit("h"), commit("a")]),
    );
    assert_eq!(review(&state).diff_refs, Some(v2()));

    let (_, head) = the_checkout(&open_in_editor(&mut state, "src/log.rs", 3));
    assert_eq!(head, sha("n"));
}

// AC 6
// GIVEN !482 narrowed to one commit, or two pushes compared
// WHEN OpenInEditor
// THEN sha is "h" forty times
// GIVEN a review of the uncommitted changes, or of a branch
// WHEN OpenInEditor
// THEN the effect is OpenInEditor("/r/src/log.rs", 3)
#[test]
fn only_an_mr_is_checked_out() {
    let mut narrowed = opened();
    check_commit(&mut narrowed, false);
    let (_, head) = the_checkout(&open_in_editor(&mut narrowed, "src/log.rs", 3));
    assert_eq!(head, sha("h"), "narrowed");

    let mut compared = with_pushes();
    compare_pushes(&mut compared);
    let (_, head) = the_checkout(&open_in_editor(&mut compared, "src/log.rs", 3));
    assert_eq!(head, sha("h"), "compared");

    for target in [Target::WorkingTree, branch("refs/heads/feature")] {
        let mut state = opened();
        open_target(&mut state, target.clone());

        let effects = open_in_editor(&mut state, "src/log.rs", 3);

        assert_eq!(effects, [editor("/r", "src/log.rs", 3)], "{target:?}");
    }
}

// AC 7
// GIVEN !482
// WHEN the uncommitted changes, !471 or another project is opened
// THEN exactly one LeaveMr("/r", 482)
#[test]
fn leaving_the_mr_removes_its_checkout() {
    let leaving: [fn(&mut State) -> Vec<Effect>; 3] = [
        |state| open_target(state, Target::WorkingTree),
        |state| {
            let project_id = state.projects[0].project_id;
            ui(state, UiMsg::OpenMr(project_id, "!471".into()))
        },
        |state| {
            let source = Source::Local {
                path: PathBuf::from("/other"),
            };
            ui(state, UiMsg::OpenProject(source))
        },
    ];
    for (index, leave) in leaving.into_iter().enumerate() {
        let mut state = opened();

        let effects = leave(&mut state);

        assert_eq!(
            left(&effects),
            [Effect::LeaveMr(Path::new("/r").into(), Forge::GitLab, 482)],
            "way {index}"
        );
    }
}

// AC 7
// GIVEN !482
// WHEN a commit is unchecked, all are shown, two pushes are compared, it is refreshed,
//      or !482 is typed again
// THEN no LeaveMr
// AND none from a branch to another
#[test]
fn staying_in_the_mr_keeps_its_checkout() {
    let mut state = opened();
    assert_eq!(left(&check_commit(&mut state, false)), [], "unchecked");
    assert_eq!(left(&check_commit(&mut state, true)), [], "all shown");

    let mut state = with_pushes();
    assert_eq!(left(&compare_pushes(&mut state)), [], "compared");

    let mut state = opened();
    let (effects, load_id) = refresh_to_v2(&mut state);
    assert_eq!(left(&effects), [], "refreshed");
    git_answers(&mut state, load_id, Arc::from([commit("n"), commit("h")]));

    let mut state = opened();
    let project_id = state.projects[0].project_id;
    let effects = ui(&mut state, UiMsg::OpenMr(project_id, "!482".into()));
    assert_eq!(left(&effects), [], "typed again");

    let mut state = opened();
    open_target(&mut state, branch("refs/heads/one"));
    let effects = open_target(&mut state, branch("refs/heads/two"));
    assert_eq!(left(&effects), [], "from a branch");
}

// AC 8
// GIVEN the checkout of AC 1 on its way
// WHEN the uncommitted changes are opened and then the answer comes
// THEN no Cancel of the checkout's job, no OpenInEditor, no notice
#[test]
fn a_checkout_left_behind_opens_nothing() {
    let mut state = opened();
    let (job_id, _) = the_checkout(&open_in_editor(&mut state, "src/log.rs", 3));

    let mut effects = open_target(&mut state, Target::WorkingTree);
    effects.extend(checked_out(&mut state, job_id, None));

    assert!(!effects.contains(&Effect::Cancel(job_id)), "{effects:?}");
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::OpenInEditor(..))),
        "{effects:?}"
    );
    assert_eq!(notices(&state), Vec::<String>::new());
}

// AC 8
// GIVEN the checkout of AC 1 on its way
// WHEN a commit is unchecked and then the answer comes
// THEN the file opens
#[test]
fn narrowing_still_opens_the_file() {
    let mut state = opened();
    let (job_id, _) = the_checkout(&open_in_editor(&mut state, "src/log.rs", 3));

    check_commit(&mut state, false);

    let effects = checked_out(&mut state, job_id, None);
    assert_eq!(effects, [editor("/w", "src/log.rs", 3)]);
}

// AC 9
// GIVEN !482 without diff_refs yet
// WHEN OpenInEditor
// THEN no effect
#[test]
fn an_mr_without_refs_opens_nothing() {
    let (mut state, _) = asking();
    assert!(matches!(review(&state).history, Target::Mr { .. }));
    assert_eq!(review(&state).diff_refs, None);

    assert_eq!(open_in_editor(&mut state, "src/log.rs", 3), []);
}

// AC 10
// GIVEN the texts of the four account failures, and two others
// WHEN about_account is asked
// THEN it is true for the four and false for the two
#[test]
fn account_failures_are_told_apart() {
    for text in [
        "HOST rejected the token: it is wrong, expired or revoked",
        "!482: No token for HOST: connect again with one",
        "The token lacks a permission: rever needs Merge Request: Read",
        "No account for gitlab.com. Add it in Settings, Accounts",
    ] {
        assert!(about_account(text), "{text}");
    }
    for text in ["HOST answered with error 503", "Couldn't save drafts: x"] {
        assert!(!about_account(text), "{text}");
    }
}
