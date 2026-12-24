use std::{path::Path, process::ExitStatus, time::Instant};

use rever_model::{AccountError, DiffRefs, ForgeCall, ForgeProject, ForgeReply};
use tracing::{info, warn};

use crate::{
    forge::{Answer, Http, account_url, address, find_token, host, not_gitlab},
    git::{Git, argv, failure},
    staging::host_key_failure,
    tokens::Tokens,
};

const SHA1_LENGTH: usize = 40;
const SHA256_LENGTH: usize = 64;

pub(crate) async fn run(call: ForgeCall, git: Git, tokens: Tokens) -> Result<ForgeReply, String> {
    let ForgeCall::OpenMr { repo, from, number } = call;
    // a refused address is never logged, it can be a token
    let server = address(&from.account.url).map_or_else(|_| "-".to_owned(), |url| host(&url));
    let project = &*from.project;
    let started = Instant::now();

    let result = open(&repo, &from, number, git, tokens).await;

    let elapsed_ms = started.elapsed().as_millis() as u64;
    match &result {
        Ok(_) => info!(
            host = server.as_str(),
            project, number, elapsed_ms, "forge call"
        ),
        Err(error) => warn!(
            host = server.as_str(),
            project,
            number,
            elapsed_ms,
            error = error.as_str(),
            "forge call failed"
        ),
    }
    result.map(ForgeReply::Refs)
}

async fn open(
    repo: &Path,
    from: &ForgeProject,
    number: u64,
    git: Git,
    tokens: Tokens,
) -> Result<DiffRefs, String> {
    let text = |error: AccountError| error.text().to_owned();
    let url = address(&from.account.url).map_err(text)?;
    let token = find_token(&url, &tokens).await.map_err(text)?;
    let http = Http::open(&url, token.clone(), from.account.ca.clone())
        .await
        .map_err(text)?;

    let project = &from.project;
    let path = format!(
        "/projects/{}/merge_requests/{number}",
        project.replace('/', "%2F")
    );
    let mr = match http.get(&path).await.map_err(text)? {
        Answer::Found(mr) => mr,
        Answer::NoPermission => {
            return Err("The token lacks a permission: rever needs Merge Request: Read".into());
        }
        Answer::NotFound => {
            return Err(format!(
                "!{number} isn't in {project}, or your account can't see it"
            ));
        }
        Answer::Moved => {
            return Err(format!(
                "{project} has moved: change the address of your git remote, then reopen the project"
            ));
        }
    };

    let refs = &mr["diff_refs"];
    if refs.is_null() {
        return Err(format!(
            "{} has no diff for !{number} yet: try again in a moment",
            host(&url)
        ));
    }
    let base_sha = refs["base_sha"].as_str().unwrap_or_default();
    let head_sha = refs["head_sha"].as_str().unwrap_or_default();
    if !(is_sha(base_sha) && is_sha(head_sha)) {
        return Err(text(not_gitlab(&host(&url))));
    }

    let cli = git.cli().ok_or("git not found")?;
    let mut command = cli.remote_command(repo).await?;
    // hooks a config defines ignore hooksPath and would see the token
    let mut args = argv(&[
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "hook.reference-transaction.enabled=false",
    ]);
    let remote = match &from.ssh {
        Some(ssh) => ssh.to_string(),
        None => {
            let server = format!("{}://{}", url.scheme(), host(&url));
            let helper = format!(
                r#"credential.{server}.helper=!f() {{ test "$1" = get && echo username=oauth2 && echo "password=$REVER_TOKEN"; }}; f"#
            );
            // the empty helper drops the user's own, which would store this token
            args.extend(argv(&["-c", "credential.helper=", "-c", &helper]));
            args.extend(argv(&["-c", "http.followRedirects=false"]));
            // only loopback accounts are http, and a proxy would read the token
            if url.scheme() == "http" {
                args.extend(argv(&["-c", "http.proxy="]));
            }
            // set and empty: unset, git opens the desktop's SSH_ASKPASS dialog
            command
                .env("REVER_TOKEN", token.expose())
                .env("GIT_ASKPASS", "");
            format!("{}/{project}.git", account_url(&url))
        }
    };
    let refspec = format!("+{head_sha}:refs/rever/mr/{number}/head");
    args.extend(argv(&[
        "fetch",
        "--no-tags",
        "--no-prune",
        "--no-write-fetch-head",
        "--no-auto-maintenance",
        "--no-recurse-submodules",
        "--",
        &remote,
        &refspec,
    ]));

    let (status, _, stderr) = cli.output(command, repo, args, None).await?;
    if !status.success() {
        return Err(explain(&stderr, status, &host(&url), number));
    }
    Ok(DiffRefs {
        base_sha: base_sha.into(),
        head_sha: head_sha.into(),
    })
}

fn is_sha(text: &str) -> bool {
    matches!(text.len(), SHA1_LENGTH | SHA256_LENGTH)
        && text
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn explain(stderr: &[u8], status: ExitStatus, server: &str, number: u64) -> String {
    let output = String::from_utf8_lossy(stderr);
    let says = |sign: &str| output.contains(sign);
    if says("Authentication failed for") || says("returned error: 403") {
        return "The token lacks a permission: rever needs Code: Download".into();
    }
    if says("not our ref") {
        return format!("{server} no longer has the commits of !{number}");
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
