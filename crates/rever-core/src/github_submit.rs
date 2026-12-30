use std::{path::Path, slice, sync::Arc, time::Duration};

use rever_model::{
    Anchor, BrowserDraft, Draft, Forge, ForgeProject, ForgeReply, LineRef, LineSide, Outcome,
    PostCall, ReviewDraft, SavedReview, ThreadList, Verdict, arrivals, name_of, outgoing,
};
use serde_json::{Value, json};
use tokio::{sync::oneshot, time::sleep};

use crate::{
    forge::{Http, PAGE_LIMIT, cut, host, unlike},
    github,
    mr::{Current, connect, missing_mr, read_mr, text},
    post::LOST_PAUSE,
    store::{self, Publishing, Sending, Uploads},
    submit::{Carried, Reply, Stop, now, trimmed},
    threads,
    tokens::Tokens,
};

// GitHub limits how fast content can be created
const MANY: usize = 20;
const MANY_PAUSE: Duration = Duration::from_secs(1);

// your pending review and what a submit needs to know about the pull request
struct Pending {
    pull_id: String,
    head_sha: String,
    // open, and not your own
    may_judge: bool,
    // None: you have no pending review
    review_id: Option<String>,
    // rever's own has no text before it is submitted
    texted: bool,
    comments: Vec<Comment>,
}

struct Comment {
    node_id: String,
    comment_id: u64,
    body: String,
    path: String,
    start_line: Option<u64>,
    line: Option<u32>,
    reply: bool,
    reply_to: Option<u64>,
}

pub(crate) async fn elsewhere(
    from: &ForgeProject,
    number: u64,
    saved: impl FnOnce() -> SavedReview,
    path: &Path,
    tokens: Tokens,
) -> Result<ForgeReply, String> {
    let (_, http) = connect(from, tokens).await?;
    let mut found = pending(&http, &from.project, number).await?;
    let mut uploads = store::load_uploads(path);
    let settled = settled(&http, &mut uploads, path).await?;
    // now: the comments may have come meanwhile and settled the drafts. And from the file: a save
    // that failed leaves posted drafts in it, and only the mark tells
    let saved = saved();
    if let Some(problem) = saved.problem {
        return Err(problem);
    }
    let posted = match settled {
        // the mark stays: this answer may be dropped, and only the mark can tell it again
        Some(posted) if saved.drafts.iter().any(|draft| among(&posted, draft)) => posted,
        Some(_) => {
            forget(&mut uploads, path)?;
            Vec::new()
        }
        None => {
            discard(&http, &mut found, &mut uploads, path).await?;
            Vec::new()
        }
    };

    let browser = found
        .comments
        .iter()
        .filter(|comment| !uploads.ids.contains(&comment.comment_id))
        .map(browser_draft)
        .collect();
    let verdicts: &[Verdict] = if found.may_judge {
        &[Verdict::Comment, Verdict::Approve, Verdict::RequestChanges]
    } else {
        &[Verdict::Comment]
    };
    Ok(ForgeReply::DraftNotes {
        browser,
        lost: Arc::default(),
        verdicts: verdicts.into(),
        posted: posted.into(),
    })
}

// the order of the writes and requests is what keeps a comment from being posted twice or lost
pub(crate) async fn publish(
    call: &PostCall,
    carried: Carried<'_>,
    tokens: Tokens,
    path: &Path,
    answered: oneshot::Sender<()>,
) -> Result<Reply, Stop> {
    let Carried {
        drafts,
        browser,
        verdict,
    } = carried;
    let (project, number) = (&*call.from.project, call.number);
    let Current {
        http, diff_refs, ..
    } = read_mr(&call.from, number, tokens).await?;
    if diff_refs != call.diff_refs {
        return Ok((Outcome::Moved, None));
    }

    let mut found = pending(&http, project, number).await?;
    let mut uploads = store::load_uploads(path);
    if uploads != Uploads::default()
        && let Some(end) = earlier(&http, call, drafts, &mut found, &mut uploads, path).await?
    {
        return Ok(end);
    }
    if !holds_only(&found.comments, browser, &[], &Uploads::default()) {
        return Ok((Outcome::Changed, None));
    }
    if verdict == Verdict::RequestChanges && drafts.is_empty() && browser.is_empty() {
        let text = "Requesting changes needs a comment or a summary";
        return Err(text.to_owned().into());
    }

    let review_id = match found.review_id.take() {
        Some(review_id) => review_id,
        None => {
            // before the request: after a lost answer rever must know that the review is its own
            uploads.opened = true;
            store::save_uploads(path, &uploads)?;
            open(&http, &found.pull_id, &call.diff_refs.head_sha).await?
        }
    };
    let sent = fill(
        &http,
        &review_id,
        drafts,
        &found.comments,
        &mut uploads,
        path,
    )
    .await?;

    // GitHub puts a comment on the newest head whatever the review's commit is, and what you
    // write in the browser meanwhile would go out unseen
    let latest = pending(&http, project, number).await?;
    if latest.head_sha != *call.diff_refs.head_sha {
        return Ok((Outcome::Moved, None));
    }
    let added: Vec<u64> = sent
        .iter()
        .map(|&(comment_id, _)| comment_id)
        .filter(|&comment_id| comment_id != 0)
        .collect();
    if !holds_only(&latest.comments, browser, &added, &uploads) {
        return Ok((Outcome::Changed, None));
    }

    let mark = Publishing {
        drafts: sent,
        browser: Vec::new(),
        newest: 0,
        since: now(),
        arrived: 0,
        review: Some(review_id.clone()),
    };
    uploads.publishing = Some(mark.clone());
    store::save_uploads(path, &uploads)?;
    submit(&http, call, &mark, &review_id, verdict, answered).await
}

// Err: the comment isn't sent
pub(crate) async fn before_comment(
    http: &Http,
    call: &PostCall,
    draft: &Draft,
    drafts: &[Draft],
    uploads: Uploads,
    path: &Path,
) -> Result<(), Reply> {
    match leftovers(http, call, draft, drafts, uploads, path).await {
        Ok(None) => Ok(()),
        // as if it had just been posted: the draft goes, and the comment shows
        Ok(Some(list)) => Err((Outcome::Done(None), Some(Ok(list)))),
        Err(text) => Err((Outcome::Refused(text), None)),
    }
}

// Some: the draft is public already, and in this list
async fn leftovers(
    http: &Http,
    call: &PostCall,
    draft: &Draft,
    drafts: &[Draft],
    mut uploads: Uploads,
    path: &Path,
) -> Result<Option<ThreadList>, String> {
    let project = &*call.from.project;
    let posted = settled(http, &mut uploads, path).await?;
    let list = threads::load(http, project, call.number, &call.diff_refs).await?;
    if posted.as_deref().is_some_and(|posted| among(posted, draft))
        || arrived(&list, slice::from_ref(draft))
    {
        return Ok(Some(list));
    }
    match posted {
        None => {
            let mut found = pending(http, project, call.number).await?;
            discard(http, &mut found, &mut uploads, path).await?;
        }
        // the mark stays while it names another draft
        Some(posted)
            if drafts
                .iter()
                .any(|other| other.draft_id != draft.draft_id && among(&posted, other)) => {}
        // else it would take this draft for a posted one on the next try
        Some(_) => forget(&mut uploads, path)?,
    }
    Ok(None)
}

// something of an earlier submit may be public; Some: this one ends here
async fn earlier(
    http: &Http,
    call: &PostCall,
    drafts: &[ReviewDraft],
    found: &mut Pending,
    uploads: &mut Uploads,
    path: &Path,
) -> Result<Option<Reply>, String> {
    let posted = settled(http, uploads, path).await?;
    let drafts: Vec<Draft> = drafts.iter().map(|carried| carried.draft.clone()).collect();
    if let Some(posted) = &posted
        && drafts.iter().any(|draft| among(posted, draft))
    {
        let text = format!(
            "Your last review did arrive on {}: check the list, then submit again",
            host(http.url())
        );
        return Ok(Some((Outcome::Unknown(text), None)));
    }

    // what rever added can have been submitted in the browser
    let list = threads::load(http, &call.from.project, call.number, &call.diff_refs).await?;
    if arrived(&list, &drafts) {
        return Ok(Some((Outcome::Changed, Some(Ok(list)))));
    }
    if posted.is_some() {
        // nothing of a submitted review is left to delete
        forget(uploads, path)?;
    } else {
        discard(http, found, uploads, path).await?;
    }
    Ok(None)
}

async fn pending(http: &Http, project: &str, number: u64) -> Result<Pending, String> {
    let server = host(http.url());
    let strange = || text(unlike(Forge::GitHub, &server));
    let (owner, name) = project.split_once('/').unwrap_or_default();
    let query = "
        query($owner: String!, $name: String!, $number: Int!, $after: String) {
          repository(owner: $owner, name: $name) {
            pullRequest(number: $number) {
              id state viewerDidAuthor headRefOid
              reviews(states: [PENDING], first: 1) {
                nodes {
                  id body
                  comments(first: 100, after: $after) {
                    pageInfo { hasNextPage endCursor }
                    nodes { id fullDatabaseId body path startLine line
                            replyTo { fullDatabaseId } }
                  }
                }
              }
            }
          }
        }";

    let mut nodes = Vec::new();
    let mut after = Value::Null;
    let (mut review_id, mut texted) = (None, false);
    let mut requests = 0;
    let pull = loop {
        let variables = json!({ "owner": owner, "name": name, "number": number, "after": after });
        let (mut data, _) = http
            .graphql(query, variables, "Pull requests: Read")
            .await
            .map_err(text)?;
        requests += 1;
        let mut pull = data["repository"]["pullRequest"].take();
        if pull.is_null() {
            return Err(missing_mr(Forge::GitHub, project, number));
        }

        let mut more = false;
        let review = pull.pointer_mut("/reviews/nodes/0");
        if let Some(review) = review.filter(|review| !review.is_null()) {
            review_id = Some(review["id"].as_str().ok_or_else(strange)?.to_owned());
            texted = !review["body"]
                .as_str()
                .unwrap_or_default()
                .trim()
                .is_empty();
            let found = review.get_mut("comments");
            more = github::page(found, &mut nodes, &mut after).ok_or_else(strange)?;
        }
        if !more || requests >= PAGE_LIMIT {
            break pull;
        }
    };

    let field = |key: &str| pull[key].as_str().map(str::to_owned).ok_or_else(strange);
    Ok(Pending {
        pull_id: field("id")?,
        head_sha: field("headRefOid")?,
        may_judge: pull["state"] == "OPEN" && pull["viewerDidAuthor"] != true,
        review_id,
        texted,
        comments: nodes
            .iter()
            .map(read_comment)
            .collect::<Option<_>>()
            .ok_or_else(strange)?,
    })
}

// none is left out: a comment that you haven't seen must not go out
fn read_comment(node: &Value) -> Option<Comment> {
    Some(Comment {
        node_id: node["id"].as_str()?.to_owned(),
        comment_id: github::database_id(node)?,
        body: node["body"].as_str().unwrap_or_default().to_owned(),
        path: node["path"].as_str()?.to_owned(),
        start_line: node["startLine"].as_u64(),
        line: node["line"].as_u64().and_then(|line| line.try_into().ok()),
        reply: !node["replyTo"].is_null(),
        reply_to: github::database_id(&node["replyTo"]),
    })
}

// the anchor is only for the label of its row
fn browser_draft(comment: &Comment) -> BrowserDraft {
    let path: Arc<str> = comment.path.as_str().into();
    let anchor = match comment.line {
        _ if comment.reply => Anchor::Reply {
            thread_id: "".into(),
        },
        None => Anchor::File { path },
        Some(line) => {
            let at = LineRef {
                side: LineSide::New,
                line,
            };
            Anchor::Line {
                path,
                start: at,
                end: at,
            }
        }
    };
    BrowserDraft {
        draft_note_id: comment.comment_id,
        anchor,
        body: comment.body.as_str().into(),
        at: None,
    }
}

struct Sent {
    pending: bool,
    body: String,
    comment_ids: Vec<u64>,
}

// None: somebody deleted it
async fn state_of(http: &Http, review_id: &str) -> Result<Option<Sent>, String> {
    let strange = || text(unlike(Forge::GitHub, &host(http.url())));
    let query = "
        query($id: ID!, $after: String) {
          node(id: $id) {
            ... on PullRequestReview {
              state body
              comments(first: 100, after: $after) {
                pageInfo { hasNextPage endCursor }
                nodes { fullDatabaseId }
              }
            }
          }
        }";

    let mut nodes = Vec::new();
    let mut after = Value::Null;
    let mut requests = 0;
    loop {
        let variables = json!({ "id": review_id, "after": after });
        let (mut data, _) = http
            .graphql(query, variables, "Pull requests: Read")
            .await
            .map_err(text)?;
        requests += 1;
        let mut review = data["node"].take();
        if review.is_null() {
            return Ok(None);
        }
        let more =
            github::page(review.get_mut("comments"), &mut nodes, &mut after).ok_or_else(strange)?;
        if !more || requests >= PAGE_LIMIT {
            return Ok(Some(Sent {
                pending: review["state"].as_str().ok_or_else(strange)? == "PENDING",
                body: review["body"].as_str().unwrap_or_default().to_owned(),
                comment_ids: nodes.iter().filter_map(github::database_id).collect(),
            }));
        }
    }
}

// the mark of a submit whose answer didn't come or was a refusal; Some: its review was submitted,
// with what that posted
async fn settled(
    http: &Http,
    uploads: &mut Uploads,
    path: &Path,
) -> Result<Option<Vec<Draft>>, String> {
    let marked = uploads
        .publishing
        .as_ref()
        .and_then(|mark| Some((mark, mark.review.as_deref()?)));
    let Some((mark, review_id)) = marked else {
        return Ok(None);
    };
    match state_of(http, review_id).await? {
        Some(sent) if !sent.pending => Ok(Some(posted(mark, &sent))),
        Some(_) => Ok(None),
        None => {
            forget(uploads, path)?;
            Ok(None)
        }
    }
}

// one that was submitted in the browser doesn't have rever's general drafts in its text, nor the
// comments that you deleted there
fn posted(mark: &Publishing, sent: &Sent) -> Vec<Draft> {
    let whole = sent.body.replace('\r', "").trim() == summary(mark).trim();
    mark.drafts
        .iter()
        .filter(|(comment_id, carried)| match carried.draft.anchor {
            Anchor::General => whole,
            _ => sent.comment_ids.contains(comment_id),
        })
        .map(|(_, carried)| carried.draft.clone())
        .collect()
}

// the general drafts are the text of the review
fn summary(mark: &Publishing) -> String {
    let general: Vec<String> = mark
        .drafts
        .iter()
        .filter(|(_, carried)| carried.draft.anchor == Anchor::General)
        .map(|(_, carried)| outgoing(Forge::GitHub, &carried.draft))
        .collect();
    general.join("\n\n")
}

// a draft without a mark is newer than the submit, even if it says the same
fn among(posted: &[Draft], draft: &Draft) -> bool {
    draft.sent.is_some()
        && posted
            .iter()
            .any(|other| other.anchor == draft.anchor && other.body == draft.body)
}

fn forget(uploads: &mut Uploads, path: &Path) -> Result<(), String> {
    *uploads = Uploads::default();
    store::save_uploads(path, uploads)
}

fn arrived(list: &ThreadList, drafts: &[Draft]) -> bool {
    arrivals(Forge::GitHub, drafts, list, &mut Vec::new())
        .iter()
        .any(Option::is_some)
}

// nothing of a submit is public: its leftovers go, and its mark once they are gone
async fn discard(
    http: &Http,
    found: &mut Pending,
    uploads: &mut Uploads,
    path: &Path,
) -> Result<(), String> {
    clear(http, found, uploads, path).await?;
    if uploads.publishing.take().is_some() {
        store::save_uploads(path, uploads)?;
    }
    Ok(())
}

// deletes what rever has added to the pending review, and nothing else
async fn clear(
    http: &Http,
    found: &mut Pending,
    uploads: &mut Uploads,
    path: &Path,
) -> Result<(), String> {
    uploads.let_go(
        found
            .comments
            .iter()
            .map(|comment| (comment.comment_id, &*comment.body)),
    );
    // the comment of an upload whose answer was lost
    if let Some(sending) = uploads.sending.take() {
        let claimed = found.comments.iter().find(|comment| {
            comment.comment_id > sending.after
                && !uploads.ids.contains(&comment.comment_id)
                && is_upload(comment, &sending)
        });
        if let Some(comment) = claimed {
            uploads.add(comment.comment_id, sending.note);
        }
        store::save_uploads(path, uploads)?;
    }

    let ids = &uploads.ids;
    let ours = |comment: &Comment| ids.contains(&comment.comment_id);
    match &found.review_id {
        // GitHub refuses to delete a submitted review, so nothing public can go this way
        Some(review_id) if uploads.opened && !found.texted && found.comments.iter().all(ours) => {
            let query = "mutation($id: ID!) { \
                         deletePullRequestReview(input: {pullRequestReviewId: $id}) \
                         { clientMutationId } }";
            // `NOT_FOUND` answers `Ok` too: what is gone is deleted
            mutate(http, query, json!({ "id": review_id })).await?;
            found.review_id = None;
            found.comments.clear();
        }
        _ if found.comments.iter().any(ours) => {
            let query = "mutation($id: ID!) { \
                         deletePullRequestReviewComment(input: {id: $id}) { clientMutationId } }";
            for comment in &found.comments {
                if ours(comment) {
                    mutate(http, query, json!({ "id": comment.node_id })).await?;
                }
            }
            found.comments.retain(|comment| !ours(comment));
        }
        // GitHub lists what was deleted for some seconds: the ids go once it no longer does
        _ if uploads.publishing.is_none() && *uploads != Uploads::default() => {
            forget(uploads, path)?;
        }
        _ => {}
    }
    Ok(())
}

fn is_upload(comment: &Comment, sending: &Sending) -> bool {
    let sent = &sending.comment;
    let there = if comment.reply {
        comment.reply_to.is_some() && comment.reply_to == sent["reply_to"].as_u64()
    } else {
        sent["path"] == *comment.path
            && sent["startLine"].as_u64() == comment.start_line
            && sent["line"].as_u64() == comment.line.map(u64::from)
    };
    there && trimmed(&comment.body) == trimmed(&sending.note)
}

async fn mutate(http: &Http, query: &str, variables: Value) -> Result<Value, String> {
    let permission = "Pull requests: Read and write";
    let (data, _) = http
        .graphql(query, variables, permission)
        .await
        .map_err(text)?;
    Ok(data)
}

async fn open(http: &Http, pull_id: &str, head_sha: &str) -> Result<String, String> {
    let query = "
        mutation($id: ID!, $commit: GitObjectID!) {
          addPullRequestReview(input: {pullRequestId: $id, commitOID: $commit}) {
            pullRequestReview { id }
          }
        }";
    let data = mutate(http, query, json!({ "id": pull_id, "commit": head_sha })).await?;
    data["addPullRequestReview"]["pullRequestReview"]["id"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| text(unlike(Forge::GitHub, &host(http.url()))))
}

// puts the line and file comments and the replies into the review; a general draft gets the id 0
async fn fill(
    http: &Http,
    review_id: &str,
    drafts: &[ReviewDraft],
    listed: &[Comment],
    uploads: &mut Uploads,
    path: &Path,
) -> Result<Vec<(u64, ReviewDraft)>, Stop> {
    let mut sent = Vec::with_capacity(drafts.len());
    let mut uploaded = 0;
    for carried in drafts {
        let comment_id = match mutation_of(review_id, &carried.draft) {
            None => 0,
            Some((query, variables)) => {
                if uploaded >= MANY {
                    sleep(MANY_PAUSE).await;
                }
                uploaded += 1;
                let after = listed
                    .iter()
                    .map(|comment| comment.comment_id)
                    .chain(uploads.ids.iter().copied())
                    .max()
                    .unwrap_or(0);
                upload(http, carried, query, variables, after, uploads, path).await?
            }
        };
        sent.push((comment_id, carried.clone()));
    }
    Ok(sent)
}

// None: the draft goes into the review's text
fn mutation_of(review_id: &str, draft: &Draft) -> Option<(&'static str, Value)> {
    let thread = "
        mutation($review: ID!, $body: String!, $path: String!,
            $subject: PullRequestReviewThreadSubjectType!, $line: Int, $side: DiffSide,
            $startLine: Int, $startSide: DiffSide) {
          addPullRequestReviewThread(input: {pullRequestReviewId: $review, body: $body,
              path: $path, subjectType: $subject, line: $line, side: $side,
              startLine: $startLine, startSide: $startSide}) {
            thread { comments(first: 1) { nodes { fullDatabaseId } } }
          }
        }";
    let reply = "
        mutation($review: ID!, $thread: ID!, $body: String!) {
          addPullRequestReviewThreadReply(input: {pullRequestReviewId: $review,
              pullRequestReviewThreadId: $thread, body: $body}) {
            comment { fullDatabaseId }
          }
        }";

    // what doesn't apply is left out, so that the schema's defaults hold
    let mut variables = json!({ "review": review_id, "body": outgoing(Forge::GitHub, draft) });
    let query = match &draft.anchor {
        Anchor::Reply { thread_id } => {
            variables["thread"] = (&**thread_id).into();
            reply
        }
        Anchor::File { path } => {
            variables["path"] = (&**path).into();
            variables["subject"] = "FILE".into();
            thread
        }
        Anchor::Line { path, start, end } => {
            variables["path"] = (&**path).into();
            variables["subject"] = "LINE".into();
            variables["line"] = end.line.into();
            variables["side"] = github::side_name(end.side).into();
            if start != end {
                variables["startLine"] = start.line.into();
                variables["startSide"] = github::side_name(start.side).into();
            }
            thread
        }
        Anchor::General | Anchor::Edit { .. } => return None,
    };
    Some((query, variables))
}

async fn upload(
    http: &Http,
    carried: &ReviewDraft,
    query: &str,
    variables: Value,
    after: u64,
    uploads: &mut Uploads,
    path: &Path,
) -> Result<u64, Stop> {
    let server = host(http.url());
    let draft = &carried.draft;
    let named = |text: String| Stop {
        text,
        name: Some(cut(&name_of(draft))),
    };
    let note = outgoing(Forge::GitHub, draft);
    let mut comment = variables.clone();
    comment["reply_to"] = carried.reply_to.into();
    uploads.sending = Some(Sending {
        after,
        note: note.clone(),
        comment,
    });
    store::save_uploads(path, uploads)?;

    // after a lost answer `sending` stays: the comment can be there, and `clear` finds it
    let data = match mutate(http, query, variables).await {
        Ok(data) => data,
        Err(text) if text.starts_with(&github::answered_with_error(&server)) => {
            uploads.sending = None;
            store::save_uploads(path, uploads)?;
            return Err(named(text));
        }
        Err(text) => return Err(text.into()),
    };
    let reply = matches!(draft.anchor, Anchor::Reply { .. });
    let (taken, comment) = if reply {
        let comment = &data["addPullRequestReviewThreadReply"]["comment"];
        (comment, comment)
    } else {
        let thread = &data["addPullRequestReviewThread"]["thread"];
        (thread, &thread["comments"]["nodes"][0])
    };
    if taken.is_null() {
        uploads.sending = None;
        store::save_uploads(path, uploads)?;
        return Err(named(if reply {
            format!("This thread is no longer on {server}")
        } else {
            format!("{server} didn't take this comment: its line may not be in {server}'s diff")
        }));
    }

    let comment_id =
        github::database_id(comment).ok_or_else(|| text(unlike(Forge::GitHub, &server)))?;
    uploads.add(comment_id, note);
    uploads.sending = None;
    store::save_uploads(path, uploads)?;
    Ok(comment_id)
}

// GitHub submits a review whole: it must hold what you saw, what rever added, and nothing else.
// what it deleted can still be listed for some seconds
fn holds_only(
    comments: &[Comment],
    browser: &[BrowserDraft],
    added: &[u64],
    uploads: &Uploads,
) -> bool {
    let as_sent = |comment: &Comment| {
        let said = uploads.said.get(&comment.comment_id);
        said.is_some_and(|said| trimmed(said) == trimmed(&comment.body))
    };
    let listed: Vec<&Comment> = comments
        .iter()
        .filter(|comment| {
            added.contains(&comment.comment_id) || !uploads.ids.contains(&comment.comment_id)
        })
        .collect();
    listed.len() == browser.len() + added.len()
        && listed.iter().all(|comment| {
            (added.contains(&comment.comment_id) && as_sent(comment))
                || browser.iter().any(|draft| {
                    draft.draft_note_id == comment.comment_id && *draft.body == *comment.body
                })
        })
}

// the one call that makes everything public
async fn submit(
    http: &Http,
    call: &PostCall,
    mark: &Publishing,
    review_id: &str,
    verdict: Verdict,
    answered: oneshot::Sender<()>,
) -> Result<Reply, Stop> {
    let event = match verdict {
        Verdict::Comment => "COMMENT",
        Verdict::Approve => "APPROVE",
        Verdict::RequestChanges => "REQUEST_CHANGES",
    };
    let mut variables = json!({ "review": review_id, "event": event });
    let summary = summary(mark);
    if !summary.is_empty() {
        variables["body"] = summary.into();
    }
    let query = "
        mutation($review: ID!, $event: PullRequestReviewEvent!, $body: String) {
          submitPullRequestReview(input: {pullRequestReviewId: $review, event: $event,
              body: $body}) {
            pullRequestReview { state }
          }
        }";

    let answer = mutate(http, query, variables).await;
    let submitted = answer.as_ref().is_ok_and(|data| {
        data["submitPullRequestReview"]["pullRequestReview"]["state"]
            .as_str()
            .is_some_and(|state| state != "PENDING")
    });
    if !submitted {
        let failure = answer
            .err()
            .unwrap_or_else(|| text(unlike(Forge::GitHub, &host(http.url()))));
        sleep(LOST_PAUSE).await;
        match state_of(http, review_id).await {
            Ok(Some(sent)) if !sent.pending && posted(mark, &sent).len() == mark.drafts.len() => {}
            // GitHub may still be at work: the mark stays, and the next check sees it
            Ok(None) => return Err(failure.into()),
            Ok(Some(sent)) if sent.pending => return Err(failure.into()),
            _ => {
                let text = format!(
                    "{failure}. Your review may have arrived: check {} before you submit again",
                    Forge::GitHub.mr_name(call.number)
                );
                return Ok((Outcome::Unknown(text), None));
            }
        }
    }

    // quitting waits for the submit, not for the read. The mark stays: the drafts leave the disk
    // only after this answer, and until then it tells what went out
    drop(answered);
    let list = threads::load(http, &call.from.project, call.number, &call.diff_refs).await;
    Ok((Outcome::Done(None), Some(list)))
}
