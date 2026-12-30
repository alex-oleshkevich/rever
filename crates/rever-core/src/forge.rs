use std::{
    error::Error as StdError,
    fs,
    iter::successors,
    net::IpAddr,
    path::{Path, PathBuf},
    str::FromStr,
    time::{Duration, Instant},
};

use reqwest::{
    Certificate, Client, Method, RequestBuilder, Response, StatusCode, Url,
    header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue, LOCATION},
    redirect::Policy,
};
use rever_model::{
    Account, AccountCall, AccountError, AccountInput, AccountReply, Checked, Forge, NO_TOKEN,
    REJECTED_TOKEN, Secret, TokenFrom, display_lines,
};
use serde_json::{Value, json};
use tokio::task::spawn_blocking;
use tracing::{info, warn};

use crate::{
    github,
    mr::{lacks, moved},
    tokens::Tokens,
};

const REQUEST_SECS: u64 = 20;
// GitLab works on a request for up to 60 s, and what it stores later would be posted again
const POST_SECS: u64 = 65;
// a page of 100 merge requests with their descriptions
const BODY_LIMIT: usize = 16 * 1024 * 1024;
const PAGE_SIZE: u32 = 100;
pub(crate) const PAGE_LIMIT: u32 = 50;
pub(crate) const PAGES_LIMIT: usize = 64 * 1024 * 1024;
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
    let forge = input.account.forge;
    let mut url = address(&input.account.url)?;
    // neither github.com nor a GHES has a path: what was pasted can be a repository's page
    if forge == Forge::GitHub {
        url.set_path("");
    }
    let typed = input.token.expose().trim();
    let (token, token_from) = if typed.is_empty() {
        let server = host(&url);
        match Tokens::from_env(&server) {
            Some(found) => found,
            None => gh_token(forge, &server, &tokens).await.ok_or_else(|| {
                failed(match forge {
                    Forge::GitLab => "Enter a token",
                    Forge::GitHub => "Enter a token, or sign in with gh auth login",
                })
            })?,
        }
    } else {
        (Secret::new(typed.to_owned()), TokenFrom::Stored)
    };

    let version = check(
        &url,
        forge,
        token.clone(),
        &token_from,
        input.account.ca.clone(),
    )
    .await?;

    let account = Account {
        url: account_url(&url),
        forge,
        ca: input.account.ca,
    };
    match &token_from {
        TokenFrom::Stored => {
            tokens
                .store(&account.url, token, input.keep_in_file)
                .await?;
        }
        TokenFrom::Env(_) => {}
        // a stored token would win over gh at the next call, and a token of gh is never stored: it
        // can change at any call
        TokenFrom::Gh => {
            // not a keyring error: the form would offer a file, which needs a typed token
            tokens
                .delete_everywhere(&account.url)
                .await
                .map_err(|error| failed(error.text()))?;
        }
    }
    let checked = Checked {
        version,
        token_from,
    };
    Ok(AccountReply::Connected(account, checked))
}

async fn test(account: Account, tokens: Tokens) -> Result<AccountReply, AccountError> {
    let url = address(&account.url)?;
    let (token, token_from) = find_token(&account, &url, &tokens).await?;

    let version = check(&url, account.forge, token, &token_from, account.ca.clone()).await?;

    let account = Account {
        url: account_url(&url),
        ..account
    };
    let checked = Checked {
        version,
        token_from,
    };
    Ok(AccountReply::Connected(account, checked))
}

pub(crate) async fn find_token(
    account: &Account,
    url: &Url,
    tokens: &Tokens,
) -> Result<(Secret, TokenFrom), AccountError> {
    let server = host(url);
    if let Some(found) = Tokens::from_env(&server) {
        return Ok(found);
    }
    if let Some(token) = tokens.find(&account_url(url)).await? {
        return Ok((token, TokenFrom::Stored));
    }
    gh_token(account.forge, &server, tokens)
        .await
        .ok_or_else(|| {
            let or_gh = match account.forge {
                Forge::GitLab => "",
                Forge::GitHub => ", or sign in with gh auth login",
            };
            failed(format!("{NO_TOKEN}{server}: connect again with one{or_gh}"))
        })
}

async fn gh_token(forge: Forge, server: &str, tokens: &Tokens) -> Option<(Secret, TokenFrom)> {
    match forge {
        Forge::GitLab => None,
        Forge::GitHub => Some((tokens.ask_gh(server).await?, TokenFrom::Gh)),
    }
}

async fn remove(url: &str, tokens: Tokens) -> Result<AccountReply, AccountError> {
    // a refused address never had a token stored
    if let Ok(url) = address(url) {
        tokens.delete(&account_url(&url)).await?;
    }
    Ok(AccountReply::Removed)
}

pub(crate) fn address(text: &str) -> Result<Url, AccountError> {
    let bad = || failed("Enter an address like github.com or gitlab.com");
    let text = text.trim();
    let complete = text.contains("://");
    let first = text.split('/').next().unwrap_or_default();
    // a token here must not become a host name that goes to DNS and into the log;
    // GitLab's newer tokens have .01. in them, whatever prefix the administrator chose
    let github_token = ["github_pat_", "ghp_", "gho_", "ghu_", "ghs_", "ghr_"]
        .iter()
        .any(|prefix| {
            // a repository can be named highs_solver
            text.match_indices(prefix)
                .any(|(at, _)| !text[..at].ends_with(|c: char| c.is_ascii_alphanumeric()))
        });
    if github_token
        || text.contains("glpat-")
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

async fn check(
    url: &Url,
    forge: Forge,
    token: Secret,
    token_from: &TokenFrom,
    ca: Option<PathBuf>,
) -> Result<Option<[u16; 3]>, AccountError> {
    let http = Http::open(url, forge, token, token_from, ca).await?;
    match forge {
        Forge::GitLab => check_gitlab(&http).await.map(Some),
        Forge::GitHub => github::check(&http).await,
    }
}

async fn check_gitlab(http: &Http) -> Result<[u16; 3], AccountError> {
    let server = host(http.url());

    let own = http.get("/personal_access_tokens/self").await?;
    if let Some(own) = own.known(&server)? {
        let has = |scope: &str| {
            own["scopes"]
                .as_array()
                .is_some_and(|scopes| scopes.iter().any(|held| held == scope))
        };
        if !has("api") && !has("granular") && own["granular"] != true {
            return Err(failed(lacks("the scope api")));
        }
    }

    let metadata = http
        .get("/metadata")
        .await?
        .known(&server)?
        .ok_or_else(|| failed(lacks("Metadata: Read")))?;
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

#[derive(Clone)]
pub(crate) struct Http {
    client: Client,
    url: Url,
    forge: Forge,
    token: Secret,
    token_from: TokenFrom,
}

impl Http {
    pub(crate) async fn open(
        url: &Url,
        forge: Forge,
        token: Secret,
        token_from: &TokenFrom,
        ca: Option<PathBuf>,
    ) -> Result<Http, AccountError> {
        let target = url.clone();
        let token_from = token_from.clone();
        spawn_blocking(move || Http::new(&target, forge, token, token_from, ca.as_deref()))
            .await
            .map_err(|_| failed(format!("Couldn't reach {}: internal error", host(url))))?
    }

    fn new(
        url: &Url,
        forge: Forge,
        token: Secret,
        token_from: TokenFrom,
        ca: Option<&Path>,
    ) -> Result<Http, AccountError> {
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
        if forge == Forge::GitHub {
            builder = builder.default_headers(HeaderMap::from_iter([
                (
                    ACCEPT,
                    HeaderValue::from_static("application/vnd.github+json"),
                ),
                (
                    HeaderName::from_static("x-github-api-version"),
                    HeaderValue::from_static("2022-11-28"),
                ),
            ]));
        }

        // with a CA a failed build is its fault, else the system's certificates are
        let client = builder.build().map_err(|error| match ca {
            Some(path) => bad_ca(path, &cause(error, REQUEST_SECS).1),
            None => untrusted(url, &cause(error, REQUEST_SECS).1),
        })?;
        Ok(Http {
            client,
            url: url.clone(),
            forge,
            token,
            token_from,
        })
    }

    pub(crate) fn url(&self) -> &Url {
        &self.url
    }

    pub(crate) fn forge(&self) -> Forge {
        self.forge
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
            let (answer, headers, read) = self.ask(&paged).await?;
            let entries = match answer {
                Answer::Found(Value::Array(entries)) => entries,
                Answer::Found(_) => return Err(unlike(self.forge, &host(&self.url))),
                refused => return Ok(refused),
            };
            all.extend(entries);
            size += read;
            // GitLab hides unreadable entries after paging: a short or empty page isn't the last
            match header_number::<u32>(&headers, "x-next-page") {
                Some(next) if next > page && next <= PAGE_LIMIT && size <= PAGES_LIMIT => {
                    page = next
                }
                _ => return Ok(Answer::Found(Value::Array(all))),
            }
        }
    }

    // the `data` of the answer, and the answer's size in bytes
    pub(crate) async fn graphql(
        &self,
        query: &str,
        variables: Value,
        permission: &str,
    ) -> Result<(Value, usize), AccountError> {
        let server = host(&self.url);
        let body = json!({ "query": query, "variables": variables }).to_string();
        let request = self
            .client
            .post(Forge::graphql(&account_url(&self.url)))
            .header(CONTENT_TYPE, "application/json")
            .body(body);
        match self.answered(request, "POST", "/graphql").await? {
            (Answer::Found(answer), headers, size) => {
                let data = github::data(&server, &headers, answer, permission)?;
                Ok((data, size))
            }
            (Answer::NoPermission, ..) => Err(failed(lacks(permission))),
            (Answer::NotFound | Answer::Moved, ..) => Err(unlike(self.forge, &server)),
        }
    }

    pub(crate) async fn ask(&self, path: &str) -> Result<(Answer, HeaderMap, usize), AccountError> {
        let request = self.client.get(format!("{}{path}", self.api()));
        self.answered(request, "GET", path).await
    }

    async fn answered(
        &self,
        request: RequestBuilder,
        method: &str,
        path: &str,
    ) -> Result<(Answer, HeaderMap, usize), AccountError> {
        let server = host(&self.url);
        let authorization = self.authorization()?;

        let started = Instant::now();
        let response = request
            .header(AUTHORIZATION, authorization)
            .send()
            .await
            .map_err(|error| self.lost(error, REQUEST_SECS))?;
        let status = response.status();
        let elapsed_ms = started.elapsed().as_millis() as u64;
        info!(
            method,
            path,
            status = status.as_u16(),
            elapsed_ms,
            "forge request"
        );
        // before the body: reading it consumes the response
        let headers = response.headers().clone();

        let mut size = 0;
        let answer = match status {
            StatusCode::UNAUTHORIZED => Err(self.rejected()),
            StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS
                if self.forge == Forge::GitHub =>
            {
                let answer = self.json(response).await?.0;
                github::refused(&server, status, &headers, &answer)
            }
            StatusCode::FORBIDDEN => {
                if self.json(response).await?.0["error"] == "insufficient_granular_scope" {
                    Ok(Answer::NoPermission)
                } else {
                    Err(forbidden(&server))
                }
            }
            StatusCode::TOO_MANY_REQUESTS => Err(rate_limited(
                &server,
                header_number(&headers, "retry-after"),
            )),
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
                    return Err(unlike(self.forge, &server));
                }
                Ok(Answer::Found(answer))
            }
            _ => Err(unlike(self.forge, &server)),
        };
        answer.map(|answer| (answer, headers, size))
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
        let url = format!("{}{path}", self.api());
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
                            return Sent::Unknown(unlike(self.forge, &server).text().to_owned());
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
                        Sent::Unknown(unlike(self.forge, &server).text().to_owned())
                    }
                    // every REST write of GitHub starts with /repos/{owner}/{name}
                    status if status.is_redirection() && self.forge == Forge::GitHub => {
                        let project: Vec<&str> = path.split('/').skip(2).take(2).collect();
                        Sent::Refused(match self.redirected(&response) {
                            Ok(_) => moved(&project.join("/")),
                            Err(error) => error.text().to_owned(),
                        })
                    }
                    // GitLab answers 401, not 403, to who may not approve
                    StatusCode::UNAUTHORIZED if path.ends_with("/approve") => {
                        Sent::Refused(format!("{server} doesn't let your account approve this"))
                    }
                    StatusCode::UNAUTHORIZED => Sent::Refused(self.rejected().text().to_owned()),
                    StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS
                        if self.forge == Forge::GitHub =>
                    {
                        let headers = response.headers().clone();
                        let answer = self.json(response).await.unwrap_or_default().0;
                        let text =
                            github::refused_write(&server, status, &headers, &answer, permission);
                        Sent::Refused(text)
                    }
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
                        let seconds = header_number(response.headers(), "retry-after");
                        Sent::Refused(rate_limited(&server, seconds).text().to_owned())
                    }
                    status => {
                        let answer = self.json(response).await.unwrap_or_default().0;
                        if self.forge == Forge::GitHub {
                            return Sent::Invalid(github::invalid(&server, status, &answer));
                        }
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
            .map_err(|_| self.rejected())?;
        authorization.set_sensitive(true);
        Ok(authorization)
    }

    pub(crate) fn api(&self) -> String {
        self.forge.api(&account_url(&self.url))
    }

    // a token that isn't stored is named, or a new one in Accounts would help only once
    fn rejected(&self) -> AccountError {
        let server = host(&self.url);
        let source = match &self.token_from {
            TokenFrom::Stored => String::new(),
            TokenFrom::Gh => " from gh".to_owned(),
            TokenFrom::Env(name) => format!(" from {name}"),
        };
        failed(format!(
            "{server}{REJECTED_TOKEN}{source}: it is wrong, expired or revoked"
        ))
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
        // the API's host, which for github.com is not the account's
        let asked = host(response.url());
        let target = response
            .headers()
            .get(LOCATION)
            .and_then(|location| response.url().join(location.to_str().ok()?).ok())
            .filter(Url::has_host)
            .map(|url| host(&url));
        match target {
            Some(other) if other != asked => Err(failed(format!(
                "{server} redirects to {}: use that address",
                cut(&other)
            ))),
            Some(_) if response.status() == StatusCode::MOVED_PERMANENTLY => Ok(Answer::Moved),
            _ => Err(unlike(self.forge, &server)),
        }
    }

    fn lost(&self, error: reqwest::Error, seconds: u64) -> AccountError {
        match cause(error, seconds) {
            (true, cause) => untrusted(&self.url, &cause),
            (false, cause) => failed(format!("Couldn't reach {}: {cause}", host(&self.url))),
        }
    }
}

pub(crate) fn header_number<T: FromStr>(headers: &HeaderMap, name: &str) -> Option<T> {
    headers.get(name)?.to_str().ok()?.parse().ok()
}

pub(crate) fn rate_limited(server: &str, seconds: Option<u64>) -> AccountError {
    let seconds = seconds.unwrap_or(WAIT_SECS).clamp(1, MAX_WAIT_SECS);
    failed(format!("{server} rate limit: try again in {seconds} s"))
}

pub(crate) fn forbidden(server: &str) -> AccountError {
    failed(format!(
        "{server} refused access (403): sign in there with a browser to see why"
    ))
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

pub(crate) fn unlike(forge: Forge, server: &str) -> AccountError {
    failed(format!("{server} doesn't answer like {}", forge.name()))
}

pub(crate) fn not_gitlab(server: &str) -> AccountError {
    unlike(Forge::GitLab, server)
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
