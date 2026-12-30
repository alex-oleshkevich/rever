use std::fmt;
use std::path::PathBuf;

use serde::Deserialize;

use crate::{Effect, State};

pub const REJECTED_TOKEN: &str = " rejected the token";
pub const NO_TOKEN: &str = "No token for ";
pub const LACKS_PERMISSION: &str = "The token lacks a permission: ";
pub const NO_ACCOUNT: &str = "No account for ";

pub fn about_account(text: &str) -> bool {
    [REJECTED_TOKEN, NO_TOKEN, LACKS_PERMISSION, NO_ACCOUNT]
        .iter()
        .any(|phrase| text.contains(phrase))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Forge {
    #[default]
    GitLab,
    GitHub,
}

impl Forge {
    pub fn name(self) -> &'static str {
        match self {
            Forge::GitLab => "GitLab",
            Forge::GitHub => "GitHub",
        }
    }

    pub fn api(self, account_url: &str) -> String {
        match self {
            Forge::GitLab => format!("{account_url}/api/v4"),
            Forge::GitHub => {
                let host = account_url
                    .strip_prefix("https://")
                    .unwrap_or_default()
                    .split('/')
                    .next()
                    .unwrap_or_default();
                match host {
                    "github.com" => "https://api.github.com".to_string(),
                    _ => match host.strip_suffix(".ghe.com") {
                        Some(tenant) => format!("https://api.{tenant}.ghe.com"),
                        None => format!("{account_url}/api/v3"),
                    },
                }
            }
        }
    }

    // GitHub's only
    pub fn graphql(account_url: &str) -> String {
        let api = Forge::GitHub.api(account_url);
        format!("{}/graphql", api.strip_suffix("/v3").unwrap_or(&api))
    }

    pub fn mr_name(self, number: u64) -> String {
        match self {
            Forge::GitLab => format!("!{number}"),
            Forge::GitHub => format!("#{number}"),
        }
    }

    pub fn mr_noun(self) -> &'static str {
        match self {
            Forge::GitLab => "merge request",
            Forge::GitHub => "pull request",
        }
    }

    pub fn of_address(text: &str) -> Option<Forge> {
        let text = text.trim().to_ascii_lowercase();
        let rest = text.strip_prefix("https://").unwrap_or(text.as_str());
        let host = rest.split('/').next()?;
        match host {
            "github.com" => Some(Forge::GitHub),
            "gitlab.com" => Some(Forge::GitLab),
            _ if host.ends_with(".ghe.com") => Some(Forge::GitHub),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TokenFrom {
    Stored,
    Gh,
    // the variable's name, never its value
    Env(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checked {
    // None: github.com has none
    pub version: Option<[u16; 3]>,
    pub token_from: TokenFrom,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Account {
    pub url: String,
    #[serde(default)]
    pub forge: Forge,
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
    Connected(Account, Checked),
    Removed,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum AccountCheck {
    #[default]
    Idle,
    Connecting,
    Testing(String),
    Removing(String),
    Connected(String, Checked),
    Tested(String, Checked),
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
        (AccountCheck::Connecting, Ok(AccountReply::Connected(account, checked))) => {
            state.account_check = AccountCheck::Connected(account.url.clone(), checked);
            vec![Effect::SaveAccount(account)]
        }
        (AccountCheck::Connecting, Err(error)) => {
            state.account_check = AccountCheck::Failed(None, error);
            Vec::new()
        }
        (AccountCheck::Testing(url), Ok(AccountReply::Connected(_, checked))) => {
            state.account_check = AccountCheck::Tested(url, checked);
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
