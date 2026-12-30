use std::{
    collections::BTreeMap,
    env, fs,
    net::TcpListener,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use keyring_core::{CredentialStore, Entry, Error as KeyringError, mock};
use rever_core::{
    Account, AccountCheck, AccountError, AccountInput, Checked, Core, CoreConfig, Forge,
    OpenKeyring, Secret, Setting, State, Theme, TokenFrom, UiMsg, about_account,
};
#[cfg(unix)]
use rever_testkit::fake_gh;
use rever_testkit::{Answer, FakeGitLab, Request, good, good_github, tls_ca};
use tempfile::TempDir;
use tokio::time::timeout;

const WAIT_SECS: u64 = 10;
const QUIT_SECS: u64 = 5;
const VERSION: [u16; 3] = [19, 6, 2];
const CHILD_URL: &str = "REVER_E13_LOOPBACK_URL";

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

fn keyring_refused(text: &str) -> AccountCheck {
    AccountCheck::Failed(None, AccountError::Keyring(text.to_string()))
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

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

fn tokens(root: &Path) -> BTreeMap<String, String> {
    serde_json::from_str(&read(&tokens_file(root))).unwrap()
}

fn files_under(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .unwrap()
        .flat_map(|item| {
            let path = item.unwrap().path();
            if path.is_dir() {
                files_under(&path)
            } else {
                vec![path]
            }
        })
        .collect()
}

#[cfg(unix)]
fn assert_private(path: &Path) {
    use std::os::unix::fs::PermissionsExt;

    assert_eq!(
        fs::metadata(path).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[cfg(not(unix))]
fn assert_private(_path: &Path) {}

fn nothing_saved(root: &Path, store: &Arc<CredentialStore>, url: &str) {
    assert!(!settings_file(root).exists());
    assert!(!tokens_file(root).exists());
    assert!(matches!(
        entry(store, url).get_password(),
        Err(KeyringError::NoEntry)
    ));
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

async fn form_error(core: &Core) -> AccountError {
    let mut state = core.state();
    let found = timeout(
        Duration::from_secs(WAIT_SECS),
        state.wait_for(|state| matches!(state.account_check, AccountCheck::Failed(None, _))),
    )
    .await
    .expect("the form shows no error")
    .expect("the core stopped");
    let AccountCheck::Failed(_, error) = &found.account_check else {
        unreachable!("the wait returns only a failed form")
    };
    error.clone()
}

// AC 9: connecting saves the account and puts the token in the keyring.
// GIVEN no settings file and a GitLab that answers the token and version checks
// WHEN the URL with a trailing slash is connected with the token glpat-e13-secret
// THEN settings.toml is exactly "[[accounts]]\nurl = \"URL\"\n"
// AND the state has that account and Connected(URL, [19, 6, 2])
// AND the keyring entry rever/URL holds the token
// AND the requests are the self and metadata paths, both with the bearer token
#[tokio::test]
async fn connect_saves_url_and_token() {
    let server = FakeGitLab::start(good);
    let url = server.url.clone();
    let root = TempDir::new().unwrap();
    let store = mock_store();
    let core = start(root.path(), Some(&store));

    core.send(connect(&format!("{url}/"), "glpat-e13-secret"));
    wait_check(&core, connected(&url)).await;
    wait_accounts(&core, vec![account(&url)]).await;

    assert_eq!(
        read(&settings_file(root.path())),
        format!("[[accounts]]\nurl = \"{url}\"\n")
    );
    assert_eq!(
        entry(&store, &url).get_password().unwrap(),
        "glpat-e13-secret"
    );
    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].path, "/api/v4/personal_access_tokens/self");
    assert_eq!(requests[1].path, "/api/v4/metadata");
    assert!(
        requests
            .iter()
            .all(|request| request.authorization.as_deref() == Some("Bearer glpat-e13-secret"))
    );
}

// AC 10: no file and no debug output holds the token.
// GIVEN no settings file and a GitLab that answers the token and version checks
// WHEN the account is connected with the token glpat-e13-secret
// THEN no file under the scratch folder contains e13-secret
// AND the debug text of the state does not contain it
#[tokio::test]
async fn the_token_is_in_no_file() {
    let server = FakeGitLab::start(good);
    let url = server.url.clone();
    let root = TempDir::new().unwrap();
    let store = mock_store();
    let core = start(root.path(), Some(&store));

    core.send(connect(&url, "glpat-e13-secret"));
    wait_accounts(&core, vec![account(&url)]).await;

    for path in files_under(root.path()) {
        assert!(!String::from_utf8_lossy(&fs::read(&path).unwrap()).contains("e13-secret"));
    }
    let state = core.state().borrow().clone();
    assert!(!format!("{state:?}").contains("e13-secret"));
}

// AC 11: the file keeps its comments and a later setting stays before the accounts.
// GIVEN settings.toml containing "# mine\ntheme = \"light\" # keep\n"
// WHEN the account is connected with the token glpat-e13-secret
// AND the UI font size is set to 16, and the core shuts down
// THEN settings.toml keeps both comment lines and "ui_font_size = 16" stands before "[[accounts]]"
// AND a new core loads one account
#[tokio::test]
async fn settings_keep_their_comments() {
    let server = FakeGitLab::start(good);
    let url = server.url.clone();
    let root = TempDir::new().unwrap();
    let store = mock_store();
    write_settings(root.path(), "# mine\ntheme = \"light\" # keep\n");
    let core = start(root.path(), Some(&store));

    core.send(connect(&url, "glpat-e13-secret"));
    wait_check(&core, connected(&url)).await;
    wait_accounts(&core, vec![account(&url)]).await;
    assert_eq!(
        read(&settings_file(root.path())),
        format!("# mine\ntheme = \"light\" # keep\n\n[[accounts]]\nurl = \"{url}\"\n")
    );

    core.send(UiMsg::SetSetting(Setting::UiFontSize(16)));
    core.shutdown();

    let text = read(&settings_file(root.path()));
    assert!(text.starts_with("# mine\ntheme = \"light\" # keep\n"));
    let font_size = text.find("ui_font_size = 16\n").unwrap();
    assert!(font_size < text.find("[[accounts]]").unwrap());

    let core = start(root.path(), Some(&store));
    assert_eq!(core.state().borrow().settings.accounts, vec![account(&url)]);
    core.shutdown();
}

// AC 12: connecting again replaces the token and the CA, and keeps the comment.
// GIVEN settings.toml with a comment above an account at "URL/" with ca "/x/old.pem"
// WHEN the account is connected again with the token glpat-e13-other
// THEN the file keeps the comment, has one entry with url "URL" and no ca line
// AND the keyring holds glpat-e13-other
#[tokio::test]
async fn connecting_again_replaces_token_and_ca() {
    let server = FakeGitLab::start(good);
    let url = server.url.clone();
    let root = TempDir::new().unwrap();
    let store = mock_store();
    write_settings(
        root.path(),
        &format!("# mine\n[[accounts]]\nurl = \"{url}/\"\nca = \"/x/old.pem\"\n"),
    );
    let core = start(root.path(), Some(&store));

    core.send(connect(&url, "glpat-e13-other"));
    wait_check(&core, connected(&url)).await;
    wait_accounts(&core, vec![account(&url)]).await;

    let text = read(&settings_file(root.path()));
    assert!(text.starts_with("# mine\n"));
    assert_eq!(text.matches("[[accounts]]").count(), 1);
    assert!(text.contains(&format!("url = \"{url}\"\n")));
    assert!(!text.contains("ca = "));
    assert_eq!(
        entry(&store, &url).get_password().unwrap(),
        "glpat-e13-other"
    );
}

// AC 13: a token saved in the keyring is found after a restart.
// GIVEN an account connected with the token glpat-e13-secret, and the core shut down
// WHEN a new core on the same folders and store tests the account
// THEN the account shows Tested(URL, [19, 6, 2])
// AND the server saw the bearer token in the test's requests
#[tokio::test]
async fn test_finds_the_token_after_a_restart() {
    let server = FakeGitLab::start(good);
    let url = server.url.clone();
    let root = TempDir::new().unwrap();
    let store = mock_store();
    let core = start(root.path(), Some(&store));

    core.send(connect(&url, "glpat-e13-secret"));
    wait_check(&core, connected(&url)).await;
    wait_accounts(&core, vec![account(&url)]).await;
    core.shutdown();

    let core = start(root.path(), Some(&store));
    core.send(UiMsg::TestAccount(url.clone()));
    wait_check(&core, tested(&url)).await;

    let requests = server.requests();
    assert_eq!(requests.len(), 4);
    assert!(
        requests[2..]
            .iter()
            .all(|request| request.authorization.as_deref() == Some("Bearer glpat-e13-secret"))
    );
}

// AC 14: removing an account deletes its token and its entry.
// GIVEN settings.toml with two accounts, and the keyring holding a token for the first
// WHEN the first account is removed
// THEN only the second account is in the file and in the state
// AND the keyring has no entry for the first
#[tokio::test]
async fn remove_deletes_token_and_entry() {
    let root = TempDir::new().unwrap();
    let store = mock_store();
    write_settings(
        root.path(),
        "[[accounts]]\nurl = \"https://a.example\"\n\n[[accounts]]\nurl = \"https://b.example\"\n",
    );
    entry(&store, "https://a.example")
        .set_password("glpat-e13-secret")
        .unwrap();
    let core = start(root.path(), Some(&store));

    core.send(UiMsg::RemoveAccount("https://a.example".to_string()));
    wait_accounts(&core, vec![account("https://b.example")]).await;

    let text = read(&settings_file(root.path()));
    assert!(text.contains("https://b.example"));
    assert!(!text.contains("https://a.example"));
    assert!(matches!(
        entry(&store, "https://a.example").get_password(),
        Err(KeyringError::NoEntry)
    ));
}

// AC 15: a broken settings file is not overwritten by a connect.
// GIVEN a started core and then settings.toml containing "theme = \n"
// WHEN the account is connected with the token glpat-e13-secret
// THEN the action notice starts with "Couldn't save settings.toml: line 1: "
// AND the file bytes are unchanged
#[tokio::test]
async fn a_broken_settings_file_stays_as_it_is() {
    let server = FakeGitLab::start(good);
    let root = TempDir::new().unwrap();
    let store = mock_store();
    let core = start(root.path(), Some(&store));
    write_settings(root.path(), "theme = \n");

    core.send(connect(&server.url, "glpat-e13-secret"));
    wait_for(&core, |state| {
        state.notices.iter().any(|notice| {
            notice
                .text
                .starts_with("Couldn't save settings.toml: line 1: ")
        })
    })
    .await;

    assert_eq!(read(&settings_file(root.path())), "theme = \n");
}

// AC 15a: an inline accounts list is refused and the notice stays after a reload.
// GIVEN settings.toml containing "accounts = []\n" at the start
// WHEN the account is connected with the token glpat-e13-secret
// THEN the notice is "Couldn't save settings.toml: accounts must be written as [[accounts]]"
// AND the file bytes are unchanged
// WHEN "ui_font_size = 16" is added to the file by hand and the settings are reloaded
// THEN the font size is 16 and the notice is still there
#[tokio::test]
async fn an_inline_accounts_list_is_refused() {
    let server = FakeGitLab::start(good);
    let root = TempDir::new().unwrap();
    let store = mock_store();
    write_settings(root.path(), "accounts = []\n");
    let core = start(root.path(), Some(&store));

    core.send(connect(&server.url, "glpat-e13-secret"));
    wait_for(&core, |state| {
        state.notices.iter().any(|notice| {
            &*notice.text == "Couldn't save settings.toml: accounts must be written as [[accounts]]"
        })
    })
    .await;
    assert_eq!(read(&settings_file(root.path())), "accounts = []\n");

    write_settings(root.path(), "accounts = []\nui_font_size = 16\n");
    core.send(UiMsg::ReloadSettings);
    wait_for(&core, |state| state.settings.ui_font_size == 16).await;
    assert!(core.state().borrow().notices.iter().any(|notice| {
        &*notice.text == "Couldn't save settings.toml: accounts must be written as [[accounts]]"
    }));
}

// AC 16: without a keyring nothing is saved and the form says so.
// GIVEN no keyring and a GitLab that answers the token and version checks
// WHEN the account is connected with the token glpat-e13-secret
// THEN the form shows "This system has no keyring"
// AND there is no settings.toml and no tokens.json
#[tokio::test]
async fn without_a_keyring_nothing_is_saved() {
    let server = FakeGitLab::start(good);
    let root = TempDir::new().unwrap();
    let core = start(root.path(), None);

    core.send(connect(&server.url, "glpat-e13-secret"));
    wait_check(&core, keyring_refused("This system has no keyring")).await;

    assert!(!settings_file(root.path()).exists());
    assert!(!tokens_file(root.path()).exists());
}

// AC 17: a token kept in the file works again and the file is private.
// GIVEN no keyring and a GitLab that answers the token and version checks
// WHEN the account is connected with keep in a file and the token glpat-e13-secret
// AND the account is tested
// THEN the account shows Connected and then Tested
// AND tokens.json is {"URL": "glpat-e13-secret"} with mode 0600
// AND the server saw the token in the test
#[tokio::test]
async fn the_file_keeps_the_token() {
    let server = FakeGitLab::start(good);
    let url = server.url.clone();
    let root = TempDir::new().unwrap();
    let core = start(root.path(), None);

    core.send(connect_with(account(&url), "glpat-e13-secret", true));
    wait_check(&core, connected(&url)).await;
    wait_accounts(&core, vec![account(&url)]).await;
    core.send(UiMsg::TestAccount(url.clone()));
    wait_check(&core, tested(&url)).await;

    assert_eq!(
        tokens(root.path()),
        BTreeMap::from([(url.clone(), "glpat-e13-secret".to_string())])
    );
    assert_private(&tokens_file(root.path()));
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.authorization.as_deref() == Some("Bearer glpat-e13-secret"))
    );
}

// AC 18: a token in the file wins over the keyring, and a keyring store empties the file.
// GIVEN settings.toml with the account, tokens.json holding glpat-e13-file, the keyring holding glpat-e13-old
// WHEN the account is tested
// AND connected with the token glpat-e13-secret
// AND tested again
// THEN the first test sends glpat-e13-file
// AND the second test sends glpat-e13-secret
// AND tokens.json is {}
// AND the keyring holds glpat-e13-secret
#[tokio::test]
async fn the_file_wins_and_a_keyring_store_empties_it() {
    let server = FakeGitLab::start(good);
    let url = server.url.clone();
    let root = TempDir::new().unwrap();
    let store = mock_store();
    write_settings(root.path(), &format!("[[accounts]]\nurl = \"{url}\"\n"));
    write_tokens(root.path(), &format!("{{\"{url}\":\"glpat-e13-file\"}}"));
    entry(&store, &url).set_password("glpat-e13-old").unwrap();
    let core = start(root.path(), Some(&store));

    core.send(UiMsg::TestAccount(url.clone()));
    wait_check(&core, tested(&url)).await;
    let requests = server.requests();
    assert!(
        requests
            .iter()
            .all(|request| request.authorization.as_deref() == Some("Bearer glpat-e13-file"))
    );

    core.send(connect(&url, "glpat-e13-secret"));
    wait_check(&core, connected(&url)).await;
    core.send(UiMsg::TestAccount(url.clone()));
    wait_check(&core, tested(&url)).await;

    let requests = server.requests();
    assert_eq!(requests.len(), 6);
    assert!(
        requests[..2]
            .iter()
            .all(|request| request.authorization.as_deref() == Some("Bearer glpat-e13-file"))
    );
    assert!(
        requests[2..]
            .iter()
            .all(|request| request.authorization.as_deref() == Some("Bearer glpat-e13-secret"))
    );
    assert!(tokens(root.path()).is_empty());
    assert_eq!(
        entry(&store, &url).get_password().unwrap(),
        "glpat-e13-secret"
    );
}

// AC 19: a damaged token file is left alone by every call.
// GIVEN tokens.json containing {"https://a.example": 5 and the account https://a.example
// WHEN that account is tested, then a connect is made, then tested, then connected with keep in a file
// THEN each call fails with "Couldn't use <state dir>/tokens.json: line 1 is damaged, fix or delete the file"
// AND the file bytes are unchanged
// AND the keyring is empty
// AND no new account is saved
#[tokio::test]
async fn a_damaged_token_file_is_left_alone() {
    let server = FakeGitLab::start(good);
    let url = server.url.clone();
    let root = TempDir::new().unwrap();
    let store = mock_store();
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
    core.send(UiMsg::TestAccount("https://a.example".to_string()));
    wait_check(&core, refused_row("https://a.example", &damaged)).await;
    core.send(connect_with(account(&url), "glpat-e13-secret", true));
    wait_check(&core, refused(&damaged)).await;

    assert_eq!(read(&tokens_file(root.path())), "{\"https://a.example\": 5");
    assert!(matches!(
        entry(&store, &url).get_password(),
        Err(KeyringError::NoEntry)
    ));
    assert!(matches!(
        entry(&store, "https://a.example").get_password(),
        Err(KeyringError::NoEntry)
    ));
    assert_eq!(
        core.state().borrow().settings.accounts,
        vec![account("https://a.example")]
    );
}

// AC 20: a locked keyring says so for Test and for Connect.
// GIVEN an account connected with the token glpat-e13-secret
// WHEN the keyring is locked and the account is tested
// THEN the row says "The keyring is locked: unlock it and try again"
// AND the keyring is locked and the account is connected again
// THEN the form says the same
// AND settings.toml is unchanged
#[tokio::test]
async fn a_locked_keyring_says_so() {
    let server = FakeGitLab::start(good);
    let url = server.url.clone();
    let root = TempDir::new().unwrap();
    let store = mock_store();
    let core = start(root.path(), Some(&store));

    core.send(connect(&url, "glpat-e13-secret"));
    wait_check(&core, connected(&url)).await;
    wait_accounts(&core, vec![account(&url)]).await;
    let saved = read(&settings_file(root.path()));

    fail_next(&store, &url, KeyringError::NoStorageAccess("locked".into()));
    core.send(UiMsg::TestAccount(url.clone()));
    wait_check(
        &core,
        keyring_refused_row(&url, "The keyring is locked: unlock it and try again"),
    )
    .await;

    fail_next(&store, &url, KeyringError::NoStorageAccess("locked".into()));
    core.send(connect(&url, "glpat-e13-secret"));
    wait_check(
        &core,
        keyring_refused("The keyring is locked: unlock it and try again"),
    )
    .await;

    assert_eq!(read(&settings_file(root.path())), saved);
}

// AC 21: a keyring error never shows the token.
// GIVEN an account connected with the token glpat-e13-secret
// WHEN the keyring returns bytes that are not UTF-8 for the token and the account is tested
// THEN the row says "The keyring failed: Password data is not valid UTF-8"
#[tokio::test]
async fn a_keyring_error_never_shows_the_token() {
    let server = FakeGitLab::start(good);
    let url = server.url.clone();
    let root = TempDir::new().unwrap();
    let store = mock_store();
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
}

// AC 22: a locked keyring blocks Remove only when the token is in the keyring alone.
// GIVEN an account connected with the token glpat-e13-secret in the keyring
// WHEN the account is removed while the keyring is locked
// THEN the row says the keyring is locked, and the account stays
// AND the account is connected with keep in a file, with the keyring still holding the token
// WHEN it is removed while the keyring is locked
// THEN the account and its tokens.json entry are gone, with no error
#[tokio::test]
async fn remove_with_a_locked_keyring() {
    let server = FakeGitLab::start(good);
    let url = server.url.clone();
    let root = TempDir::new().unwrap();
    let store = mock_store();
    let core = start(root.path(), Some(&store));

    core.send(connect(&url, "glpat-e13-secret"));
    wait_check(&core, connected(&url)).await;
    wait_accounts(&core, vec![account(&url)]).await;

    fail_next(&store, &url, KeyringError::NoStorageAccess("locked".into()));
    core.send(UiMsg::RemoveAccount(url.clone()));
    wait_check(
        &core,
        keyring_refused_row(&url, "The keyring is locked: unlock it and try again"),
    )
    .await;
    assert_eq!(core.state().borrow().settings.accounts, vec![account(&url)]);

    core.send(connect_with(account(&url), "glpat-e13-secret", true));
    wait_check(&core, connected(&url)).await;
    fail_next(&store, &url, KeyringError::NoStorageAccess("locked".into()));
    core.send(UiMsg::RemoveAccount(url.clone()));
    wait_for(&core, |state| state.settings.accounts.is_empty()).await;

    assert_eq!(core.state().borrow().account_check, AccountCheck::Idle);
    assert!(tokens(root.path()).is_empty());
}

// AC 23: an account written by hand has no token, and is removed all the same.
// GIVEN settings.toml with the account "http://x.example" and no keyring
// WHEN the account is removed
// THEN the account is gone from the file and the state
// AND the account check is Idle
// GIVEN the account "https://a.example" and a keyring without a token for it
// WHEN the account is removed
// THEN the same
#[tokio::test]
async fn remove_a_hand_written_account() {
    let root = TempDir::new().unwrap();
    write_settings(root.path(), "[[accounts]]\nurl = \"http://x.example\"\n");
    let core = start(root.path(), None);

    core.send(UiMsg::RemoveAccount("http://x.example".to_string()));
    wait_for(&core, |state| state.settings.accounts.is_empty()).await;

    assert_eq!(core.state().borrow().account_check, AccountCheck::Idle);
    assert!(!read(&settings_file(root.path())).contains("x.example"));
    core.shutdown();

    let root = TempDir::new().unwrap();
    let store = mock_store();
    write_settings(root.path(), "[[accounts]]\nurl = \"https://a.example\"\n");
    let core = start(root.path(), Some(&store));
    core.send(UiMsg::RemoveAccount("https://a.example".to_string()));
    wait_for(&core, |state| state.settings.accounts.is_empty()).await;
    assert_eq!(core.state().borrow().account_check, AccountCheck::Idle);
}

// AC 24: quitting does not wait for a keyring that never answers.
// GIVEN a keyring that parks its thread forever and a GitLab that answers
// WHEN the account is connected and both requests are in
// AND the theme is set to light while the check is still Connecting
// AND the core is shut down on another thread
// THEN the theme is light while the state is Connecting
// AND shutdown returns within 5 seconds
#[tokio::test]
async fn quitting_does_not_wait_for_the_keyring() {
    let (asked_tx, asked_rx) = mpsc::channel::<()>();
    let server = FakeGitLab::start(move |req| {
        let _ = asked_tx.send(());
        good(req)
    });
    let parked: OpenKeyring = Arc::new(|| -> keyring_core::Result<Arc<CredentialStore>> {
        loop {
            thread::park();
        }
    });
    let root = TempDir::new().unwrap();
    let core = Arc::new(Core::start(config(root.path(), Some(parked))).unwrap());

    core.send(connect(&server.url, "glpat-e13-secret"));
    asked_rx
        .recv_timeout(Duration::from_secs(WAIT_SECS))
        .expect("the first request");
    asked_rx
        .recv_timeout(Duration::from_secs(WAIT_SECS))
        .expect("the second request");
    core.send(UiMsg::SetSetting(Setting::Theme(Theme::Light)));
    wait_for(&core, |state| {
        state.settings.theme == Theme::Light && state.account_check == AccountCheck::Connecting
    })
    .await;

    let (done_tx, done_rx) = mpsc::channel();
    let quitting = Arc::clone(&core);
    thread::spawn(move || {
        quitting.shutdown();
        let _ = done_tx.send(());
    });
    done_rx
        .recv_timeout(Duration::from_secs(QUIT_SECS))
        .expect("shutdown waited for the keyring");
}

// AC 25: quitting in the middle of a connect saves nothing.
// GIVEN a GitLab that holds its first answer
// WHEN the account is connected and the first request is in
// AND the core is shut down on another thread
// THEN shutdown returns within 5 seconds
// AND there is no settings.toml and no keyring entry
#[tokio::test]
async fn quitting_in_the_middle_saves_nothing() {
    let (asked_tx, asked_rx) = mpsc::channel::<()>();
    let (_release_tx, release_rx) = mpsc::channel::<()>();
    let release_rx = Mutex::new(release_rx);
    let server = FakeGitLab::start(move |req| {
        let _ = asked_tx.send(());
        let _ = release_rx.lock().unwrap().recv();
        good(req)
    });
    let root = TempDir::new().unwrap();
    let store = mock_store();
    let core = Arc::new(start(root.path(), Some(&store)));

    core.send(connect(&server.url, "glpat-e13-secret"));
    asked_rx
        .recv_timeout(Duration::from_secs(WAIT_SECS))
        .expect("the first request");
    let (done_tx, done_rx) = mpsc::channel();
    let quitting = Arc::clone(&core);
    thread::spawn(move || {
        quitting.shutdown();
        let _ = done_tx.send(());
    });
    done_rx
        .recv_timeout(Duration::from_secs(QUIT_SECS))
        .expect("shutdown waited for the server");

    assert!(!settings_file(root.path()).exists());
    assert!(matches!(
        entry(&store, &server.url).get_password(),
        Err(KeyringError::NoEntry)
    ));
}

// AC 26: a token without the api scope is refused after one request.
// GIVEN a GitLab whose token has only the read_api scope
// WHEN the account is connected with the token glpat-e13-secret
// THEN the form says "The token lacks a permission: rever needs the scope api"
// AND the server got one request
// AND nothing is saved
#[tokio::test]
async fn a_token_without_api_is_refused() {
    let server = FakeGitLab::start(|req| {
        if req.path.ends_with("/personal_access_tokens/self") {
            reply(200, r#"{"scopes":["read_api"]}"#)
        } else {
            good(req)
        }
    });
    let root = TempDir::new().unwrap();
    let store = mock_store();
    let core = start(root.path(), Some(&store));

    core.send(connect(&server.url, "glpat-e13-secret"));
    wait_check(
        &core,
        refused("The token lacks a permission: rever needs the scope api"),
    )
    .await;

    assert_eq!(server.requests().len(), 1);
    nothing_saved(root.path(), &store, &server.url);
}

// AC 27: fine-grained tokens connect, and a missing metadata permission is named.
// GIVEN three GitLabs: granular self and metadata; self refused as insufficient; granular self and metadata refused
// WHEN each account is connected with the token glpat-e13-secret, in that order
// THEN the first two show Connected
// AND the third says "The token lacks a permission: rever needs Metadata: Read"
#[tokio::test]
async fn fine_grained_tokens() {
    let granular = r#"{"granular":true,"scopes":["granular"]}"#;
    let insufficient = r#"{"error":"insufficient_granular_scope"}"#;
    let first = FakeGitLab::start(|req| {
        if req.path.ends_with("/personal_access_tokens/self") {
            reply(200, granular)
        } else {
            good(req)
        }
    });
    let second = FakeGitLab::start(|req| {
        if req.path.ends_with("/personal_access_tokens/self") {
            reply(403, insufficient)
        } else {
            good(req)
        }
    });
    let third = FakeGitLab::start(|req| {
        if req.path.ends_with("/personal_access_tokens/self") {
            reply(200, granular)
        } else {
            reply(403, insufficient)
        }
    });
    let root = TempDir::new().unwrap();
    let store = mock_store();
    let core = start(root.path(), Some(&store));

    core.send(connect(&first.url, "glpat-e13-secret"));
    wait_check(&core, connected(&first.url)).await;
    wait_accounts(&core, vec![account(&first.url)]).await;
    core.send(connect(&second.url, "glpat-e13-secret"));
    wait_check(&core, connected(&second.url)).await;
    wait_accounts(&core, vec![account(&first.url), account(&second.url)]).await;
    core.send(connect(&third.url, "glpat-e13-secret"));
    wait_check(
        &core,
        refused("The token lacks a permission: rever needs Metadata: Read"),
    )
    .await;
    assert!(entry(&store, &third.url).get_password().is_err());
}

// AC 28: a rejected token changes nothing.
// GIVEN an account connected with the token glpat-e13-secret
// WHEN it is connected with the token glpat-e13-other, which the GitLab rejects with 401
// THEN the form says "HOST rejected the token: it is wrong, expired or revoked"
// AND the keyring still holds glpat-e13-secret
#[tokio::test]
async fn a_rejected_token_changes_nothing() {
    let server = FakeGitLab::start(|req| {
        if req.authorization.as_deref() == Some("Bearer glpat-e13-secret") {
            good(req)
        } else {
            reply(401, "{}")
        }
    });
    let url = server.url.clone();
    let root = TempDir::new().unwrap();
    let store = mock_store();
    let core = start(root.path(), Some(&store));

    core.send(connect(&url, "glpat-e13-secret"));
    wait_check(&core, connected(&url)).await;
    wait_accounts(&core, vec![account(&url)]).await;

    core.send(connect(&url, "glpat-e13-other"));
    wait_check(
        &core,
        refused(&format!(
            "{} rejected the token: it is wrong, expired or revoked",
            host(&url)
        )),
    )
    .await;

    assert_eq!(
        entry(&store, &url).get_password().unwrap(),
        "glpat-e13-secret"
    );
}

// AC 29: rate limits name the wait, clamped to one hour.
// GIVEN three GitLabs answering 429 with Retry-After 42, without one, and 99999999
// WHEN each is connected with the token glpat-e13-secret
// THEN the forms say "try again in 42 s", "60 s" and "3600 s"
#[tokio::test]
async fn rate_limits() {
    let after_42 = FakeGitLab::start(|_| Answer {
        status: 429,
        headers: vec![("Retry-After".to_string(), "42".to_string())],
        body: "slow down".into(),
    });
    let no_header = FakeGitLab::start(|_| reply(429, "slow down"));
    let huge = FakeGitLab::start(|_| Answer {
        status: 429,
        headers: vec![("Retry-After".to_string(), "99999999".to_string())],
        body: "slow down".into(),
    });
    let root = TempDir::new().unwrap();
    let store = mock_store();
    let core = start(root.path(), Some(&store));

    for (server, seconds) in [(&after_42, 42), (&no_header, 60), (&huge, 3600)] {
        core.send(connect(&server.url, "glpat-e13-secret"));
        wait_check(
            &core,
            refused(&format!(
                "{} rate limit: try again in {seconds} s",
                host(&server.url)
            )),
        )
        .await;
        nothing_saved(root.path(), &store, &server.url);
    }
}

// AC 30: answers that are not GitLab are refused with the same text.
// GIVEN six GitLabs: a 404, HTML, metadata without a version, "unknown" as version, a right answer of 2 MiB, and a 302 to /users/sign_in
// WHEN each is connected with the token glpat-e13-secret
// THEN each form says "HOST doesn't answer like GitLab"
// AND nothing is saved
// Superseded 2026-12-24 (E14, step 2): the right answer is 17 MiB, above the new limit of 16
#[tokio::test]
async fn not_gitlab() {
    let big = format!(
        r#"{{"scopes":["api"],"version":"19.6.2","pad":"{}"}}"#,
        "x".repeat(17 * 1024 * 1024)
    );
    let servers = [
        FakeGitLab::start(|_| reply(404, "not found")),
        FakeGitLab::start(|_| reply(200, "<html><body>Sign in</body></html>")),
        FakeGitLab::start(|req| {
            if req.path.ends_with("/metadata") {
                reply(200, r#"{"revision":"abc"}"#)
            } else {
                reply(200, r#"{"scopes":["api"]}"#)
            }
        }),
        FakeGitLab::start(|req| {
            if req.path.ends_with("/metadata") {
                reply(200, r#"{"version":"unknown"}"#)
            } else {
                reply(200, r#"{"scopes":["api"]}"#)
            }
        }),
        FakeGitLab::start(move |_| reply(200, &big)),
        FakeGitLab::start(|_| Answer {
            status: 302,
            headers: vec![("Location".to_string(), "/users/sign_in".to_string())],
            body: Vec::new(),
        }),
    ];
    let root = TempDir::new().unwrap();
    let store = mock_store();
    let core = start(root.path(), Some(&store));

    for server in &servers {
        core.send(connect(&server.url, "glpat-e13-secret"));
        wait_check(
            &core,
            refused(&format!("{} doesn't answer like GitLab", host(&server.url))),
        )
        .await;
        nothing_saved(root.path(), &store, &server.url);
    }
}

// AC 31: server errors and a 403 without a reason are named.
// GIVEN a GitLab answering 503 and one answering 403 with a plain message
// WHEN each is connected with the token glpat-e13-secret
// THEN the forms say "HOST answered with error 503" and "HOST refused access (403): sign in there with a browser to see why"
#[tokio::test]
async fn server_errors() {
    let unavailable = FakeGitLab::start(|_| reply(503, "down"));
    let forbidden = FakeGitLab::start(|_| reply(403, r#"{"message":"403 Forbidden"}"#));
    let root = TempDir::new().unwrap();
    let store = mock_store();
    let core = start(root.path(), Some(&store));

    core.send(connect(&unavailable.url, "glpat-e13-secret"));
    wait_check(
        &core,
        refused(&format!(
            "{} answered with error 503",
            host(&unavailable.url)
        )),
    )
    .await;
    nothing_saved(root.path(), &store, &unavailable.url);

    core.send(connect(&forbidden.url, "glpat-e13-secret"));
    wait_check(
        &core,
        refused(&format!(
            "{} refused access (403): sign in there with a browser to see why",
            host(&forbidden.url)
        )),
    )
    .await;
    nothing_saved(root.path(), &store, &forbidden.url);
}

// AC 32: redirects to another server are named and not followed.
// GIVEN a GitLab that redirects to a second GitLab
// WHEN the first is connected with the token glpat-e13-secret
// THEN the form says "HOST redirects to OTHER: use that address", with host and port only
// AND the second GitLab got no request
#[tokio::test]
async fn redirects_are_not_followed() {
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
    let store = mock_store();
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

    assert!(second.requests().is_empty());
    nothing_saved(root.path(), &store, &first.url);
}

// AC 33: an unreachable address is named without the scheme.
// GIVEN a port that nobody listens on
// WHEN an account at that address is connected with the token glpat-e13-secret
// THEN the form says "Couldn't reach HOST: " followed by the cause
// AND the text has no "http://"
#[tokio::test]
async fn unreachable() {
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let root = TempDir::new().unwrap();
    let store = mock_store();
    let core = start(root.path(), Some(&store));

    core.send(connect(
        &format!("http://127.0.0.1:{port}"),
        "glpat-e13-secret",
    ));
    let error = form_error(&core).await;

    assert!(
        error
            .text()
            .starts_with(&format!("Couldn't reach 127.0.0.1:{port}: "))
    );
    assert!(!error.text().contains("http://"));
    nothing_saved(root.path(), &store, &format!("http://127.0.0.1:{port}"));
}

// AC 34: bad addresses are refused before any network use.
// GIVEN ten texts, seven of them not addresses and three of them http to another computer
// WHEN each is connected in a new core with the token glpat-e13-secret
// THEN the form says "Enter an address like gitlab.com" or "http sends the token unencrypted: use https"
#[tokio::test]
async fn bad_addresses() {
    let cases = [
        ("", "Enter an address like github.com or gitlab.com"),
        (
            "ftp://x.example",
            "Enter an address like github.com or gitlab.com",
        ),
        (
            "https://ada:pw@x.example",
            "Enter an address like github.com or gitlab.com",
        ),
        ("gitlab", "Enter an address like github.com or gitlab.com"),
        (
            "glpat-e13-secret.01.x",
            "Enter an address like github.com or gitlab.com",
        ),
        (
            "example-e13-secret.01.x",
            "Enter an address like github.com or gitlab.com",
        ),
        (
            "acme-glpat-e13.secret",
            "Enter an address like github.com or gitlab.com",
        ),
        (
            "http://x.example",
            "http sends the token unencrypted: use https",
        ),
        (
            "http://127.0.0.1.example.com",
            "http sends the token unencrypted: use https",
        ),
        (
            "http://localhost.example.com",
            "http sends the token unencrypted: use https",
        ),
    ];

    for (address, text) in cases {
        let root = TempDir::new().unwrap();
        let core = start(root.path(), None);
        core.send(connect(address, "glpat-e13-secret"));
        wait_check(&core, refused(text)).await;
        assert!(!settings_file(root.path()).exists());
        assert!(!tokens_file(root.path()).exists());
        core.shutdown();
    }
}

// AC 35: bad tokens are refused before any request, except a token with a newline at its end.
// GIVEN a GitLab that accepts only the bearer token glpat-e13-secret
// WHEN a token of spaces is connected
// THEN the form says "Enter a token" and no request was sent
// WHEN the token glpat-e13-secret with a newline at its end is connected
// THEN the account shows Connected
// WHEN the token "glpat-e13" + newline + "secret" is connected
// THEN the form says the text of AC 28 and no request was sent
#[tokio::test]
async fn bad_tokens() {
    let server = FakeGitLab::start(|req| {
        if req.authorization.as_deref() == Some("Bearer glpat-e13-secret") {
            good(req)
        } else {
            reply(401, "{}")
        }
    });
    let url = server.url.clone();
    let root = TempDir::new().unwrap();
    let store = mock_store();
    let core = start(root.path(), Some(&store));

    core.send(connect(&url, "   "));
    wait_check(&core, refused("Enter a token")).await;
    assert!(server.requests().is_empty());
    nothing_saved(root.path(), &store, &url);

    core.send(connect(&url, "glpat-e13-secret\n"));
    wait_check(&core, connected(&url)).await;
    wait_accounts(&core, vec![account(&url)]).await;
    assert_eq!(server.requests().len(), 2);

    core.send(connect(&url, "glpat-e13\nsecret"));
    wait_check(
        &core,
        refused(&format!(
            "{} rejected the token: it is wrong, expired or revoked",
            host(&url)
        )),
    )
    .await;
    assert_eq!(server.requests().len(), 2);
}

// AC 36: a GitLab under a path keeps the path.
// GIVEN a GitLab
// WHEN it is connected at "URL/git/?a=1#b"
// THEN settings.toml has the account "URL/git"
// AND every request starts with /git/api/v4/
#[tokio::test]
async fn a_gitlab_under_a_path() {
    let server = FakeGitLab::start(good);
    let url = server.url.clone();
    let root = TempDir::new().unwrap();
    let store = mock_store();
    let core = start(root.path(), Some(&store));

    core.send(connect(&format!("{url}/git/?a=1#b"), "glpat-e13-secret"));
    wait_check(&core, connected(&format!("{url}/git"))).await;
    wait_accounts(&core, vec![account(&format!("{url}/git"))]).await;

    assert_eq!(
        read(&settings_file(root.path())),
        format!("[[accounts]]\nurl = \"{url}/git\"\n")
    );
    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    assert!(
        requests
            .iter()
            .all(|request| request.path.starts_with("/git/api/v4/"))
    );
}

// AC 37: a loopback GitLab is reached without the proxy.
// GIVEN HTTP_PROXY, http_proxy and ALL_PROXY set to a second fake server, NO_PROXY unset
// WHEN a child process connects to the GitLab on loopback
// THEN the child is Connected
// AND the second fake server got no request
#[test]
fn loopback_skips_the_proxy() {
    let server = FakeGitLab::start(good);
    let proxy = FakeGitLab::start(good);

    let status = Command::new(env::current_exe().unwrap())
        .args(["--exact", "loopback_skips_the_proxy_child", "--ignored"])
        .env(CHILD_URL, &server.url)
        .env("HTTP_PROXY", &proxy.url)
        .env("http_proxy", &proxy.url)
        .env("ALL_PROXY", &proxy.url)
        .env_remove("NO_PROXY")
        .env_remove("no_proxy")
        .status()
        .unwrap();

    assert!(status.success());
    assert_eq!(server.requests().len(), 2);
    assert!(proxy.requests().is_empty());
}

// The child of loopback_skips_the_proxy: it does nothing unless the parent names a server.
#[tokio::test]
#[ignore = "run by loopback_skips_the_proxy"]
async fn loopback_skips_the_proxy_child() {
    let Ok(url) = env::var(CHILD_URL) else {
        return;
    };
    let root = TempDir::new().unwrap();
    let store = mock_store();
    let core = start(root.path(), Some(&store));

    core.send(connect(&url, "glpat-e13-secret"));
    wait_check(&core, connected(&url)).await;
    core.shutdown();
}

// AC 38: a certificate the computer does not trust is named.
// GIVEN a GitLab over TLS with a certificate this computer does not trust
// WHEN it is connected typed as its host, without a scheme
// THEN the form starts with "This computer doesn't trust the certificate of HOST: "
#[tokio::test]
async fn an_untrusted_certificate() {
    let server = FakeGitLab::start_on(0, true, good);
    let addr = host(&server.url).to_string();
    let root = TempDir::new().unwrap();
    let store = mock_store();
    let core = start(root.path(), Some(&store));

    core.send(connect(&addr, "glpat-e13-secret"));
    let error = form_error(&core).await;

    assert!(error.text().starts_with(&format!(
        "This computer doesn't trust the certificate of {addr}: "
    )));
    nothing_saved(root.path(), &store, &format!("https://{addr}"));
}

// AC 39: a custom CA lets the account connect and test after a restart.
// GIVEN a GitLab over TLS and the CA certificate in fixtures/tls
// WHEN it is connected typed as its host, with that CA
// AND the core restarts and the account is tested
// THEN the account shows Connected and then Tested
// AND settings.toml has url "https://HOST" and the CA path
#[cfg(not(target_os = "macos"))]
#[tokio::test]
async fn a_custom_ca() {
    let server = FakeGitLab::start_on(0, true, good);
    let addr = host(&server.url).to_string();
    let saved = format!("https://{addr}");
    let root = TempDir::new().unwrap();
    let store = mock_store();
    let core = start(root.path(), Some(&store));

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

    let core = start(root.path(), Some(&store));
    core.send(UiMsg::TestAccount(saved.clone()));
    wait_check(&core, tested(&saved)).await;

    let text = read(&settings_file(root.path()));
    assert!(text.contains(&format!("url = \"{saved}\"\n")));
    assert!(text.contains(&format!("ca = \"{}\"\n", tls_ca().display())));
}

// AC 40: a CA file that cannot be used is named, and no request is sent.
// GIVEN a GitLab over TLS, and three CA files: a missing one, a text file note.pem, and broken.pem with a certificate that is no certificate
// WHEN the GitLab is connected with each in turn
// THEN the forms start with the file name, and note.pem says "note.pem: no certificate in this file"
// AND the server got no request
#[tokio::test]
async fn a_bad_ca_file() {
    let server = FakeGitLab::start_on(0, true, good);
    let addr = host(&server.url).to_string();
    let root = TempDir::new().unwrap();
    let store = mock_store();
    fs::write(root.path().join("note.pem"), "just some text\n").unwrap();
    fs::write(
        root.path().join("broken.pem"),
        "-----BEGIN CERTIFICATE-----\nbm90IGEgY2VydGlmaWNhdGU=\n-----END CERTIFICATE-----\n",
    )
    .unwrap();
    let core = start(root.path(), Some(&store));

    core.send(connect_with(
        Account {
            url: addr.clone(),
            forge: Forge::GitLab,
            ca: Some(root.path().join("missing.pem")),
        },
        "glpat-e13-secret",
        false,
    ));
    wait_for(&core, |state| {
        matches!(
            &state.account_check,
            AccountCheck::Failed(None, AccountError::Failed(text)) if text.starts_with("missing.pem: ")
        )
    })
    .await;

    core.send(connect_with(
        Account {
            url: addr.clone(),
            forge: Forge::GitLab,
            ca: Some(root.path().join("note.pem")),
        },
        "glpat-e13-secret",
        false,
    ));
    wait_check(&core, refused("note.pem: no certificate in this file")).await;

    core.send(connect_with(
        Account {
            url: addr.clone(),
            forge: Forge::GitLab,
            ca: Some(root.path().join("broken.pem")),
        },
        "glpat-e13-secret",
        false,
    ));
    wait_for(&core, |state| {
        matches!(
            &state.account_check,
            AccountCheck::Failed(None, AccountError::Failed(text)) if text.starts_with("broken.pem: ")
        )
    })
    .await;

    assert!(server.requests().is_empty());
    nothing_saved(root.path(), &store, &format!("https://{addr}"));
}

const GITHUB_VERSION: [u16; 3] = [3, 21, 0];
const CHILD_GITHUB: &str = "REVER_E29_GITHUB_URL";
const CHILD_GITLAB: &str = "REVER_E29_GITLAB_URL";
const RESET_SECS: u64 = 90;

fn github(url: &str) -> Account {
    Account {
        url: url.to_string(),
        forge: Forge::GitHub,
        ca: None,
    }
}

fn connect_github(url: &str, token: &str) -> UiMsg {
    connect_with(github(url), token, false)
}

fn github_connected(url: &str, token_from: TokenFrom) -> AccountCheck {
    AccountCheck::Connected(url.to_string(), checked(Some(GITHUB_VERSION), token_from))
}

#[cfg(unix)]
fn github_tested(url: &str, token_from: TokenFrom) -> AccountCheck {
    AccountCheck::Tested(url.to_string(), checked(Some(GITHUB_VERSION), token_from))
}

fn github_entry(url: &str) -> String {
    format!("[[accounts]]\nurl = \"{url}\"\nforge = \"github\"\n")
}

fn sent<'a>(request: &'a Request, name: &str) -> Option<&'a str> {
    request
        .headers
        .iter()
        .find(|(header, _)| header == name)
        .map(|(_, value)| value.as_str())
}

fn answered(status: u16, headers: &[(&str, &str)], body: &str) -> Answer {
    Answer {
        status,
        headers: headers
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect(),
        body: body.into(),
    }
}

fn user_answers(user: impl Fn() -> Answer + Send + Sync + 'static) -> FakeGitLab {
    FakeGitLab::start(move |req| {
        if req.path == "/api/v3/user" {
            user()
        } else {
            good_github(req)
        }
    })
}

async fn assert_refused(server: &FakeGitLab, text: &str) {
    let root = TempDir::new().unwrap();
    let store = mock_store();
    let core = start(root.path(), Some(&store));

    core.send(connect_github(&server.url, "ghp_e29secret"));
    wait_check(&core, refused(text)).await;

    nothing_saved(root.path(), &store, &server.url);
    core.shutdown();
}

fn all_send(server: &FakeGitLab, authorization: &str) -> bool {
    server
        .requests()
        .iter()
        .all(|request| request.authorization.as_deref() == Some(authorization))
}

fn variable(url: &str) -> String {
    let (_, port) = url.rsplit_once(':').unwrap();
    format!("REVER_TOKEN_127_0_0_1_{port}")
}

fn run_child(name: &str, variables: &[(&str, &str)]) -> bool {
    Command::new(env::current_exe().unwrap())
        .args(["--exact", name, "--ignored"])
        .envs(variables.iter().copied())
        .status()
        .unwrap()
        .success()
}

#[cfg(unix)]
fn start_in(root: &Path, store: Option<&Arc<CredentialStore>>, bin: &Path) -> Core {
    let config = CoreConfig {
        search_path: Some(bin.as_os_str().to_owned()),
        ..config(root, store.map(opener))
    };
    Core::start(config).unwrap()
}

#[cfg(unix)]
fn signed_in(root: &Path) -> PathBuf {
    let body = format!(
        "echo \"$*\" > '{}'\necho gho_e29secret",
        gh_args(root).display()
    );
    fake_gh(&root.join("bin"), &body)
}

#[cfg(unix)]
fn gh_args(root: &Path) -> PathBuf {
    root.join("gh-args")
}

// E29 AC 5: connecting GitHub checks the token and the server and saves the forge.
// GIVEN a GitHub Enterprise that answers the user and the meta request
// WHEN its URL is connected as GitHub with the token ghp_e29secret
// THEN the state is Connected with version 3.21.0 and a stored token
// AND the requests are GET /api/v3/user and GET /api/v3/meta
// AND each has the bearer token and the GitHub headers
// AND settings.toml has the url and forge = "github"
// AND the keyring holds the token
#[tokio::test]
async fn connect_saves_a_github_account() {
    let server = FakeGitLab::start(good_github);
    let url = server.url.clone();
    let root = TempDir::new().unwrap();
    let store = mock_store();
    let core = start(root.path(), Some(&store));

    core.send(connect_github(&url, "ghp_e29secret"));
    wait_check(&core, github_connected(&url, TokenFrom::Stored)).await;
    wait_accounts(&core, vec![github(&url)]).await;

    let text = read(&settings_file(root.path()));
    assert!(text.contains(&format!("url = \"{url}\"\n")), "{text}");
    assert!(text.contains("forge = \"github\"\n"), "{text}");
    assert_eq!(entry(&store, &url).get_password().unwrap(), "ghp_e29secret");
    let requests = server.requests();
    let lines: Vec<(&str, &str)> = requests
        .iter()
        .map(|request| (request.method.as_str(), request.path.as_str()))
        .collect();
    assert_eq!(lines, [("GET", "/api/v3/user"), ("GET", "/api/v3/meta")]);
    for request in &requests {
        assert_eq!(
            request.authorization.as_deref(),
            Some("Bearer ghp_e29secret")
        );
        assert_eq!(sent(request, "x-github-api-version"), Some("2022-11-28"));
        assert_eq!(sent(request, "accept"), Some("application/vnd.github+json"));
    }
}

// E29 AC 6: connecting the same URL as GitLab replaces the account and drops the forge key.
// GIVEN a GitHub account connected at a URL that also answers as GitLab
// WHEN the same URL is connected as GitLab
// THEN settings.toml has one [[accounts]] and no forge
#[tokio::test]
async fn gitlab_replaces_a_github_account() {
    let server = FakeGitLab::start(|req| {
        if req.path.starts_with("/api/v3/") {
            good_github(req)
        } else {
            good(req)
        }
    });
    let url = server.url.clone();
    let root = TempDir::new().unwrap();
    let store = mock_store();
    let core = start(root.path(), Some(&store));
    core.send(connect_github(&url, "ghp_e29secret"));
    wait_check(&core, github_connected(&url, TokenFrom::Stored)).await;
    wait_accounts(&core, vec![github(&url)]).await;

    core.send(connect(&url, "glpat-e29-secret"));
    wait_check(&core, connected(&url)).await;
    wait_accounts(&core, vec![account(&url)]).await;

    let text = read(&settings_file(root.path()));
    assert_eq!(text.matches("[[accounts]]").count(), 1, "{text}");
    assert!(!text.contains("forge"), "{text}");
}

// E29 AC 7: an account without a forge is GitLab.
// GIVEN settings.toml with an account without forge and one with forge = "github"
// WHEN the core starts
// THEN the first is GitLab and the second is GitHub
#[tokio::test]
async fn the_forge_is_read_from_the_settings() {
    let root = TempDir::new().unwrap();
    write_settings(
        root.path(),
        "[[accounts]]\nurl = \"https://a.example\"\n\n[[accounts]]\nurl = \"https://github.com\"\nforge = \"github\"\n",
    );

    let core = start(root.path(), None);

    assert_eq!(
        core.state().borrow().settings.accounts,
        vec![account("https://a.example"), github("https://github.com")]
    );
}

// E29 AC 8: a token with a repo scope, or without any listed, connects.
// GIVEN GitHubs whose X-OAuth-Scopes are "repo, read:org", "public_repo", "" and no header
// WHEN each is connected
// THEN each shows Connected
#[tokio::test]
async fn scopes_that_connect() {
    for scopes in [Some("repo, read:org"), Some("public_repo"), Some(""), None] {
        let server = FakeGitLab::start(move |req| {
            let mut answer = good_github(req);
            if req.path == "/api/v3/user" {
                answer
                    .headers
                    .retain(|(name, _)| !name.eq_ignore_ascii_case("x-oauth-scopes"));
                answer
                    .headers
                    .extend(scopes.map(|held| ("X-OAuth-Scopes".to_string(), held.to_string())));
            }
            answer
        });
        let root = TempDir::new().unwrap();
        let store = mock_store();
        let core = start(root.path(), Some(&store));

        core.send(connect_github(&server.url, "ghp_e29secret"));
        wait_check(&core, github_connected(&server.url, TokenFrom::Stored)).await;
        core.shutdown();
    }
}

// E29 AC 9: a classic token without a repo scope is refused.
// GIVEN GitHubs whose X-OAuth-Scopes are "read:org, gist" and "repo:status"
// WHEN each is connected
// THEN the form says "The token lacks a permission: rever needs the scope repo"
// AND nothing is saved
#[tokio::test]
async fn a_token_without_repo_is_refused() {
    for scopes in ["read:org, gist", "repo:status"] {
        let server = user_answers(move || {
            answered(
                200,
                &[("X-OAuth-Scopes", scopes)],
                r#"{"login":"dan","id":7}"#,
            )
        });

        assert_refused(
            &server,
            "The token lacks a permission: rever needs the scope repo",
        )
        .await;
    }
}

// E29 AC 10: a server that says no version still connects.
// GIVEN GitHubs whose meta answers 404 and {}
// WHEN each is connected
// THEN each shows Connected with no version
#[tokio::test]
async fn an_unknown_github_version_connects() {
    for (status, body) in [(404, ""), (200, "{}")] {
        let server = FakeGitLab::start(move |req| {
            if req.path == "/api/v3/meta" {
                reply(status, body)
            } else {
                good_github(req)
            }
        });
        let root = TempDir::new().unwrap();
        let store = mock_store();
        let core = start(root.path(), Some(&store));

        core.send(connect_github(&server.url, "ghp_e29secret"));
        wait_check(
            &core,
            AccountCheck::Connected(server.url.clone(), checked(None, TokenFrom::Stored)),
        )
        .await;
        core.shutdown();
    }
}

// E29 AC 11: answers that are not GitHub are refused with the same text.
// GIVEN GitHubs whose user request answers {}, [], HTML and 404
// WHEN each is connected
// THEN the form says "HOST doesn't answer like GitHub"
#[tokio::test]
async fn not_github() {
    for (status, body) in [(200, "{}"), (200, "[]"), (200, "<html>"), (404, "")] {
        let server = user_answers(move || reply(status, body));

        assert_refused(
            &server,
            &format!("{} doesn't answer like GitHub", host(&server.url)),
        )
        .await;
    }
}

// E29 AC 12: a rejected GitHub token saves nothing.
// GIVEN a GitHub that answers 401
// WHEN it is connected
// THEN the form says "HOST rejected the token: it is wrong, expired or revoked"
// AND nothing is saved
#[tokio::test]
async fn github_rejects_a_token() {
    let server = FakeGitLab::start(|_| reply(401, r#"{"message":"Bad credentials"}"#));

    assert_refused(
        &server,
        &format!(
            "{} rejected the token: it is wrong, expired or revoked",
            host(&server.url)
        ),
    )
    .await;
}

// E29 AC 13: GitHub's rate limits name the wait.
// GIVEN a user request answering 429, 403 with retry-after 7, 403 with no requests
// remaining and a reset 90 s ahead or in the past, and 403 with a secondary limit message
// WHEN each is connected
// THEN the forms say "try again in" 60 s, 7 s, 30 to 90 s, 1 s and 60 s
#[tokio::test]
async fn github_rate_limits() {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let ahead = (now + RESET_SECS).to_string();
    let past = (now - RESET_SECS).to_string();
    let limited = r#"{"message":"API rate limit exceeded"}"#;
    let servers = [
        (answered(429, &[], limited), 60..=60),
        (answered(403, &[("retry-after", "7")], limited), 7..=7),
        (
            answered(
                403,
                &[
                    ("x-ratelimit-remaining", "0"),
                    ("x-ratelimit-reset", &ahead),
                ],
                limited,
            ),
            30..=90,
        ),
        (
            answered(
                403,
                &[("x-ratelimit-remaining", "0"), ("x-ratelimit-reset", &past)],
                limited,
            ),
            1..=1,
        ),
        (
            answered(
                403,
                &[],
                r#"{"message":"You have exceeded a secondary rate limit"}"#,
            ),
            60..=60,
        ),
    ];

    for (answer, seconds) in servers {
        let server = user_answers(move || Answer {
            status: answer.status,
            headers: answer.headers.clone(),
            body: answer.body.clone(),
        });
        let root = TempDir::new().unwrap();
        let core = start(root.path(), None);

        core.send(connect_github(&server.url, "ghp_e29secret"));
        let error = form_error(&core).await;

        let waited: u64 = error
            .text()
            .strip_prefix(&format!("{} rate limit: try again in ", host(&server.url)))
            .and_then(|rest| rest.strip_suffix(" s"))
            .and_then(|number| number.parse().ok())
            .unwrap_or_else(|| panic!("not a rate limit: {}", error.text()));
        assert!(seconds.contains(&waited), "{waited} is not in {seconds:?}");
        core.shutdown();
    }
}

// E29 AC 14: a single sign-on refusal is named and its URL is never shown.
// GIVEN a user request answering 403 with X-GitHub-SSO "required; url=https://evil.example/x"
// WHEN it is connected
// THEN the form says "The token lacks a permission: authorize it for the organization's
// single sign-on on HOST"
// AND "evil" is nowhere in the state
#[tokio::test]
async fn single_sign_on_is_named() {
    let server = user_answers(|| {
        answered(
            403,
            &[("X-GitHub-SSO", "required; url=https://evil.example/x")],
            r#"{"message":"Resource protected by organization SAML enforcement."}"#,
        )
    });
    let root = TempDir::new().unwrap();
    let store = mock_store();
    let core = start(root.path(), Some(&store));

    core.send(connect_github(&server.url, "ghp_e29secret"));
    wait_check(
        &core,
        refused(&format!(
            "The token lacks a permission: authorize it for the organization's single sign-on on {}",
            host(&server.url)
        )),
    )
    .await;

    let state = core.state().borrow().clone();
    assert!(!format!("{state:?}").contains("evil"));
    nothing_saved(root.path(), &store, &server.url);
}

// E29 AC 15: another 403 says to sign in with a browser.
// GIVEN a user request answering 403 "Forbidden" with 10 requests remaining
// WHEN it is connected
// THEN the form says "HOST refused access (403): sign in there with a browser to see why"
#[tokio::test]
async fn github_refuses_access() {
    let server = user_answers(|| {
        answered(
            403,
            &[("x-ratelimit-remaining", "10")],
            r#"{"message":"Forbidden"}"#,
        )
    });

    assert_refused(
        &server,
        &format!(
            "{} refused access (403): sign in there with a browser to see why",
            host(&server.url)
        ),
    )
    .await;
}

// E29 AC 16: a GitHub token or a word typed as the URL is refused before any request.
// GIVEN six texts with a GitHub token prefix, an empty text and "github"
// WHEN each is connected as GitHub
// THEN the form says "Enter an address like github.com or gitlab.com"
// AND nothing is saved
#[tokio::test]
async fn a_github_token_is_no_address() {
    for address in [
        "github_pat_e29.x",
        "ghp_e29.x",
        "gho_e29.x",
        "ghu_e29.x",
        "ghs_e29.x",
        "ghr_e29.x",
        "",
        "github",
    ] {
        let root = TempDir::new().unwrap();
        let core = start(root.path(), None);

        core.send(connect_github(address, "ghp_e29secret"));
        wait_check(
            &core,
            refused("Enter an address like github.com or gitlab.com"),
        )
        .await;

        assert!(!settings_file(root.path()).exists(), "{address:?}");
        assert!(!tokens_file(root.path()).exists(), "{address:?}");
        core.shutdown();
    }
}

// E29 AC 17: the path of a GitHub address is dropped.
// GIVEN a GitHub Enterprise
// WHEN it is connected with the URL "URL/acme/highs_solver/pull/482"
// THEN the account's URL is "URL"
#[tokio::test]
async fn a_pasted_repository_url_works() {
    let server = FakeGitLab::start(good_github);
    let url = server.url.clone();
    let root = TempDir::new().unwrap();
    let store = mock_store();
    let core = start(root.path(), Some(&store));

    core.send(connect_github(
        &format!("{url}/acme/highs_solver/pull/482"),
        "ghp_e29secret",
    ));
    wait_check(&core, github_connected(&url, TokenFrom::Stored)).await;
    wait_accounts(&core, vec![github(&url)]).await;

    let text = read(&settings_file(root.path()));
    assert!(text.contains(&format!("url = \"{url}\"\n")), "{text}");
}

// E29 AC 18: a variable named after the host wins over the stored token, on both forges.
// GIVEN a child process with REVER_TOKEN_127_0_0_1_PORT for a GitHub and a GitLab
// AND tokens.json holding another token for each
// WHEN each account is tested with the variable set to env-secret and a newline, and again set to a space
// THEN each request has "Bearer env-secret" and the token comes from that variable
// AND with the empty variable the stored token is sent
#[test]
fn a_variable_wins_over_the_stored_token() {
    for (value, authorization) in [
        ("env-secret\n", "Bearer env-secret"),
        (" ", "Bearer stored-secret"),
    ] {
        let github = FakeGitLab::start(good_github);
        let gitlab = FakeGitLab::start(good);

        assert!(run_child(
            "a_variable_wins_child",
            &[
                (CHILD_GITHUB, github.url.as_str()),
                (CHILD_GITLAB, gitlab.url.as_str()),
                (variable(&github.url).as_str(), value),
                (variable(&gitlab.url).as_str(), value),
            ],
        ));

        for server in [&github, &gitlab] {
            assert_eq!(server.requests().len(), 2);
            assert!(all_send(server, authorization), "{value:?}");
        }
    }
}

// The child of a_variable_wins_over_the_stored_token: it does nothing on its own.
#[tokio::test]
#[ignore = "run by a_variable_wins_over_the_stored_token"]
async fn a_variable_wins_child() {
    let (Ok(github_url), Ok(gitlab_url)) = (env::var(CHILD_GITHUB), env::var(CHILD_GITLAB)) else {
        return;
    };
    let root = TempDir::new().unwrap();
    write_settings(
        root.path(),
        &format!(
            "{}\n[[accounts]]\nurl = \"{gitlab_url}\"\n",
            github_entry(&github_url)
        ),
    );
    write_tokens(
        root.path(),
        &format!("{{\"{github_url}\":\"stored-secret\",\"{gitlab_url}\":\"stored-secret\"}}"),
    );
    let core = start(root.path(), None);

    for (url, version) in [(&github_url, GITHUB_VERSION), (&gitlab_url, VERSION)] {
        let name = variable(url);
        let token_from = if env::var(&name).is_ok_and(|value| !value.trim().is_empty()) {
            TokenFrom::Env(name)
        } else {
            TokenFrom::Stored
        };
        core.send(UiMsg::TestAccount(url.clone()));
        wait_check(
            &core,
            AccountCheck::Tested(url.clone(), checked(Some(version), token_from)),
        )
        .await;
    }
    core.shutdown();
}

// E29 AC 19: an empty token field uses the variable and stores nothing.
// GIVEN a child process with the variable for a GitHub and a GitLab, and no stored token
// WHEN each is connected with an empty token
// THEN each shows Connected with the token from the variable
// AND there is no tokens.json and the keyring is empty
#[test]
fn an_empty_field_takes_the_variable() {
    let github = FakeGitLab::start(good_github);
    let gitlab = FakeGitLab::start(good);

    assert!(run_child(
        "an_empty_field_child",
        &[
            (CHILD_GITHUB, github.url.as_str()),
            (CHILD_GITLAB, gitlab.url.as_str()),
            (variable(&github.url).as_str(), "env-secret"),
            (variable(&gitlab.url).as_str(), "env-secret"),
        ],
    ));

    for server in [&github, &gitlab] {
        assert_eq!(server.requests().len(), 2);
        assert!(all_send(server, "Bearer env-secret"));
    }
}

// The child of an_empty_field_takes_the_variable: it does nothing on its own.
#[tokio::test]
#[ignore = "run by an_empty_field_takes_the_variable"]
async fn an_empty_field_child() {
    let (Ok(github_url), Ok(gitlab_url)) = (env::var(CHILD_GITHUB), env::var(CHILD_GITLAB)) else {
        return;
    };
    let root = TempDir::new().unwrap();
    let store = mock_store();
    let core = start(root.path(), Some(&store));

    core.send(connect_github(&github_url, ""));
    wait_check(
        &core,
        github_connected(&github_url, TokenFrom::Env(variable(&github_url))),
    )
    .await;
    wait_accounts(&core, vec![github(&github_url)]).await;
    core.send(connect(&gitlab_url, ""));
    wait_check(
        &core,
        AccountCheck::Connected(
            gitlab_url.clone(),
            checked(Some(VERSION), TokenFrom::Env(variable(&gitlab_url))),
        ),
    )
    .await;
    wait_accounts(&core, vec![github(&github_url), account(&gitlab_url)]).await;
    core.shutdown();

    assert!(!tokens_file(root.path()).exists());
    for url in [&github_url, &gitlab_url] {
        assert!(matches!(
            entry(&store, url).get_password(),
            Err(KeyringError::NoEntry)
        ));
    }
}

// E29 AC 20 and 21: an empty token field uses gh, which is never stored.
// GIVEN a gh that prints gho_e29secret, and tokens.json with another token for the URL
// WHEN the GitHub is connected with an empty token
// THEN it shows Connected with the token from gh, asked with "auth token --hostname HOST"
// AND tokens.json has no entry for the URL, and only bin/gh holds gho_e29secret
// WHEN the core restarts and the account is tested
// THEN it shows Tested with the token from gh
#[cfg(unix)]
#[tokio::test]
async fn an_empty_field_takes_the_sign_in_of_gh() {
    let server = FakeGitLab::start(good_github);
    let url = server.url.clone();
    let root = TempDir::new().unwrap();
    let store = mock_store();
    let bin = signed_in(root.path());
    write_tokens(root.path(), &format!("{{\"{url}\":\"ghp_e29stored\"}}"));
    let core = start_in(root.path(), Some(&store), &bin);

    core.send(connect_github(&url, ""));
    wait_check(&core, github_connected(&url, TokenFrom::Gh)).await;
    wait_accounts(&core, vec![github(&url)]).await;

    assert_eq!(
        read(&gh_args(root.path())),
        format!("auth token --hostname {}\n", host(&url))
    );
    assert!(all_send(&server, "Bearer gho_e29secret"));
    assert!(!tokens(root.path()).contains_key(&url));
    assert!(matches!(
        entry(&store, &url).get_password(),
        Err(KeyringError::NoEntry)
    ));
    for path in files_under(root.path()) {
        if path != bin.join("gh") {
            assert!(
                !String::from_utf8_lossy(&fs::read(&path).unwrap()).contains("gho_e29secret"),
                "{}",
                path.display()
            );
        }
    }
    core.shutdown();

    let core = start_in(root.path(), Some(&store), &bin);
    core.send(UiMsg::TestAccount(url.clone()));
    wait_check(&core, github_tested(&url, TokenFrom::Gh)).await;
}

// E29 AC 20a: a refused token of gh names gh and changes nothing.
// GIVEN an account with a token in tokens.json and one in the keyring
// AND a gh whose token gets a 401
// WHEN the account is connected with an empty token
// THEN the form says "HOST rejected the token from gh: it is wrong, expired or revoked"
// AND tokens.json, the keyring and settings.toml are unchanged
#[cfg(unix)]
#[tokio::test]
async fn a_refused_token_of_gh_changes_nothing() {
    let server = FakeGitLab::start(|req| {
        if req.authorization.as_deref() == Some("Bearer gho_e29secret") {
            reply(401, "{}")
        } else {
            good_github(req)
        }
    });
    let url = server.url.clone();
    let root = TempDir::new().unwrap();
    let store = mock_store();
    let bin = signed_in(root.path());
    write_settings(root.path(), &github_entry(&url));
    write_tokens(root.path(), &format!("{{\"{url}\":\"ghp_e29stored\"}}"));
    entry(&store, &url).set_password("ghp_e29keyring").unwrap();
    let core = start_in(root.path(), Some(&store), &bin);

    core.send(connect_github(&url, ""));
    wait_check(
        &core,
        refused(&format!(
            "{} rejected the token from gh: it is wrong, expired or revoked",
            host(&url)
        )),
    )
    .await;

    assert_eq!(read(&settings_file(root.path())), github_entry(&url));
    assert_eq!(
        read(&tokens_file(root.path())),
        format!("{{\"{url}\":\"ghp_e29stored\"}}")
    );
    assert_eq!(
        entry(&store, &url).get_password().unwrap(),
        "ghp_e29keyring"
    );
}

// E29 AC 20b: a refused variable is named, and a typed token doesn't replace it.
// GIVEN the variable of AC 18 answered with 401, and a stored token
// WHEN the account is tested, then connected with a good typed token, then tested
// THEN both tests say "HOST rejected the token from VARIABLE: it is wrong, expired or revoked"
// AND the connect shows Connected
// AND about_account is true for that text and for the one that names gh
#[test]
fn a_refused_variable_is_named() {
    let server = FakeGitLab::start(|req| {
        if req.authorization.as_deref() == Some("Bearer env-secret") {
            reply(401, "{}")
        } else {
            good_github(req)
        }
    });

    assert!(run_child(
        "a_refused_variable_child",
        &[
            (CHILD_GITHUB, server.url.as_str()),
            (variable(&server.url).as_str(), "env-secret"),
        ],
    ));

    let sent: Vec<Option<String>> = server
        .requests()
        .into_iter()
        .map(|request| request.authorization)
        .collect();
    let env = Some("Bearer env-secret".to_string());
    let typed = Some("Bearer ghp_e29typed".to_string());
    assert_eq!(sent, [env.clone(), typed.clone(), typed, env]);
}

// The child of a_refused_variable_is_named: it does nothing on its own.
#[tokio::test]
#[ignore = "run by a_refused_variable_is_named"]
async fn a_refused_variable_child() {
    let Ok(url) = env::var(CHILD_GITHUB) else {
        return;
    };
    let root = TempDir::new().unwrap();
    let store = mock_store();
    write_settings(root.path(), &github_entry(&url));
    write_tokens(root.path(), &format!("{{\"{url}\":\"ghp_e29stored\"}}"));
    let core = start(root.path(), Some(&store));
    let refusal = format!(
        "{} rejected the token from {}: it is wrong, expired or revoked",
        host(&url),
        variable(&url)
    );

    core.send(UiMsg::TestAccount(url.clone()));
    wait_check(&core, refused_row(&url, &refusal)).await;
    core.send(connect_github(&url, "ghp_e29typed"));
    wait_check(&core, github_connected(&url, TokenFrom::Stored)).await;
    wait_accounts(&core, vec![github(&url)]).await;
    core.send(UiMsg::TestAccount(url.clone()));
    wait_check(&core, refused_row(&url, &refusal)).await;
    core.shutdown();

    assert!(about_account(&refusal));
    assert!(about_account(&format!(
        "{} rejected the token from gh: it is wrong, expired or revoked",
        host(&url)
    )));
}

// E29 AC 20c: a token that is not a user's is named.
// GIVEN a user request answering 403 "Resource not accessible by integration"
// WHEN it is connected
// THEN the form says "The token lacks a permission: rever needs a token of your user account"
#[tokio::test]
async fn a_job_token_is_named() {
    let server = user_answers(|| {
        answered(
            403,
            &[],
            r#"{"message":"Resource not accessible by integration"}"#,
        )
    });

    assert_refused(
        &server,
        "The token lacks a permission: rever needs a token of your user account",
    )
    .await;
}

// E29 AC 20d: a locked keyring stops the connect with gh.
// GIVEN a gh that prints a token, and a keyring that is locked
// WHEN the GitHub is connected with an empty token
// THEN the form says "The keyring is locked: unlock it and try again"
#[cfg(unix)]
#[tokio::test]
async fn a_locked_keyring_stops_gh() {
    let server = FakeGitLab::start(good_github);
    let url = server.url.clone();
    let root = TempDir::new().unwrap();
    let store = mock_store();
    let bin = signed_in(root.path());
    entry(&store, &url).set_password("ghp_e29keyring").unwrap();
    let core = start_in(root.path(), Some(&store), &bin);

    fail_next(&store, &url, KeyringError::NoStorageAccess("locked".into()));
    core.send(connect_github(&url, ""));
    wait_check(
        &core,
        refused("The keyring is locked: unlock it and try again"),
    )
    .await;
    assert!(!settings_file(root.path()).exists());
}

// E29 AC 20e: a token that the keyring won't give up stops the connect with gh.
// GIVEN a gh that prints a token, a token in tokens.json and a keyring that is locked
// WHEN the GitHub is connected with an empty token
// THEN the form says "The keyring is locked: unlock it and try again"
// AND tokens.json still has the token
#[cfg(unix)]
#[tokio::test]
async fn a_locked_keyring_keeps_the_file_token() {
    let server = FakeGitLab::start(good_github);
    let url = server.url.clone();
    let root = TempDir::new().unwrap();
    let store = mock_store();
    let bin = signed_in(root.path());
    entry(&store, &url).set_password("ghp_e29keyring").unwrap();
    write_tokens(root.path(), &format!("{{\"{url}\":\"ghp_e29file\"}}"));
    let core = start_in(root.path(), Some(&store), &bin);

    fail_next(&store, &url, KeyringError::NoStorageAccess("locked".into()));
    core.send(connect_github(&url, ""));
    wait_check(
        &core,
        refused("The keyring is locked: unlock it and try again"),
    )
    .await;

    assert!(read(&tokens_file(root.path())).contains("ghp_e29file"));
}

// E29 AC 25a: gh is asked only for a host that it takes literally.
// GIVEN a gh that writes a marker and exits 1
// WHEN x.github.com and a.b.ghe.com are connected with an empty token
// THEN the form says "Enter a token, or sign in with gh auth login"
// AND gh didn't run
// AND the same with a port (E19 AC 123)
#[cfg(unix)]
#[tokio::test]
async fn gh_is_not_asked_for_a_host_it_reads_as_another() {
    let root = TempDir::new().unwrap();
    let bin = root.path().join("bin");
    let marker = root.path().join("marker");
    fs::create_dir_all(&bin).unwrap();
    fake_gh(&bin, &format!("echo ran > '{}'\nexit 1", marker.display()));

    for url in [
        "https://x.github.com",
        "https://a.b.ghe.com",
        "https://x.github.com:8443",
        "https://a.b.ghe.com:8443",
    ] {
        let core = start_in(root.path(), None, &bin);
        core.send(connect_github(url, ""));
        wait_check(
            &core,
            refused("Enter a token, or sign in with gh auth login"),
        )
        .await;
        assert!(!marker.exists(), "{url}");
        core.shutdown();
    }
}

// E29 AC 22: the stored token is used before gh is asked.
// GIVEN an account with a stored token, and a gh
// WHEN the account is tested
// THEN the stored token is sent
// AND gh didn't run
#[cfg(unix)]
#[tokio::test]
async fn a_stored_token_wins_over_gh() {
    let server = FakeGitLab::start(good_github);
    let url = server.url.clone();
    let root = TempDir::new().unwrap();
    let bin = signed_in(root.path());
    write_settings(root.path(), &github_entry(&url));
    write_tokens(root.path(), &format!("{{\"{url}\":\"ghp_e29stored\"}}"));
    let core = start_in(root.path(), None, &bin);

    core.send(UiMsg::TestAccount(url.clone()));
    wait_check(&core, github_tested(&url, TokenFrom::Stored)).await;

    assert!(all_send(&server, "Bearer ghp_e29stored"));
    assert!(!gh_args(root.path()).exists());
}

// E29 AC 23: gh doesn't see the Enterprise token variables.
// GIVEN a child process with GH_ENTERPRISE_TOKEN and GITHUB_ENTERPRISE_TOKEN set
// AND a gh that writes whether it sees them
// WHEN a GitHub is connected with an empty token
// THEN gh sees neither
#[cfg(unix)]
#[test]
fn gh_never_sees_the_enterprise_variables() {
    let server = FakeGitLab::start(good_github);

    assert!(run_child(
        "gh_variables_child",
        &[
            (CHILD_GITHUB, server.url.as_str()),
            ("GH_ENTERPRISE_TOKEN", "enterprise-secret"),
            ("GITHUB_ENTERPRISE_TOKEN", "enterprise-secret"),
        ],
    ));

    assert_eq!(server.requests().len(), 2);
    assert!(all_send(&server, "Bearer gho_e29secret"));
}

// The child of gh_never_sees_the_enterprise_variables: it does nothing on its own.
#[cfg(unix)]
#[tokio::test]
#[ignore = "run by gh_never_sees_the_enterprise_variables"]
async fn gh_variables_child() {
    let Ok(url) = env::var(CHILD_GITHUB) else {
        return;
    };
    let root = TempDir::new().unwrap();
    let store = mock_store();
    let seen = root.path().join("seen");
    let bin = fake_gh(
        &root.path().join("bin"),
        &format!(
            "echo \"${{GH_ENTERPRISE_TOKEN+seen}}|${{GITHUB_ENTERPRISE_TOKEN+seen}}\" > '{}'\necho gho_e29secret",
            seen.display()
        ),
    );
    let core = start_in(root.path(), Some(&store), &bin);

    core.send(connect_github(&url, ""));
    wait_check(&core, github_connected(&url, TokenFrom::Gh)).await;
    core.shutdown();

    assert_eq!(read(&seen), "|\n");
}

// E29 AC 24: without a token from gh the texts say how to sign in.
// GIVEN no gh, a gh that exits with 1, and a gh that prints nothing
// WHEN the GitHub is connected with an empty token, and its account without a token is tested
// THEN the form says "Enter a token, or sign in with gh auth login"
// AND the row says "No token for HOST: connect again with one, or sign in with gh auth login"
#[cfg(unix)]
#[tokio::test]
async fn without_a_token_of_gh_the_texts_say_how() {
    for body in [None, Some("echo gho_e29secret\nexit 1"), Some("exit 0")] {
        let server = FakeGitLab::start(good_github);
        let url = server.url.clone();
        let root = TempDir::new().unwrap();
        let store = mock_store();
        let bin = root.path().join("bin");
        fs::create_dir_all(&bin).unwrap();
        if let Some(body) = body {
            fake_gh(&bin, body);
        }
        write_settings(root.path(), &github_entry(&url));
        let core = start_in(root.path(), Some(&store), &bin);

        core.send(connect_github(&url, ""));
        wait_check(
            &core,
            refused("Enter a token, or sign in with gh auth login"),
        )
        .await;
        core.send(UiMsg::TestAccount(url.clone()));
        wait_check(
            &core,
            refused_row(
                &url,
                &format!(
                    "No token for {}: connect again with one, or sign in with gh auth login",
                    host(&url)
                ),
            ),
        )
        .await;

        assert!(server.requests().is_empty(), "{body:?}");
        core.shutdown();
    }
}

// E29 AC 25: gh is never asked for a GitLab.
// GIVEN a gh that prints a token
// WHEN a GitLab is connected with an empty token
// THEN the form says "Enter a token"
// AND gh didn't run
#[cfg(unix)]
#[tokio::test]
async fn gitlab_never_asks_gh() {
    let server = FakeGitLab::start(good);
    let url = server.url.clone();
    let root = TempDir::new().unwrap();
    let store = mock_store();
    let bin = signed_in(root.path());
    let core = start_in(root.path(), Some(&store), &bin);

    core.send(connect(&url, ""));
    wait_check(&core, refused("Enter a token")).await;

    assert!(!gh_args(root.path()).exists());
    assert!(server.requests().is_empty());
}

// E29 AC 26: a GitHub that redirects elsewhere is named and not followed.
// GIVEN a GitHub that answers 302 to http://127.0.0.1:OTHER/x
// WHEN it is connected
// THEN the form says "HOST redirects to 127.0.0.1:OTHER: use that address"
// AND the other server got no request
#[tokio::test]
async fn github_redirects_are_not_followed() {
    let second = FakeGitLab::start(good_github);
    let location = format!("{}/x", second.url);
    let first = FakeGitLab::start(move |_| answered(302, &[("Location", &location)], ""));

    assert_refused(
        &first,
        &format!(
            "{} redirects to {}: use that address",
            host(&first.url),
            host(&second.url)
        ),
    )
    .await;

    assert!(second.requests().is_empty());
}

// E19 AC 116: the variable of one host is never sent to another.
// GIVEN a child process with REVER_TOKEN_GIT_EXAMPLE_INVALID and REVER_TOKEN_MY__GIT_INVALID
// WHEN git-example.invalid and my-git.invalid are connected with an empty token
// THEN the first asks for a token, and the second is tried with its variable
#[test]
fn a_variable_belongs_to_one_host() {
    assert!(run_child(
        "a_variable_belongs_to_one_host_child",
        &[
            ("REVER_TOKEN_GIT_EXAMPLE_INVALID", "env-secret"),
            ("REVER_TOKEN_MY__GIT_INVALID", "env-secret"),
        ],
    ));
}

// The child of a_variable_belongs_to_one_host: it does nothing on its own.
#[tokio::test]
#[ignore = "run by a_variable_belongs_to_one_host"]
async fn a_variable_belongs_to_one_host_child() {
    if env::var("REVER_TOKEN_MY__GIT_INVALID").is_err() {
        return;
    }
    let root = TempDir::new().unwrap();
    let core = start(root.path(), None);

    core.send(connect("https://git-example.invalid", ""));
    wait_check(&core, refused("Enter a token")).await;
    core.send(connect("https://my-git.invalid", ""));
    wait_for(&core, |state| {
        matches!(&state.account_check, AccountCheck::Failed(None, AccountError::Failed(text))
            if text.starts_with("Couldn't reach my-git.invalid"))
    })
    .await;

    core.shutdown();
}
