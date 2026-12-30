use std::path::Path;
use std::sync::Arc;

use crate::draft::{
    Draft, DraftId, DraftInput, LineRef, LineSide, Stored, draft_from, keep_draft, move_drafts,
    put_draft, set_drafts,
};
use crate::forge::{DiffRefs, ForgeProject, account_project, host_of, no_account};
use crate::pushes::reviewed;
use crate::refresh::{posted_meanwhile, take_newer_list};
use crate::review::{
    JobId, Load, Review, ReviewId, Target, ready_repo, repo_path, review_mut, take_id,
};
use crate::staging::file_name;
use crate::submit::{
    BrowserDraft, ReviewDraft, Verdict, ask, keep_lost, missing_text, not_submitted, pair,
    settle_mark, take_lost, unseen,
};
use crate::thread::{Note, Spot, Thread, ThreadList, ThreadSource, display_lines, load_threads};
use crate::{Anchor, Effect, Forge, NoticeSource, State, retain_notices, show_notice};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForgeWrite {
    Comment {
        draft: Draft,
        old_path: Option<Arc<str>>,
        // the thread's first note
        reply_to: Option<u64>,
    },
    Resolve {
        thread_id: Arc<str>,
        on: bool,
    },
    Delete {
        thread_id: Arc<str>,
        note_id: u64,
    },
    Submit {
        drafts: Arc<[ReviewDraft]>,
        browser: Arc<[BrowserDraft]>,
        verdict: Verdict,
    },
}

impl ForgeWrite {
    pub fn carries(&self, anchor: &Anchor, body: &str) -> bool {
        match self {
            ForgeWrite::Comment { draft, .. } => draft.anchor == *anchor && *draft.body == *body,
            ForgeWrite::Submit { drafts, .. } => drafts
                .iter()
                .any(|sent| sent.draft.anchor == *anchor && *sent.draft.body == *body),
            ForgeWrite::Resolve { .. } | ForgeWrite::Delete { .. } => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PostState {
    Running,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Post {
    pub repo: Arc<Path>,
    pub history: Target,
    pub diff_refs: DiffRefs,
    pub write: ForgeWrite,
    pub state: PostState,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PostCall {
    pub repo: Arc<Path>,
    pub history: Target,
    pub from: ForgeProject,
    pub number: u64,
    pub diff_refs: DiffRefs,
    pub write: ForgeWrite,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    // the id of the note in GitLab's answer
    Done(Option<u64>),
    Refused(String),
    Unknown(String),
    Moved,
    Changed,
    // how many GitLab didn't take, and those of them only the browser had
    Missing(usize, Arc<[BrowserDraft]>),
    // the comments are posted, the verdict isn't
    Partly(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PostReply {
    pub outcome: Outcome,
    pub threads: Option<Result<ThreadList, String>>,
}

pub(crate) struct Route {
    pub(crate) from: ForgeProject,
    number: u64,
    diff_refs: DiffRefs,
}

impl State {
    pub fn posts_of(&self, review: &Review) -> impl Iterator<Item = (JobId, &Post)> {
        let repo = repo_path(self, review.project_id);
        let history = review.history.clone();
        self.posts
            .iter()
            .filter(move |(_, post)| Some(&post.repo) == repo.as_ref() && post.history == history)
            .map(|(job_id, post)| (*job_id, post))
    }
}

// GitLab runs /merge, /close and the like from any comment
pub fn outgoing(forge: Forge, draft: &Draft) -> String {
    let text = draft.body.replace('\r', "");
    if forge == Forge::GitHub {
        return text;
    }
    let lines: Vec<&str> = text.split('\n').collect();

    // an HTML block, `>>>` or `$$` can swallow a fence line, and then no fence is certain
    let mut certain = !lines.iter().any(|line| {
        line.trim_start().starts_with('<') || line.starts_with(">>>") || line.starts_with("$$")
    });
    // without the offset a suggestion replaces only the last line of a range
    let above = match &draft.anchor {
        Anchor::Line { start, end, .. }
            if start.side == LineSide::New && end.side == LineSide::New =>
        {
            end.line.checked_sub(start.line).filter(|&above| above > 0)
        }
        _ => None,
    };

    let mut fence_end = 0;
    let mut sent = Vec::with_capacity(lines.len());
    for (index, &line) in lines.iter().enumerate() {
        let mut fenced = index < fence_end;
        let mut suggestion = None;
        if !fenced && let Some((run, info)) = fence(line) {
            suggestion = above.filter(|_| info.trim() == "suggestion");
            let close = lines[index + 1..]
                .iter()
                .position(|next| {
                    fence(next).is_some_and(|(other, info)| {
                        other.starts_with(run) && info.trim().is_empty()
                    })
                })
                .map(|at| index + 1 + at);
            // the first line that could close it has to do so beyond doubt
            certain = certain
                && line.starts_with(run)
                && !(run.starts_with('`') && info.contains('`'))
                && close.is_some_and(|at| lines[at].trim_start_matches(&run[..1]).is_empty());
            if certain && let Some(at) = close {
                fence_end = at + 1;
                fenced = true;
            }
        }
        sent.push(match suggestion {
            Some(above) => format!("{}:-{above}+0", line.trim_end()),
            None => escaped(line, fenced),
        });
    }
    sent.join("\n")
}

fn fence(line: &str) -> Option<(&str, &str)> {
    let rest = line.trim_start();
    let mark = rest.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let info = rest.trim_start_matches(mark);
    let run = &rest[..rest.len() - info.len()];
    (run.len() >= 3).then_some((run, info))
}

fn escaped(line: &str, fenced: bool) -> String {
    if !fenced && is_command(line) {
        format!("\\{line}")
    } else {
        line.to_owned()
    }
}

fn is_command(line: &str) -> bool {
    line.starts_with('/') && line[1..].starts_with(|c: char| c.is_ascii_alphabetic())
}

// a text for comparing with one from the browser, whose commands GitLab runs and removes
pub fn comparable(forge: Forge, text: &str) -> String {
    let text = text.replace('\r', "");
    if forge == Forge::GitHub {
        return text.trim().to_owned();
    }
    let kept: Vec<&str> = text.split('\n').filter(|line| !is_command(line)).collect();
    // GitLab removes only commands it knows, so a text of such lines alone can stay as it is
    match kept.join("\n").trim() {
        "" => text.trim().to_owned(),
        kept => kept.to_owned(),
    }
}

pub fn name_of(draft: &Draft) -> String {
    let name = match &draft.anchor {
        Anchor::Line { path, end, .. } => format!("{}:{}", file_name(path), end.line),
        Anchor::File { path } => file_name(path).to_owned(),
        Anchor::Reply { .. } | Anchor::Edit { .. } | Anchor::General => draft
            .body
            .trim()
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned(),
    };
    display_lines(&name)
}

pub(crate) fn post_now(state: &mut State, review_id: ReviewId, input: DraftInput) -> Vec<Effect> {
    if input.body.trim().is_empty() {
        return Vec::new();
    }
    let draft = draft_from(state, review_id, input);
    let Some(review) = state.reviews.get(&review_id) else {
        return Vec::new();
    };
    if on_its_way(state, review, &draft.anchor, &draft.body) {
        return Vec::new();
    }

    let old_path = old_path(review, &draft.anchor);
    // with commits unchecked the line numbers belong to another version
    let other_lines = path_and_end(&draft.anchor).is_some() && review.target != review.history;
    let highest_listed = review
        .threads
        .found
        .as_ref()
        .map(|found| highest(found, &draft.anchor));
    let reply_to = first_note_id(review, &draft.anchor);
    // only the list names the note that GitHub takes a reply below, and tells a lost comment from
    // an older one that says the same
    let unlisted = review.threads.found.is_none() && !matches!(draft.anchor, Anchor::Edit { .. });

    let route = if other_lines {
        None
    } else {
        route(state, review_id)
    };
    // a draft that isn't sent keeps the mark it had
    let Some(route) = route else {
        return keep_draft(state, review_id, draft);
    };
    let forge = route.from.account.forge;
    if unlisted && forge == Forge::GitHub {
        let text = format!(
            "The comments of {} aren't loaded yet",
            forge.mr_name(route.number)
        );
        show_notice(state, NoticeSource::Action, text);
        return keep_draft(state, review_id, draft);
    }
    let paired = state.reviews.get(&review_id).and_then(|review| {
        let mut said: Vec<(&Draft, bool)> = review
            .drafts
            .iter()
            .map(|other| {
                if other.draft_id == draft.draft_id {
                    (&draft, true)
                } else {
                    (other, false)
                }
            })
            .collect();
        if !said.iter().any(|&(_, goes)| goes) {
            said.push((&draft, true));
        }
        pair(forge, &said, &state.submission.browser, &[])
    });
    if let Some(text) = paired {
        show_notice(state, NoticeSource::Action, text);
        return keep_draft(state, review_id, draft);
    }

    // a draft on its way always has a mark, or no later list could recognize its note
    let saved = Draft {
        sent: highest_listed.or(draft.sent).or(Some(0)),
        ..draft.clone()
    };
    // the post saves the drafts itself, and sends nothing if that fails
    put_draft(state, review_id, saved);
    // posted on the version it was written for: GitLab traces it to the newest one
    let diff_refs = draft.at.clone().unwrap_or(route.diff_refs);
    start(
        state,
        review_id,
        Route { diff_refs, ..route },
        ForgeWrite::Comment {
            draft,
            old_path,
            reply_to,
        },
    )
}

pub(crate) fn resolve(
    state: &mut State,
    review_id: ReviewId,
    thread_id: Arc<str>,
    on: bool,
) -> Vec<Effect> {
    let Some(review) = state.reviews.get(&review_id) else {
        return Vec::new();
    };
    let running = state.posts_of(review).any(|(_, post)| {
        matches!(&post.write, ForgeWrite::Resolve { thread_id: other, .. } if *other == thread_id)
    });
    if running {
        return Vec::new();
    }
    match route(state, review_id) {
        Some(route) => start(
            state,
            review_id,
            route,
            ForgeWrite::Resolve { thread_id, on },
        ),
        None => Vec::new(),
    }
}

pub(crate) fn delete_note(
    state: &mut State,
    review_id: ReviewId,
    thread_id: Arc<str>,
    note_id: u64,
) -> Vec<Effect> {
    let Some(review) = state.reviews.get(&review_id) else {
        return Vec::new();
    };
    let running = state.posts_of(review).any(|(_, post)| {
        matches!(&post.write, ForgeWrite::Delete { note_id: other, .. } if *other == note_id)
    });
    if running {
        return Vec::new();
    }
    match route(state, review_id) {
        Some(route) => start(
            state,
            review_id,
            route,
            ForgeWrite::Delete { thread_id, note_id },
        ),
        None => Vec::new(),
    }
}

pub(crate) fn posted(state: &mut State, job_id: JobId, reply: PostReply) -> Vec<Effect> {
    let Some(post) = Arc::make_mut(&mut state.posts).remove(&job_id) else {
        return Vec::new();
    };
    let submitted = matches!(post.write, ForgeWrite::Submit { .. });
    let posted = matches!(reply.outcome, Outcome::Done(_));
    let review_id = state
        .reviews
        .values()
        .find(|review| {
            review.history == post.history
                && repo_path(state, review.project_id).as_ref() == Some(&post.repo)
        })
        .map(|review| review.review_id);

    let mut effects = Vec::new();
    // ahead of the drafts' save, so that the notice of a failed one stays
    if submitted && matches!(reply.outcome, Outcome::Done(_) | Outcome::Partly(_)) {
        effects.extend(reviewed(state, review_id, &post));
    }
    let mut read_error = None;
    // the list answers for a delete even if the review was left or has another version
    let gone = match (&post.write, &reply.threads) {
        (ForgeWrite::Delete { note_id, .. }, Some(Ok(found))) => !found
            .threads
            .iter()
            .flat_map(|thread| &thread.notes)
            .any(|note| note.note_id == *note_id),
        _ => false,
    };
    if let Some(review_id) = review_id {
        let note_id = match reply.outcome {
            Outcome::Done(note_id) => note_id,
            Outcome::Refused(_)
            | Outcome::Unknown(_)
            | Outcome::Moved
            | Outcome::Changed
            | Outcome::Missing(..)
            | Outcome::Partly(_) => None,
        };
        let mut listed = None;
        // a list read for another version of the MR has its threads on other lines
        let same_version = state
            .reviews
            .get(&review_id)
            .is_some_and(|review| review.diff_refs.as_ref() == Some(&post.diff_refs));
        match reply.threads.filter(|_| same_version) {
            Some(Ok(found)) => {
                listed = Some(found.clone());
                effects.extend(take_newer_list(state, review_id, found));
            }
            Some(Err(text)) => {
                if let Some(review) = review_mut(state, review_id)
                    && !matches!(review.threads.load, Load::Loading { .. })
                {
                    review.threads.load = Load::Failed(text.as_str().into());
                }
                read_error = Some(text);
            }
            None if !same_version => {
                // a running load can have been answered before this comment was there
                if let Some(review) = review_mut(state, review_id)
                    && let Load::Loading { job_id } = review.threads.load
                {
                    review.threads.load = Load::Ready;
                    effects.push(Effect::Cancel(job_id));
                }
                effects.extend(load_threads(state, review_id));
            }
            None => {}
        }
        if !matches!(reply.outcome, Outcome::Refused(_)) {
            effects.extend(posted_meanwhile(state, review_id));
        }
        effects.extend(settle_post(
            state,
            review_id,
            &post,
            &reply.outcome,
            note_id,
            listed.as_ref(),
        ));
    }

    let unread = review_id
        .and_then(|review_id| state.reviews.get(&review_id))
        .is_none_or(|review| review.stored != Stored::Loaded);
    match reply.outcome {
        outcome @ (Outcome::Done(_) | Outcome::Partly(_)) => {
            // no drafts in memory to settle, so the file loses them
            if unread {
                let carried: Vec<&Draft> = match &post.write {
                    ForgeWrite::Comment { draft, .. } => vec![draft],
                    ForgeWrite::Submit { drafts, .. } => {
                        drafts.iter().map(|sent| &sent.draft).collect()
                    }
                    ForgeWrite::Resolve { .. } | ForgeWrite::Delete { .. } => Vec::new(),
                };
                effects.extend(carried.into_iter().map(|draft| {
                    Effect::ForgetDraft(post.repo.clone(), post.history.clone(), draft.clone())
                }));
            }
            let done = match &post.write {
                ForgeWrite::Comment { draft, .. } => match draft.anchor {
                    Anchor::Edit { .. } => Some("saved"),
                    _ => Some("posted"),
                },
                ForgeWrite::Delete { .. } => Some("deleted"),
                ForgeWrite::Resolve { .. } => None,
                ForgeWrite::Submit { .. } => {
                    // posted with the rest, and the pair rule would still see them
                    if review_id.is_some() {
                        state.submission.browser = Arc::default();
                    }
                    None
                }
            };
            if let (Some(error), Some(done)) = (read_error, done) {
                let text =
                    format!("The comment is {done}, but the comments couldn't be loaded: {error}");
                show_notice(state, NoticeSource::Action, text);
            }
            // the drafts are gone as after `Done`, and why the verdict isn't there is still to say
            if matches!(outcome, Outcome::Partly(_)) {
                effects.extend(match review_id {
                    Some(review_id) => not_submitted(state, review_id, outcome),
                    None => unseen(state, &post.repo, &post.history, outcome),
                });
            }
        }
        // it never stays as a failed post: that would hold its drafts in place
        outcome if submitted => {
            effects.extend(match review_id {
                Some(review_id) => not_submitted(state, review_id, outcome),
                None => unseen(state, &post.repo, &post.history, outcome),
            });
        }
        Outcome::Unknown(_) if gone => {}
        Outcome::Refused(text) | Outcome::Unknown(text) => {
            failed(state, review_id, job_id, post, text)
        }
        // the last submit lost a browser draft, so this comment wasn't sent
        Outcome::Missing(missing, lost) => {
            let text = match review_id.filter(|_| !unread) {
                Some(review_id) => {
                    let (taken, text) = take_lost(state, review_id, missing, &lost);
                    effects.extend(taken);
                    text
                }
                None => {
                    effects.extend(keep_lost(state, &post.repo, &post.history, &lost));
                    missing_text(missing)
                }
            };
            failed(state, review_id, job_id, post, text);
            effects.extend(move_drafts(state));
        }
        // only a submit ends so
        Outcome::Moved | Outcome::Changed => {}
    }
    if submitted && let Some(review_id) = review_id {
        if state.submission.load.is_none() {
            // opened again while the submit ran, its popover could not check
            effects.extend(ask(state, review_id));
        } else if posted {
            effects.extend(settle_mark(state, review_id));
        }
    }
    effects
}

pub(crate) fn settle(state: &mut State, review_id: ReviewId) -> Vec<Effect> {
    settle_without(state, review_id, Vec::new())
}

pub(crate) fn old_path(review: &Review, anchor: &Anchor) -> Option<Arc<str>> {
    let (path, _) = path_and_end(anchor)?;
    review
        .files
        .iter()
        .find(|file| *file.new_path == *path)
        .map(|file| file.old_path.clone())
}

pub(crate) fn route(state: &mut State, review_id: ReviewId) -> Option<Route> {
    let review = state.reviews.get(&review_id)?;
    let Target::Mr {
        forge,
        project,
        number,
    } = &review.history
    else {
        return None;
    };
    let number = *number;
    // a post saves the drafts it carries: before they are read that would overwrite the file
    let diff_refs = review
        .diff_refs
        .clone()
        .filter(|_| review.stored == Stored::Loaded);
    let Some(diff_refs) = diff_refs else {
        let text = format!("{} isn't loaded yet", forge.mr_name(number));
        show_notice(state, NoticeSource::Action, text);
        return None;
    };
    let repo = ready_repo(state, review.project_id)?;

    let Some(from) = account_project(repo, &state.settings.accounts, project) else {
        let text = no_account(host_of(project), false);
        show_notice(state, NoticeSource::Action, text);
        return None;
    };
    Some(Route {
        from,
        number,
        diff_refs,
    })
}

pub(crate) fn start(
    state: &mut State,
    review_id: ReviewId,
    route: Route,
    write: ForgeWrite,
) -> Vec<Effect> {
    let Some(review) = state.reviews.get(&review_id) else {
        return Vec::new();
    };
    let Some(repo) = repo_path(state, review.project_id) else {
        return Vec::new();
    };
    let history = review.history.clone();
    let drafts = review.drafts.clone();
    retain_notices(state, |notice| notice.source != NoticeSource::Action);

    let job_id = JobId(take_id(state));
    let post = Post {
        repo: repo.clone(),
        history: history.clone(),
        diff_refs: route.diff_refs.clone(),
        write: write.clone(),
        state: PostState::Running,
    };
    Arc::make_mut(&mut state.posts).insert(job_id, post);
    let call = PostCall {
        repo,
        history,
        from: route.from,
        number: route.number,
        diff_refs: route.diff_refs,
        write,
    };
    vec![Effect::Post(job_id, call, drafts)]
}

// draft ids are new after every load from disk, so anchor and text name a draft
pub(crate) fn on_its_way(state: &State, review: &Review, anchor: &Anchor, body: &str) -> bool {
    state
        .posts_of(review)
        .any(|(_, post)| post.state == PostState::Running && post.write.carries(anchor, body))
}

fn settle_post(
    state: &mut State,
    review_id: ReviewId,
    post: &Post,
    outcome: &Outcome,
    note_id: Option<u64>,
    listed: Option<&ThreadList>,
) -> Vec<Effect> {
    let Some(review) = state.reviews.get(&review_id) else {
        return Vec::new();
    };
    let mut drafts = review.drafts.to_vec();

    // GitHub counts the conversation apart from the review comments, and an edit adds no id
    let same_row = |anchor: &Anchor| match (&post.history, &post.write) {
        (
            Target::Mr {
                forge: Forge::GitHub,
                ..
            },
            ForgeWrite::Comment { draft: posted, .. },
        ) => {
            !matches!(posted.anchor, Anchor::Edit { .. })
                && (posted.anchor == Anchor::General) == (*anchor == Anchor::General)
        }
        _ => true,
    };
    // posts take turns, so no note of this answer belongs to a comment still waiting
    for draft in &mut drafts {
        if on_its_way(state, review, &draft.anchor, &draft.body) {
            let listed = listed.map(|found| highest(found, &draft.anchor));
            let answered = note_id.filter(|_| same_row(&draft.anchor));
            let newest = listed.max(answered).unwrap_or(0);
            draft.sent = draft.sent.map(|sent| sent.max(newest));
        }
    }
    match &post.write {
        ForgeWrite::Comment { draft: posted, .. } => {
            if let Some(index) = drafts
                .iter()
                .position(|draft| draft.anchor == posted.anchor && draft.body == posted.body)
            {
                match outcome {
                    Outcome::Done(_) => {
                        drafts.remove(index);
                    }
                    Outcome::Refused(_) => drafts[index].sent = posted.sent,
                    Outcome::Unknown(_)
                    | Outcome::Moved
                    | Outcome::Changed
                    | Outcome::Missing(..)
                    | Outcome::Partly(_) => {}
                }
            }
        }
        ForgeWrite::Submit { .. } if matches!(outcome, Outcome::Done(_) | Outcome::Partly(_)) => {
            drafts.retain(|draft| !post.write.carries(&draft.anchor, &draft.body));
        }
        // the marks stay: uploaded drafts can be published in the browser, and then only they tell
        ForgeWrite::Submit { .. } => {}
        ForgeWrite::Resolve { .. } | ForgeWrite::Delete { .. } => {}
    }

    let mut effects = if drafts[..] == review.drafts[..] {
        Vec::new()
    } else {
        set_drafts(state, review_id, drafts)
    };
    // a refused submit can have found what was published in the browser meanwhile
    if !matches!(outcome, Outcome::Refused(_)) || matches!(post.write, ForgeWrite::Submit { .. }) {
        let taken = note_id.into_iter().collect();
        effects.extend(settle_without(state, review_id, taken));
    }
    effects
}

// `taken` holds the used notes: one note settles one draft at most
fn settle_without(state: &mut State, review_id: ReviewId, mut taken: Vec<u64>) -> Vec<Effect> {
    let Some(review) = state.reviews.get(&review_id) else {
        return Vec::new();
    };
    let Some(found) = &review.threads.found else {
        return Vec::new();
    };
    let Target::Mr { forge, .. } = review.history else {
        return Vec::new();
    };

    let waiting: Vec<Draft> = review
        .drafts
        .iter()
        .filter(|draft| !on_its_way(state, review, &draft.anchor, &draft.body))
        .cloned()
        .collect();
    let arrived: Vec<DraftId> = waiting
        .iter()
        .zip(arrivals(forge, &waiting, found, &mut taken))
        .filter_map(|(draft, note_id)| note_id.map(|_| draft.draft_id))
        .collect();
    if arrived.is_empty() {
        return Vec::new();
    }
    let drafts = review
        .drafts
        .iter()
        .filter(|draft| !arrived.contains(&draft.draft_id))
        .cloned()
        .collect();
    set_drafts(state, review_id, drafts)
}

// the note each draft became, one note for one draft; the used ones go into `taken`
pub fn arrivals(
    forge: Forge,
    drafts: &[Draft],
    found: &ThreadList,
    taken: &mut Vec<u64>,
) -> Vec<Option<u64>> {
    let mut notes = vec![None; drafts.len()];
    // an outdated draft may stand anywhere, so it takes no note that has a draft of its own
    for outdated in [false, true] {
        for (draft, note_id) in drafts.iter().zip(&mut notes) {
            if draft.outdated == outdated {
                *note_id = arrival(forge, draft, found, taken);
                taken.extend(*note_id);
            }
        }
    }
    notes
}

fn arrival(forge: Forge, draft: &Draft, found: &ThreadList, taken: &[u64]) -> Option<u64> {
    let sent = draft.sent?;
    let me = found.me;
    let text = outgoing(forge, draft);
    found
        .threads
        .iter()
        .flat_map(|thread| in_place(thread, draft))
        .filter(|note| Some(note.author_id) == me)
        .filter(|note| match &draft.anchor {
            Anchor::Edit { note_id, .. } => note.note_id == *note_id,
            _ => note.note_id > sent && !taken.contains(&note.note_id),
        })
        .find(|note| note.body.replace('\r', "").trim_end() == text.trim_end())
        .map(|note| note.note_id)
}

// the notes of a thread that a draft can have become
fn in_place<'a>(thread: &'a Thread, draft: &Draft) -> &'a [Note] {
    let anchor = &draft.anchor;
    let first = thread.notes.get(..1).unwrap_or_default();
    match (anchor, &thread.spot) {
        // GitLab traces an outdated draft by other rules than rever
        (Anchor::Line { .. } | Anchor::File { .. }, Spot::Diff(_) | Spot::Outdated(_))
            if draft.outdated =>
        {
            first
        }
        (Anchor::Reply { thread_id } | Anchor::Edit { thread_id, .. }, _)
            if *thread_id == thread.thread_id =>
        {
            &thread.notes
        }
        (Anchor::General, Spot::General) if thread.source != ThreadSource::Summary => first,
        (Anchor::Line { .. } | Anchor::File { .. }, Spot::Diff(at))
            if path_and_end(at) == path_and_end(anchor) =>
        {
            first
        }
        (Anchor::Line { path, .. } | Anchor::File { path }, Spot::Outdated(at))
            if path_and_end(at).is_some_and(|(other, _)| other == &**path) =>
        {
            first
        }
        _ => &[],
    }
}

pub(crate) fn first_note_id(review: &Review, anchor: &Anchor) -> Option<u64> {
    let Anchor::Reply { thread_id } = anchor else {
        return None;
    };
    let found = review.threads.found.as_ref()?;
    let thread = found
        .threads
        .iter()
        .find(|thread| thread.thread_id == *thread_id)?;
    thread.notes.first().map(|note| note.note_id)
}

fn path_and_end(anchor: &Anchor) -> Option<(&str, Option<LineRef>)> {
    match anchor {
        Anchor::Line { path, end, .. } => Some((path, Some(*end))),
        Anchor::File { path } => Some((path, None)),
        Anchor::Reply { .. } | Anchor::Edit { .. } | Anchor::General => None,
    }
}

// the newest id in the row that a note of this anchor counts in
pub fn highest(found: &ThreadList, anchor: &Anchor) -> u64 {
    found
        .threads
        .iter()
        .filter(|thread| match thread.source {
            ThreadSource::Discussion => true,
            ThreadSource::Review => *anchor != Anchor::General,
            ThreadSource::Conversation => *anchor == Anchor::General,
            ThreadSource::Summary => false,
        })
        .flat_map(|thread| &thread.notes)
        .map(|note| note.note_id)
        .max()
        .unwrap_or(0)
}

fn failed(state: &mut State, review_id: Option<ReviewId>, job_id: JobId, post: Post, text: String) {
    let review = review_id
        .and_then(|review_id| state.reviews.get(&review_id))
        .filter(|review| review.stored == Stored::Loaded);
    let Some(review) = review else {
        if let Target::Mr { forge, number, .. } = post.history {
            let text = format!("{}: {text}", forge.mr_name(number));
            show_notice(state, NoticeSource::Action, text);
        }
        return;
    };

    if let ForgeWrite::Comment { draft, .. } = &post.write {
        let there = review
            .drafts
            .iter()
            .any(|other| other.anchor == draft.anchor && other.body == draft.body);
        // the list showed that it arrived
        if !there {
            return;
        }
        let post = Post {
            state: PostState::Failed,
            ..post
        };
        Arc::make_mut(&mut state.posts).insert(job_id, post);
    }
    show_notice(state, NoticeSource::Action, text);
}
