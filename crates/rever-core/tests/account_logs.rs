use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use keyring_core::{CredentialStore, Entry, Error as KeyringError, mock};
use rever_core::{
    Account, AccountCheck, AccountError, AccountInput, Core, CoreConfig, OpenKeyring, Secret,
    State, UiMsg,
};
use rever_testkit::{Answer, FakeGitLab, good, tls_ca};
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

fn connected(url: &str) -> AccountCheck {
    AccountCheck::Connected(url.to_string(), VERSION)
}

fn tested(url: &str) -> AccountCheck {
    AccountCheck::Tested(url.to_string(), VERSION)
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
        body: body.to_string(),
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
        body: String::new(),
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
    wait_check(&core, refused("Enter an address like gitlab.com")).await;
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
