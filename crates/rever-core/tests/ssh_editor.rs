#![cfg(unix)]

use std::{
    env, fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::Duration,
};

use rever_core::{
    Core, CoreConfig, Load, ProjectId, RemoteCheck, Review, Source, SshConfig, State, Stored,
    Target, UiMsg,
};
use rever_testkit::{
    FakeGitLab, FakeSsh, MrOrigin, build_clean_repo, build_mr_origin, fake_editor, fake_ssh,
    own_git,
};
use tempfile::TempDir;
use tokio::time::{sleep, timeout};

const WAIT_SECS: u64 = 60;
const SWEEP_SECS: u64 = 5;
const POLL_MILLIS: u64 = 10;
const GATHER_MILLIS: u64 = 50;
const HOST: &str = "devbox";
const HOST_WITH_PORT: &str = "me@devbox:2222";
const TOKEN: &str = "glpat-e19secret";
const CHECKOUTS: &str = ".local/state/rever/worktrees";
const OTHER_ID: &str = "0123456789abcdef";
const AWAY: &str = "ssh: connect to host devbox port 22: Connection refused";
const EDITORS: [&str; 7] = [
    "zed",
    "zeditor",
    "code",
    "code-insiders",
    "codium",
    "cursor",
    "gedit",
];

struct Sandbox {
    _dir: TempDir,
    root: PathBuf,
    ssh: FakeSsh,
}

impl Sandbox {
    // bin/ is this computer, server/ is the other machine
    fn new() -> Sandbox {
        // macOS's own temp folder is too long for a control socket
        let dir = TempDir::new_in("/tmp").unwrap();
        let root = dir.path().canonicalize().unwrap();
        let ssh = fake_ssh(&root.join("bin"), &root.join("server"));
        own_git(&root.join("bin"));
        own_git(&root.join("tools"));
        for name in EDITORS {
            fake_editor(&root.join("bin"), name, &root.join("editor.txt"), 0);
        }
        Sandbox {
            _dir: dir,
            root,
            ssh,
        }
    }

    // a repository on the server, with the files `names` besides its own
    fn repo(&self, names: &[&str]) -> PathBuf {
        let repo = self.root.join("repo");
        build_clean_repo(&repo);
        for name in names {
            fs::write(repo.join(name), "one\ntwo\n").unwrap();
        }
        repo
    }

    fn config(&self, visual: &str) -> CoreConfig {
        CoreConfig {
            config_dir: self.root.join("config"),
            state_dir: self.root.join("state"),
            search_path: Some(self.root.join("bin").into()),
            home_dir: None,
            visual: Some(visual.into()),
            editor: None,
            keyring: None,
            ssh: SshConfig {
                gather: Duration::from_millis(GATHER_MILLIS),
                ..SshConfig::default()
            },
        }
    }

    fn editor_file(&self) -> PathBuf {
        self.root.join("editor.txt")
    }

    fn checkouts_dir(&self) -> PathBuf {
        self.ssh.home().join(CHECKOUTS)
    }

    fn id(&self) -> String {
        let text = fs::read_to_string(self.root.join("state/id")).unwrap();
        text.trim().to_string()
    }

    // every worktree of `repo` but itself, as the server's git lists them
    fn worktrees(&self, repo: &Path) -> Vec<PathBuf> {
        self.git(repo, &["worktree", "list", "--porcelain"])
            .lines()
            .filter_map(|line| line.strip_prefix("worktree "))
            .map(PathBuf::from)
            .filter(|path| path != repo)
            .collect()
    }

    fn git(&self, dir: &Path, args: &[&str]) -> String {
        let mut command = Command::new(self.root.join("tools/git"));
        for (name, _) in env::vars_os() {
            if name.as_encoded_bytes().starts_with(b"GIT_") {
                command.env_remove(name);
            }
        }
        let output = command.current_dir(dir).args(args).output().unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim_end().into()
    }
}

struct Session {
    core: Core,
    project: ProjectId,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.core.shutdown();
    }
}

impl Session {
    async fn open(sandbox: &Sandbox, visual: &str, host: &str, path: &Path) -> Session {
        let core = Core::start(sandbox.config(visual)).unwrap();
        let mut session = Session {
            core,
            project: ProjectId(0),
        };
        session.core.send(UiMsg::OpenProject(Source::Ssh {
            host: host.into(),
            path: path.to_str().unwrap().into(),
        }));
        let state = session
            .wait_for(|state| {
                current(state).is_some_and(|review| {
                    review.target == Target::WorkingTree
                        && review.load == Load::Ready
                        && review.stored == Stored::Loaded
                })
            })
            .await;
        session.project = state.active_project_id.unwrap();
        session
    }

    async fn wait_for(&self, condition: impl Fn(&State) -> bool) -> Arc<State> {
        let mut receiver = self.core.state();
        let state = timeout(
            Duration::from_secs(WAIT_SECS),
            receiver.wait_for(|state| condition(state)),
        )
        .await
        .expect("in time")
        .unwrap();
        Arc::clone(&state)
    }

    fn edit(&self, path: &str, line: u32) {
        let state = Arc::clone(&self.core.state().borrow());
        let review_id = current(&state).unwrap().review_id;
        self.core
            .send(UiMsg::OpenInEditor(review_id, path.into(), line));
    }

    async fn notice(&self, matches: impl Fn(&str) -> bool) -> String {
        let state = self
            .wait_for(|state| state.notices.iter().any(|notice| matches(&notice.text)))
            .await;
        state
            .notices
            .iter()
            .find(|notice| matches(&notice.text))
            .unwrap()
            .text
            .to_string()
    }

    async fn open_mr(&self, number: u64) {
        self.core
            .send(UiMsg::OpenMr(self.project, format!("!{number}")));
        self.wait_for(|state| {
            current(state).is_some_and(|review| {
                matches!(review.target, Target::Mr { number: found, .. } if found == number)
                    && review.load == Load::Ready
                    && review.stored == Stored::Loaded
                    && review.threads.load == Load::Ready
            })
        })
        .await;
    }

    fn leave(&self) {
        self.core
            .send(UiMsg::OpenReview(self.project, Target::WorkingTree));
    }
}

fn current(state: &State) -> Option<&Arc<Review>> {
    state
        .reviews
        .values()
        .find(|review| Some(review.project_id) == state.active_project_id)
}

async fn until(condition: impl Fn() -> bool) {
    timeout(Duration::from_secs(WAIT_SECS), async {
        while !condition() {
            sleep(Duration::from_millis(POLL_MILLIS)).await;
        }
    })
    .await
    .expect("in time");
}

async fn assert_started(sandbox: &Sandbox, expected: String) {
    let read = || fs::read_to_string(sandbox.editor_file()).unwrap_or_default();
    timeout(Duration::from_secs(WAIT_SECS), async {
        while read() != expected {
            sleep(Duration::from_millis(POLL_MILLIS)).await;
        }
    })
    .await
    .ok();
    assert_eq!(read(), expected);
    fs::remove_file(sandbox.editor_file()).unwrap();
}

// E19 AC 90: Zed gets an ssh address with the user, the port and the line.
// GIVEN an ssh project of me@devbox:2222, $VISUAL a fake zed and a file "a b#c.rs"
// WHEN it is opened at line 7
// THEN zed gets ssh://me@devbox:2222/…/a%20b%23c.rs:7
#[tokio::test]
async fn zed_gets_an_ssh_address() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo(&["a b#c.rs"]);
    let session = Session::open(&sandbox, "zed", HOST_WITH_PORT, &repo).await;

    session.edit("a b#c.rs", 7);

    let root = repo.display();
    assert_started(
        &sandbox,
        format!("zed\nssh://me@devbox:2222{root}/a%20b%23c.rs:7\n"),
    )
    .await;
}

// E19 AC 90: what a URL gives a meaning is percent-encoded, a leading dash is not an option.
// GIVEN files with a leading dash, %, ?, a colon and a non-ASCII letter
// WHEN each is opened in zeditor
// THEN each address is percent-encoded as UTF-8, with :line after it
#[tokio::test]
async fn zed_addresses_are_percent_encoded() {
    let cases = [
        ("-dash.rs", "-dash.rs"),
        ("100%.rs", "100%25.rs"),
        ("why?.rs", "why%3F.rs"),
        ("at:12.rs", "at%3A12.rs"),
        ("é.rs", "%C3%A9.rs"),
    ];
    let sandbox = Sandbox::new();
    let repo = sandbox.repo(&cases.map(|(name, _)| name));
    let session = Session::open(&sandbox, "zeditor", HOST, &repo).await;

    for (name, encoded) in cases {
        session.edit(name, 3);

        let root = repo.display();
        assert_started(
            &sandbox,
            format!("zeditor\nssh://devbox{root}/{encoded}:3\n"),
        )
        .await;
    }
}

// E19 AC 90: a repository opened below the home folder.
// GIVEN the project devbox:~/work/api
// WHEN a file is opened
// THEN the editor gets its absolute path on the server
#[tokio::test]
async fn a_home_path_reaches_the_editor_absolute() {
    let sandbox = Sandbox::new();
    let repo = sandbox.ssh.home().join("work/api");
    build_clean_repo(&repo);
    fs::write(repo.join("x.rs"), "one\n").unwrap();
    let session = Session::open(&sandbox, "zed", HOST, Path::new("~/work/api")).await;

    session.edit("x.rs", 1);

    let root = repo.display();
    assert_started(&sandbox, format!("zed\nssh://devbox{root}/x.rs:1\n")).await;
}

// E19 AC 91: VS Code and its kin take a remote authority.
// GIVEN a fake code, code-insiders, codium or cursor, and the host devbox or me@devbox
// WHEN x.rs is opened at line 7
// THEN it gets --remote ssh-remote+[user@]host --goto /…/x.rs:7
#[tokio::test]
async fn vs_code_gets_the_remote_authority() {
    for editor in ["code", "code-insiders", "codium", "cursor"] {
        for host in [HOST, "me@devbox"] {
            let sandbox = Sandbox::new();
            let repo = sandbox.repo(&["x.rs"]);
            let session = Session::open(&sandbox, editor, host, &repo).await;

            session.edit("x.rs", 7);

            let root = repo.display();
            assert_started(
                &sandbox,
                format!("{editor}\n--remote\nssh-remote+{host}\n--goto\n{root}/x.rs:7\n"),
            )
            .await;
        }
    }
}

// E19 AC 92: what an editor can't open is said, and nothing starts.
// GIVEN a fake code with a port that isn't the config's, and a fake gedit
// WHEN a file is opened
// THEN the notice says why
// AND no editor started
#[tokio::test]
async fn an_editor_that_cannot_open_the_server_is_said() {
    let cases = [
        (
            "code",
            HOST_WITH_PORT,
            "VS Code can't open me@devbox:2222: name it in your ssh config without a port",
        ),
        (
            "gedit",
            HOST,
            "Couldn't open in editor: gedit can't open files on devbox. Set $VISUAL to Zed or VS Code",
        ),
    ];
    for (editor, host, expected) in cases {
        let sandbox = Sandbox::new();
        let repo = sandbox.repo(&["x.rs"]);
        let session = Session::open(&sandbox, editor, host, &repo).await;

        session.edit("x.rs", 7);

        session.notice(|text| text == expected).await;
        assert!(!sandbox.editor_file().exists(), "{editor}");
    }
}

// the MR !482 of the server's repository, with an account for its forge here
struct Mr {
    sandbox: Sandbox,
    _dir: TempDir,
    origin: MrOrigin,
    _server: FakeGitLab,
    session: Session,
}

impl Mr {
    async fn open() -> Mr {
        let sandbox = Sandbox::new();
        let dir = TempDir::new().unwrap();
        let origin = build_mr_origin(dir.path());
        let server = FakeGitLab::start(origin.answer(TOKEN));
        origin.use_ssh();
        let url = &server.url;
        fs::create_dir_all(sandbox.root.join("config")).unwrap();
        fs::write(
            sandbox.root.join("config/settings.toml"),
            format!("[[accounts]]\nurl = \"{url}\"\n"),
        )
        .unwrap();
        fs::create_dir_all(sandbox.root.join("state")).unwrap();
        fs::write(
            sandbox.root.join("state/tokens.json"),
            format!("{{\"{url}\":\"{TOKEN}\"}}"),
        )
        .unwrap();
        let session = Session::open(&sandbox, "zed", HOST, &origin.repo).await;
        session.open_mr(482).await;
        Mr {
            sandbox,
            _dir: dir,
            origin,
            _server: server,
            session,
        }
    }

    // the path on the server of the file `path` once it is opened
    async fn open_file(&self, path: &str) -> PathBuf {
        let editor_file = self.sandbox.editor_file();
        fs::remove_file(&editor_file).ok();
        self.session.edit(path, 1);
        let read = || fs::read_to_string(&editor_file).unwrap_or_default();
        until(|| read().ends_with(":1\n")).await;
        let text = read();
        let file = text
            .strip_prefix("zed\nssh://devbox")
            .and_then(|rest| rest.strip_suffix(":1\n"))
            .unwrap_or_else(|| panic!("not a zed address: {text:?}"));
        PathBuf::from(file)
    }

    // the checkout's folder, after src/log.rs was opened in it
    async fn checkout(&self) -> PathBuf {
        let file = self.open_file("src/log.rs").await;
        let dir = file.parent().and_then(Path::parent).unwrap().to_path_buf();
        assert_eq!(file, dir.join("src/log.rs"));
        dir
    }

    fn worktrees(&self) -> Vec<PathBuf> {
        self.sandbox.worktrees(&self.origin.repo)
    }

    fn add_worktree(&self, folder: &Path) {
        let folder = folder.to_str().unwrap();
        self.sandbox.git(
            &self.origin.repo,
            // rever keeps a worktree with a reflog: you worked in it
            &[
                "-c",
                "core.logAllRefUpdates=false",
                "worktree",
                "add",
                "-q",
                "--detach",
                folder,
                &self.origin.head,
            ],
        );
    }
}

// E19 AC 93: the checkout of an MR is on the server, and goes with the MR.
// GIVEN an MR of a server
// WHEN a file is opened
// THEN its worktree is at the head below ~/.local/state/rever/worktrees/{id} there
// WHEN the MR is left
// THEN the worktree is gone
#[tokio::test]
async fn the_checkout_is_on_the_server_and_goes_with_the_mr() {
    let mr = Mr::open().await;

    let dir = mr.checkout().await;

    let id = mr.sandbox.id();
    assert!(
        id.len() == 16 && id.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "{id:?}"
    );
    assert!(
        dir.starts_with(mr.sandbox.checkouts_dir().join(&id)),
        "{dir:?}"
    );
    assert!(dir.ends_with("482"), "{dir:?}");
    assert_eq!(mr.sandbox.git(&dir, &["rev-parse", "HEAD"]), mr.origin.head);
    assert_eq!(mr.worktrees(), std::slice::from_ref(&dir));
    assert!(!mr.sandbox.root.join("state/worktrees").exists());

    mr.session.leave();

    until(|| !dir.exists() && mr.worktrees().is_empty()).await;
}

// E19 AC 93: a checkout somebody worked in stays.
// GIVEN the checkout with a changed file
// WHEN the MR is left
// THEN it is still there, and the notice names it
#[tokio::test]
async fn a_changed_checkout_stays() {
    let mr = Mr::open().await;
    let dir = mr.checkout().await;
    fs::write(dir.join("src/log.rs"), "mine\n").unwrap();

    mr.session.leave();

    let expected = format!(
        "Kept the checkout of !482 with your changes: {}",
        dir.display()
    );
    mr.session.notice(|text| text == expected).await;
    assert_eq!(
        fs::read_to_string(dir.join("src/log.rs")).unwrap(),
        "mine\n"
    );
}

// E19 AC 94: the sweep takes only this rever's checkouts.
// GIVEN beside them a worktree below another id, one that isn't rever's and a plain folder
// WHEN the MR is left, rever restarts, and a crash had left a checkout of its own
// THEN its own are gone and all the others are still there
// AND the id is the same
#[tokio::test]
async fn the_folders_of_others_stay() {
    let mut mr = Mr::open().await;
    let dir = mr.checkout().await;
    let id = mr.sandbox.id();
    let own = mr.sandbox.checkouts_dir().join(&id);
    let other = mr
        .sandbox
        .checkouts_dir()
        .join(OTHER_ID)
        .join(dir.strip_prefix(&own).unwrap());
    let yours = mr.sandbox.checkouts_dir().join("yours");
    let notes = dir.parent().unwrap().join("notes");
    mr.add_worktree(&other);
    mr.add_worktree(&yours);
    fs::create_dir_all(&notes).unwrap();
    fs::write(notes.join("keep.txt"), "mine\n").unwrap();

    mr.session.leave();
    until(|| !dir.exists()).await;
    assert!(other.exists() && yours.exists() && notes.join("keep.txt").exists());

    mr.session.core.shutdown();
    let left = own.join("left/2");
    mr.add_worktree(&left);
    mr.session = Session::open(&mr.sandbox, "zed", HOST, &mr.origin.repo).await;

    until(|| !left.exists()).await;
    // the checkout waits for the sweep, so an opened file proves that the sweep is over
    mr.session.open_mr(482).await;
    mr.checkout().await;
    assert!(other.exists(), "swept another id's");
    assert!(yours.exists(), "swept a worktree that isn't rever's");
    assert!(notes.join("keep.txt").exists());
    assert_eq!(mr.sandbox.id(), id);
}

// E19 AC 93, 94: leaving while the server is away keeps the folder, the next open sweeps it.
// GIVEN an untouched checkout, and a server that stops answering
// WHEN the MR is left
// THEN the folder stays
// WHEN the server is back and the project opens again
// THEN the folder is gone
#[tokio::test]
async fn a_checkout_left_while_away_is_swept_at_the_next_open() {
    let mut mr = Mr::open().await;
    let dir = mr.checkout().await;
    let folder = dir.to_str().unwrap().to_string();
    mr.sandbox.ssh.fail(255, AWAY);
    let before = mr.sandbox.ssh.runs().len();

    mr.session.leave();

    until(|| {
        mr.sandbox
            .ssh
            .runs()
            .iter()
            .skip(before)
            .any(|run| run.ended && run.script.contains(&folder))
    })
    .await;
    mr.session.core.shutdown();
    assert!(dir.exists());

    mr.sandbox.ssh.unset("fail");
    mr.session = Session::open(&mr.sandbox, "zed", HOST, &mr.origin.repo).await;

    until(|| !dir.exists() && mr.worktrees().is_empty()).await;
}

// E19 AC 95: a link of the MR that leads out of the checkout.
// GIVEN !495, whose notes.md is a link to a file outside
// WHEN notes.md is opened
// THEN it is refused with today's text and no editor starts
// WHEN inside.rs, a link that stays inside, is opened
// THEN it opens
#[tokio::test]
async fn a_link_that_leads_out_is_refused() {
    let mr = Mr::open().await;
    mr.session.open_mr(495).await;

    mr.session.edit("notes.md", 1);

    mr.session
        .notice(|text| text == "Couldn't open in editor: notes.md leads out of the checkout")
        .await;
    assert!(!mr.sandbox.editor_file().exists());
    let file = mr.open_file("inside.rs").await;
    assert!(file.ends_with("495/inside.rs"), "{file:?}");
}

// E19 AC 95a: an old git there would let the MR choose a filter to run.
// GIVEN git 2.39.5 on the server
// WHEN a file of an MR is opened
// THEN the text names the server, its git and the one it needs, and no folder is made there
#[tokio::test]
async fn an_old_git_there_makes_no_checkout() {
    let mut mr = Mr::open().await;
    mr.session.core.shutdown();
    mr.sandbox.ssh.set("git-version", "2.39.5");
    mr.session = Session::open(&mr.sandbox, "zed", HOST, &mr.origin.repo).await;
    mr.session.open_mr(482).await;

    mr.session.edit("src/token.rs", 1);

    let text = "devbox has git 2.39.5; an MR's checkout needs 2.41 or newer";
    mr.session.notice(move |said| said.contains(text)).await;
    assert!(!mr.sandbox.checkouts_dir().exists());
    assert!(!mr.sandbox.editor_file().exists());
}

// E19 AC 95: without readlink -f the server can't vouch for a link.
// GIVEN !495 and a server without readlink
// WHEN inside.rs is opened
// THEN it is refused and no editor starts
#[tokio::test]
async fn a_link_is_refused_without_readlink() {
    let mr = Mr::open().await;
    mr.session.open_mr(495).await;
    fs::remove_file(mr.sandbox.root.join("server/server-bin/readlink")).unwrap();

    mr.session.edit("inside.rs", 1);

    mr.session
        .notice(|text| text.starts_with("Couldn't ") && text.contains("inside.rs"))
        .await;
    assert!(!mr.sandbox.editor_file().exists());
}

impl Mr {
    // the same computer and server, after rever quit
    async fn start_again(&mut self, path: &Path) {
        self.session = Session::open(&self.sandbox, "zed", HOST, path).await;
    }
}

// E19 AC 110: testing a remote sweeps nothing.
// GIVEN a file of an MR open from its checkout on the server
// WHEN TestRemote is sent for that project
// THEN the checkout stays
#[tokio::test]
async fn testing_a_remote_keeps_the_checkout() {
    let mr = Mr::open().await;
    let dir = mr.checkout().await;
    // goes with the folder if it is swept and made again
    fs::write(dir.join("marker"), "mine\n").unwrap();
    let exclude = mr.origin.repo.join(".git/info/exclude");
    fs::write(exclude, "marker\n").unwrap();
    let source = Source::Ssh {
        host: HOST.into(),
        path: mr.origin.repo.to_str().unwrap().into(),
    };

    mr.session.core.send(UiMsg::TestRemote(source.clone()));

    mr.session
        .wait_for(|state| state.remote_check == RemoteCheck::Tested(source.clone()))
        .await;
    // a sweep runs on its own after the answer, and nothing tells that there is none
    sleep(Duration::from_secs(SWEEP_SECS)).await;
    assert!(dir.join("marker").exists(), "swept");
}

// E19 AC 111: without a readable id there is no folder that is rever's.
// GIVEN <state>/id empty or "../x" at the next start, and worktrees below the folder of checkouts
// WHEN the project opens and a file of an MR is opened
// THEN nothing is removed, the text names the file, and no editor starts
#[tokio::test]
async fn a_broken_id_removes_nothing() {
    for broken in ["", "../x"] {
        let mut mr = Mr::open().await;
        let dir = mr.checkout().await;
        let checkouts = mr.sandbox.checkouts_dir();
        let own = checkouts.join(mr.sandbox.id());
        mr.session.core.shutdown();
        fs::remove_file(mr.sandbox.editor_file()).ok();
        let id_file = mr.sandbox.root.join("state/id");
        fs::write(&id_file, broken).unwrap();
        let beside = [
            own.join("left/2"),
            checkouts.join(OTHER_ID).join("repo/482"),
            checkouts.join("yours"),
            // where "../x" would lead
            checkouts.parent().unwrap().join("x/repo/482"),
        ];
        for folder in &beside {
            mr.add_worktree(folder);
        }
        let repo = mr.origin.repo.clone();

        mr.start_again(&repo).await;
        mr.session.open_mr(482).await;
        mr.session.edit("src/log.rs", 1);

        let text = format!("{} holds no id: delete it", id_file.display());
        mr.session.notice(|notice| notice.contains(&text)).await;
        for folder in &beside {
            assert!(folder.exists(), "{broken:?} removed {folder:?}");
        }
        assert!(!mr.sandbox.editor_file().exists(), "{broken:?} {dir:?}");
    }
}

// E19 AC 112: a kept checkout opened as a project sweeps nothing beside it.
// GIVEN a kept checkout, and an untouched one beside it
// WHEN the kept one opens as a project
// THEN the other stays
#[tokio::test]
async fn a_kept_checkout_as_a_project_keeps_its_neighbours() {
    let mut mr = Mr::open().await;
    let dir = mr.checkout().await;
    fs::write(dir.join("src/log.rs"), "mine\n").unwrap();
    mr.session.leave();
    mr.session
        .notice(|text| text.starts_with("Kept the checkout of !482"))
        .await;
    mr.session.core.shutdown();
    let beside = dir.parent().unwrap().join("483");
    mr.add_worktree(&beside);

    mr.start_again(&dir).await;

    // the checkout waits for the sweep, so an opened file proves that the sweep is over
    mr.session.open_mr(482).await;
    mr.open_file("src/log.rs").await;
    assert!(beside.exists(), "swept the checkout beside");
    assert_eq!(
        fs::read_to_string(dir.join("src/log.rs")).unwrap(),
        "mine\n"
    );
}

// E19 AC 123: what rever keeps of a private repository is private too.
// GIVEN an MR of a server
// WHEN a file is opened
// THEN only you can enter rever's folder of checkouts there, and its state folder here
#[tokio::test]
async fn the_folders_of_rever_are_private() {
    let mr = Mr::open().await;
    let mode = |folder: &Path| fs::metadata(folder).unwrap().permissions().mode() & 0o777;

    mr.checkout().await;

    let there = mr.sandbox.checkouts_dir().join(mr.sandbox.id());
    assert_eq!(mode(&there), 0o700);
    assert_eq!(mode(&mr.sandbox.root.join("state")), 0o700);

    // E19 AC 124: and when a file of a checkout that is there already is opened
    fs::set_permissions(&there, fs::Permissions::from_mode(0o755)).unwrap();
    fs::remove_file(mr.sandbox.editor_file()).unwrap();
    mr.checkout().await;
    assert_eq!(mode(&there), 0o700);
}

// E19 AC 123: a link of the MR that leads into the checkout of another.
// GIVEN the checkout with beside.rs, a link to a file in the folder next to it
// WHEN beside.rs is opened
// THEN it is refused as one that leads out
#[tokio::test]
async fn a_link_to_another_checkout_is_refused() {
    let mr = Mr::open().await;
    let dir = mr.checkout().await;
    let other = dir.with_file_name("7");
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("theirs.rs"), "theirs\n").unwrap();
    symlink("../7/theirs.rs", dir.join("beside.rs")).unwrap();

    mr.session.edit("beside.rs", 1);

    mr.session
        .notice(|text| text == "Couldn't open in editor: beside.rs leads out of the checkout")
        .await;
}
