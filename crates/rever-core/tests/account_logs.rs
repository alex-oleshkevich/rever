#[cfg(unix)]
use std::{env, process::Command};
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use keyring_core::{CredentialStore, Entry, Error as KeyringError, mock};
use rever_core::{
    Account, AccountCheck, AccountError, AccountInput, Checked, Core, CoreConfig, Forge,
    OpenKeyring, Secret, State, TokenFrom, UiMsg,
};
use rever_testkit::{Answer, FakeGitLab, good, tls_ca};
#[cfg(unix)]
use rever_testkit::{fake_gh, good_github};
use tempfile::TempDir;
use tokio::time::timeout;
use tracing::Level;

const WAIT_SECS: u64 = 10;
const VERSION: [u16; 3] = [19, 6, 2];

#[derive(Clone, Default)]
struct Buffer(Arc<Mutex<Vec<u8>>>);

impl io::Write for Buffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn mock_store() -> Arc<CredentialStore> {
    mock::Store::new().unwrap()
}

fn opener(store: &Arc<CredentialStore>) -> OpenKeyring {
    let store = Arc::clone(store);
    Arc::new(move || -> keyring_core::Result<Arc<CredentialStore>> { Ok(Arc::clone(&store)) })
}

fn config(root: &Path, keyring: Option<OpenKeyring>) -> CoreConfig {
    CoreConfig {
        config_dir: root.join("config"),
        state_dir: root.join("state"),
        search_path: None,
        home_dir: None,
        visual: None,
        editor: None,
        keyring,
        ssh: rever_core::SshConfig::default(),
    }
}

fn start(root: &Path, store: Option<&Arc<CredentialStore>>) -> Core {
    Core::start(config(root, store.map(opener))).unwrap()
}

fn entry(store: &Arc<CredentialStore>, url: &str) -> Entry {
    Entry::new_in_store(store, "rever", url).unwrap()
}

fn fail_next(store: &Arc<CredentialStore>, url: &str, error: KeyringError) {
    let credential = entry(store, url);
    credential
        .as_any()
        .downcast_ref::<mock::Cred>()
        .unwrap()
        .set_error(error);
}

fn account(url: &str) -> Account {
    Account {
        url: url.to_string(),
        forge: Forge::GitLab,
        ca: None,
    }
}

fn connect(url: &str, token: &str) -> UiMsg {
    connect_with(account(url), token, false)
}

fn connect_with(account: Account, token: &str, keep_in_file: bool) -> UiMsg {
    UiMsg::ConnectAccount(AccountInput {
        account,
        token: Secret::new(token.to_string()),
        keep_in_file,
    })
}

fn checked(version: Option<[u16; 3]>, token_from: TokenFrom) -> Checked {
    Checked {
        version,
        token_from,
    }
}

fn connected(url: &str) -> AccountCheck {
    AccountCheck::Connected(url.to_string(), checked(Some(VERSION), TokenFrom::Stored))
}

fn tested(url: &str) -> AccountCheck {
    AccountCheck::Tested(url.to_string(), checked(Some(VERSION), TokenFrom::Stored))
}

fn refused(text: &str) -> AccountCheck {
    AccountCheck::Failed(None, AccountError::Failed(text.to_string()))
}

fn refused_row(url: &str, text: &str) -> AccountCheck {
    AccountCheck::Failed(
        Some(url.to_string()),
        AccountError::Failed(text.to_string()),
    )
}

fn keyring_refused_row(url: &str, text: &str) -> AccountCheck {
    AccountCheck::Failed(
        Some(url.to_string()),
        AccountError::Keyring(text.to_string()),
    )
}

fn host(url: &str) -> &str {
    url.trim_start_matches("https://")
        .trim_start_matches("http://")
}

fn reply(status: u16, body: &str) -> Answer {
    Answer {
        status,
        headers: Vec::new(),
        body: body.into(),
    }
}

fn settings_file(root: &Path) -> PathBuf {
    root.join("config/settings.toml")
}

fn tokens_file(root: &Path) -> PathBuf {
    root.join("state/tokens.json")
}

fn write_settings(root: &Path, text: &str) {
    fs::create_dir_all(root.join("config")).unwrap();
    fs::write(settings_file(root), text).unwrap();
}

fn write_tokens(root: &Path, text: &str) {
    fs::create_dir_all(root.join("state")).unwrap();
    fs::write(tokens_file(root), text).unwrap();
}

async fn wait_for(core: &Core, condition: impl Fn(&State) -> bool) {
    let mut state = core.state();
    timeout(
        Duration::from_secs(WAIT_SECS),
        state.wait_for(|state| condition(state)),
    )
    .await
    .expect("the state did not change in time")
    .expect("the core stopped");
}

async fn wait_check(core: &Core, expected: AccountCheck) {
    wait_for(core, |state| state.account_check == expected).await;
}

async fn wait_accounts(core: &Core, expected: Vec<Account>) {
    wait_for(core, |state| state.settings.accounts == expected).await;
}

async fn custom_ca(store: &Arc<CredentialStore>) {
    let server = FakeGitLab::start_on(0, true, good);
    let addr = host(&server.url).to_string();
    let saved = format!("https://{addr}");
    let root = TempDir::new().unwrap();

    let core = start(root.path(), Some(store));
    core.send(connect_with(
        Account {
            url: addr.clone(),
            forge: Forge::GitLab,
            ca: Some(tls_ca()),
        },
        "glpat-e13-secret",
        false,
    ));
    wait_check(&core, connected(&saved)).await;
    wait_accounts(
        &core,
        vec![Account {
            url: saved.clone(),
            forge: Forge::GitLab,
            ca: Some(tls_ca()),
        }],
    )
    .await;
    core.shutdown();

    let core = start(root.path(), Some(store));
    core.send(UiMsg::TestAccount(saved.clone()));
    wait_check(&core, tested(&saved)).await;
    core.shutdown();
}

#[tokio::test]
async fn the_log_never_holds_a_token() {
    let buffer = Buffer::default();
    let writer = buffer.clone();
    tracing_subscriber::fmt()
        .with_max_level(Level::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .init();

    let store = mock_store();
    let server = FakeGitLab::start(good);
    let url = server.url.clone();

    let root = TempDir::new().unwrap();
    let core = start(root.path(), Some(&store));
    core.send(connect(&format!("{url}/"), "glpat-e13-secret"));
    wait_check(&core, connected(&url)).await;
    wait_accounts(&core, vec![account(&url)]).await;
    core.shutdown();

    let root = TempDir::new().unwrap();
    let core = start(root.path(), None);
    core.send(connect_with(account(&url), "glpat-e13-secret", true));
    wait_check(&core, connected(&url)).await;
    wait_accounts(&core, vec![account(&url)]).await;
    core.send(UiMsg::TestAccount(url.clone()));
    wait_check(&core, tested(&url)).await;
    core.shutdown();

    let root = TempDir::new().unwrap();
    write_settings(root.path(), "[[accounts]]\nurl = \"https://a.example\"\n");
    write_tokens(root.path(), "{\"https://a.example\": 5");
    let damaged = format!(
        "Couldn't use {}: line 1 is damaged, fix or delete the file",
        tokens_file(root.path()).display()
    );
    let core = start(root.path(), Some(&store));
    core.send(UiMsg::TestAccount("https://a.example".to_string()));
    wait_check(&core, refused_row("https://a.example", &damaged)).await;
    core.send(connect(&url, "glpat-e13-secret"));
    wait_check(&core, refused(&damaged)).await;
    core.shutdown();

    let root = TempDir::new().unwrap();
    let core = start(root.path(), Some(&store));
    core.send(connect(&url, "glpat-e13-secret"));
    wait_check(&core, connected(&url)).await;
    wait_accounts(&core, vec![account(&url)]).await;
    fail_next(
        &store,
        &url,
        KeyringError::BadEncoding("glpat-e13-secret".as_bytes().to_vec()),
    );
    core.send(UiMsg::TestAccount(url.clone()));
    wait_check(
        &core,
        keyring_refused_row(&url, "The keyring failed: Password data is not valid UTF-8"),
    )
    .await;
    core.shutdown();

    let picky = FakeGitLab::start(|req| {
        if req.authorization.as_deref() == Some("Bearer glpat-e13-secret") {
            good(req)
        } else {
            reply(401, "{}")
        }
    });
    let root = TempDir::new().unwrap();
    let core = start(root.path(), Some(&store));
    core.send(connect(&picky.url, "glpat-e13-secret"));
    wait_check(&core, connected(&picky.url)).await;
    wait_accounts(&core, vec![account(&picky.url)]).await;
    core.send(connect(&picky.url, "glpat-e13-other"));
    wait_check(
        &core,
        refused(&format!(
            "{} rejected the token: it is wrong, expired or revoked",
            host(&picky.url)
        )),
    )
    .await;
    core.shutdown();

    let second = FakeGitLab::start(good);
    let second_url = second.url.clone();
    let first = FakeGitLab::start(move |_| Answer {
        status: 302,
        headers: vec![(
            "Location".to_string(),
            format!("{second_url}/api/v4/metadata"),
        )],
        body: Vec::new(),
    });
    let root = TempDir::new().unwrap();
    let core = start(root.path(), Some(&store));
    core.send(connect(&first.url, "glpat-e13-secret"));
    wait_check(
        &core,
        refused(&format!(
            "{} redirects to {}: use that address",
            host(&first.url),
            host(&second.url)
        )),
    )
    .await;
    core.shutdown();

    let root = TempDir::new().unwrap();
    let core = start(root.path(), Some(&store));
    core.send(connect("example-e13-secret.01.x", "glpat-e13-secret"));
    wait_check(
        &core,
        refused("Enter an address like github.com or gitlab.com"),
    )
    .await;
    core.send(connect("http://x.example", "glpat-e13-secret"));
    wait_check(
        &core,
        refused("http sends the token unencrypted: use https"),
    )
    .await;
    core.shutdown();

    if !cfg!(target_os = "macos") {
        custom_ca(&store).await;
    }

    let log = String::from_utf8_lossy(&buffer.0.lock().unwrap()).into_owned();
    assert!(log.contains("account call"));
    assert!(log.contains("account call failed"));
    assert!(log.contains("forge request"));
    assert!(!log.contains("e13-secret"));
    assert!(!log.contains("103, 108, 112"));
}

#[cfg(unix)]
const CHILD_URL: &str = "REVER_E29_LOG_URL";

#[cfg(unix)]
fn github(url: &str) -> Account {
    Account {
        url: url.to_string(),
        forge: Forge::GitHub,
        ca: None,
    }
}

#[cfg(unix)]
fn start_in(root: &Path, store: &Arc<CredentialStore>, bin: PathBuf) -> Core {
    let config = CoreConfig {
        search_path: Some(bin.into_os_string()),
        ..config(root, Some(opener(store)))
    };
    Core::start(config).unwrap()
}

#[cfg(unix)]
fn variable(url: &str) -> String {
    let (_, port) = url.rsplit_once(':').unwrap();
    format!("REVER_TOKEN_127_0_0_1_{port}")
}

// E29 AC 27: the log names a GitHub account call and never a token.
// GIVEN a child process with the variable of AC 18, and every log level on
// WHEN it connects with a typed token, meets a single sign-on refusal, tests with the
// variable, connects with the token of gh, meets a gh that fails, and types six token texts
// THEN the log has action="connect" and the host
// AND no token, no "Bearer", no value of the variable, no single sign-on URL and none of
// the typed texts
#[cfg(unix)]
#[test]
fn the_log_never_holds_a_github_token() {
    let server = FakeGitLab::start(good_github);

    let status = Command::new(env::current_exe().unwrap())
        .args([
            "--exact",
            "the_log_never_holds_a_github_token_child",
            "--ignored",
        ])
        .env(CHILD_URL, &server.url)
        .env(variable(&server.url), "env-secret")
        .status()
        .unwrap();

    assert!(status.success());
    assert_eq!(server.requests().len(), 2);
}

// The child of the_log_never_holds_a_github_token: it does nothing on its own.
#[cfg(unix)]
#[tokio::test]
#[ignore = "run by the_log_never_holds_a_github_token"]
async fn the_log_never_holds_a_github_token_child() {
    let Ok(env_url) = env::var(CHILD_URL) else {
        return;
    };
    let buffer = Buffer::default();
    let writer = buffer.clone();
    tracing_subscriber::fmt()
        .with_max_level(Level::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .init();
    let store = mock_store();

    let typed = FakeGitLab::start(good_github);
    let root = TempDir::new().unwrap();
    let core = start(root.path(), Some(&store));
    core.send(connect_with(github(&typed.url), "ghp_e29secret", false));
    wait_check(
        &core,
        AccountCheck::Connected(
            typed.url.clone(),
            checked(Some([3, 21, 0]), TokenFrom::Stored),
        ),
    )
    .await;
    wait_accounts(&core, vec![github(&typed.url)]).await;
    core.shutdown();

    let sso = FakeGitLab::start(|_| Answer {
        status: 403,
        headers: vec![(
            "X-GitHub-SSO".to_string(),
            "required; url=https://evil.example/x".to_string(),
        )],
        body: Vec::new(),
    });
    let root = TempDir::new().unwrap();
    let core = start(root.path(), Some(&store));
    core.send(connect_with(github(&sso.url), "ghp_e29secret", false));
    wait_check(
        &core,
        refused(&format!(
            "The token lacks a permission: authorize it for the organization's single sign-on on {}",
            host(&sso.url)
        )),
    )
    .await;
    core.shutdown();

    let root = TempDir::new().unwrap();
    write_settings(
        root.path(),
        &format!("[[accounts]]\nurl = \"{env_url}\"\nforge = \"github\"\n"),
    );
    let core = start(root.path(), Some(&store));
    core.send(UiMsg::TestAccount(env_url.clone()));
    wait_check(
        &core,
        AccountCheck::Tested(
            env_url.clone(),
            checked(Some([3, 21, 0]), TokenFrom::Env(variable(&env_url))),
        ),
    )
    .await;
    core.shutdown();

    let signed_in = FakeGitLab::start(good_github);
    let root = TempDir::new().unwrap();
    let bin = fake_gh(&root.path().join("bin"), "echo gho_e29secret");
    let core = start_in(root.path(), &store, bin);
    core.send(connect_with(github(&signed_in.url), "", false));
    wait_check(
        &core,
        AccountCheck::Connected(
            signed_in.url.clone(),
            checked(Some([3, 21, 0]), TokenFrom::Gh),
        ),
    )
    .await;
    wait_accounts(&core, vec![github(&signed_in.url)]).await;
    core.shutdown();

    let failing = FakeGitLab::start(good_github);
    let root = TempDir::new().unwrap();
    let bin = fake_gh(&root.path().join("bin"), "echo gho_e29secret\nexit 1");
    let core = start_in(root.path(), &store, bin);
    core.send(connect_with(github(&failing.url), "", false));
    wait_check(
        &core,
        refused("Enter a token, or sign in with gh auth login"),
    )
    .await;
    core.shutdown();

    for address in [
        "github_pat_e29.x",
        "ghp_e29.x",
        "gho_e29.x",
        "ghu_e29.x",
        "ghs_e29.x",
        "ghr_e29.x",
    ] {
        let root = TempDir::new().unwrap();
        let core = start(root.path(), Some(&store));
        core.send(connect_with(github(address), "ghp_e29secret", false));
        wait_check(
            &core,
            refused("Enter an address like github.com or gitlab.com"),
        )
        .await;
        core.shutdown();
    }

    let log = String::from_utf8_lossy(&buffer.0.lock().unwrap()).into_owned();
    assert!(log.contains("action=\"connect\""));
    assert!(log.contains(host(&typed.url)));
    for secret in ["e29secret", "env-secret", "Bearer", "evil.example", "e29.x"] {
        assert!(!log.contains(secret), "{secret} is in the log");
    }
}
