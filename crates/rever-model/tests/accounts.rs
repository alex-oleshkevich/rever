use rever_model::{
    Account, AccountCall, AccountCheck, AccountError, AccountInput, AccountReply, Checked, Effect,
    Forge, Msg, Secret, Settings, State, TokenFrom, UiMsg, update,
};

const VERSION: [u16; 3] = [19, 6, 2];

fn account() -> Account {
    Account {
        url: "https://git.acme.internal".into(),
        forge: Forge::GitLab,
        ca: None,
    }
}

fn checked() -> Checked {
    Checked {
        version: Some(VERSION),
        token_from: TokenFrom::Stored,
    }
}

fn input() -> AccountInput {
    AccountInput {
        account: account(),
        token: Secret::new("glpat-e13-secret".into()),
        keep_in_file: false,
    }
}

fn with_saved_account() -> State {
    let mut state = State::default();
    update(
        &mut state,
        Msg::Settings(Ok(Settings {
            accounts: vec![account()],
            ..Settings::default()
        })),
    );
    state
}

// AC 1
// GIVEN the account input with the token
// WHEN the token, the connect message and the connect call are printed with {:?}
// THEN the token prints as Secret(***)
// AND the connect message and the connect call do not contain the token
#[test]
fn a_secret_never_prints() {
    let token = format!("{:?}", input().token);
    let message = format!("{:?}", UiMsg::ConnectAccount(input()));
    let call = format!("{:?}", Effect::Account(AccountCall::Connect(input())));

    assert_eq!(token, "Secret(***)");
    assert!(!message.contains("e13-secret"));
    assert!(!call.contains("e13-secret"));
}

// AC 2
// GIVEN a saved account
// WHEN the user connects it
// THEN the state is Connecting
// AND one connect call is returned
// WHEN the user tests, removes or connects it again
// THEN no effect is returned
// AND the state is still Connecting
#[test]
fn one_account_call_at_a_time() {
    let mut state = with_saved_account();
    let url = account().url;

    let effects = update(&mut state, Msg::Ui(UiMsg::ConnectAccount(input())));

    assert_eq!(state.account_check, AccountCheck::Connecting);
    assert_eq!(
        effects,
        vec![Effect::Account(AccountCall::Connect(input()))]
    );

    for msg in [
        UiMsg::TestAccount(url.clone()),
        UiMsg::RemoveAccount(url),
        UiMsg::ConnectAccount(input()),
    ] {
        let effects = update(&mut state, Msg::Ui(msg));

        assert!(effects.is_empty());
        assert_eq!(state.account_check, AccountCheck::Connecting);
    }
}

// AC 3
// GIVEN a connect call
// WHEN the check answers with the account and version 19.6.2
// THEN the state is Connected with the account's url and the version
// AND one save effect for the account is returned
// AND the settings still have no account
#[test]
fn a_connected_account_is_saved() {
    let mut state = State::default();
    update(&mut state, Msg::Ui(UiMsg::ConnectAccount(input())));

    let effects = update(
        &mut state,
        Msg::Account(Ok(AccountReply::Connected(account(), checked()))),
    );

    assert_eq!(
        state.account_check,
        AccountCheck::Connected(account().url, checked())
    );
    assert_eq!(effects, vec![Effect::SaveAccount(account())]);
    assert!(state.settings.accounts.is_empty());
}

// AC 4
// GIVEN a connect call
// WHEN the check refuses it with "x"
// THEN the state is Failed with no account
// AND no effect is returned
// WHEN the user connects again
// THEN the state is Connecting
// AND one connect call is returned
#[test]
fn a_failed_connect_saves_nothing() {
    let mut state = State::default();
    update(&mut state, Msg::Ui(UiMsg::ConnectAccount(input())));

    let effects = update(
        &mut state,
        Msg::Account(Err(AccountError::Failed("x".into()))),
    );

    assert_eq!(
        state.account_check,
        AccountCheck::Failed(None, AccountError::Failed("x".into()))
    );
    assert!(effects.is_empty());

    let effects = update(&mut state, Msg::Ui(UiMsg::ConnectAccount(input())));

    assert_eq!(state.account_check, AccountCheck::Connecting);
    assert_eq!(
        effects,
        vec![Effect::Account(AccountCall::Connect(input()))]
    );
}

// AC 5
// GIVEN a saved account
// WHEN the user tests it
// THEN the state is Testing with the url
// AND one test call with the saved account is returned
// WHEN the check answers with the account and version 19.6.2
// THEN the state is Tested with the url and the version
// AND no effect is returned
// WHEN the user tests it again and the check refuses with "x"
// THEN the state is Failed with the url
// AND no effect is returned
// WHEN the user tests "https://nowhere.example", which is not saved
// THEN no effect is returned
// AND the state does not change
#[test]
fn test_uses_the_saved_account() {
    let mut state = with_saved_account();
    let url = account().url;

    let effects = update(&mut state, Msg::Ui(UiMsg::TestAccount(url.clone())));

    assert_eq!(state.account_check, AccountCheck::Testing(url.clone()));
    assert_eq!(effects, vec![Effect::Account(AccountCall::Test(account()))]);

    let effects = update(
        &mut state,
        Msg::Account(Ok(AccountReply::Connected(account(), checked()))),
    );

    assert_eq!(
        state.account_check,
        AccountCheck::Tested(url.clone(), checked())
    );
    assert!(effects.is_empty());

    let effects = update(&mut state, Msg::Ui(UiMsg::TestAccount(url.clone())));

    assert_eq!(state.account_check, AccountCheck::Testing(url.clone()));
    assert_eq!(effects, vec![Effect::Account(AccountCall::Test(account()))]);

    let effects = update(
        &mut state,
        Msg::Account(Err(AccountError::Failed("x".into()))),
    );

    assert_eq!(
        state.account_check,
        AccountCheck::Failed(Some(url), AccountError::Failed("x".into()))
    );
    assert!(effects.is_empty());

    let before = state.account_check.clone();
    let effects = update(
        &mut state,
        Msg::Ui(UiMsg::TestAccount("https://nowhere.example".into())),
    );

    assert!(effects.is_empty());
    assert_eq!(state.account_check, before);
}

// AC 6
// GIVEN no account call is running
// WHEN the user removes the account
// THEN the state is Removing with the url
// AND one remove call is returned
// WHEN the removal succeeds
// THEN the state is Idle
// AND one effect that removes the account from the settings file is returned
#[test]
fn remove_deletes_the_token_first() {
    let mut state = State::default();
    let url = account().url;

    let effects = update(&mut state, Msg::Ui(UiMsg::RemoveAccount(url.clone())));

    assert_eq!(state.account_check, AccountCheck::Removing(url.clone()));
    assert_eq!(
        effects,
        vec![Effect::Account(AccountCall::Remove(url.clone()))]
    );

    let effects = update(&mut state, Msg::Account(Ok(AccountReply::Removed)));

    assert_eq!(state.account_check, AccountCheck::Idle);
    assert_eq!(effects, vec![Effect::RemoveAccount(url)]);
}

// AC 7
// GIVEN a saved account
// AND a remove call
// WHEN the keyring refuses it with "x"
// THEN the state is Failed with the url and the keyring error
// AND no effect is returned
// AND the settings still have the account
#[test]
fn a_failed_remove_keeps_the_account() {
    let mut state = with_saved_account();
    let url = account().url;
    update(&mut state, Msg::Ui(UiMsg::RemoveAccount(url.clone())));

    let effects = update(
        &mut state,
        Msg::Account(Err(AccountError::Keyring("x".into()))),
    );

    assert_eq!(
        state.account_check,
        AccountCheck::Failed(Some(url), AccountError::Keyring("x".into()))
    );
    assert!(effects.is_empty());
    assert_eq!(state.settings.accounts, vec![account()]);
}

// E29 AC 1: GitHub's API base depends on the host, compared whole.
// GIVEN account URLs on github.com, ghe.com, a server of its own and two look-alikes
// WHEN Forge::GitHub.api is called with each
// THEN github.com and ghe.com have the api. host
// AND every other URL ends in /api/v3
#[test]
fn github_api_base() {
    let cases = [
        ("https://github.com", "https://api.github.com"),
        ("https://acme.ghe.com", "https://api.acme.ghe.com"),
        (
            "https://git.acme.internal",
            "https://git.acme.internal/api/v3",
        ),
        (
            "https://github.com.evil.example",
            "https://github.com.evil.example/api/v3",
        ),
        ("https://evilghe.com", "https://evilghe.com/api/v3"),
        ("http://127.0.0.1:8080", "http://127.0.0.1:8080/api/v3"),
    ];

    for (url, api) in cases {
        assert_eq!(Forge::GitHub.api(url), api, "{url}");
    }
}

// E29 AC 40a: GitHub's GraphQL address depends on the host.
// GIVEN account URLs on github.com, ghe.com and a server of its own
// WHEN Forge::graphql is called with each
// THEN github.com and ghe.com have the api. host, the other ends in /api/graphql
#[test]
fn github_graphql_address() {
    for (url, address) in [
        ("https://github.com", "https://api.github.com/graphql"),
        ("https://acme.ghe.com", "https://api.acme.ghe.com/graphql"),
        (
            "https://git.acme.internal",
            "https://git.acme.internal/api/graphql",
        ),
    ] {
        assert_eq!(Forge::graphql(url), address);
    }
}

// E29 AC 2: GitLab's API base keeps the path.
// GIVEN "https://gitlab.com" and "https://x.example/git"
// WHEN Forge::GitLab.api is called with each
// THEN each ends in /api/v4
#[test]
fn gitlab_api_base() {
    assert_eq!(
        Forge::GitLab.api("https://gitlab.com"),
        "https://gitlab.com/api/v4"
    );
    assert_eq!(
        Forge::GitLab.api("https://x.example/git"),
        "https://x.example/git/api/v4"
    );
}

// E29 AC 3: a host whose forge is known names it.
// GIVEN texts as typed in the URL field
// WHEN Forge::of_address reads each
// THEN github.com and ghe.com are GitHub, gitlab.com is GitLab
// AND any other text is none
#[test]
fn forge_of_an_address() {
    for text in [
        "github.com",
        "GitHub.com",
        " https://github.com/acme/api ",
        "acme.ghe.com",
    ] {
        assert_eq!(Forge::of_address(text), Some(Forge::GitHub), "{text:?}");
    }
    assert_eq!(Forge::of_address("gitlab.com"), Some(Forge::GitLab));
    for text in [
        "",
        "git.acme.internal",
        "github.com.evil.example",
        "evilghe.com",
    ] {
        assert_eq!(Forge::of_address(text), None, "{text:?}");
    }
}

// E29 AC 4: a GitHub account is saved with its forge, and the check keeps what it found.
// GIVEN a connect call that runs
// WHEN the check answers with a GitHub account, no version and a token from gh
// THEN the state is Connected with the url and the same Checked
// AND one save effect for the account with forge GitHub is returned
#[test]
fn a_connected_github_account_is_saved() {
    let account = Account {
        url: "https://github.com".into(),
        forge: Forge::GitHub,
        ca: None,
    };
    let checked = Checked {
        version: None,
        token_from: TokenFrom::Gh,
    };
    let mut state = State::default();
    update(
        &mut state,
        Msg::Ui(UiMsg::ConnectAccount(AccountInput {
            account: account.clone(),
            token: Secret::new(String::new()),
            keep_in_file: false,
        })),
    );

    let effects = update(
        &mut state,
        Msg::Account(Ok(AccountReply::Connected(
            account.clone(),
            checked.clone(),
        ))),
    );

    assert_eq!(
        state.account_check,
        AccountCheck::Connected(account.url.clone(), checked)
    );
    assert_eq!(effects, vec![Effect::SaveAccount(account)]);
}
