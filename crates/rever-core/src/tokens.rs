use std::{
    collections::BTreeMap,
    env,
    ffi::OsString,
    fs,
    io::{self, ErrorKind},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

#[cfg(target_os = "macos")]
use apple_native_keyring_store::keychain::Store;
use keyring_core::{CredentialStore, Entry, Error};
use rever_model::{AccountError, Secret, TokenFrom};
use tokio::{task::spawn_blocking, time::timeout};
use tracing::warn;
#[cfg(target_os = "windows")]
use windows_native_keyring_store::Store;
#[cfg(target_os = "linux")]
use zbus_secret_service_keyring_store::Store;

use crate::{spawn, store};

const KEYRING_WAIT: Duration = Duration::from_secs(120);

pub type OpenKeyring = Arc<dyn Fn() -> keyring_core::Result<Arc<CredentialStore>> + Send + Sync>;

pub(crate) fn platform_keyring() -> Option<OpenKeyring> {
    Some(Arc::new(|| {
        Store::new().map(|store| store as Arc<CredentialStore>)
    }))
}

#[derive(Clone)]
pub(crate) struct Tokens {
    file: PathBuf,
    keyring: Option<OpenKeyring>,
    search_path: Option<OsString>,
}

impl Tokens {
    pub(crate) fn new(
        file: PathBuf,
        keyring: Option<OpenKeyring>,
        search_path: Option<OsString>,
    ) -> Tokens {
        Tokens {
            file,
            keyring,
            search_path,
        }
    }

    pub(crate) fn from_env(host: &str) -> Option<(Secret, TokenFrom)> {
        // two hosts never share a variable: the token of one would go to the other
        if host.contains('_') {
            return None;
        }
        let suffix: String = host
            .replace('-', "__")
            .chars()
            .map(|letter| {
                if letter.is_ascii_alphanumeric() {
                    letter.to_ascii_uppercase()
                } else {
                    '_'
                }
            })
            .collect();
        let name = format!("REVER_TOKEN_{suffix}");
        let token = env::var(&name).ok()?.trim().to_owned();
        (!token.is_empty()).then(|| (Secret::new(token), TokenFrom::Env(name)))
    }

    pub(crate) async fn ask_gh(&self, host: &str) -> Option<Secret> {
        // gh reads another *.github.com as github.com, and a.b.ghe.com as b.ghe.com
        let name = host.split(':').next().unwrap_or(host);
        let tenant = name.strip_suffix(".ghe.com").unwrap_or_default();
        if name.ends_with(".github.com") || tenant.contains('.') {
            return None;
        }

        let found = which::which_in_global("gh", self.search_path.as_ref())
            .ok()
            .and_then(|mut hits| hits.next());
        let Some(program) = found else {
            warn!(host, "no token from gh: gh not found");
            return None;
        };
        let mut command = spawn::command(&program);
        command
            .args(["auth", "token", "--hostname", host])
            // gh would send these to any server that isn't GitHub's own
            .env_remove("GH_ENTERPRISE_TOKEN")
            .env_remove("GITHUB_ENTERPRISE_TOKEN")
            // a killed gh can lose the token it has just renewed, and you are signed out
            .kill_on_drop(false);

        // the output is the token: only the exit status is ever logged
        match timeout(KEYRING_WAIT, command.output()).await {
            Ok(Ok(output)) => {
                let token = str::from_utf8(&output.stdout).unwrap_or_default().trim();
                if output.status.success() && !token.is_empty() {
                    return Some(Secret::new(token.to_owned()));
                }
                warn!(host, status = output.status.code(), "no token from gh");
            }
            Ok(Err(error)) => warn!(host, error = error.to_string(), "no token from gh"),
            Err(_) => warn!(host, "no token from gh: no answer in 2 minutes"),
        }
        None
    }

    pub(crate) async fn find(&self, url: &str) -> Result<Option<Secret>, AccountError> {
        // a store into the keyring removes the file's entry, so one that is there is newer
        if let Some(token) = self.read().await?.remove(url) {
            return Ok(Some(Secret::new(token)));
        }

        let found = self
            .keyring(url, |entry| match entry.get_password() {
                Ok(token) => Ok(Some(Secret::new(token))),
                Err(Error::NoEntry) => Ok(None),
                Err(error) => Err(error),
            })
            .await?;
        Ok(found.flatten())
    }

    pub(crate) async fn store(
        &self,
        url: &str,
        token: Secret,
        keep_in_file: bool,
    ) -> Result<(), AccountError> {
        let mut tokens = self.read().await?;
        if keep_in_file {
            let old = tokens.insert(url.to_owned(), token.expose().to_owned());
            if old.as_deref() == Some(token.expose()) {
                return Ok(());
            }
        } else {
            self.keyring(url, move |entry| entry.set_password(token.expose()))
                .await?
                .ok_or_else(|| AccountError::Keyring("This system has no keyring".into()))?;
            if tokens.remove(url).is_none() {
                return Ok(());
            }
        }
        self.write(tokens).await
    }

    pub(crate) async fn delete(&self, url: &str) -> Result<(), AccountError> {
        let mut tokens = self.read().await?;
        let in_file = tokens.remove(url).is_some();
        if in_file {
            self.write(tokens).await?;
        }

        match self.delete_from_keyring(url).await {
            Ok(Some(())) => Ok(()),
            Ok(None) => {
                warn!("no keyring to delete the token from");
                Ok(())
            }
            Err(error) if in_file => {
                warn!(error = error.text(), "keyring delete failed");
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    // the keyring first: when it refuses, nothing has changed
    pub(crate) async fn delete_everywhere(&self, url: &str) -> Result<(), AccountError> {
        self.delete_from_keyring(url).await?;
        let mut tokens = self.read().await?;
        if tokens.remove(url).is_some() {
            self.write(tokens).await?;
        }
        Ok(())
    }

    async fn delete_from_keyring(&self, url: &str) -> Result<Option<()>, AccountError> {
        self.keyring(url, |entry| match entry.delete_credential() {
            Err(Error::NoEntry) => Ok(()),
            answer => answer,
        })
        .await
    }

    // Ok(None): there is no keyring
    async fn keyring<T: Send + 'static>(
        &self,
        url: &str,
        work: impl FnOnce(Entry) -> keyring_core::Result<T> + Send + 'static,
    ) -> Result<Option<T>, AccountError> {
        let Some(open) = self.keyring.clone() else {
            return Ok(None);
        };
        let url = url.to_owned();

        // zbus's blocking calls panic on an async worker
        let call = spawn_blocking(move || {
            let store = open()
                .inspect_err(|error| warn!(error = error.to_string(), "keyring open failed"))
                .ok()?;
            Some(Entry::new_in_store(&store, "rever", &url).and_then(work))
        });

        // only Display: Debug of a keyring error prints the secret's bytes
        let text = match timeout(KEYRING_WAIT, call).await {
            Ok(Ok(None)) => return Ok(None),
            Ok(Ok(Some(Ok(value)))) => return Ok(Some(value)),
            Ok(Ok(Some(Err(Error::NoStorageAccess(_))))) => {
                "The keyring is locked: unlock it and try again".into()
            }
            Ok(Ok(Some(Err(error)))) => format!("The keyring failed: {error}"),
            Ok(Err(_)) => "The keyring failed: internal error".into(),
            Err(_) => "The keyring didn't answer in 2 minutes".into(),
        };
        Err(AccountError::Keyring(text))
    }

    async fn read(&self) -> Result<BTreeMap<String, String>, AccountError> {
        self.on_disk(|path| match fs::read(path) {
            // serde_json's own text can quote a token
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|error| {
                format!("line {} is damaged, fix or delete the file", error.line())
            }),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(error) => Err(error.to_string()),
        })
        .await
    }

    async fn write(&self, tokens: BTreeMap<String, String>) -> Result<(), AccountError> {
        self.on_disk(move |path| {
            serde_json::to_vec(&tokens)
                .map_err(io::Error::other)
                .and_then(|bytes| store::replace(path, &bytes))
                .map_err(|error| error.to_string())
        })
        .await
    }

    async fn on_disk<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Path) -> Result<T, String> + Send + 'static,
    ) -> Result<T, AccountError> {
        let path = self.file.clone();
        spawn_blocking(move || work(&path))
            .await
            .unwrap_or_else(|_| Err("internal error".into()))
            .map_err(|cause| {
                AccountError::Failed(format!("Couldn't use {}: {cause}", self.file.display()))
            })
    }
}
