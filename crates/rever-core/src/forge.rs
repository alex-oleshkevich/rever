use std::{
    error::Error as StdError,
    fs,
    iter::successors,
    net::IpAddr,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use reqwest::{
    Certificate, Client, Response, StatusCode, Url,
    header::{AUTHORIZATION, HeaderValue, LOCATION, RETRY_AFTER},
    redirect::Policy,
};
use rever_model::{Account, AccountCall, AccountError, AccountInput, AccountReply, Secret};
use serde_json::Value;
use tokio::task::spawn_blocking;
use tracing::{info, warn};

use crate::tokens::Tokens;

const REQUEST_SECS: u64 = 20;
// a page of 100 merge requests with their descriptions
const BODY_LIMIT: usize = 16 * 1024 * 1024;
const TEXT_LIMIT: usize = 200;
const WAIT_SECS: u64 = 60;
const MAX_WAIT_SECS: u64 = 3600;

pub(crate) async fn run(call: AccountCall, tokens: Tokens) -> Result<AccountReply, AccountError> {
    let (action, text) = match &call {
        AccountCall::Connect(input) => ("connect", &input.account.url),
        AccountCall::Test(account) => ("test", &account.url),
        AccountCall::Remove(url) => ("remove", url),
    };
    // a refused address is never logged, it can be a token
    let server = address(text).map_or_else(|_| "-".to_owned(), |url| host(&url));
    let started = Instant::now();

    let result = match call {
        AccountCall::Connect(input) => connect(input, tokens).await,
        AccountCall::Test(account) => test(account, tokens).await,
        AccountCall::Remove(url) => remove(&url, tokens).await,
    };

    let elapsed_ms = started.elapsed().as_millis() as u64;
    match &result {
        Ok(_) => info!(host = server.as_str(), action, elapsed_ms, "account call"),
        Err(error) => warn!(
            host = server.as_str(),
            action,
            error = error.text(),
            "account call failed"
        ),
    }
    result
}

async fn connect(input: AccountInput, tokens: Tokens) -> Result<AccountReply, AccountError> {
    let url = address(&input.account.url)?;
    let token = input.token.expose().trim();
    if token.is_empty() {
        return Err(failed("Enter a token"));
    }
    let token = Secret::new(token.to_owned());

    let version = check(&url, token.clone(), input.account.ca.clone()).await?;

    let account = Account {
        url: account_url(&url),
        ca: input.account.ca,
    };
    tokens
        .store(&account.url, token, input.keep_in_file)
        .await?;
    Ok(AccountReply::Connected(account, version))
}

async fn test(account: Account, tokens: Tokens) -> Result<AccountReply, AccountError> {
    let url = address(&account.url)?;
    let token = find_token(&url, &tokens).await?;

    let version = check(&url, token, account.ca.clone()).await?;

    let account = Account {
        url: account_url(&url),
        ca: account.ca,
    };
    Ok(AccountReply::Connected(account, version))
}

pub(crate) async fn find_token(url: &Url, tokens: &Tokens) -> Result<Secret, AccountError> {
    tokens.find(&account_url(url)).await?.ok_or_else(|| {
        failed(format!(
            "No token for {}: connect again with one",
            host(url)
        ))
    })
}

async fn remove(url: &str, tokens: Tokens) -> Result<AccountReply, AccountError> {
    // a refused address never had a token stored
    if let Ok(url) = address(url) {
        tokens.delete(&account_url(&url)).await?;
    }
    Ok(AccountReply::Removed)
}

pub(crate) fn address(text: &str) -> Result<Url, AccountError> {
    let bad = || failed("Enter an address like gitlab.com");
    let text = text.trim();
    let complete = text.contains("://");
    let first = text.split('/').next().unwrap_or_default();
    // a token here must not become a host name that goes to DNS and into the log;
    // GitLab's newer tokens have .01. in them, whatever prefix the administrator chose
    if text.contains("glpat-")
        || first.contains(".01.")
        || !(complete || first.contains(['.', ':']) || first == "localhost")
    {
        return Err(bad());
    }

    let text = if complete {
        text.to_owned()
    } else {
        format!("https://{text}")
    };
    let mut url = Url::parse(&text).map_err(|_| bad())?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(bad());
    }
    match url.scheme() {
        "https" => {}
        "http" if is_loopback(&url) => {}
        "http" => return Err(failed("http sends the token unencrypted: use https")),
        _ => return Err(bad()),
    }

    url.set_query(None);
    url.set_fragment(None);
    Ok(url)
}

pub(crate) fn account_url(url: &Url) -> String {
    url.as_str().trim_end_matches('/').to_owned()
}

fn is_loopback(url: &Url) -> bool {
    let name = url.host_str().unwrap_or_default();
    name == "localhost"
        || name
            .trim_matches(['[', ']'])
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

pub(crate) fn host(url: &Url) -> String {
    let name = url.host_str().unwrap_or_default();
    match url.port() {
        Some(port) => format!("{name}:{port}"),
        None => name.to_owned(),
    }
}

async fn check(url: &Url, token: Secret, ca: Option<PathBuf>) -> Result<[u16; 3], AccountError> {
    let http = Http::open(url, token, ca).await?;
    let server = host(url);

    let own = http.get("/personal_access_tokens/self").await?;
    if let Some(own) = own.known(&server)? {
        let has = |scope: &str| {
            own["scopes"]
                .as_array()
                .is_some_and(|scopes| scopes.iter().any(|held| held == scope))
        };
        if !has("api") && !has("granular") && own["granular"] != true {
            return Err(failed(
                "The token lacks a permission: rever needs the scope api",
            ));
        }
    }

    let metadata = http
        .get("/metadata")
        .await?
        .known(&server)?
        .ok_or_else(|| failed("The token lacks a permission: rever needs Metadata: Read"))?;
    metadata["version"]
        .as_str()
        .and_then(parse_version)
        .ok_or_else(|| not_gitlab(&server))
}

fn parse_version(text: &str) -> Option<[u16; 3]> {
    let mut parts = text.split(['.', '-']).map(|part| part.parse().ok());
    Some([parts.next()??, parts.next()??, parts.next()??])
}

pub(crate) enum Answer {
    Found(Value),
    NoPermission,
    NotFound,
    Moved,
}

impl Answer {
    // None: a fine-grained token may not read this path
    pub(crate) fn known(self, server: &str) -> Result<Option<Value>, AccountError> {
        match self {
            Answer::Found(value) => Ok(Some(value)),
            Answer::NoPermission => Ok(None),
            Answer::NotFound | Answer::Moved => Err(not_gitlab(server)),
        }
    }
}

pub(crate) struct Http {
    client: Client,
    url: Url,
    token: Secret,
}

impl Http {
    pub(crate) async fn open(
        url: &Url,
        token: Secret,
        ca: Option<PathBuf>,
    ) -> Result<Http, AccountError> {
        let target = url.clone();
        spawn_blocking(move || Http::new(&target, token, ca.as_deref()))
            .await
            .map_err(|_| failed(format!("Couldn't reach {}: internal error", host(url))))?
    }

    fn new(url: &Url, token: Secret, ca: Option<&Path>) -> Result<Http, AccountError> {
        let mut builder = Client::builder()
            .user_agent("rever")
            .redirect(Policy::none())
            .timeout(Duration::from_secs(REQUEST_SECS));
        // reqwest sends even loopback requests, token included, to HTTP_PROXY
        if url.scheme() == "http" {
            builder = builder.no_proxy();
        }
        if let Some(path) = ca {
            builder = builder.tls_certs_merge(certificates(path)?);
        }

        // with a CA a failed build is its fault, else the system's certificates are
        let client = builder.build().map_err(|error| match ca {
            Some(path) => bad_ca(path, &cause(error).1),
            None => untrusted(url, &cause(error).1),
        })?;
        Ok(Http {
            client,
            url: url.clone(),
            token,
        })
    }

    pub(crate) async fn get(&self, path: &str) -> Result<Answer, AccountError> {
        let server = host(&self.url);
        let mut authorization = HeaderValue::from_str(&format!("Bearer {}", self.token.expose()))
            .map_err(|_| rejected(&server))?;
        authorization.set_sensitive(true);

        let started = Instant::now();
        let response = self
            .client
            .get(format!("{}/api/v4{path}", account_url(&self.url)))
            .header(AUTHORIZATION, authorization)
            .send()
            .await
            .map_err(|error| self.lost(error))?;
        let status = response.status();
        let elapsed_ms = started.elapsed().as_millis() as u64;
        info!(path, status = status.as_u16(), elapsed_ms, "forge request");

        match status {
            StatusCode::UNAUTHORIZED => Err(rejected(&server)),
            StatusCode::FORBIDDEN => {
                if self.json(response).await?["error"] == "insufficient_granular_scope" {
                    Ok(Answer::NoPermission)
                } else {
                    Err(failed(format!(
                        "{server} refused access (403): sign in there with a browser to see why"
                    )))
                }
            }
            StatusCode::TOO_MANY_REQUESTS => {
                let seconds = response
                    .headers()
                    .get(RETRY_AFTER)
                    .and_then(|value| value.to_str().ok()?.parse().ok())
                    .unwrap_or(WAIT_SECS)
                    .clamp(1, MAX_WAIT_SECS);
                Err(failed(format!(
                    "{server} rate limit: try again in {seconds} s"
                )))
            }
            status if status.is_server_error() => Err(failed(format!(
                "{server} answered with error {}",
                status.as_u16()
            ))),
            StatusCode::NOT_FOUND => Ok(Answer::NotFound),
            status if status.is_redirection() => self.redirected(&response),
            status if status.is_success() => {
                let answer = self.json(response).await?;
                if answer.is_null() {
                    return Err(not_gitlab(&server));
                }
                Ok(Answer::Found(answer))
            }
            _ => Err(not_gitlab(&server)),
        }
    }

    // Null: not JSON, or over the limit
    async fn json(&self, mut response: Response) -> Result<Value, AccountError> {
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|error| self.lost(error))? {
            if body.len() + chunk.len() > BODY_LIMIT {
                return Ok(Value::Null);
            }
            body.extend_from_slice(&chunk);
        }
        Ok(serde_json::from_slice(&body).unwrap_or_default())
    }

    // of Location only host and port are shown: the rest is the server's text
    fn redirected(&self, response: &Response) -> Result<Answer, AccountError> {
        let server = host(&self.url);
        let target = response
            .headers()
            .get(LOCATION)
            .and_then(|location| self.url.join(location.to_str().ok()?).ok())
            .filter(Url::has_host)
            .map(|url| host(&url));
        match target {
            Some(other) if other != server => Err(failed(format!(
                "{server} redirects to {}: use that address",
                cut(&other)
            ))),
            Some(_) if response.status() == StatusCode::MOVED_PERMANENTLY => Ok(Answer::Moved),
            _ => Err(not_gitlab(&server)),
        }
    }

    fn lost(&self, error: reqwest::Error) -> AccountError {
        match cause(error) {
            (true, cause) => untrusted(&self.url, &cause),
            (false, cause) => failed(format!("Couldn't reach {}: {cause}", host(&self.url))),
        }
    }
}

fn certificates(path: &Path) -> Result<Vec<Certificate>, AccountError> {
    let pem = fs::read(path).map_err(|error| bad_ca(path, &error.to_string()))?;
    let certificates =
        Certificate::from_pem_bundle(&pem).map_err(|error| bad_ca(path, &cause(error).1))?;
    if certificates.is_empty() {
        return Err(bad_ca(path, "no certificate in this file"));
    }
    Ok(certificates)
}

// whether the certificate was refused, and the cause to show
fn cause(error: reqwest::Error) -> (bool, String) {
    let error = error.without_url();
    // rustls's error sits in an io::Error whose source() skips it: search every link's text
    let links: Vec<String> = successors(Some(&error as &dyn StdError), |link| (*link).source())
        .map(ToString::to_string)
        .collect();
    let refused = links
        .iter()
        .find_map(|link| link.split_once("invalid peer certificate: "));
    match refused {
        Some((_, reason)) => (true, cut(reason)),
        None if error.is_timeout() => (false, format!("no answer in {REQUEST_SECS} s")),
        None => (false, cut(links.last().map_or("", String::as_str))),
    }
}

pub(crate) fn cut(text: &str) -> String {
    text.chars().take(TEXT_LIMIT).collect()
}

pub(crate) fn failed(text: impl Into<String>) -> AccountError {
    AccountError::Failed(text.into())
}

fn rejected(server: &str) -> AccountError {
    failed(format!(
        "{server} rejected the token: it is wrong, expired or revoked"
    ))
}

pub(crate) fn not_gitlab(server: &str) -> AccountError {
    failed(format!("{server} doesn't answer like GitLab"))
}

fn untrusted(url: &Url, cause: &str) -> AccountError {
    failed(format!(
        "This computer doesn't trust the certificate of {}: {cause}",
        host(url)
    ))
}

fn bad_ca(path: &Path, cause: &str) -> AccountError {
    let name = path.file_name().unwrap_or(path.as_os_str());
    failed(format!("{}: {cause}", name.to_string_lossy()))
}
