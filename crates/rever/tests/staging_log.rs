#![cfg(unix)]
#![allow(clippy::disallowed_methods, clippy::disallowed_types)]

use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use rever::logs;
use rever_core::{
    Change, Core, CoreConfig, Files, HunkAction, LineRef, LineSide, Load, ProjectLoad, Review,
    Source, State, Stored, Target, UiMsg, Work,
};
use rever_testkit::{own_git, staging_repo};
use tempfile::TempDir;

const WAIT_SECS: u64 = 15;
const POLL_MS: u64 = 10;

fn wait_for(core: &Core, condition: impl Fn(&State) -> bool) -> Arc<State> {
    let started = Instant::now();
    loop {
        let state = Arc::clone(&core.state().borrow());
        if condition(&state) {
            return state;
        }
        assert!(started.elapsed() < Duration::from_secs(WAIT_SECS));
        thread::sleep(Duration::from_millis(POLL_MS));
    }
}

fn loaded(state: &State) -> Option<&Arc<Review>> {
    state.reviews.values().find(|review| {
        review.target == Target::WorkingTree
            && review.load == Load::Ready
            && review.stored == Stored::Loaded
    })
}

fn write(core: &Core, change: Change) -> Work {
    let before = wait_for(core, |state| loaded(state).is_some());
    let review = loaded(&before).unwrap();
    let old = before.projects[0].work.clone();
    core.send(UiMsg::Write(review.review_id, review.load_id, change));
    let state = wait_for(core, |state| {
        let work = &state.projects[0].work;
        *work != old && !matches!(work, Work::Running { .. }) && loaded(state).is_some()
    });
    state.projects[0].work.clone()
}

fn script(path: &Path, body: &str) {
    // a child writes it, or a fork elsewhere can hold it open and exec fails as busy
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

// AC 16a: the log names what a write touched, and never holds the message or a hook's words.
// GIVEN S with the app's log file
// WHEN Unstage(back.txt) is sent, then Commit("#1 fix\n\nbody") with a failing hook, then without it
// THEN the log has "back.txt" and its old index blob 11592585ded88bdf672e77d6b8b21929a7763625
// AND it holds neither "#1 fix" nor a line of the hook
// Added 2026-12-24 (E25b): AC 51a: GIVEN the state after the last step, WHEN Hunk(Stage, f.txt, New 22) is sent, THEN the log has "stage hunk" and b13cfac0e9b23a3222c773d0857aa2723045875e
#[test]
fn the_log_has_the_files_and_no_message() {
    let logs_dir = TempDir::new().unwrap();
    let guard = logs::init(logs_dir.path()).unwrap();
    let fixture = staging_repo();
    let root = TempDir::new().unwrap();
    let hook = fixture.path().join(".git/hooks/pre-commit");
    script(
        &hook,
        "yes 'a line of hook output' | head -n 3300\necho no\nexit 1",
    );
    let core = Core::start(CoreConfig {
        config_dir: root.path().join("config"),
        state_dir: root.path().join("state"),
        search_path: Some(own_git(&root.path().join("bin")).into()),
        home_dir: None,
        visual: None,
        editor: None,
        keyring: None,
        ssh: rever_core::SshConfig::default(),
    })
    .unwrap();
    core.send(UiMsg::OpenProject(Source::Local {
        path: fixture.path().to_path_buf(),
    }));
    wait_for(&core, |state| {
        state
            .projects
            .first()
            .is_some_and(|project| matches!(project.load, ProjectLoad::Ready(_)))
    });

    let unstaged = write(&core, Change::Unstage(Files::One("back.txt".into())));
    assert!(matches!(unstaged, Work::Done { .. }), "{unstaged:?}");
    let failed = write(&core, Change::Commit("#1 fix\n\nbody".into()));
    assert!(
        matches!(&failed, Work::Failed { output, .. } if output.contains("a line of hook output")),
        "{failed:?}"
    );
    fs::remove_file(hook).unwrap();
    let committed = write(&core, Change::Commit("#1 fix\n\nbody".into()));
    assert!(matches!(committed, Work::Done { .. }), "{committed:?}");
    let staged = write(
        &core,
        Change::Hunk(
            HunkAction::Stage,
            "f.txt".into(),
            LineRef {
                side: LineSide::New,
                line: 22,
            },
        ),
    );
    assert!(
        matches!(&staged, Work::Done { text, .. } if text.as_ref() == "Staged a hunk of f.txt"),
        "{staged:?}"
    );
    core.shutdown();
    drop(guard);

    let log: String = fs::read_dir(logs_dir.path())
        .unwrap()
        .map(|entry| fs::read_to_string(entry.unwrap().path()).unwrap())
        .collect();
    assert!(log.contains("back.txt"));
    assert!(log.contains("11592585ded88bdf672e77d6b8b21929a7763625"));
    assert!(!log.contains("#1 fix"));
    assert!(!log.contains("a line of hook output"));
    assert!(log.contains("stage hunk"));
    assert!(log.contains("b13cfac0e9b23a3222c773d0857aa2723045875e"));
}
