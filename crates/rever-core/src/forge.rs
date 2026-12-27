use std::{
    error::Error as StdError,
    fs,
    iter::successors,
    net::IpAddr,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use reqwest::{
    Certificate, Client, Method, Response, StatusCode, Url,
    header::{AUTHORIZATION, CONTENT_TYPE, HeaderValue, LOCATION, RETRY_AFTER},
    redirect::Policy,
};
use rever_model::{
    Account, AccountCall, AccountError, AccountInput, AccountReply, Secret, display_lines,
};
use serde_json::Value;
use tokio::task::spawn_blocking;
use tracing::{info, warn};

use crate::{mr::lacks, tokens::Tokens};

const REQUEST_SECS: u64 = 20;
// GitLab works on a request for up to 60 s, and what it stores later would be posted again
const POST_SECS: u64 = 65;
// a page of 100 merge requests with their descriptions
const BODY_LIMIT: usize = 16 * 1024 * 1024;
const PAGE_SIZE: u32 = 100;
const PAGE_LIMIT: u32 = 50;
const PAGES_LIMIT: usize = 64 * 1024 * 1024;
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

pub(crate) fn parse_version(text: &str) -> Option<[u16; 3]> {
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

pub(crate) enum Sent {
    Done(Option<u64>),
    Refused(String),
    Unknown(String),
    // status 500: the server itself has given up
    Failed(String),
    // 400, 422 and the like: what GitLab has against this one text
    Invalid(String),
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
            Some(path) => bad_ca(path, &cause(error, REQUEST_SECS).1),
            None => untrusted(url, &cause(error, REQUEST_SECS).1),
        })?;
        Ok(Http {
            client,
            url: url.clone(),
            token,
        })
    }

    pub(crate) fn url(&self) -> &Url {
        &self.url
    }

    pub(crate) async fn get(&self, path: &str) -> Result<Answer, AccountError> {
        Ok(self.ask(path).await?.0)
    }

    pub(crate) async fn get_all(&self, path: &str) -> Result<Answer, AccountError> {
        let mut all = Vec::new();
        let mut page = 1;
        let mut size = 0;
        loop {
            let paged = format!("{path}?per_page={PAGE_SIZE}&page={page}");
            let (answer, next, read) = self.ask(&paged).await?;
            let entries = match answer {
                Answer::Found(Value::Array(entries)) => entries,
                Answer::Found(_) => return Err(not_gitlab(&host(&self.url))),
                refused => return Ok(refused),
            };
            all.extend(entries);
            size += read;
            // GitLab hides unreadable entries after paging: a short or empty page isn't the last
            match next {
                Some(next) if next > page && next <= PAGE_LIMIT && size <= PAGES_LIMIT => {
                    page = next
                }
                _ => return Ok(Answer::Found(Value::Array(all))),
            }
        }
    }

    async fn ask(&self, path: &str) -> Result<(Answer, Option<u32>, usize), AccountError> {
        let server = host(&self.url);
        let authorization = self.authorization()?;

        let started = Instant::now();
        let response = self
            .client
            .get(format!("{}/api/v4{path}", account_url(&self.url)))
            .header(AUTHORIZATION, authorization)
            .send()
            .await
            .map_err(|error| self.lost(error, REQUEST_SECS))?;
        let status = response.status();
        let elapsed_ms = started.elapsed().as_millis() as u64;
        info!(
            method = "GET",
            path,
            status = status.as_u16(),
            elapsed_ms,
            "forge request"
        );
        // before the body: reading it consumes the response
        let next = response
            .headers()
            .get("x-next-page")
            .and_then(|value| value.to_str().ok()?.parse().ok());

        let mut size = 0;
        let answer = match status {
            StatusCode::UNAUTHORIZED => Err(rejected(&server)),
            StatusCode::FORBIDDEN => {
                if self.json(response).await?.0["error"] == "insufficient_granular_scope" {
                    Ok(Answer::NoPermission)
                } else {
                    Err(failed(format!(
                        "{server} refused access (403): sign in there with a browser to see why"
                    )))
                }
            }
            StatusCode::TOO_MANY_REQUESTS => Err(rate_limited(&server, &response)),
            status if status.is_server_error() => Err(failed(format!(
                "{server} answered with error {}",
                status.as_u16()
            ))),
            StatusCode::NOT_FOUND => Ok(Answer::NotFound),
            status if status.is_redirection() => self.redirected(&response),
            status if status.is_success() => {
                let (answer, read) = self.json(response).await?;
                size = read;
                if answer.is_null() {
                    return Err(not_gitlab(&server));
                }
                Ok(Answer::Found(answer))
            }
            _ => Err(not_gitlab(&server)),
        };
        answer.map(|answer| (answer, next, size))
    }

    // missing: the text of a 404
    pub(crate) async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
        permission: &str,
        missing: &str,
    ) -> Sent {
        let server = host(&self.url);
        let authorization = match self.authorization() {
            Ok(authorization) => authorization,
            Err(error) => return Sent::Refused(error.text().to_owned()),
        };
        let url = format!("{}/api/v4{path}", account_url(&self.url));
        let wait = if method == Method::POST {
            POST_SECS
        } else {
            REQUEST_SECS
        };
        let mut request = self
            .client
            .request(method.clone(), url)
            .timeout(Duration::from_secs(wait))
            .header(AUTHORIZATION, authorization);
        if let Some(body) = body {
            request = request
                .header(CONTENT_TYPE, "application/json")
                .body(serde_json::to_vec(body).unwrap_or_default());
        }

        let started = Instant::now();
        match request.send().await {
            Ok(response) => {
                let status = response.status();
                info!(
                    method = method.as_str(),
                    path,
                    status = status.as_u16(),
                    elapsed_ms = started.elapsed().as_millis() as u64,
                    "forge request"
                );
                match status {
                    StatusCode::NO_CONTENT => Sent::Done(None),
                    StatusCode::OK | StatusCode::CREATED => {
                        let answer = self.json(response).await.unwrap_or_default().0;
                        // a proxy's login page answers 200 too
                        if answer.is_null() {
                            return Sent::Unknown(not_gitlab(&server).text().to_owned());
                        }
                        // a new discussion holds its note, the answer to a reply is the note
                        let note_id = answer["notes"][0]["id"]
                            .as_u64()
                            .or_else(|| answer["id"].as_u64());
                        // only a POST makes a note: a resolve answers with the thread's old ones
                        Sent::Done(note_id.filter(|_| method == Method::POST))
                    }
                    status if status.is_server_error() => {
                        let text = format!("{server} answered with error {}", status.as_u16());
                        // a proxy's 502 can stand for a request GitLab is still working on
                        if status == StatusCode::INTERNAL_SERVER_ERROR {
                            Sent::Failed(text)
                        } else {
                            Sent::Unknown(text)
                        }
                    }
                    status if status.is_success() => {
                        Sent::Unknown(not_gitlab(&server).text().to_owned())
                    }
                    // GitLab answers 401, not 403, to who may not approve
                    StatusCode::UNAUTHORIZED if path.ends_with("/approve") => {
                        Sent::Refused(format!("{server} doesn't let your account approve this"))
                    }
                    StatusCode::UNAUTHORIZED => Sent::Refused(rejected(&server).text().to_owned()),
                    StatusCode::FORBIDDEN => {
                        let answer = self.json(response).await.unwrap_or_default().0;
                        Sent::Refused(match answer["error"].as_str() {
                            Some("insufficient_granular_scope") => lacks(permission),
                            Some("insufficient_scope") => "The token lacks the scope api".into(),
                            _ => format!("{server} doesn't let your account do this"),
                        })
                    }
                    StatusCode::NOT_FOUND => Sent::Refused(missing.to_owned()),
                    StatusCode::TOO_MANY_REQUESTS => {
                        Sent::Refused(rate_limited(&server, &response).text().to_owned())
                    }
                    status => {
                        let answer = self.json(response).await.unwrap_or_default().0;
                        let message = answer["message"]
                            .as_str()
                            .or_else(|| answer["error"].as_str());
                        Sent::Invalid(match message {
                            Some(message) => {
                                let message = display_lines(message).replace('\n', " ");
                                format!("{server} refused this: {}", cut(&message))
                            }
                            None => format!("{server} refused this ({})", status.as_u16()),
                        })
                    }
                }
            }
            Err(error) if error.is_connect() => {
                Sent::Refused(self.lost(error, wait).text().to_owned())
            }
            Err(error) => Sent::Unknown(self.lost(error, wait).text().to_owned()),
        }
    }

    fn authorization(&self) -> Result<HeaderValue, AccountError> {
        let mut authorization = HeaderValue::from_str(&format!("Bearer {}", self.token.expose()))
            .map_err(|_| rejected(&host(&self.url)))?;
        authorization.set_sensitive(true);
        Ok(authorization)
    }

    // Null: not JSON, or over the limit
    async fn json(&self, mut response: Response) -> Result<(Value, usize), AccountError> {
        let mut body = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| self.lost(error, REQUEST_SECS))?
        {
            if body.len() + chunk.len() > BODY_LIMIT {
                return Ok((Value::Null, 0));
            }
            body.extend_from_slice(&chunk);
        }
        Ok((
            serde_json::from_slice(&body).unwrap_or_default(),
            body.len(),
        ))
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

    fn lost(&self, error: reqwest::Error, seconds: u64) -> AccountError {
        match cause(error, seconds) {
            (true, cause) => untrusted(&self.url, &cause),
            (false, cause) => failed(format!("Couldn't reach {}: {cause}", host(&self.url))),
        }
    }
}

fn rate_limited(server: &str, response: &Response) -> AccountError {
    let seconds = response
        .headers()
        .get(RETRY_AFTER)
        .and_then(|value| value.to_str().ok()?.parse().ok())
        .unwrap_or(WAIT_SECS)
        .clamp(1, MAX_WAIT_SECS);
    failed(format!("{server} rate limit: try again in {seconds} s"))
}

fn certificates(path: &Path) -> Result<Vec<Certificate>, AccountError> {
    let pem = fs::read(path).map_err(|error| bad_ca(path, &error.to_string()))?;
    let certificates = Certificate::from_pem_bundle(&pem)
        .map_err(|error| bad_ca(path, &cause(error, REQUEST_SECS).1))?;
    if certificates.is_empty() {
        return Err(bad_ca(path, "no certificate in this file"));
    }
    Ok(certificates)
}

// whether the certificate was refused, and the cause to show
fn cause(error: reqwest::Error, seconds: u64) -> (bool, String) {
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
        None if error.is_timeout() => (false, format!("no answer in {seconds} s")),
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
