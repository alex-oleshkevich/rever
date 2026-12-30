use std::path::{Path, PathBuf};
use std::sync::Arc;

use rever_model::{
    Anchor, DraftInput, Effect, FileDiff, FileKind, FileStatus, GitJob, GitOutput, JobId, LineRef,
    LineSide, Load, Msg, Part, ProjectId, Refresh, RemoteCheck, Repo, ReviewId, SavedReview,
    Source, Staging, State, Target, UiMsg, read_remote, update,
};

const SERVER_ADDRESS: &str = "ssh://devbox/home/me/work/api";
const OFFLINE_TEXT: &str = "Couldn't reach devbox: ssh: connect to host devbox port 22: timed out";

fn ssh(host: &str, path: &str) -> Source {
    Source::Ssh {
        host: host.into(),
        path: path.into(),
    }
}

fn local(path: &str) -> Source {
    Source::Local {
        path: PathBuf::from(path),
    }
}

fn open(state: &mut State, source: Source) -> JobId {
    update(state, Msg::Ui(UiMsg::OpenProject(source)))
        .into_iter()
        .find_map(|effect| match effect {
            Effect::Git(job_id, GitJob::OpenRepo { .. }) => Some(job_id),
            _ => None,
        })
        .unwrap()
}

fn opened(state: &mut State, job_id: JobId, address: &str) -> Vec<Effect> {
    let repo = Repo {
        path: Path::new(address).into(),
        name: address.into(),
        head: None,
        dirty: false,
        base: None,
        remotes: Arc::default(),
        branches: Arc::default(),
    };
    update(state, Msg::Git(job_id, Ok(GitOutput::Repo(Arc::new(repo)))))
}

fn saved(effects: &[Effect]) -> Vec<String> {
    let mut lists = effects.iter().filter_map(|effect| match effect {
        Effect::SaveProjects(paths) => Some(paths.clone()),
        _ => None,
    });
    let mut list = lists.next().unwrap();
    list.sort();
    list
}

// E19 AC 1: the three ways to write a repository on a server.
// GIVEN devbox:~/work/api, me@devbox:/srv/api, ssh://me@devbox:2222/srv/api, [::1]:/srv/api, devbox:~
// WHEN read_remote reads each
// THEN each is Ssh with its host and path
#[test]
fn a_remote_is_read_as_a_host_and_a_path() {
    let cases = [
        ("devbox:~/work/api", "devbox", "~/work/api"),
        ("me@devbox:/srv/api", "me@devbox", "/srv/api"),
        ("ssh://me@devbox:2222/srv/api", "me@devbox:2222", "/srv/api"),
        ("[::1]:/srv/api", "[::1]", "/srv/api"),
        ("devbox:~", "devbox", "~"),
    ];

    for (text, host, path) in cases {
        assert_eq!(read_remote(text), Some(ssh(host, path)), "{text}");
    }
}

// E19 AC 2: nothing that ssh would take as an option, and nothing that isn't a remote.
// GIVEN bad hosts, bad users, relative paths, folders and a web address
// WHEN read_remote reads each
// THEN it is None
#[test]
fn what_is_no_remote_is_refused() {
    let texts = [
        "-x:/srv",
        "-x@h:/srv",
        "me@-x:/srv",
        "-oProxyCommand=x:/srv",
        "a b:/srv",
        "a;b@h:/x",
        "de$box:/x",
        "devbox:",
        "devbox:work/api",
        "devbox:~bob/x",
        "/srv/api",
        r"C:\work",
        "https://h/x",
    ];

    for text in texts {
        assert_eq!(read_remote(text), None, "{text}");
    }
    #[cfg(windows)]
    assert_eq!(read_remote("C:/work"), None);
}

// E19 AC 3: an address leads back to its source.
// GIVEN each source of AC 1, and the folder /home/u/api
// WHEN from_address reads its address
// THEN it is the same source
// AND the address of devbox:~/work/api is ssh://devbox/~/work/api
#[test]
fn an_address_gives_the_same_source() {
    let sources = [
        ssh("devbox", "~/work/api"),
        ssh("me@devbox", "/srv/api"),
        ssh("me@devbox:2222", "/srv/api"),
        ssh("[::1]", "/srv/api"),
        ssh("devbox", "~"),
        local("/home/u/api"),
    ];

    for source in sources {
        assert_eq!(
            Source::from_address(&source.address()),
            Some(source.clone()),
            "{source:?}"
        );
    }
    assert_eq!(
        ssh("devbox", "~/work/api").address().to_str(),
        Some("ssh://devbox/~/work/api")
    );
}

// E19 AC 4: projects.json is a file, so its hosts are checked too.
// GIVEN the address ssh://-oProxyCommand=x/srv
// WHEN from_address reads it
// THEN it is None
#[test]
fn a_bad_host_in_an_address_is_refused() {
    assert_eq!(
        Source::from_address(Path::new("ssh://-oProxyCommand=x/srv")),
        None
    );
}

// E19 AC 8: the same path here and on a server are two projects.
// GIVEN /srv/api opened here and ready
// WHEN devbox:/srv/api is opened and ready
// THEN there are two projects
// AND projects.json gets /srv/api and ssh://devbox/srv/api
#[test]
fn the_same_path_here_and_there_are_two_projects() {
    let mut state = State::default();
    let job_id = open(&mut state, local("/srv/api"));
    opened(&mut state, job_id, "/srv/api");

    let job_id = open(&mut state, ssh("devbox", "/srv/api"));
    let effects = opened(&mut state, job_id, "ssh://devbox/srv/api");

    assert_eq!(state.projects.len(), 2);
    assert_eq!(state.projects[0].source, ssh("devbox", "/srv/api"));
    assert_eq!(saved(&effects), ["/srv/api", "ssh://devbox/srv/api"]);
}

// E19 AC 11a: a server that failed is remembered, a folder that failed isn't.
// GIVEN devbox:/srv/api opened and failed the next time
// AND devbx:/srv/api, a typing mistake, and the folder /gone failed
// WHEN the folder /srv/web opens
// THEN projects.json gets /srv/web and ssh://devbox/srv/api, and neither of the others
#[test]
fn a_failed_server_project_stays_in_the_list() {
    let mut state = State::default();
    let job_id = open(&mut state, ssh("devbox", "/srv/api"));
    opened(&mut state, job_id, "ssh://devbox/srv/api");
    for source in [
        ssh("devbox", "/srv/api"),
        ssh("devbx", "/srv/api"),
        local("/gone"),
    ] {
        let job_id = open(&mut state, source);
        update(&mut state, Msg::Git(job_id, Err("no".into())));
    }

    let job_id = open(&mut state, local("/srv/web"));
    let effects = opened(&mut state, job_id, "/srv/web");

    assert_eq!(saved(&effects), ["/srv/web", "ssh://devbox/srv/api"]);
}

fn jobs(effects: &[Effect]) -> Vec<(JobId, String)> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Git(job_id, GitJob::OpenRepo { path } | GitJob::TestRepo { path }) => {
                Some((*job_id, path.to_str().unwrap().to_string()))
            }
            _ => None,
        })
        .collect()
}

fn send(state: &mut State, message: UiMsg) -> Vec<Effect> {
    update(state, Msg::Ui(message))
}

fn open_ready(state: &mut State, source: Source) -> ProjectId {
    let address = source.address();
    let job_id = open(state, source);
    opened(state, job_id, address.to_str().unwrap());
    state.active_project_id.unwrap()
}

fn testing_job(state: &State) -> JobId {
    match &state.remote_check {
        RemoteCheck::Testing { job_id, .. } => *job_id,
        check => panic!("no test runs: {check:?}"),
    }
}

// E19 AC 30: a test of a remote leaves the open project alone.
// GIVEN a server project in the list and a local one active with its review
// WHEN TestRemote is sent for the server project
// THEN the check is Testing, and the answer makes it Tested
// AND a second test that fails makes it Failed with ssh's text
// AND the active project, the projects and the review stay
#[test]
fn a_remote_test_leaves_the_open_project_alone() {
    let mut state = State::default();
    let server = ssh("devbox", "/srv/api");
    open_ready(&mut state, server.clone());
    open_ready(&mut state, local("/srv/web"));
    let active = state.active_project_id;
    let projects = state.projects.clone();
    let reviews = state.reviews.clone();
    assert!(!reviews.is_empty());

    let effects = send(&mut state, UiMsg::TestRemote(server.clone()));

    let job_id = testing_job(&state);
    assert_eq!(
        jobs(&effects),
        [(job_id, "ssh://devbox/srv/api".to_string())]
    );
    assert_eq!(
        state.remote_check,
        RemoteCheck::Testing {
            job_id,
            source: server.clone(),
            add: false,
        }
    );
    assert_eq!(state.active_project_id, active);
    assert_eq!(state.projects, projects);
    assert_eq!(state.reviews, reviews);

    opened(&mut state, job_id, "ssh://devbox/srv/api");

    assert_eq!(state.remote_check, RemoteCheck::Tested(server.clone()));
    assert_eq!(state.active_project_id, active);
    assert_eq!(state.projects, projects);
    assert_eq!(state.reviews, reviews);

    send(&mut state, UiMsg::TestRemote(server.clone()));
    let job_id = testing_job(&state);
    update(&mut state, Msg::Git(job_id, Err(OFFLINE_TEXT.into())));

    assert_eq!(
        state.remote_check,
        RemoteCheck::Failed(server, OFFLINE_TEXT.into())
    );
    assert_eq!(state.active_project_id, active);
    assert_eq!(state.projects, projects);
    assert_eq!(state.reviews, reviews);
}

// E19 AC 31: a remote is added once its test has passed.
// GIVEN a local project, and the host devbox with the folder ~/work/api
// WHEN AddRemote is sent and the test passes
// THEN the project is first, active and saved as ssh://devbox/home/me/work/api
#[test]
fn an_added_remote_is_opened_after_its_test() {
    let mut state = State::default();
    let local_id = open_ready(&mut state, local("/srv/web"));

    let effects = send(&mut state, UiMsg::AddRemote(ssh("devbox", "~/work/api")));

    let job_id = testing_job(&state);
    assert_eq!(
        jobs(&effects),
        [(job_id, "ssh://devbox/~/work/api".to_string())]
    );
    assert!(matches!(
        state.remote_check,
        RemoteCheck::Testing { add: true, .. }
    ));
    assert_eq!(state.projects.len(), 1);
    assert_eq!(state.active_project_id, Some(local_id));

    assert_eq!(opened(&mut state, job_id, SERVER_ADDRESS), []);
    let source = ssh("devbox", "/home/me/work/api");
    assert_eq!(state.remote_check, RemoteCheck::Added(source.clone()));
    let effects = send(&mut state, UiMsg::OpenProject(source.clone()));
    assert_eq!(state.remote_check, RemoteCheck::Tested(source));
    let [(job_id, path)] = &jobs(&effects)[..] else {
        panic!("the project is not opened: {effects:?}");
    };
    assert_eq!(path, SERVER_ADDRESS);
    let effects = opened(&mut state, *job_id, SERVER_ADDRESS);

    assert_eq!(state.projects.len(), 2);
    assert_eq!(state.projects[0].source, ssh("devbox", "/home/me/work/api"));
    assert_eq!(state.active_project_id, Some(state.projects[0].project_id));
    assert_eq!(saved(&effects), ["/srv/web", SERVER_ADDRESS]);
}

// E19 AC 31: a remote whose test fails is not added.
// GIVEN a local project
// WHEN AddRemote is sent and the test fails
// THEN there is no new project and nothing is saved
// AND the check is Failed with ssh's text
#[test]
fn a_remote_that_fails_its_test_is_not_added() {
    let mut state = State::default();
    open_ready(&mut state, local("/srv/web"));
    let active = state.active_project_id;
    let projects = state.projects.clone();
    let source = ssh("devbox", "~/work/api");
    send(&mut state, UiMsg::AddRemote(source.clone()));

    let job_id = testing_job(&state);
    let effects = update(&mut state, Msg::Git(job_id, Err(OFFLINE_TEXT.into())));

    assert_eq!(effects, []);
    assert_eq!(state.projects, projects);
    assert_eq!(state.active_project_id, active);
    assert_eq!(
        state.remote_check,
        RemoteCheck::Failed(source, OFFLINE_TEXT.into())
    );
}

// E19 AC 32: a repository that is in the list is not added twice.
// GIVEN devbox:/home/me/work/api in the list, and a local project active
// WHEN AddRemote is sent for devbox:~/work/api and the test answers that address
// THEN the project in the list is opened
// AND it is saved in one line
#[test]
fn an_added_remote_that_is_listed_is_opened() {
    let mut state = State::default();
    let server_id = open_ready(&mut state, ssh("devbox", "/home/me/work/api"));
    open_ready(&mut state, local("/srv/web"));
    send(&mut state, UiMsg::AddRemote(ssh("devbox", "~/work/api")));

    let job_id = testing_job(&state);
    assert_eq!(opened(&mut state, job_id, SERVER_ADDRESS), []);
    let source = ssh("devbox", "/home/me/work/api");
    assert_eq!(state.remote_check, RemoteCheck::Added(source.clone()));
    let effects = send(&mut state, UiMsg::OpenProject(source.clone()));
    assert_eq!(state.remote_check, RemoteCheck::Tested(source));
    let [(job_id, _)] = &jobs(&effects)[..] else {
        panic!("the project is not opened: {effects:?}");
    };
    let effects = opened(&mut state, *job_id, SERVER_ADDRESS);

    assert_eq!(state.projects.len(), 2);
    assert_eq!(state.projects[0].project_id, server_id);
    assert_eq!(state.active_project_id, Some(server_id));
    assert_eq!(saved(&effects), ["/srv/web", SERVER_ADDRESS]);
}

// E19 AC 33: one check at a time.
// GIVEN a test of devbox:/srv/api that runs
// WHEN TestRemote and AddRemote are sent for other:/srv/api
// THEN nothing new starts and the first check stays
#[test]
fn a_second_check_is_ignored() {
    let mut state = State::default();
    send(&mut state, UiMsg::TestRemote(ssh("devbox", "/srv/api")));
    let running = state.remote_check.clone();

    for message in [
        UiMsg::TestRemote(ssh("other", "/srv/api")),
        UiMsg::AddRemote(ssh("other", "/srv/api")),
    ] {
        assert_eq!(send(&mut state, message), []);
        assert_eq!(state.remote_check, running);
    }
}

// E19 AC 34: the active project can't be removed, another one can.
// GIVEN two server projects, one active
// WHEN RemoveRemote is sent for the active one
// THEN nothing changes
// WHEN it is sent for the other
// THEN it leaves the list and the saved list
#[test]
fn only_an_inactive_remote_is_removed() {
    let mut state = State::default();
    let inactive_id = open_ready(&mut state, ssh("devbox", "/srv/api"));
    let active_id = open_ready(&mut state, ssh("devbox", "/srv/web"));
    let projects = state.projects.clone();

    let effects = send(&mut state, UiMsg::RemoveRemote(active_id));

    assert_eq!(effects, []);
    assert_eq!(state.projects, projects);

    let effects = send(&mut state, UiMsg::RemoveRemote(inactive_id));

    let left: Vec<ProjectId> = state
        .projects
        .iter()
        .map(|project| project.project_id)
        .collect();
    assert_eq!(left, [active_id]);
    assert_eq!(state.active_project_id, Some(active_id));
    assert_eq!(saved(&effects), ["ssh://devbox/srv/web"]);
}

const OTHER_TEXT: &str = "git: fatal: bad object";

fn diff(path: &str) -> Arc<[Arc<FileDiff>]> {
    Arc::from([Arc::new(FileDiff {
        old_path: path.into(),
        new_path: path.into(),
        status: FileStatus::Modified,
        old_mode: 0o100644,
        new_mode: 0o100644,
        kind: FileKind::Text,
        added: 1,
        removed: 1,
        generated: false,
        patch: "@@ -1 +1 @@\n-one\n+two\n".into(),
        full_context: false,
        blob: "2222222".into(),
    })])
}

fn loaded(path: &str) -> GitOutput {
    GitOutput::Review {
        files: diff(path),
        commits: Some(Arc::from([])),
        staging: Some(Arc::new(Staging {
            head: "abc123".into(),
            ..Staging::default()
        })),
    }
}

fn review_job(effects: &[Effect]) -> JobId {
    effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Git(job_id, GitJob::LoadReview { .. }) => Some(*job_id),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no review is loaded: {effects:?}"))
}

fn only_review(state: &State) -> ReviewId {
    *state.reviews.keys().next().unwrap()
}

// a server's review on screen with a draft on a.txt
fn server_review() -> (State, ReviewId) {
    let mut state = State::default();
    let job_id = open(&mut state, ssh("devbox", "/srv/api"));
    let effects = opened(&mut state, job_id, "ssh://devbox/srv/api");
    let job_id = review_job(&effects);
    let review_id = only_review(&state);
    update(&mut state, Msg::Git(job_id, Ok(loaded("a.txt"))));
    update(
        &mut state,
        Msg::ReviewState(review_id, SavedReview::default()),
    );
    let line = LineRef {
        side: LineSide::New,
        line: 1,
    };
    let input = DraftInput {
        draft_id: None,
        anchor: Anchor::Line {
            path: "a.txt".into(),
            start: line,
            end: line,
        },
        quote: "+two".into(),
        body: "why?".into(),
        at: None,
    };
    send(&mut state, UiMsg::SaveDraft(review_id, input));
    assert_eq!(state.reviews[&review_id].drafts.len(), 1);
    (state, review_id)
}

fn refresh_fails(state: &mut State, review_id: ReviewId, text: &str) {
    let job_id = review_job(&send(state, UiMsg::Refresh(review_id)));
    update(state, Msg::Git(job_id, Err(text.into())));
}

// E19 AC 50: a server that can't be reached takes nothing away.
// GIVEN a server's review on screen with a draft
// WHEN Refresh is sent and the server can't be reached
// THEN files, commits, staging and draft stay, and the load is Ready
// AND offline is ssh's text and the refresh is Idle
#[test]
fn a_failed_reload_of_a_server_review_keeps_the_diff() {
    let (mut state, review_id) = server_review();
    let before = state.reviews[&review_id].clone();
    assert_eq!(before.offline, None);

    refresh_fails(&mut state, review_id, OFFLINE_TEXT);

    let review = &state.reviews[&review_id];
    assert_eq!(review.files, before.files);
    assert_eq!(review.commits, before.commits);
    assert_eq!(review.staging, before.staging);
    assert_eq!(review.drafts, before.drafts);
    assert_eq!(review.load, Load::Ready);
    assert_eq!(review.offline.as_deref(), Some(OFFLINE_TEXT));
    assert_eq!(state.refresh, Refresh::Idle);
}

// E19 AC 51: the next load that works ends it.
// GIVEN an offline review
// WHEN the server is back and Refresh is sent
// THEN the new files show and offline is None
#[test]
fn a_reload_that_works_ends_offline() {
    let (mut state, review_id) = server_review();
    refresh_fails(&mut state, review_id, OFFLINE_TEXT);

    let job_id = review_job(&send(&mut state, UiMsg::Refresh(review_id)));
    update(&mut state, Msg::Git(job_id, Ok(loaded("b.txt"))));

    let review = &state.reviews[&review_id];
    assert_eq!(review.files, diff("b.txt"));
    assert_eq!(review.load, Load::Ready);
    assert_eq!(review.offline, None);
}

// E19 AC 52: any other failure is a failure.
// GIVEN a server's review on screen
// WHEN Refresh is sent and git there fails with "git: fatal: bad object"
// THEN the load is Failed with it, and offline is None
#[test]
fn another_failure_of_a_reload_is_failed() {
    let (mut state, review_id) = server_review();

    refresh_fails(&mut state, review_id, OTHER_TEXT);

    let review = &state.reviews[&review_id];
    assert_eq!(review.load, Load::Failed(OTHER_TEXT.into()));
    assert_eq!(review.offline, None);
}

// E19 AC 53: a first load has nothing to keep.
// GIVEN a server's review on screen
// WHEN another target is opened and the server can't be reached
// THEN the new review is Failed with ssh's text, and offline is None
#[test]
fn a_first_load_offline_is_failed() {
    let (mut state, _) = server_review();
    let project_id = state.active_project_id.unwrap();
    let target = Target::Commit {
        sha: "abc123".into(),
    };

    let job_id = review_job(&send(&mut state, UiMsg::OpenReview(project_id, target)));
    update(&mut state, Msg::Git(job_id, Err(OFFLINE_TEXT.into())));

    let review = &state.reviews[&only_review(&state)];
    assert_eq!(review.load, Load::Failed(OFFLINE_TEXT.into()));
    assert_eq!(review.offline, None);
}

// E19 AC 114: when the server is out of reach, the filters name the diff that stays.
// GIVEN a server's review on screen with all changes and whitespace shown
// WHEN only staged changes are asked for, or whitespace is hidden, and the server can't be reached
// THEN the old files stay, the part is All again and whitespace is shown again
// AND with the server back the same choice loads the other diff
#[test]
fn an_offline_filter_goes_back_to_the_shown_diff() {
    type Choice = fn(ReviewId) -> UiMsg;
    let choices: [(Choice, Part, bool); 2] = [
        (
            |review_id| UiMsg::ShowPart(review_id, Part::Staged),
            Part::Staged,
            false,
        ),
        (|_| UiMsg::HideWhitespace(true), Part::All, true),
    ];
    for (choice, part, hidden) in choices {
        let (mut state, review_id) = server_review();
        let before = state.reviews[&review_id].files.clone();

        let job_id = review_job(&send(&mut state, choice(review_id)));
        update(&mut state, Msg::Git(job_id, Err(OFFLINE_TEXT.into())));

        let review = &state.reviews[&review_id];
        assert_eq!(review.offline.as_deref(), Some(OFFLINE_TEXT));
        assert_eq!(review.files, before);
        assert_eq!(review.part, Part::All);
        assert!(!state.hide_whitespace);

        let job_id = review_job(&send(&mut state, choice(review_id)));
        update(&mut state, Msg::Git(job_id, Ok(loaded("b.txt"))));

        let review = &state.reviews[&review_id];
        assert_eq!(review.files, diff("b.txt"));
        assert_eq!((review.part, state.hide_whitespace), (part, hidden));
    }
}
