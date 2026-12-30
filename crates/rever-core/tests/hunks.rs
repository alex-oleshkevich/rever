#![cfg(unix)]

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::Duration,
};

use rever_core::{
    Change, Core, CoreConfig, HunkAction, LineRef, LineSide, Load, NoticeId, Part, Project,
    ProjectLoad, Review, Source, State, Stored, Target, UiMsg, Work,
};
use rever_testkit::{clean_repo, own_git, staging_repo};
use tempfile::TempDir;
use tokio::time::timeout;

const WAIT_SECS: u64 = 15;
const BLOCKS: usize = 6;

fn sandbox() -> TempDir {
    let dir = TempDir::new().unwrap();
    own_git(&dir.path().join("bin"));
    own_git(&dir.path().join("tools"));
    dir
}

fn git(sandbox: &Path, repo: &Path, args: &[&str]) -> Vec<u8> {
    let mut command = Command::new(sandbox.join("tools/git"));
    for (name, _) in env::vars_os() {
        if name.as_encoded_bytes().starts_with(b"GIT_") {
            command.env_remove(name);
        }
    }
    let output = command.current_dir(repo).args(args).output().unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

fn config(sandbox: &Path) -> CoreConfig {
    CoreConfig {
        config_dir: sandbox.join("config"),
        state_dir: sandbox.join("state"),
        search_path: Some(sandbox.join("bin").into()),
        home_dir: None,
        visual: None,
        editor: None,
        keyring: None,
        ssh: rever_core::SshConfig::default(),
    }
}

fn f_text(added: bool, edited: &[usize]) -> String {
    let lead = if added { "n1\nn2\nn3\nn4\n" } else { "" };
    let blocks: String = (1..=BLOCKS)
        .map(|block| {
            let x = if edited.contains(&block) { "y" } else { "x" };
            format!("{{\n  {x}\n}}\n\n")
        })
        .collect();
    format!("{lead}a\nb\nc\nd\n{blocks}")
}

fn hunk(action: HunkAction, path: &str, line: u32) -> Change {
    Change::Hunk(
        action,
        path.into(),
        LineRef {
            side: LineSide::New,
            line,
        },
    )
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

fn project(state: &State) -> Option<&Project> {
    state
        .projects
        .iter()
        .find(|project| Some(project.project_id) == state.active_project_id)
}

fn review(state: &State) -> Option<&Arc<Review>> {
    state
        .reviews
        .values()
        .find(|review| Some(review.project_id) == state.active_project_id)
}

fn settled(review: &Review) -> bool {
    !matches!(review.load, Load::Loading { .. })
}

struct Rig {
    sandbox: TempDir,
    repo: PathBuf,
    core: Core,
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.core.shutdown();
    }
}

impl Rig {
    async fn open(repo: &Path) -> Rig {
        Rig::open_in(sandbox(), repo).await
    }

    async fn open_in(sandbox: TempDir, repo: &Path) -> Rig {
        let core = Core::start(config(sandbox.path())).unwrap();
        core.send(UiMsg::OpenProject(Source::Local {
            path: repo.to_path_buf(),
        }));
        wait_for(&core, |state| {
            project(state).is_some_and(|project| matches!(project.load, ProjectLoad::Ready(_)))
                && review(state).is_some_and(|review| {
                    review.target == Target::WorkingTree
                        && review.load == Load::Ready
                        && review.stored == Stored::Loaded
                })
        })
        .await;
        Rig {
            sandbox,
            repo: repo.to_path_buf(),
            core,
        }
    }

    fn state(&self) -> Arc<State> {
        Arc::clone(&self.core.state().borrow())
    }

    fn review(&self) -> Arc<Review> {
        Arc::clone(review(&self.state()).unwrap())
    }

    async fn show(&self, part: Part) {
        self.core
            .send(UiMsg::ShowPart(self.review().review_id, part));
        wait_for(&self.core, |state| {
            review(state).is_some_and(|review| review.part == part && settled(review))
        })
        .await;
    }

    async fn write(&self, change: Change) -> String {
        let before = self.state();
        let shown = self.review();
        let old = project(&before).unwrap().work.clone();
        let seen: Vec<NoticeId> = before
            .notices
            .iter()
            .map(|notice| notice.notice_id)
            .collect();
        self.core
            .send(UiMsg::Write(shown.review_id, shown.load_id, change));

        let state = wait_for(&self.core, |state| {
            let work = &project(state).unwrap().work;
            let ended = *work != old && matches!(work, Work::Done { .. } | Work::Failed { .. });
            let noticed = state
                .notices
                .iter()
                .any(|notice| !seen.contains(&notice.notice_id));
            (ended || noticed)
                && !matches!(work, Work::Running { .. })
                && review(state).is_some_and(|review| settled(review))
        })
        .await;

        if let Some(notice) = state
            .notices
            .iter()
            .find(|notice| !seen.contains(&notice.notice_id))
        {
            return notice.text.to_string();
        }
        match &project(&state).unwrap().work {
            Work::Done { text, .. } => text.to_string(),
            other => panic!("the write did not succeed: {other:?}"),
        }
    }

    fn index(&self, path: &str) -> Vec<u8> {
        let spec = format!(":{path}");
        git(
            self.sandbox.path(),
            &self.repo,
            &["cat-file", "blob", &spec],
        )
    }
}

// AC 46: a hunk staged from All takes the copy of the code that the screen showed.
// GIVEN S in All
// WHEN Hunk(Stage, f.txt, New 22) is sent
// THEN the text is "Staged a hunk of f.txt"
// AND the index of f.txt is F2, all of it
// AND part is Unstaged
// AND f.txt on disk is F1
#[tokio::test]
async fn a_hunk_from_all_takes_the_copy_on_screen() {
    let fixture = staging_repo();
    let rig = Rig::open(fixture.path()).await;

    assert_eq!(
        rig.write(hunk(HunkAction::Stage, "f.txt", 22)).await,
        "Staged a hunk of f.txt"
    );

    assert_eq!(rig.index("f.txt"), f_text(false, &[4]).into_bytes());
    assert_eq!(rig.review().part, Part::Unstaged);
    assert_eq!(
        fs::read(rig.repo.join("f.txt")).unwrap(),
        f_text(true, &[4]).into_bytes()
    );
}

// AC 47: a hunk unstaged from Staged takes its new start from the index.
// GIVEN S in Staged
// WHEN Hunk(Unstage, g.txt, New 22) is sent
// THEN the text is "Unstaged a hunk of g.txt"
// AND the index of g.txt is G2, all of it
// AND part is Staged
#[tokio::test]
async fn a_hunk_from_staged_is_unstaged_in_place() {
    let fixture = staging_repo();
    let rig = Rig::open(fixture.path()).await;
    rig.show(Part::Staged).await;

    assert_eq!(
        rig.write(hunk(HunkAction::Unstage, "g.txt", 22)).await,
        "Unstaged a hunk of g.txt"
    );

    assert_eq!(rig.index("g.txt"), f_text(true, &[3]).into_bytes());
    assert_eq!(rig.review().part, Part::Staged);
}

// AC 48: a hunk staged from Unstaged keeps the line that is already in the index.
// GIVEN S in Unstaged
// WHEN Hunk(Stage, both.txt, New 18) is sent
// THEN the text is "Staged a hunk of both.txt"
// AND the index of both.txt has L2 and L18 and nothing else changed
#[tokio::test]
async fn a_hunk_keeps_the_line_already_staged() {
    let fixture = staging_repo();
    let rig = Rig::open(fixture.path()).await;
    rig.show(Part::Unstaged).await;

    assert_eq!(
        rig.write(hunk(HunkAction::Stage, "both.txt", 18)).await,
        "Staged a hunk of both.txt"
    );

    let expected: String = (1..=20)
        .map(|n| match n {
            2 => "L2\n".to_string(),
            18 => "L18\n".to_string(),
            n => format!("l{n}\n"),
        })
        .collect();
    assert_eq!(rig.index("both.txt"), expected.into_bytes());
}

// AC 49: a file changed after it was read stages nothing.
// GIVEN S, then a line added to f.txt on disk
// WHEN Hunk(Stage, f.txt, New 22) is sent
// THEN the notice is "f.txt changed since you read it, so nothing was staged"
// AND the index of f.txt is F0
// AND part is All
#[tokio::test]
async fn a_hunk_of_a_file_changed_after_the_read_stages_nothing() {
    let fixture = staging_repo();
    let rig = Rig::open(fixture.path()).await;
    fs::write(
        rig.repo.join("f.txt"),
        format!("{}extra\n", f_text(true, &[4])),
    )
    .unwrap();

    assert_eq!(
        rig.write(hunk(HunkAction::Stage, "f.txt", 22)).await,
        "f.txt changed since you read it, so nothing was staged"
    );

    assert_eq!(rig.index("f.txt"), f_text(false, &[]).into_bytes());
    assert_eq!(rig.review().part, Part::All);
}

// AC 49a: what another process stages while git reads the hunk stops the write.
// GIVEN S loaded, then a clean filter on f.txt that stages a changed g.txt whenever it runs
// WHEN Hunk(Stage, f.txt, New 22) is sent
// THEN the notice is that the staged changes moved on
// AND the index of f.txt is F0
#[tokio::test]
async fn an_add_while_reading_the_hunk_refuses_it() {
    let fixture = staging_repo();
    let sandbox = sandbox();
    let root = sandbox.path().display().to_string();
    let clean = format!("[ -e '{root}/loaded' ] && '{root}/tools/git' add g.txt; cat");
    git(
        sandbox.path(),
        fixture.path(),
        &["config", "filter.race.clean", &clean],
    );
    let attributes = fixture.path().join(".git/info/attributes");
    fs::write(attributes, "f.txt filter=race\n").unwrap();
    let rig = Rig::open_in(sandbox, fixture.path()).await;
    fs::write(rig.repo.join("g.txt"), "outside\n").unwrap();
    fs::write(rig.sandbox.path().join("loaded"), "").unwrap();

    assert_eq!(
        rig.write(hunk(HunkAction::Stage, "f.txt", 22)).await,
        "The branch or the staged changes are no longer the ones on screen. Look again, then retry"
    );

    assert_eq!(rig.index("g.txt"), b"outside\n");
    assert_eq!(rig.index("f.txt"), f_text(false, &[]).into_bytes());
}

// AC 49b: a name with brackets is a name, not a pattern.
// GIVEN a repository with a1.txt and a[1].txt, both F0 committed and F1 on disk
// WHEN Hunk(Stage, a[1].txt, New 22) is sent
// THEN the text is "Staged a hunk of a[1].txt"
// AND the index of a[1].txt is F2, and that of a1.txt is F0
#[tokio::test]
async fn a_hunk_of_a_name_with_brackets_is_staged() {
    let fixture = clean_repo();
    let sandbox = sandbox();
    let repo = fixture.path();
    for name in ["a1.txt", "a[1].txt"] {
        fs::write(repo.join(name), f_text(false, &[])).unwrap();
    }
    git(sandbox.path(), repo, &["add", "."]);
    git(sandbox.path(), repo, &["commit", "-q", "-m", "F0"]);
    for name in ["a1.txt", "a[1].txt"] {
        fs::write(repo.join(name), f_text(true, &[4])).unwrap();
    }
    let rig = Rig::open_in(sandbox, repo).await;

    assert_eq!(
        rig.write(hunk(HunkAction::Stage, "a[1].txt", 22)).await,
        "Staged a hunk of a[1].txt"
    );

    assert_eq!(rig.index("a[1].txt"), f_text(false, &[4]).into_bytes());
    assert_eq!(rig.index("a1.txt"), f_text(false, &[]).into_bytes());
}

// AC 50: the user's git settings don't change the hunk that is staged.
// GIVEN S with apply.whitespace=fix, apply.ignoreWhitespace=change, diff.interHunkContext=99,
// diff.context=10, diff.noprefix=true, diff.suppressBlankEmpty=true and color.ui=always in its config,
// and f.txt on disk with a trailing space on its changed line
// WHEN Hunk(Stage, f.txt, New 22) is sent
// THEN the text is "Staged a hunk of f.txt"
// AND the index of f.txt is F2 with that trailing space
#[tokio::test]
async fn the_user_git_settings_do_not_change_the_staged_hunk() {
    let fixture = staging_repo();
    let sandbox = sandbox();
    for (key, value) in [
        ("apply.whitespace", "fix"),
        ("apply.ignoreWhitespace", "change"),
        ("diff.interHunkContext", "99"),
        ("diff.context", "10"),
        ("diff.noprefix", "true"),
        ("diff.suppressBlankEmpty", "true"),
        ("color.ui", "always"),
    ] {
        git(sandbox.path(), fixture.path(), &["config", key, value]);
    }
    fs::write(
        fixture.path().join("f.txt"),
        f_text(true, &[4]).replacen("  y\n", "  y \n", 1),
    )
    .unwrap();
    let rig = Rig::open_in(sandbox, fixture.path()).await;

    assert_eq!(
        rig.write(hunk(HunkAction::Stage, "f.txt", 22)).await,
        "Staged a hunk of f.txt"
    );

    assert_eq!(
        rig.index("f.txt"),
        f_text(false, &[4])
            .replacen("  y\n", "  y \n", 1)
            .into_bytes()
    );
}

// AC 51: every hunk of a file staged one at a time leaves the file in the index as on disk.
// GIVEN a repository whose only change is f.txt: F0 committed, F1 on disk
// WHEN Hunk(Stage, f.txt, New 22) and then Hunk(Stage, f.txt, New 1) are sent
// THEN each text is "Staged a hunk of f.txt"
// AND no unstaged entry is f.txt
// AND the index of f.txt is F1
#[tokio::test]
async fn every_hunk_staged_one_at_a_time_gives_the_file_on_disk() {
    let fixture = clean_repo();
    let sandbox = sandbox();
    let repo = fixture.path();
    fs::write(repo.join("f.txt"), f_text(false, &[])).unwrap();
    git(sandbox.path(), repo, &["add", "f.txt"]);
    git(sandbox.path(), repo, &["commit", "-q", "-m", "F0"]);
    fs::write(repo.join("f.txt"), f_text(true, &[4])).unwrap();
    let rig = Rig::open_in(sandbox, repo).await;

    for line in [22, 1] {
        assert_eq!(
            rig.write(hunk(HunkAction::Stage, "f.txt", line)).await,
            "Staged a hunk of f.txt"
        );
    }

    assert!(
        rig.review()
            .staging
            .unstaged
            .iter()
            .all(|entry| &*entry.path != "f.txt")
    );
    assert_eq!(rig.index("f.txt"), f_text(true, &[4]).into_bytes());
}
