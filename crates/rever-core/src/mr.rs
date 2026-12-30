use std::{
    collections::HashSet,
    path::{Path, PathBuf, absolute},
    sync::Arc,
    time::Instant,
};

use reqwest::Url;
use rever_model::{
    AccountError, DiffRefs, Forge, ForgeCall, ForgeProject, ForgeReply, LACKS_PERMISSION, Mr,
    MrGroups, MrInfo, MrState, Push, Pushes, Secret, remote_name,
};
use serde_json::Value;
use tokio::task::spawn_blocking;
use tracing::{info, warn};

use crate::{
    checkout::HOOKS_OFF,
    forge::{Answer, Http, account_url, address, cut, find_token, host, not_gitlab},
    git::{Exit, Git, argv, failure},
    github::{self, Head, single_sign_on},
    markdown::shown,
    staging::host_key_failure,
    store, submit, threads,
    tokens::Tokens,
};

const SHA1_LENGTH: usize = 40;
const SHA256_LENGTH: usize = 64;
const LIST_LIMIT: usize = 100;
// GitLab's own limit
const TITLE_LIMIT: usize = 255;
// the start of `created_at` that is shown, `d` for a digit
const DATE_SHAPE: &[u8] = b"dddd-dd-ddTdd:dd";

pub(crate) async fn run(
    call: ForgeCall,
    git: Git,
    tokens: Tokens,
    reviews_dir: PathBuf,
) -> Result<ForgeReply, String> {
    let (action, from, number) = match &call {
        ForgeCall::OpenMr { from, number, .. } => ("open", from.clone(), Some(*number)),
        ForgeCall::ListMrs { from } => ("list", from.clone(), None),
        ForgeCall::Threads { from, number, .. } => ("threads", from.clone(), Some(*number)),
        ForgeCall::DraftNotes { from, number, .. } => ("drafts", from.clone(), Some(*number)),
        ForgeCall::FetchPushes { from, number, .. } => ("pushes", from.clone(), Some(*number)),
        ForgeCall::Refresh {
            from,
            number,
            fetch,
            ..
        } => {
            let action = if *fetch { "refresh" } else { "look" };
            (action, from.clone(), Some(*number))
        }
    };
    let started = Instant::now();

    let result = match call {
        ForgeCall::OpenMr { repo, from, number } => open(&repo, &from, number, git, tokens)
            .await
            .map(|(diff_refs, mr, pushes)| ForgeReply::Opened(diff_refs, mr, pushes)),
        ForgeCall::ListMrs { from } => list(&from, tokens).await.map(ForgeReply::Mrs),
        ForgeCall::Threads {
            from,
            number,
            diff_refs,
        } => async {
            let (_, http) = connect(&from, tokens).await?;
            threads::load(&http, &from.project, number, &diff_refs).await
        }
        .await
        .map(ForgeReply::Threads),
        ForgeCall::Refresh {
            repo,
            from,
            number,
            shown,
            fetch,
        } => refresh(&repo, &from, number, &shown, fetch, git, tokens).await,
        ForgeCall::FetchPushes {
            repo,
            from,
            number,
            heads,
        } => fetch_pushes(&repo, &from, number, &heads, git, tokens)
            .await
            .map(|()| ForgeReply::Fetched),
        ForgeCall::DraftNotes {
            repo,
            history,
            from,
            number,
            drafts,
        } => {
            let uploads = store::uploads_path(&reviews_dir, &repo, &history);
            let mut drafts = drafts.to_vec();
            if from.account.forge == Forge::GitHub {
                // a save that failed leaves posted drafts on disk, and only the mark tells
                let saved = store::load_review_state(&reviews_dir, &repo, &history);
                if let Some(problem) = saved.problem {
                    return Err(problem);
                }
                drafts.extend(saved.drafts.iter().cloned());
            }
            submit::elsewhere(&from, number, &drafts, &uploads, tokens).await
        }
    };

    let error = result.as_ref().err().map(String::as_str);
    log_call(&from, action, number, started, error);
    result
}

pub(crate) fn log_call(
    from: &ForgeProject,
    action: &str,
    number: Option<u64>,
    started: Instant,
    error: Option<&str>,
) {
    // a refused address is never logged, it can be a token
    let server = address(&from.account.url).map_or_else(|_| "-".to_owned(), |url| host(&url));
    let project = &*from.project;
    let elapsed_ms = started.elapsed().as_millis() as u64;
    match error {
        None => info!(
            host = server.as_str(),
            action, project, number, elapsed_ms, "forge call"
        ),
        Some(error) => warn!(
            host = server.as_str(),
            action, project, number, elapsed_ms, error, "forge call failed"
        ),
    }
}

pub(crate) struct Current {
    url: Url,
    token: Secret,
    pub(crate) http: Http,
    pub(crate) diff_refs: DiffRefs,
    mr: MrInfo,
    // None: GitLab, which lists its versions itself
    head: Option<Head>,
}

pub(crate) async fn read_mr(
    from: &ForgeProject,
    number: u64,
    tokens: Tokens,
) -> Result<Current, String> {
    let url = address(&from.account.url).map_err(text)?;
    let (token, token_from) = find_token(&from.account, &url, &tokens)
        .await
        .map_err(text)?;
    let http = Http::open(
        &url,
        from.account.forge,
        token.clone(),
        &token_from,
        from.account.ca.clone(),
    )
    .await
    .map_err(text)?;

    let (diff_refs, mr, head) = match from.account.forge {
        Forge::GitLab => {
            let (diff_refs, mr) = read_merge_request(&http, &from.project, number).await?;
            (diff_refs, mr, None)
        }
        Forge::GitHub => {
            let pull = github::read_pull(&http, &from.project, number).await?;
            (pull.diff_refs, pull.mr, Some(pull.head))
        }
    };
    Ok(Current {
        url,
        token,
        http,
        diff_refs,
        mr,
        head,
    })
}

async fn read_merge_request(
    http: &Http,
    project: &str,
    number: u64,
) -> Result<(DiffRefs, MrInfo), String> {
    let path = format!(
        "/projects/{}/merge_requests/{number}",
        project.replace('/', "%2F")
    );
    let mr = mr_answer(http.get(&path).await.map_err(text)?, project, number)?;

    let server = host(http.url());
    let refs = &mr["diff_refs"];
    if refs.is_null() {
        return Err(format!(
            "{server} has no diff for !{number} yet: try again in a moment"
        ));
    }
    let base_sha = refs["base_sha"].as_str().unwrap_or_default();
    let start_sha = refs["start_sha"].as_str().unwrap_or_default();
    let head_sha = refs["head_sha"].as_str().unwrap_or_default();
    if !(is_sha(base_sha) && is_sha(start_sha) && is_sha(head_sha)) {
        return Err(text(not_gitlab(&server)));
    }

    let diff_refs = DiffRefs {
        base_sha: base_sha.into(),
        start_sha: start_sha.into(),
        head_sha: head_sha.into(),
    };
    let state = match mr["state"].as_str() {
        Some("merged") => MrState::Merged,
        Some("closed") => MrState::Closed,
        _ if mr["draft"] == true => MrState::Draft,
        _ => MrState::Open,
    };
    let mr = mr_info(
        Forge::GitLab,
        mr["title"].as_str().unwrap_or_default(),
        state,
        mr["author"]["name"].as_str().unwrap_or_default(),
        mr["description"].as_str().unwrap_or_default(),
        format!("{}/{project}", account_url(http.url())).into(),
    )
    .await;
    Ok((diff_refs, mr))
}

async fn fetch_head(
    repo: &Path,
    from: &ForgeProject,
    number: u64,
    current: &Current,
    git: Git,
) -> Result<(), String> {
    let head_sha = &current.diff_refs.head_sha;
    let refspec = format!("+{head_sha}:refs/rever/mr/{number}/head");
    let Current { url, token, .. } = current;
    fetch(repo, from, number, url, token, &[refspec], git).await
}

// without a destination nothing gets a ref, and git may drop an old push again
async fn fetch_pushes(
    repo: &Path,
    from: &ForgeProject,
    number: u64,
    heads: &[Arc<str>; 2],
    git: Git,
    tokens: Tokens,
) -> Result<(), String> {
    let cli = git.cli(repo).ok_or("git not found")?;
    let mut missing = Vec::new();
    for head in heads {
        let commit = format!("{head}^{{commit}}");
        let args = argv(&["cat-file", "-e", "--end-of-options", &commit]);
        let (status, ..) = cli.output(cli.command(repo), repo, args, None).await?;
        if !status.success() {
            missing.push(head.to_string());
        }
    }
    if missing.is_empty() {
        return Ok(());
    }
    let url = address(&from.account.url).map_err(text)?;
    let (token, _) = find_token(&from.account, &url, &tokens)
        .await
        .map_err(text)?;
    fetch(repo, from, number, &url, &token, &missing, git).await
}

async fn fetch(
    repo: &Path,
    from: &ForgeProject,
    number: u64,
    url: &Url,
    token: &Secret,
    refspecs: &[String],
    git: Git,
) -> Result<(), String> {
    let project = &from.project;
    let mut cli = git.cli(repo).ok_or("git not found")?;
    let mut command = cli.remote_command(repo).await?;
    // hooks a config defines ignore hooksPath and would see the token
    let mut args = argv(&["-c", "core.fsmonitor=false"]);
    args.extend(argv(&HOOKS_OFF));
    let remote = match (&cli.host, &from.ssh) {
        // a server fetches with its own access, and this account's token stays here. By the
        // remote's name: the address in the server's config can hold that access
        (Some(server), _) => remote_name(&cli.remotes(repo).await?, from)
            .ok_or_else(|| {
                let name = server.name();
                format!(
                    "{project} isn't a remote of this repository on {name} any more: reopen the project"
                )
            })?
            .to_string(),
        (None, Some(ssh)) => ssh.to_string(),
        (None, None) => {
            let remote = format!("{}/{project}.git", account_url(url));
            let server = format!("{}://{}", url.scheme(), host(url));
            let username = match from.account.forge {
                Forge::GitLab => "oauth2",
                Forge::GitHub => "x-access-token",
            };
            let helper = format!(
                r#"credential.{server}.helper=!f() {{ test "$1" = get && echo username={username} && echo "password=$REVER_TOKEN"; }}; f"#
            );
            // the empty helper drops the user's own, which would store this token
            args.extend(argv(&["-c", "credential.helper=", "-c", &helper]));
            // scoped to the remote: the user's setting for one server beats an unscoped `-c`
            args.extend(argv(&["-c", &format!("http.{remote}.sslVerify=true")]));
            args.extend(argv(&[
                "-c",
                &format!("http.{remote}.followRedirects=false"),
            ]));
            // only loopback accounts are http, and a proxy would read the token
            if url.scheme() == "http" {
                args.extend(argv(&["-c", &format!("http.{remote}.proxy=")]));
            }
            // set and empty: unset, git opens the desktop's SSH_ASKPASS dialog
            command
                .env("REVER_TOKEN", token.expose())
                .env("GIT_ASKPASS", "");
            command.env_remove("GIT_SSL_NO_VERIFY");
            // git would look for a relative path in the repository
            if let Some(ca) = from.account.ca.as_deref().and_then(|ca| absolute(ca).ok()) {
                command.env("GIT_SSL_CAINFO", ca);
            }
            remote
        }
    };
    args.extend(argv(&[
        "fetch",
        "--no-tags",
        "--no-prune",
        "--no-write-fetch-head",
        "--no-auto-maintenance",
        "--no-recurse-submodules",
    ]));
    args.extend(argv(&["--", &remote]));
    args.extend(refspecs.iter().map(Into::into));
    // the server's own way to its forge (GIT_SSH_COMMAND, GIT_ASKPASS) stays, as for a push
    cli.keep = true;

    let (status, _, stderr) = cli.output(command, repo, args, None).await?;
    if !status.success() {
        let through = cli.host.as_ref().map(|server| server.name());
        return Err(explain(&stderr, status, from, &host(url), number, through));
    }
    Ok(())
}

async fn open(
    repo: &Path,
    from: &ForgeProject,
    number: u64,
    git: Git,
    tokens: Tokens,
) -> Result<(DiffRefs, MrInfo, Pushes), String> {
    let current = read_mr(from, number, tokens).await?;
    let (fetched, pushes) = tokio::join!(
        fetch_head(repo, from, number, &current, git),
        pushes(&current, &from.project, number),
    );
    fetched?;
    Ok((current.diff_refs, current.mr, pushes))
}

// a list that can't be read never fails the call around it
async fn pushes(current: &Current, project: &str, number: u64) -> Pushes {
    let found = match &current.head {
        Some(head) => github::pushes(&current.http, project, head, &current.diff_refs).await,
        None => versions(&current.http, project, number).await,
    };
    match found {
        Ok(pushes) => Pushes::Listed(pushes.into()),
        Err(reason) => Pushes::Failed(reason.into()),
    }
}

async fn versions(http: &Http, project: &str, number: u64) -> Result<Vec<Push>, String> {
    let path = format!(
        "/projects/{}/merge_requests/{number}/versions",
        project.replace('/', "%2F")
    );
    let answer = http.get_all(&path).await.map_err(text)?;
    Ok(read_pushes(&mr_answer(answer, project, number)?))
}

fn read_pushes(versions: &Value) -> Vec<Push> {
    // GitLab's page counts without the empty ones
    let counted: Vec<&Value> = versions
        .as_array()
        .into_iter()
        .flatten()
        .filter(|version| version["state"] != "empty")
        .collect();
    let count = counted.len();
    counted
        .into_iter()
        .enumerate()
        .filter_map(|(index, version)| {
            let sha = |field: &str| -> Option<Arc<str>> {
                version[field]
                    .as_str()
                    .filter(|sha| is_sha(sha))
                    .map(Arc::from)
            };
            Some(Push {
                number: u32::try_from(count - index).ok()?,
                at: written_at(version["created_at"].as_str().unwrap_or_default()),
                diff_refs: DiffRefs {
                    base_sha: sha("base_commit_sha")?,
                    start_sha: sha("start_commit_sha")?,
                    head_sha: sha("head_commit_sha")?,
                },
            })
        })
        .collect()
}

// only a known shape gets through, so no control character reaches the screen
pub(crate) fn written_at(created_at: &str) -> Arc<str> {
    let shaped = created_at.len() >= DATE_SHAPE.len()
        && created_at
            .bytes()
            .zip(DATE_SHAPE)
            .all(|(byte, &wanted)| match wanted {
                b'd' => byte.is_ascii_digit(),
                _ => byte == wanted,
            });
    if shaped {
        created_at[..DATE_SHAPE.len()].replace('T', " ").into()
    } else {
        "".into()
    }
}

async fn refresh(
    repo: &Path,
    from: &ForgeProject,
    number: u64,
    shown: &DiffRefs,
    fetch: bool,
    git: Git,
    tokens: Tokens,
) -> Result<ForgeReply, String> {
    let current = read_mr(from, number, tokens).await?;
    let same_version = current.diff_refs == *shown;
    let (fetched, pushes) = tokio::join!(
        async {
            if fetch && !same_version {
                fetch_head(repo, from, number, &current, git).await
            } else {
                Ok(())
            }
        },
        async {
            if fetch {
                Some(pushes(&current, &from.project, number).await)
            } else {
                None
            }
        },
    );
    fetched?;

    let threads = if fetch || same_version {
        let found = threads::load(&current.http, &from.project, number, &current.diff_refs).await?;
        Some(found)
    } else {
        None
    };
    Ok(ForgeReply::Refreshed(
        current.diff_refs,
        current.mr,
        threads,
        pushes,
    ))
}

pub(crate) async fn mr_info(
    forge: Forge,
    title: &str,
    state: MrState,
    author: &str,
    description: &str,
    project_url: Arc<str>,
) -> MrInfo {
    let description = description.to_owned();
    let base = project_url.clone();
    let description = spawn_blocking(move || shown(&description, &base, forge))
        .await
        .unwrap_or_default();

    MrInfo {
        title: title.chars().take(TITLE_LIMIT).collect::<String>().into(),
        state,
        author: cut(author).into(),
        description,
        project_url,
    }
}

pub(crate) async fn connect(from: &ForgeProject, tokens: Tokens) -> Result<(Url, Http), String> {
    let url = address(&from.account.url).map_err(text)?;
    let (token, token_from) = find_token(&from.account, &url, &tokens)
        .await
        .map_err(text)?;
    let http = Http::open(
        &url,
        from.account.forge,
        token,
        &token_from,
        from.account.ca.clone(),
    )
    .await
    .map_err(text)?;
    Ok((url, http))
}

async fn list(from: &ForgeProject, tokens: Tokens) -> Result<MrGroups, String> {
    let (_, http) = connect(from, tokens).await?;
    let [review_requested, mine, all] = match from.account.forge {
        Forge::GitLab => list_merge_requests(&http, &from.project).await?,
        Forge::GitHub => github::list(&http, &from.project).await?,
    };
    let more = all.len() == LIST_LIMIT;

    let mut seen = HashSet::new();
    let mut unseen = |group: Vec<Mr>| -> Vec<Mr> {
        group
            .into_iter()
            .filter(|mr| seen.insert(mr.number))
            .collect()
    };
    Ok(MrGroups {
        review_requested: unseen(review_requested),
        mine: unseen(mine),
        open: unseen(all),
        more,
    })
}

// review requested, mine, all open
async fn list_merge_requests(http: &Http, project: &str) -> Result<[Vec<Mr>; 3], String> {
    let server = host(http.url());
    let get =
        |path: String, permission: &'static str| answer(http, path, permission, project, &server);
    let entries = |value: Value| merge_requests(&value).ok_or_else(|| text(not_gitlab(&server)));

    let user = get("/user".into(), "User: Read").await?;
    let user_id = user["id"]
        .as_u64()
        .ok_or_else(|| text(not_gitlab(&server)))?;
    let all_path = format!(
        "/projects/{}/merge_requests?state=opened&order_by=updated_at&per_page={LIST_LIMIT}",
        project.replace('/', "%2F")
    );
    let permission = "Merge Request: Read";
    let (review_requested, mine, all) = tokio::try_join!(
        get(format!("{all_path}&reviewer_id={user_id}"), permission),
        get(format!("{all_path}&scope=created_by_me"), permission),
        get(all_path, permission),
    )?;
    Ok([entries(review_requested)?, entries(mine)?, entries(all)?])
}

async fn answer(
    http: &Http,
    path: String,
    permission: &str,
    project: &str,
    server: &str,
) -> Result<Value, String> {
    match http.get(&path).await.map_err(text)? {
        Answer::Found(value) => Ok(value),
        Answer::NoPermission => Err(lacks(permission)),
        Answer::NotFound => Err(no_project(project, server)),
        Answer::Moved => Err(moved(project)),
    }
}

pub(crate) fn mr_answer(answer: Answer, project: &str, number: u64) -> Result<Value, String> {
    match answer {
        Answer::Found(value) => Ok(value),
        Answer::NoPermission => Err(lacks("Merge Request: Read")),
        Answer::NotFound => Err(missing_mr(Forge::GitLab, project, number)),
        Answer::Moved => Err(moved(project)),
    }
}

pub(crate) fn missing_mr(forge: Forge, project: &str, number: u64) -> String {
    let name = forge.mr_name(number);
    format!("{name} isn't in {project}, or your account can't see it")
}

pub(crate) fn no_project(project: &str, server: &str) -> String {
    format!("{project} isn't on {server}, or your account can't see it")
}

// None: not GitLab's list
fn merge_requests(answer: &Value) -> Option<Vec<Mr>> {
    answer
        .as_array()?
        .iter()
        .map(|entry| {
            Some(Mr {
                number: entry["iid"].as_u64()?,
                title: cut(entry["title"].as_str().unwrap_or_default()).into(),
                author: cut(entry["author"]["name"].as_str().unwrap_or_default()).into(),
            })
        })
        .collect()
}

pub(crate) fn text(error: AccountError) -> String {
    error.text().to_owned()
}

pub(crate) fn lacks(permission: &str) -> String {
    format!("{LACKS_PERMISSION}rever needs {permission}")
}

pub(crate) fn moved(project: &str) -> String {
    format!("{project} has moved: change the address of your git remote, then reopen the project")
}

pub(crate) fn is_sha(text: &str) -> bool {
    matches!(text.len(), SHA1_LENGTH | SHA256_LENGTH)
        && text
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

// through: the server whose git fetched with its own access
fn explain(
    stderr: &[u8],
    status: Exit,
    from: &ForgeProject,
    server: &str,
    number: u64,
    through: Option<&str>,
) -> String {
    let output = String::from_utf8_lossy(stderr);
    let says = |sign: &str| output.contains(sign);
    let forge = from.account.forge;
    if let Some(through) = through
        && no_access(&output)
    {
        let project = &from.project;
        return format!(
            "{server} doesn't let {through} read {project}: set up git's access there, then retry"
        );
    }
    // before the 403, which comes with it over https
    if forge == Forge::GitHub && says("SAML SSO") {
        return match from.ssh {
            None => single_sign_on(server),
            Some(_) => format!(
                "Your ssh key isn't authorized for the organization's single sign-on on {server}"
            ),
        };
    }
    if says("Authentication failed for") || says("returned error: 403") {
        return lacks(match forge {
            Forge::GitLab => "Code: Download",
            Forge::GitHub => "Contents: Read",
        });
    }
    if says("not our ref") {
        let name = forge.mr_name(number);
        return format!("{server} no longer has the commits of {name}");
    }
    if let Some(text) = host_key_failure(&output, "retry") {
        return text;
    }
    if says("Permission denied (") {
        return format!("{server} refused your ssh key. Check ssh-agent, then retry");
    }

    // ssh's or the server's reason stands before git's own line, GitLab's inside a box of "="
    let reason = output
        .split_once("fatal: Could not read from remote repository")
        .and_then(|(before, _)| {
            before.lines().rfind(|line| {
                let said = line.strip_prefix("remote:").unwrap_or(line);
                said.chars().any(char::is_alphabetic)
            })
        });
    failure(reason.map_or(stderr, str::as_bytes), status)
}

// a key, a host key or a password that is missing or wrong, or https's 403 or 404
fn no_access(output: &str) -> bool {
    let says = |sign: &str| output.contains(sign);
    let signs = [
        "Permission denied (",
        "Host key verification failed",
        "could not read Username",
        "could not read Password",
        "Authentication failed",
        "returned error: 403",
        "returned error: 404",
    ];
    // a changed host key is a warning, not access that is missing
    !says("REMOTE HOST IDENTIFICATION HAS CHANGED")
        && (signs.into_iter().any(says) || says("fatal: repository '") && says("' not found"))
}
