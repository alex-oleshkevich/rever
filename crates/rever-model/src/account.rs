use std::fmt;
use std::path::PathBuf;

use serde::Deserialize;

use crate::{Effect, State};

pub const REJECTED_TOKEN: &str = " rejected the token: ";
pub const NO_TOKEN: &str = "No token for ";
pub const LACKS_PERMISSION: &str = "The token lacks a permission: ";
pub const NO_ACCOUNT: &str = "No GitLab account for ";

pub fn about_account(text: &str) -> bool {
    [REJECTED_TOKEN, NO_TOKEN, LACKS_PERMISSION, NO_ACCOUNT]
        .iter()
        .any(|phrase| text.contains(phrase))
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Account {
    pub url: String,
    pub ca: Option<PathBuf>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(text: String) -> Secret {
        Secret(text)
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(***)")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountInput {
    pub account: Account,
    pub token: Secret,
    pub keep_in_file: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AccountError {
    Keyring(String),
    Failed(String),
}

impl AccountError {
    pub fn text(&self) -> &str {
        match self {
            AccountError::Keyring(text) | AccountError::Failed(text) => text,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AccountCall {
    Connect(AccountInput),
    Test(Account),
    Remove(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AccountReply {
    Connected(Account, [u16; 3]),
    Removed,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum AccountCheck {
    #[default]
    Idle,
    Connecting,
    Testing(String),
    Removing(String),
    Connected(String, [u16; 3]),
    Tested(String, [u16; 3]),
    Failed(Option<String>, AccountError),
}

impl AccountCheck {
    pub fn is_running(&self) -> bool {
        matches!(
            self,
            AccountCheck::Connecting | AccountCheck::Testing(_) | AccountCheck::Removing(_)
        )
    }
}

pub(crate) fn connect(state: &mut State, input: AccountInput) -> Vec<Effect> {
    if state.account_check.is_running() {
        return Vec::new();
    }
    state.account_check = AccountCheck::Connecting;
    vec![Effect::Account(AccountCall::Connect(input))]
}

pub(crate) fn test(state: &mut State, url: &str) -> Vec<Effect> {
    if state.account_check.is_running() {
        return Vec::new();
    }
    let Some(account) = state
        .settings
        .accounts
        .iter()
        .find(|account| account.url == url)
    else {
        return Vec::new();
    };
    state.account_check = AccountCheck::Testing(url.to_string());
    vec![Effect::Account(AccountCall::Test(account.clone()))]
}

pub(crate) fn remove(state: &mut State, url: String) -> Vec<Effect> {
    if state.account_check.is_running() {
        return Vec::new();
    }
    state.account_check = AccountCheck::Removing(url.clone());
    vec![Effect::Account(AccountCall::Remove(url))]
}

pub(crate) fn done(state: &mut State, result: Result<AccountReply, AccountError>) -> Vec<Effect> {
    let running = std::mem::take(&mut state.account_check);
    match (running, result) {
        (AccountCheck::Connecting, Ok(AccountReply::Connected(account, version))) => {
            state.account_check = AccountCheck::Connected(account.url.clone(), version);
            vec![Effect::SaveAccount(account)]
        }
        (AccountCheck::Connecting, Err(error)) => {
            state.account_check = AccountCheck::Failed(None, error);
            Vec::new()
        }
        (AccountCheck::Testing(url), Ok(AccountReply::Connected(_, version))) => {
            state.account_check = AccountCheck::Tested(url, version);
            Vec::new()
        }
        (AccountCheck::Testing(url), Err(error)) => {
            state.account_check = AccountCheck::Failed(Some(url), error);
            Vec::new()
        }
        (AccountCheck::Removing(url), Ok(AccountReply::Removed)) => {
            state.account_check = AccountCheck::Idle;
            vec![Effect::RemoveAccount(url)]
        }
        (AccountCheck::Removing(url), Err(error)) => {
            state.account_check = AccountCheck::Failed(Some(url), error);
            Vec::new()
        }
        (running, _) => {
            state.account_check = running;
            Vec::new()
        }
    }
}
