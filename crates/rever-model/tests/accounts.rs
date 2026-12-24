use rever_model::{
    Account, AccountCall, AccountCheck, AccountError, AccountInput, AccountReply, Effect, Msg,
    Secret, Settings, State, UiMsg, update,
};

const VERSION: [u16; 3] = [19, 6, 2];

fn account() -> Account {
    Account {
        url: "https://git.acme.internal".into(),
        ca: None,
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
        Msg::Account(Ok(AccountReply::Connected(account(), VERSION))),
    );

    assert_eq!(
        state.account_check,
        AccountCheck::Connected(account().url, VERSION)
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
        Msg::Account(Ok(AccountReply::Connected(account(), VERSION))),
    );

    assert_eq!(
        state.account_check,
        AccountCheck::Tested(url.clone(), VERSION)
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
