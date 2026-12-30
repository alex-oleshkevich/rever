use std::{
    path::Path,
    slice,
    sync::Arc,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use reqwest::Method;
use rever_model::{
    Anchor, BrowserDraft, DiffRefs, Draft, Forge, ForgeProject, ForgeReply, Outcome, PostCall,
    ReviewDraft, ThreadList, Verdict, arrivals, comparable, highest, name_of, outgoing,
};
use serde_json::{Value, json};
use tokio::sync::oneshot;

use crate::{
    forge::{Answer, Http, Sent, cut, host, not_gitlab, parse_version},
    git::Git,
    github_submit,
    mr::{Current, connect, is_sha, lacks, log_call, missing_mr, mr_answer, read_mr, text},
    post,
    store::{self, Publishing, Sending, Uploads},
    threads,
    tokens::Tokens,
};

// GitLab before 19.7 ignores `ids` and publishes every draft you have on the merge request
const IDS_SINCE: [u16; 3] = [19, 7, 0];
// the first whose `bulk_publish` takes a `reviewer_state`
const STATE_SINCE: [u16; 3] = [19, 2, 0];
// GitLab works on a publish for up to 60 s, after up to 90 s in its queue
const ARRIVING_SECS: u64 = 150;

pub(crate) type Reply = (Outcome, Option<Result<ThreadList, String>>);

// what a submit sends
#[derive(Clone, Copy)]
pub(crate) struct Carried<'a> {
    pub(crate) drafts: &'a [ReviewDraft],
    pub(crate) browser: &'a [BrowserDraft],
    pub(crate) verdict: Verdict,
}

// ends a submit before anything is public
pub(crate) struct Stop {
    pub(crate) text: String,
    // of the draft that the forge refused
    pub(crate) name: Option<String>,
}

impl From<String> for Stop {
    fn from(text: String) -> Self {
        Stop { text, name: None }
    }
}

struct DraftNote {
    draft_note_id: u64,
    note: String,
    thread_id: Option<String>,
    position: Value,
    resolve: bool,
}

enum Ended {
    // the seconds until the last submit counts as over
    Arriving(u64),
    // with the browser drafts that GitLab lost
    Over(Vec<BrowserDraft>),
}

pub(crate) async fn elsewhere(
    from: &ForgeProject,
    number: u64,
    drafts: &[Draft],
    path: &Path,
    tokens: Tokens,
) -> Result<ForgeReply, String> {
    if from.account.forge == Forge::GitHub {
        return github_submit::elsewhere(from, number, drafts, path, tokens).await;
    }
    let (_, http) = connect(from, tokens.clone()).await?;
    // without it rever can't tell your comments from others', nor see that one of yours arrived
    let user = http.get("/user").await.map_err(text)?;
    let Some(user) = user.known(&host(http.url())).map_err(text)? else {
        return Err(lacks("User: Read"));
    };
    let notes = notes_path(&from.project, number);
    let mr = mr_path(&from.project, number);
    let approvals = format!("{mr}/approvals");
    let (listed, mr, version, approvals) = tokio::join!(
        draft_notes(&http, &from.project, number),
        http.get(&mr),
        version(&http),
        http.get(&approvals),
    );
    let mut listed = listed?;
    let mr = mr_answer(mr.map_err(text)?, &from.project, number)?;
    // unread approvals offer no verdict, and the comments can still go
    let approvals = match approvals {
        Ok(Answer::Found(approvals)) => Some(approvals),
        _ => None,
    };
    let verdicts = offered(&mr, approvals, version?, user["id"].as_u64());
    let mut uploads = store::load_uploads(path);
    claim(&mut uploads, &listed, path)?;

    let mut lost = Vec::new();
    if uploads.publishing.is_some() {
        // the comments are matched by their place, which only the current version tells
        let refs = read_mr(from, number, tokens).await?.diff_refs;
        let list = threads::load(&http, &from.project, number, &refs).await?;
        let ended = end_mark(&http, &notes, &mut uploads, &mut listed, &list, path).await?;
        if let Ended::Over(gone) = ended {
            lost = gone;
        }
    }
    // with a mark, a draft that is gone says that GitLab is done
    if uploads.publishing.is_none() && lost.is_empty() {
        // you deleted or changed these drafts: a review in the browser would post them
        let stale: Vec<u64> = listed
            .iter()
            .filter(|entry| uploads.ids.contains(&entry.draft_note_id))
            .filter(|entry| !drafts.iter().any(|draft| copies(draft, entry)))
            .map(|entry| entry.draft_note_id)
            .collect();
        for draft_note_id in stale {
            // a failure keeps the id, and the next submit tries again
            remove(
                &http,
                &notes,
                &mut uploads,
                &mut listed,
                draft_note_id,
                path,
            )
            .await
            .ok();
        }
    }

    let browser = listed
        .into_iter()
        .filter(|entry| !uploads.ids.contains(&entry.draft_note_id))
        .map(browser_draft)
        .collect();
    Ok(ForgeReply::DraftNotes {
        browser,
        lost: lost.into(),
        verdicts,
        posted: Arc::default(),
    })
}

pub(crate) async fn run(
    call: &PostCall,
    carried: Carried<'_>,
    git: &Git,
    tokens: Tokens,
    path: &Path,
    answered: oneshot::Sender<()>,
) -> (Outcome, Option<Result<ThreadList, String>>) {
    let started = Instant::now();
    let published = match call.from.account.forge {
        Forge::GitLab => publish(call, carried, git, tokens, path, answered).await,
        Forge::GitHub => github_submit::publish(call, carried, tokens, path, answered).await,
    };
    let (outcome, threads, name) = match published {
        Ok((outcome, threads)) => (outcome, threads, None),
        Err(stop) => {
            let text = format!("{}. Nothing was posted yet", stop.text);
            (Outcome::Refused(text), None, stop.name)
        }
    };
    let error = post::failure_of(&outcome, &threads);
    log_call(&call.from, "submit", Some(call.number), started, error);

    // a reply is named by its first line, which stays out of the log
    let outcome = match (outcome, name) {
        (Outcome::Refused(text), Some(name)) => Outcome::Refused(format!("{name}: {text}")),
        (outcome, _) => outcome,
    };
    (outcome, threads)
}

// Err: the comment isn't sent
pub(crate) async fn before_comment(
    http: &Http,
    call: &PostCall,
    draft: &Draft,
    drafts: &[Draft],
    path: &Path,
) -> Result<(), Reply> {
    let mut uploads = store::load_uploads(path);
    if uploads == Uploads::default() {
        // a mark: an earlier try may have arrived after the list was read
        return match draft.sent {
            Some(_) => not_there(http, call, draft).await,
            None => Ok(()),
        };
    }
    if http.forge() == Forge::GitHub {
        return github_submit::before_comment(http, call, draft, drafts, uploads, path).await;
    }
    match leftovers(http, call, draft, &mut uploads, path).await {
        Ok(None) => Ok(()),
        Ok(Some(end)) => Err(end),
        Err(text) => Err((Outcome::Refused(text), None)),
    }
}

async fn not_there(http: &Http, call: &PostCall, draft: &Draft) -> Result<(), Reply> {
    let list = threads::load(http, &call.from.project, call.number, &call.diff_refs)
        .await
        .map_err(|text| (Outcome::Refused(text), None))?;
    if list.me.is_none() {
        return Err((Outcome::Refused(lacks("User: Read")), None));
    }
    let found = arrivals(http.forge(), slice::from_ref(draft), &list, &mut Vec::new());
    if found.iter().any(Option::is_some) {
        return Err((Outcome::Done(None), Some(Ok(list))));
    }
    Ok(())
}

// the order of the writes and requests is what keeps a comment from being posted twice or lost
async fn publish(
    call: &PostCall,
    carried: Carried<'_>,
    git: &Git,
    tokens: Tokens,
    path: &Path,
    answered: oneshot::Sender<()>,
) -> Result<Reply, Stop> {
    let Carried {
        drafts,
        browser,
        verdict,
    } = carried;
    // `Approve` and `Request changes` go without a comment too
    let commented = !drafts.is_empty() || !browser.is_empty();
    let project = &*call.from.project;
    let number = call.number;
    let Current {
        http,
        diff_refs: refs,
        ..
    } = read_mr(&call.from, number, tokens).await?;
    if refs != call.diff_refs {
        return Ok((Outcome::Moved, None));
    }
    let version = version(&http).await?;
    let notes = notes_path(project, number);

    // the drafts first: a note is public before its draft goes, so the list can't miss one
    let mut listed = draft_notes(&http, project, number).await?;
    let (found, asked) = threads::load_with_verdict(&http, project, number, &refs).await?;
    if found.me.is_none() {
        return Err(lacks("User: Read").into());
    }
    let me = found.me;
    // every note of GitLab counts in one row of ids
    let newest = highest(&found, &Anchor::General);
    let mut uploads = store::load_uploads(path);
    let mut browser = browser.to_vec();
    if let Some(claimed) = claim(&mut uploads, &listed, path)? {
        browser.retain(|draft| draft.draft_note_id != claimed);
    }

    match end_mark(&http, &notes, &mut uploads, &mut listed, &found, path).await? {
        Ended::Arriving(seconds) => return Ok((still_arriving(&http, seconds), Some(Ok(found)))),
        Ended::Over(lost) if !lost.is_empty() => {
            return Ok((Outcome::Missing(lost.len(), lost.into()), Some(Ok(found))));
        }
        Ended::Over(_) => {}
    }
    if !commented && verdict == Verdict::Approve {
        let outcome = give(&http, call, verdict, me, commented).await;
        return Ok((outcome, Some(Ok(found))));
    }

    // before the first draft note, which turns `requested_changes` into `review_started`
    let state = match verdict {
        Verdict::RequestChanges => Some("requested_changes"),
        Verdict::Comment if version >= STATE_SINCE => {
            if !asked {
                Some("reviewed")
            } else if reviewer_state(&http, project, number, me).await? == "requested_changes" {
                Some("requested_changes")
            } else {
                // `reviewed` could lift your block on the merge, and you may have withdrawn it
                None
            }
        }
        Verdict::Comment | Verdict::Approve => None,
    };

    let own: Vec<Draft> = drafts.iter().map(|carried| carried.draft.clone()).collect();
    let mut taken = Vec::new();
    if arrivals(Forge::GitLab, &own, &found, &mut taken)
        .iter()
        .any(Option::is_some)
    {
        return Ok((Outcome::Changed, None));
    }
    let as_shown = |draft: &BrowserDraft| {
        listed
            .iter()
            .any(|entry| entry.draft_note_id == draft.draft_note_id && *entry.note == *draft.body)
    };
    if !browser.iter().all(as_shown) {
        return Ok((Outcome::Changed, None));
    }
    uploads
        .ids
        .retain(|&draft_note_id| holds(&listed, draft_note_id));
    uploads
        .said
        .retain(|&draft_note_id, _| holds(&listed, draft_note_id));

    let mut comments = Vec::with_capacity(drafts.len());
    for carried in drafts {
        comments.push(draft_note(git, call, carried).await?);
    }
    let mut held = take_over(&comments, &listed, &uploads.ids);
    // an equal draft from the browser goes in place of an upload, and stays the browser's
    browser.retain(|draft| !held.contains(&Some(draft.draft_note_id)));

    let left_over: Vec<u64> = uploads
        .ids
        .iter()
        .copied()
        .filter(|id| !held.contains(&Some(*id)))
        .collect();
    for draft_note_id in left_over {
        remove(
            &http,
            &notes,
            &mut uploads,
            &mut listed,
            draft_note_id,
            path,
        )
        .await?;
    }

    if twins(drafts, &held, &listed) {
        let text = "You have two draft replies in one thread, and GitLab takes only one: \
                    delete one of them";
        return Ok((Outcome::Unknown(text.into()), None));
    }

    let not_found = missing_mr(call.from.account.forge, project, number);
    for ((carried, mut comment), held) in drafts.iter().zip(comments).zip(&mut held) {
        if held.is_some() {
            continue;
        }
        let after = listed
            .iter()
            .map(|entry| entry.draft_note_id)
            .chain(uploads.ids.iter().copied())
            .max()
            .unwrap_or(0);
        let said = comment["note"].as_str().unwrap_or_default().to_owned();
        *held = Some(loop {
            let note = said.clone();
            let head = comment["position"]["head_sha"].as_str();
            let outdated = head.is_some_and(|head| *head != *refs.head_sha);
            uploads.sending = Some(Sending {
                after,
                note,
                moved_to: outdated.then(|| refs.head_sha.to_string()),
                comment: comment.clone(),
            });
            store::save_uploads(path, &uploads)?;
            let sent = http
                .send(
                    Method::POST,
                    &notes,
                    Some(&comment),
                    "Merge Request: Update",
                    &not_found,
                )
                .await;
            let answer = match sent {
                Sent::Done(Some(draft_note_id)) => Ok(draft_note_id),
                Sent::Refused(text) => Err((false, text)),
                Sent::Invalid(text) => Err((true, text)),
                // the draft note may be there: `sending` stays, and the next look claims it
                Sent::Done(None) => return Err(text(not_gitlab(&host(http.url()))).into()),
                Sent::Unknown(text) | Sent::Failed(text) => return Err(text.into()),
            };
            if let Ok(draft_note_id) = answer {
                uploads.add(draft_note_id, said.clone());
            }
            uploads.sending = None;
            store::save_uploads(path, &uploads)?;
            match answer {
                Ok(draft_note_id) => break draft_note_id,
                // who may not resolve a thread may still reply to it
                Err((true, _)) if comment["resolve_discussion"] == true => {
                    comment["resolve_discussion"] = false.into();
                }
                Err((invalid, text)) => {
                    let name = invalid.then(|| cut(&name_of(&carried.draft)));
                    return Err(Stop { text, name });
                }
            }
        });
    }

    let ids: Vec<u64> = held
        .iter()
        .flatten()
        .copied()
        .chain(browser.iter().map(|draft| draft.draft_note_id))
        .collect();
    let mut body = json!({});
    if let Some(state) = state {
        body["reviewer_state"] = state.into();
    }
    // only a server that ignores `ids` needs another look right before the publish
    let found = if version < IDS_SINCE {
        draft_notes(&http, project, number).await?
    } else {
        listed
    };
    if version < IDS_SINCE && unseen(&found, &ids) {
        return Ok((Outcome::Changed, None));
    }

    let mark = Publishing {
        drafts: held
            .iter()
            .flatten()
            .copied()
            .zip(drafts.iter().cloned())
            .collect(),
        browser,
        newest,
        since: now(),
        arrived: newest,
        review: None,
    };
    let published = mark.clone();
    // without a draft there is nothing whose arrival could be waited for
    if commented {
        uploads.publishing = Some(mark);
        store::save_uploads(path, &uploads)?;
    }
    if version >= IDS_SINCE {
        body["ids"] = ids.into();
    }
    let body = (body != json!({})).then_some(body);
    let sent = http
        .send(
            Method::POST,
            &format!("{notes}/bulk_publish"),
            body.as_ref(),
            "Merge Request: Update",
            &not_found,
        )
        .await;
    // quitting waits for the publish, and for an approval that is still to come
    let _approving = (verdict == Verdict::Approve).then_some(answered);
    // finished: GitLab is no longer at work on it
    let (finished, failure) = match sent {
        Sent::Done(_) => (true, None),
        Sent::Failed(text) => (true, Some(text)),
        Sent::Unknown(text) => (false, Some(text)),
        Sent::Refused(text) | Sent::Invalid(text) => {
            uploads.publishing = None;
            // a mark that stays only delays the next press: the publish's reason matters more
            store::save_uploads(path, &uploads).ok();
            return Err(text.into());
        }
    };

    // nothing can be missing, and the reviewers tell whether the verdict was taken
    if !commented {
        let list = threads::load(&http, project, number, &refs).await;
        let outcome = give(&http, call, verdict, me, commented).await;
        return Ok((outcome, Some(list)));
    }

    let left = draft_notes(&http, project, number).await;
    let list = threads::load(&http, project, number, &refs).await;
    let may_have = |text: &str| {
        Outcome::Unknown(format!(
            "{text}. Your comments may have arrived: check !{number} before you submit again"
        ))
    };
    let (mut left, list) = match (left, list) {
        (Ok(left), Ok(list)) => (left, list),
        (Err(text), list) => return Ok((may_have(&text), Some(list))),
        (Ok(_), Err(text)) => return Ok((may_have(&text), Some(Err(text)))),
    };

    let (own, others) = notes_there(&published, &left, &list);
    let noted: Vec<(u64, bool)> = marked(&published)
        .zip(own.iter().chain(&others).copied())
        .collect();
    let ended = finished
        || !noted.iter().any(|&(id, _)| holds(&left, id))
        || noted.iter().all(|&(_, note)| note);
    if !ended {
        uploads.publishing = arriving(&published, &left, &list, now());
        store::save_uploads(path, &uploads).ok();
        let text = format!(
            "{}. Some comments may still be arriving: check !{number} before you submit again",
            failure.unwrap_or_default()
        );
        return Ok((Outcome::Unknown(text), Some(Ok(list))));
    }

    let mut kept = Vec::new();
    // after a 204 GitLab has removed what it posted
    if failure.is_some() {
        for &(draft_note_id, note) in &noted {
            if note && unchanged(&published, &left, draft_note_id) {
                match delete(&http, &notes, draft_note_id).await {
                    Ok(()) => left.retain(|entry| entry.draft_note_id != draft_note_id),
                    Err(_) => kept.push(draft_note_id),
                }
            }
        }
    }
    let lost = lost(&published, &others, &left);
    let missing = own.iter().filter(|&&note| !note).count()
        + published
            .browser
            .iter()
            .zip(&others)
            .filter(|&(draft, &note)| {
                !note && (holds(&left, draft.draft_note_id) || !commands_only(&draft.body))
            })
            .count();

    uploads
        .ids
        .retain(|&draft_note_id| holds(&left, draft_note_id));
    uploads
        .said
        .retain(|&draft_note_id, _| holds(&left, draft_note_id));
    for entry in &left {
        let draft_note_id = entry.draft_note_id;
        if kept.contains(&draft_note_id) && !uploads.ids.contains(&draft_note_id) {
            uploads.add(draft_note_id, entry.note.clone());
        }
    }
    uploads.publishing = None;
    store::save_uploads(path, &uploads).ok();

    let outcome = if !lost.is_empty() {
        Outcome::Missing(missing, lost.into())
    } else if missing == 0 {
        give(&http, call, verdict, me, commented).await
    } else {
        match failure.filter(|_| finished) {
            Some(text) => {
                Outcome::Unknown(format!("{text}. The comments still listed weren't posted"))
            }
            None => Outcome::Missing(missing, Arc::default()),
        }
    };
    Ok((outcome, Some(Ok(list))))
}

// the comments are out, or there were none: the verdict is what is left
async fn give(
    http: &Http,
    call: &PostCall,
    verdict: Verdict,
    me: Option<u64>,
    commented: bool,
) -> Outcome {
    let number = call.number;
    let text = match verdict {
        Verdict::Comment => return Outcome::Done(None),
        Verdict::Approve => {
            let Err(text) = approve(http, call).await else {
                return Outcome::Done(None);
            };
            let text = format!("!{number} wasn't approved: {text}");
            if commented {
                format!("Your comments are posted, but {text}")
            } else {
                text
            }
        }
        // GitLab answers 204 even when it couldn't set the state
        Verdict::RequestChanges => {
            let state = reviewer_state(http, &call.from.project, number, me).await;
            match (state, commented) {
                (Ok(state), _) if state == "requested_changes" => return Outcome::Done(None),
                (Ok(_), true) => "Your comments are posted, but changes weren't requested".into(),
                (Ok(_), false) => "Changes weren't requested".into(),
                (Err(text), _) => {
                    format!("{text}. Changes may have been requested: check !{number}")
                }
            }
        }
    };
    if commented {
        Outcome::Partly(text)
    } else {
        Outcome::Refused(text)
    }
}

async fn approve(http: &Http, call: &PostCall) -> Result<(), String> {
    let mr = mr_path(&call.from.project, call.number);
    let body = json!({ "sha": call.diff_refs.head_sha });
    let sent = http
        .send(
            Method::POST,
            &format!("{mr}/approve"),
            Some(&body),
            "Merge Request: Approve",
            &missing_mr(call.from.account.forge, &call.from.project, call.number),
        )
        .await;
    let failure = match sent {
        Sent::Done(_) => return Ok(()),
        Sent::Refused(text) | Sent::Unknown(text) | Sent::Failed(text) | Sent::Invalid(text) => {
            text
        }
    };
    // the answer can be lost, and GitLab refuses a second approval
    match http.get(&format!("{mr}/approvals")).await {
        Ok(Answer::Found(approvals)) if approvals["user_has_approved"] == true => Ok(()),
        _ => Err(failure),
    }
}

// your state as a reviewer, empty if you aren't one
async fn reviewer_state(
    http: &Http,
    project: &str,
    number: u64,
    me: Option<u64>,
) -> Result<String, String> {
    let path = format!("{}/reviewers", mr_path(project, number));
    let answer = http.get_all(&path).await.map_err(text)?;
    let reviewers = mr_answer(answer, project, number)?;
    let yours = reviewers
        .as_array()
        .into_iter()
        .flatten()
        .find(|reviewer| reviewer["user"]["id"].as_u64() == me);
    let state = yours.and_then(|reviewer| reviewer["state"].as_str());
    Ok(state.unwrap_or_default().to_owned())
}

// GitLab counts your role, "authors can't approve" and "already approved" into `user_can_approve`
fn offered(
    mr: &Value,
    approvals: Option<Value>,
    version: [u16; 3],
    me: Option<u64>,
) -> Arc<[Verdict]> {
    let mut offered = vec![Verdict::Comment];
    if let Some(approvals) = approvals.filter(|_| mr["state"] == "opened") {
        let can_approve = approvals["user_can_approve"] == true;
        if can_approve {
            offered.push(Verdict::Approve);
        }
        // an author can't be a reviewer
        if version >= STATE_SINCE
            && mr["author"]["id"].as_u64() != me
            && (can_approve || approvals["user_has_approved"] == true)
        {
            offered.push(Verdict::RequestChanges);
        }
    }
    offered.into()
}

// what the last submit left behind, before a comment can be posted beside it
async fn leftovers(
    http: &Http,
    call: &PostCall,
    draft: &Draft,
    uploads: &mut Uploads,
    path: &Path,
) -> Result<Option<Reply>, String> {
    let project = &*call.from.project;
    let notes = notes_path(project, call.number);
    let mut listed = draft_notes(http, project, call.number).await?;
    let list = threads::load(http, project, call.number, &call.diff_refs).await?;
    if list.me.is_none() {
        return Err(lacks("User: Read"));
    }
    claim(uploads, &listed, path)?;
    match end_mark(http, &notes, uploads, &mut listed, &list, path).await? {
        Ended::Arriving(seconds) => {
            return Ok(Some((still_arriving(http, seconds), Some(Ok(list)))));
        }
        Ended::Over(lost) if !lost.is_empty() => {
            let outcome = Outcome::Missing(lost.len(), lost.into());
            return Ok(Some((outcome, Some(Ok(list)))));
        }
        Ended::Over(_) => {}
    }

    let notes_of_it = arrivals(
        Forge::GitLab,
        slice::from_ref(draft),
        &list,
        &mut Vec::new(),
    );
    if notes_of_it.iter().any(Option::is_some) {
        let text = format!("This comment is already on {}", host(http.url()));
        return Ok(Some((Outcome::Unknown(text), Some(Ok(list)))));
    }
    // else it would be published a second time later
    let stale: Vec<u64> = listed
        .iter()
        .filter(|entry| uploads.ids.contains(&entry.draft_note_id) && copies(draft, entry))
        .map(|entry| entry.draft_note_id)
        .collect();
    for draft_note_id in stale {
        remove(http, &notes, uploads, &mut listed, draft_note_id, path).await?;
    }
    Ok(None)
}

fn mr_path(project: &str, number: u64) -> String {
    let project = project.replace('/', "%2F");
    format!("/projects/{project}/merge_requests/{number}")
}

fn notes_path(project: &str, number: u64) -> String {
    format!("{}/draft_notes", mr_path(project, number))
}

async fn version(http: &Http) -> Result<[u16; 3], String> {
    let server = host(http.url());
    let metadata = http
        .get("/metadata")
        .await
        .map_err(text)?
        .known(&server)
        .map_err(text)?
        .ok_or_else(|| lacks("Metadata: Read"))?;
    metadata["version"]
        .as_str()
        .and_then(parse_version)
        .ok_or_else(|| text(not_gitlab(&server)))
}

async fn draft_notes(http: &Http, project: &str, number: u64) -> Result<Vec<DraftNote>, String> {
    let path = notes_path(project, number);
    let answer = http.get_all(&path).await.map_err(text)?;
    mr_answer(answer, project, number)?
        .as_array()
        .into_iter()
        .flatten()
        .map(|entry| {
            Some(DraftNote {
                draft_note_id: entry["id"].as_u64()?,
                note: entry["note"].as_str()?.to_owned(),
                thread_id: entry["discussion_id"].as_str().map(str::to_owned),
                position: entry["position"].clone(),
                resolve: entry["resolve_discussion"] == true,
            })
        })
        .collect::<Option<_>>()
        .ok_or_else(|| text(not_gitlab(&host(http.url()))))
}

async fn delete(http: &Http, notes: &str, draft_note_id: u64) -> Result<(), String> {
    let path = format!("{notes}/{draft_note_id}");
    // `send` answers a 404 with this text, and every other failure with one of its own
    let gone = "";
    let sent = http
        .send(Method::DELETE, &path, None, "Merge Request: Update", gone)
        .await;
    match sent {
        Sent::Done(_) => Ok(()),
        Sent::Refused(text) if text == gone => Ok(()),
        Sent::Refused(text) | Sent::Unknown(text) | Sent::Failed(text) | Sent::Invalid(text) => {
            Err(text)
        }
    }
}

async fn remove(
    http: &Http,
    notes: &str,
    uploads: &mut Uploads,
    listed: &mut Vec<DraftNote>,
    draft_note_id: u64,
    path: &Path,
) -> Result<(), String> {
    delete(http, notes, draft_note_id).await?;
    listed.retain(|entry| entry.draft_note_id != draft_note_id);
    uploads.ids.retain(|&other| other != draft_note_id);
    uploads.said.remove(&draft_note_id);
    store::save_uploads(path, uploads)
}

// the draft note of an upload whose answer was lost
fn claim(uploads: &mut Uploads, listed: &[DraftNote], path: &Path) -> Result<Option<u64>, String> {
    uploads.let_go(
        listed
            .iter()
            .map(|entry| (entry.draft_note_id, &*entry.note)),
    );
    // looked for once: what comes up later is taken for the browser's, and stays
    let Some(sending) = uploads.sending.take() else {
        return Ok(None);
    };
    let claimed = listed.iter().find(|entry| {
        entry.draft_note_id > sending.after
            && !uploads.ids.contains(&entry.draft_note_id)
            && is_upload(entry, &sending)
    });
    let claimed = claimed.map(|entry| entry.draft_note_id);
    if let Some(draft_note_id) = claimed {
        uploads.add(draft_note_id, sending.note);
    }
    store::save_uploads(path, uploads)?;
    Ok(claimed)
}

// the mark of the last submit: drops it once GitLab is done, with what that leaves to do
async fn end_mark(
    http: &Http,
    notes: &str,
    uploads: &mut Uploads,
    listed: &mut Vec<DraftNote>,
    list: &ThreadList,
    path: &Path,
) -> Result<Ended, String> {
    let Some(mark) = uploads.publishing.clone() else {
        return Ok(Ended::Over(Vec::new()));
    };
    let now = now();
    if let Some(waiting) = arriving(&mark, listed, list, now) {
        let seconds = ARRIVING_SECS - (now - waiting.since);
        if waiting != mark {
            uploads.publishing = Some(waiting);
            store::save_uploads(path, uploads)?;
        }
        return Ok(Ended::Arriving(seconds));
    }

    let (_, others) = notes_there(&mark, listed, list);
    let lost = lost(&mark, &others, listed);
    for (draft, note) in mark.browser.iter().zip(others) {
        if note && unchanged(&mark, listed, draft.draft_note_id) {
            remove(http, notes, uploads, listed, draft.draft_note_id, path).await?;
        }
    }
    uploads.publishing = None;
    store::save_uploads(path, uploads)?;
    Ok(Ended::Over(lost))
}

// None: GitLab is done with the publish, or has given up
fn arriving(
    mark: &Publishing,
    listed: &[DraftNote],
    list: &ThreadList,
    now: u64,
) -> Option<Publishing> {
    // GitLab deletes the drafts at the very end
    if !marked(mark).any(|draft_note_id| holds(listed, draft_note_id)) {
        return None;
    }
    let arrived = list
        .threads
        .iter()
        .flat_map(|thread| &thread.notes)
        .filter(|note| Some(note.author_id) == list.me)
        .map(|note| note.note_id)
        .max()
        .unwrap_or(0);
    let mut mark = mark.clone();
    // a `since` ahead of now: the clock was ahead when it was written
    if arrived > mark.arrived || mark.since > now {
        mark.arrived = mark.arrived.max(arrived);
        mark.since = now;
    }
    if now - mark.since >= ARRIVING_SECS {
        return None;
    }
    Some(mark)
}

// which of the mark's drafts, and which of its browser drafts, have their note
fn notes_there(
    mark: &Publishing,
    listed: &[DraftNote],
    list: &ThreadList,
) -> (Vec<bool>, Vec<bool>) {
    let mut taken = Vec::new();
    let mut own = vec![false; mark.drafts.len()];
    // those gone from GitLab's drafts choose first: it has published them
    for there in [false, true] {
        let (places, drafts): (Vec<usize>, Vec<Draft>) = mark
            .drafts
            .iter()
            .enumerate()
            .filter(|(_, (draft_note_id, _))| holds(listed, *draft_note_id) == there)
            .map(|(place, (_, carried))| {
                let draft = Draft {
                    sent: Some(mark.newest),
                    ..carried.draft.clone()
                };
                (place, draft)
            })
            .unzip();
        for (place, note_id) in
            places
                .into_iter()
                .zip(arrivals(Forge::GitLab, &drafts, list, &mut taken))
        {
            own[place] = note_id.is_some();
        }
    }

    // by text alone: the place of a browser draft was never compared with anything
    let mut others = vec![false; mark.browser.len()];
    for there in [false, true] {
        for (draft, other) in mark.browser.iter().zip(&mut others) {
            if holds(listed, draft.draft_note_id) != there {
                continue;
            }
            let said = comparable(Forge::GitLab, &draft.body);
            let note = list
                .threads
                .iter()
                .flat_map(|thread| &thread.notes)
                .filter(|note| Some(note.author_id) == list.me)
                .filter(|note| note.note_id > mark.newest && !taken.contains(&note.note_id))
                .find(|note| comparable(Forge::GitLab, &note.body) == said);
            if let Some(note) = note {
                taken.push(note.note_id);
                *other = true;
            }
        }
    }
    (own, others)
}

// browser drafts that GitLab no longer has and never posted
fn lost(mark: &Publishing, others: &[bool], listed: &[DraftNote]) -> Vec<BrowserDraft> {
    mark.browser
        .iter()
        .zip(others)
        .filter(|&(draft, &note)| {
            !note && !holds(listed, draft.draft_note_id) && !commands_only(&draft.body)
        })
        .map(|(draft, _)| draft.clone())
        .collect()
}

// GitLab runs a draft of command lines alone, and then there is no note to find
fn commands_only(body: &str) -> bool {
    body.lines().all(|line| {
        line.trim().is_empty()
            || line
                .strip_prefix('/')
                .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_alphabetic()))
    })
}

fn marked(mark: &Publishing) -> impl Iterator<Item = u64> + '_ {
    let own = mark.drafts.iter().map(|&(draft_note_id, _)| draft_note_id);
    own.chain(mark.browser.iter().map(|draft| draft.draft_note_id))
}

async fn draft_note(git: &Git, call: &PostCall, carried: &ReviewDraft) -> Result<Value, String> {
    let ReviewDraft {
        draft,
        old_path,
        resolved,
        reply_to: _,
    } = carried;
    let resolved = *resolved;
    // an outdated draft goes to its own version
    let refs = draft.at.as_ref().unwrap_or(&call.diff_refs);
    let mut comment =
        post::comment(git, &call.repo, refs, draft, old_path.as_deref(), "note").await?;
    if let Anchor::Reply { thread_id } = &draft.anchor {
        comment["in_reply_to_discussion_id"] = thread_id.to_string().into();
        comment["resolve_discussion"] = resolved.into();
    }
    Ok(comment)
}

fn take_over(comments: &[Value], listed: &[DraftNote], ids: &[u64]) -> Vec<Option<u64>> {
    let mut held: Vec<Option<u64>> = Vec::with_capacity(comments.len());
    for comment in comments {
        let free: Vec<u64> = listed
            .iter()
            .filter(|entry| is_draft_of(entry, comment))
            .map(|entry| entry.draft_note_id)
            .filter(|&draft_note_id| !held.contains(&Some(draft_note_id)))
            .collect();
        // rever's own first: else a twin from the browser is taken and rever's deleted
        let own = free
            .iter()
            .find(|draft_note_id| ids.contains(draft_note_id));
        held.push(own.or_else(|| free.first()).copied());
    }
    held
}

fn is_draft_of(entry: &DraftNote, comment: &Value) -> bool {
    trimmed(&entry.note) == trimmed(comment["note"].as_str().unwrap_or_default())
        && entry.thread_id.as_deref() == comment["in_reply_to_discussion_id"].as_str()
        && entry.resolve == (comment["resolve_discussion"] == true)
        && [
            "base_sha",
            "start_sha",
            "head_sha",
            "new_path",
            "old_line",
            "new_line",
        ]
        .iter()
        .all(|key| entry.position[key] == comment["position"][key])
        // a position ends on its line, and only the range says where it starts
        && ["old_line", "new_line"].iter().all(|key| {
            let start = |position: &Value| position["line_range"]["start"][key].clone();
            start(&entry.position) == start(&comment["position"])
        })
}

// GitLab moves an outdated one to another line of the newest version
fn is_upload(entry: &DraftNote, sending: &Sending) -> bool {
    let sent = &sending.comment;
    let moved = sending.moved_to.as_deref();
    is_draft_of(entry, sent)
        || (moved.is_some_and(|head| entry.position["head_sha"] == *head)
            && entry.position["new_path"] == sent["position"]["new_path"]
            && entry.thread_id.as_deref() == sent["in_reply_to_discussion_id"].as_str()
            && sent["note"].as_str().map(trimmed) == Some(trimmed(&entry.note)))
}

// the text of this draft as sent, in its thread; GitLab may have traced it to another place
fn copies(draft: &Draft, entry: &DraftNote) -> bool {
    let thread_id = match &draft.anchor {
        Anchor::Reply { thread_id } => Some(&**thread_id),
        _ => None,
    };
    entry.thread_id.as_deref() == thread_id
        && trimmed(&entry.note) == trimmed(&outgoing(Forge::GitLab, draft))
}

pub(crate) fn trimmed(text: &str) -> String {
    text.replace('\r', "").trim_end().to_owned()
}

// GitLab takes one draft reply per thread
fn twins(drafts: &[ReviewDraft], held: &[Option<u64>], listed: &[DraftNote]) -> bool {
    let mut replied = Vec::new();
    drafts.iter().zip(held).any(|(carried, held)| {
        let Anchor::Reply { thread_id } = &carried.draft.anchor else {
            return false;
        };
        let second = replied.contains(&thread_id);
        replied.push(thread_id);
        second
            || listed.iter().any(|entry| {
                entry.thread_id.as_deref() == Some(&**thread_id)
                    && Some(entry.draft_note_id) != *held
            })
    })
}

fn browser_draft(entry: DraftNote) -> BrowserDraft {
    let position = &entry.position;
    let sha = |key: &str| {
        position[key]
            .as_str()
            .filter(|sha| is_sha(sha))
            .map(Arc::<str>::from)
    };
    let at = match (sha("base_sha"), sha("start_sha"), sha("head_sha")) {
        (Some(base_sha), Some(start_sha), Some(head_sha)) => Some(DiffRefs {
            base_sha,
            start_sha,
            head_sha,
        }),
        _ => None,
    };
    let path = position["new_path"]
        .as_str()
        .or_else(|| position["old_path"].as_str());
    // a thread id goes into a request path once this draft is posted
    let anchor = match (entry.thread_id.filter(|id| is_sha(id)), path) {
        (Some(thread_id), _) => Anchor::Reply {
            thread_id: thread_id.into(),
        },
        (None, Some(path)) => threads::anchor(position, path.into()),
        (None, None) => Anchor::General,
    };
    BrowserDraft {
        draft_note_id: entry.draft_note_id,
        anchor,
        body: entry.note.into(),
        at,
    }
}

fn holds(listed: &[DraftNote], draft_note_id: u64) -> bool {
    listed
        .iter()
        .any(|entry| entry.draft_note_id == draft_note_id)
}

// still what was published, so deleting it loses nothing
fn unchanged(mark: &Publishing, listed: &[DraftNote], draft_note_id: u64) -> bool {
    let own = mark
        .drafts
        .iter()
        .find(|(other, _)| *other == draft_note_id)
        .map(|(_, carried)| outgoing(Forge::GitLab, &carried.draft));
    let said = own.or_else(|| {
        let mut browser = mark.browser.iter();
        browser
            .find(|draft| draft.draft_note_id == draft_note_id)
            .map(|draft| draft.body.to_string())
    });
    said.is_some_and(|said| {
        listed.iter().any(|entry| {
            entry.draft_note_id == draft_note_id && trimmed(&entry.note) == trimmed(&said)
        })
    })
}

fn unseen(found: &[DraftNote], ids: &[u64]) -> bool {
    found
        .iter()
        .any(|entry| !ids.contains(&entry.draft_note_id))
}

fn still_arriving(http: &Http, seconds: u64) -> Outcome {
    Outcome::Unknown(format!(
        "Your last submit may still be arriving on {}: try again in {seconds} s",
        host(http.url())
    ))
}

pub(crate) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
