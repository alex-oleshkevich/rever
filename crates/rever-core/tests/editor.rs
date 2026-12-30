#![cfg(unix)]

use std::ffi::OsString;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use rever_core::{
    Core, CoreConfig, Load, Notice, NoticeSource, ProjectLoad, ReviewId, Source, State, UiMsg,
};
use rever_testkit::{FixtureRepo, clean_repo, editor_bin, fake_editor};
use tempfile::TempDir;
use tokio::time::{sleep, timeout};

const WAIT_SECS: u64 = 10;
const POLL_MILLIS: u64 = 20;

struct Fixture {
    _repo: FixtureRepo,
    _root: TempDir,
    core: Core,
    out: PathBuf,
    target: PathBuf,
    review_id: ReviewId,
}

impl Fixture {
    async fn start(visual: Option<&str>, editor: Option<&str>, fakes: &[(&str, i32)]) -> Fixture {
        let repo = clean_repo();
        let root = TempDir::new().unwrap();
        let out = root.path().join("out.txt");
        let bin = editor_bin(&root.path().join("bin"));
        for (name, code) in fakes {
            fake_editor(&bin, name, &out, *code);
        }
        let core = Core::start(CoreConfig {
            config_dir: root.path().join("config"),
            state_dir: root.path().join("state"),
            search_path: Some(bin.into()),
            home_dir: None,
            visual: visual.map(OsString::from),
            editor: editor.map(OsString::from),
            keyring: None,
            ssh: rever_core::SshConfig::default(),
        })
        .unwrap();
        core.send(UiMsg::OpenProject(Source::Local {
            path: repo.path().to_path_buf(),
        }));

        let state = wait_for(&core, |state| {
            state
                .projects
                .iter()
                .any(|project| matches!(project.load, ProjectLoad::Ready(_)))
                && state
                    .reviews
                    .values()
                    .any(|review| review.load == Load::Ready)
        })
        .await;
        let target = state
            .projects
            .iter()
            .find_map(|project| match &project.load {
                ProjectLoad::Ready(ready) => Some(ready.path.join("a.txt")),
                _ => None,
            })
            .unwrap();
        let review_id = state
            .reviews
            .values()
            .find(|review| review.load == Load::Ready)
            .unwrap()
            .review_id;

        Fixture {
            _repo: repo,
            _root: root,
            core,
            out,
            target,
            review_id,
        }
    }

    fn request(&self) {
        self.core
            .send(UiMsg::OpenInEditor(self.review_id, "a.txt".into(), 12));
    }

    async fn assert_written(&self, expected: String) {
        timeout(Duration::from_secs(WAIT_SECS), async {
            while fs::read_to_string(&self.out).unwrap_or_default() != expected {
                sleep(Duration::from_millis(POLL_MILLIS)).await;
            }
        })
        .await
        .ok();
        assert_eq!(fs::read_to_string(&self.out).unwrap_or_default(), expected);
    }

    async fn notice(&self, text: &str) -> Notice {
        let state = wait_for(&self.core, |state| {
            state.notices.iter().any(|notice| &*notice.text == text)
        })
        .await;
        state
            .notices
            .iter()
            .find(|notice| &*notice.text == text)
            .unwrap()
            .clone()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.core.shutdown();
    }
}

async fn wait_for(core: &Core, condition: impl Fn(&State) -> bool) -> Arc<State> {
    let mut receiver = core.state();
    let state = timeout(
        Duration::from_secs(WAIT_SECS),
        receiver.wait_for(|state| condition(state)),
    )
    .await
    .unwrap()
    .unwrap();
    Arc::clone(&state)
}

// A visual editor runs with its own arguments, then the line and the file.
// GIVEN $VISUAL is "fake-visual --new-window" and the bin holds fake-visual and zed
// WHEN the user opens a.txt at line 12
// THEN the out file is format!("fake-visual\n--new-window\n+12\n{}\n", target.display())
#[tokio::test]
async fn visual_runs_with_its_arguments() {
    let fixture = Fixture::start(
        Some("fake-visual --new-window"),
        None,
        &[("fake-visual", 0), ("zed", 0)],
    )
    .await;

    fixture.request();

    fixture
        .assert_written(format!(
            "fake-visual\n--new-window\n+12\n{}\n",
            fixture.target.display()
        ))
        .await;
}

// Zed is found before $EDITOR.
// GIVEN no $VISUAL, $EDITOR "fake-gui" and the bin holds zed, zeditor and fake-gui
// WHEN the user opens a.txt at line 12
// THEN the out file is format!("zed\n{}:12\n", target.display())
#[tokio::test]
async fn zed_is_found_before_editor() {
    let fixture = Fixture::start(
        None,
        Some("fake-gui"),
        &[("zed", 0), ("zeditor", 0), ("fake-gui", 0)],
    )
    .await;

    fixture.request();

    fixture
        .assert_written(format!("zed\n{}:12\n", fixture.target.display()))
        .await;
}

// zeditor is the next candidate when zed is missing.
// GIVEN no $VISUAL and no $EDITOR, and the bin holds zeditor only
// WHEN the user opens a.txt at line 12
// THEN the out file is format!("zeditor\n{}:12\n", target.display())
#[tokio::test]
async fn zeditor_is_found_when_zed_is_not() {
    let fixture = Fixture::start(None, None, &[("zeditor", 0)]).await;

    fixture.request();

    fixture
        .assert_written(format!("zeditor\n{}:12\n", fixture.target.display()))
        .await;
}

// VS Code takes the --goto form.
// GIVEN $VISUAL "code" and the bin holds code
// WHEN the user opens a.txt at line 12
// THEN the out file is format!("code\n--goto\n{}:12\n", target.display())
#[tokio::test]
async fn code_takes_the_goto_form() {
    let fixture = Fixture::start(Some("code"), None, &[("code", 0)]).await;

    fixture.request();

    fixture
        .assert_written(format!("code\n--goto\n{}:12\n", fixture.target.display()))
        .await;
}

// A terminal $VISUAL is skipped, and zed is used instead.
// GIVEN $VISUAL "nvim" and the bin holds nvim and zed
// WHEN the user opens a.txt at line 12
// THEN the out file is format!("zed\n{}:12\n", target.display())
#[tokio::test]
async fn terminal_visual_is_skipped() {
    let fixture = Fixture::start(Some("nvim"), None, &[("nvim", 0), ("zed", 0)]).await;

    fixture.request();

    fixture
        .assert_written(format!("zed\n{}:12\n", fixture.target.display()))
        .await;
}

// A terminal $VISUAL with -nw falls back to a GUI $EDITOR.
// GIVEN $VISUAL "emacs -nw", $EDITOR "fake-gui" and the bin holds emacs and fake-gui
// WHEN the user opens a.txt at line 12
// THEN the out file is format!("fake-gui\n+12\n{}\n", target.display())
#[tokio::test]
async fn terminal_visual_falls_back_to_editor() {
    let fixture = Fixture::start(
        Some("emacs -nw"),
        Some("fake-gui"),
        &[("emacs", 0), ("fake-gui", 0)],
    )
    .await;

    fixture.request();

    fixture
        .assert_written(format!("fake-gui\n+12\n{}\n", fixture.target.display()))
        .await;
}

// With no editor found, the user gets a notice and nothing is opened.
// GIVEN $VISUAL "nvim", $EDITOR "vim" and the bin holds nvim and vim
// WHEN the user opens a.txt at line 12
// THEN a notice from the action says "Couldn't open in editor: set $VISUAL or install Zed"
// AND the out file does not exist
#[tokio::test]
async fn no_editor_gives_a_notice() {
    let fixture = Fixture::start(Some("nvim"), Some("vim"), &[("nvim", 0), ("vim", 0)]).await;

    fixture.request();

    let notice = fixture
        .notice("Couldn't open in editor: set $VISUAL or install Zed")
        .await;
    assert_eq!(notice.source, NoticeSource::Action);
    assert!(!fixture.out.exists());
}

// An editor that exits with an error is reported with its status.
// GIVEN $VISUAL "fake-fail" and the bin holds fake-fail, which exits with 3
// WHEN the user opens a.txt at line 12
// THEN the out file is format!("fake-fail\n+12\n{}\n", target.display())
// AND the notice "Couldn't open in editor: fake-fail failed (exit status: 3)" is shown
#[tokio::test]
async fn failed_editor_gives_a_notice() {
    let fixture = Fixture::start(Some("fake-fail"), None, &[("fake-fail", 3)]).await;

    fixture.request();

    fixture
        .notice("Couldn't open in editor: fake-fail failed (exit status: 3)")
        .await;
    fixture
        .assert_written(format!("fake-fail\n+12\n{}\n", fixture.target.display()))
        .await;
}

// AC 51
// GIVEN a review of a.txt, the file gone from the disk
// WHEN the user opens it
// THEN one notice says "Couldn't open in editor: a.txt isn't on disk"
// AND no editor ran
#[tokio::test]
async fn a_file_that_is_gone_gives_a_notice() {
    let fixture = Fixture::start(Some("fake-visual"), None, &[("fake-visual", 0)]).await;
    fs::remove_file(&fixture.target).unwrap();

    fixture.request();

    let notice = fixture
        .notice("Couldn't open in editor: a.txt isn't on disk")
        .await;
    assert_eq!(notice.source, NoticeSource::Action);
    assert!(!fixture.out.exists());
}

// AC 55
// GIVEN $VISUAL is a shell script that writes its process id and its process group beside the file
// WHEN the user opens a.txt
// THEN the two are the same: the editor leads a group of its own
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_editor_has_its_own_process_group() {
    let visual = r#"/bin/sh -c 'read -r pid name state parent group rest < /proc/$$/stat; echo "$pid $group" > "$1.group"'"#;
    let fixture = Fixture::start(Some(visual), None, &[]).await;
    let written = PathBuf::from(format!("{}.group", fixture.target.display()));

    fixture.request();

    let text = timeout(Duration::from_secs(WAIT_SECS), async {
        loop {
            let text = fs::read_to_string(&written).unwrap_or_default();
            if text.ends_with('\n') {
                return text;
            }
            sleep(Duration::from_millis(POLL_MILLIS)).await;
        }
    })
    .await
    .unwrap();
    let (pid, group) = text.trim().split_once(' ').unwrap();
    assert_eq!(pid, group);
}
