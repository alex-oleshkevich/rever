# GitLab API for reviewing merge requests

Checked 2026-12-24 against the documentation and source of `gitlab-org/gitlab` `master` (19.8-pre; the newest release tag read is 19.7). Nothing was tried on an instance.

Marks: **[doc]** the documentation says it, **[src]** read from GitLab's source and not documented (can change without notice), **[try]** only a real instance can tell.

Sources are short names; prefix them with `https://gitlab.com/gitlab-org/gitlab/-/blob/master/`. All paths below are under `/api/v4`. Everything is Free unless a tier is named.

## What PLAN.md says that is wrong or incomplete

| Statement | Truth | Source |
|---|---|---|
| Verdict "request changes": GraphQL where supported, else hidden | REST since 19.2: `bulk_publish` takes `reviewer_state=requested_changes` or `reviewed`. It answers 204 even when the state was not set; read it back. GraphQL `mergeRequestRequestChanges` is only needed before 19.2 (§7) | `lib/api/draft_notes.rb` |
| Submit: summary as a draft note, then `bulk_publish`; verdict is a separate call | Since 19.2 `bulk_publish` takes `note` (summary), `internal` and `reviewer_state`; since 19.7 `ids`. Approval stays separate | `doc/api/draft_notes.md` |
| "`bulk_publish` publishes all of your drafts" | True without `ids`. 19.7+ can publish only rever's own drafts | same |
| "A failed submit resumes from the stored ids" | `bulk_publish` answers success when single drafts fail; they stay as drafts. List drafts after every publish | `app/services/draft_notes/publish_service.rb` |
| Replies can be drafts (implied) | One draft reply per thread per user (uniqueness on author, MR, discussion) | `app/models/draft_note.rb` |
| No limit on drafts | 200 unpublished drafts per user per MR (19.6+, admin can raise) | `doc/administration/instance_limits.md` |
| Comments outside hunks: no | GitLab takes comments on unchanged lines outside hunks (it unfolds the diff itself). Not for unchanged files, or new or deleted files (§5) | `lib/gitlab/diff/lines_unfolder.rb` |
| `line_code` is `sha1(path)_old_new` | `old`/`new` are diff line counters: an added line still has an `old` number, a removed line a `new` one. `path` is `new_path`, else `old_path` (§5) | `gems/gitlab-diff/lib/gitlab/diff/line.rb` |
| You can't approve your own MR | Default only. A project can let authors approve (Premium setting). Use `user_can_approve` | `doc/user/project/merge_requests/approvals/settings.md` |
| Merged or closed MR opens by `!123` through `refs/merge-requests/N/head` | The head ref is deleted 14 days after close or merge | `doc/user/project/merge_requests/merge_request_troubleshooting.md` |
| Fetch `+refs/heads/<target>` for the base | The target branch may be gone or force-pushed. The base and start SHA come from `diff_refs` | §3 |
| "Couldn't load" when the fork's branch is gone | The head ref and `diff_refs` live in the target project; a missing fork does not remove them | §3 |
| "`If-None-Match` ... costs no rate limit" | Said for GitHub only, rightly: GitLab documents 304 but no discount. Count every request | `doc/api/rest/troubleshooting.md` |
| A token lacking a scope | Also fine-grained tokens (GA 19.2), which a group or instance can force; other error name (§9, §11) | `doc/auth/tokens/fine_grained_access_tokens.md` |
| (missing) | A line starting with `/` in any comment or summary runs as a quick action (`/merge`, `/close`, `/approve`) | `doc/api/notes.md` |
| (missing) | GitLab.com Free: 100 API requests a minute, 5,000 an hour, 60 new comments a minute | `doc/user/gitlab_com/rate_limits.md` |
| Capability "Resolve: REST (discussion `resolved`)", file comments gated | Correct. `position_type: file`: threads since 16.4, drafts since 17.2 | §5 |

## 1. Listing and finding the project

| Need | Call | Version | Source |
|---|---|---|---|
| Review requested from me | `GET /projects/:id/merge_requests?state=opened&reviewer_username=<me>&order_by=updated_at` | - | `doc/api/merge_requests.md` |
| Mine | same with `author_username=<me>` (or `scope=created_by_me`) | - | same |
| All open | same without the filter. `state` defaults to `all` | - | same |
| Me | `GET /user` → `id`, `username` | - | `doc/api/users.md` |
| Project by path | `GET /projects/group%2Fsub%2Fname` | - | `doc/api/rest/_index.md` |

Also `scope=reviews_for_me` (in 18.5, not in 18.2: use `reviewer_id=<your numeric id>`, known since 13.8), `draft=true|false`, `iids[]=`, `view=simple` (only iid, URL, title, description, basic state).

- **Offset pagination:** `page`, `per_page` (default 20, max 100). Follow `Link` `rel="next"`; also `x-next-page`, `x-total`, `x-total-pages`. Over 10,000 records `x-total*` and `rel="last"` are omitted [doc].
- **Keyset pagination:** not listed for merge requests; use offset [doc].
- **`with_merge_status_recheck`:** asks for an async recheck of `merge_status`; ignored below Developer. rever does not need it.
- **ETag:** the API troubleshooting page lists `304`, and CORS exposes `ETag` (`config/application.rb`). Which endpoints send one is not documented [try]. The server also caches list entries for up to 8 hours, keyed on the MR and user [src, `lib/api/merge_requests.rb`].
- **A list entry has:** `iid`, `project_id`, `title`, `description`, `state`, `draft`, `author`, `assignees`, `reviewers`, `labels`, `sha`, `source_branch`, `target_branch`, `source_project_id`, `target_project_id`, `merge_commit_sha`, `squash_commit_sha`, `detailed_merge_status`, `user_notes_count`, `references.full`, `web_url`, times.
- **Only the single-MR call has:** `diff_refs`, `changes_count` (string, `"1000+"`), `user.can_merge`, `head_pipeline`, `subscribed`.
- **Moved or renamed project:** `GET`/`HEAD` on the old path answer `301` with `Location: .../projects/<id>`. Other methods answer `405 {"message":"Non GET methods are not allowed for moved projects"}`. Resolve the path once and use the numeric `id` [doc].
- A reverse proxy that decodes `%2F` gives 404 on self-managed [doc].

```json
{"iid":1,"project_id":3,"title":"test1","state":"merged","draft":false,"sha":"8888888888888888888888888888888888888888",
 "source_project_id":2,"target_project_id":3,"reviewers":[{"id":2,"username":"kenyatta_oconnell"}],"references":{"full":"my-group/my-project!1"}}
```

## 2. One merge request

`GET /projects/:id/merge_requests/:iid` (`doc/api/merge_requests.md`). `?render_html=true` adds `title_html`, `description_html`.

| Field | Notes |
|---|---|
| `state` | `opened`, `closed`, `merged`, `locked` (short-lived) |
| `draft` | `work_in_progress` is deprecated |
| `sha` | source branch head |
| `diff_refs{base_sha,start_sha,head_sha}` | latest diff version. base = merge base, start = target head when the version was made |
| `source_project_id` | differs from `target_project_id` for forks |
| `merge_commit_sha`, `squash_commit_sha` | null until merged |
| `detailed_merge_status` | includes `requested_changes`, `not_approved`, `preparing`, `checking` |
| `discussion_locked` | only members can comment or resolve |
| `reviewers[]` | users without review state; state is `GET .../reviewers` → `[{"user":{...},"state":"reviewed","created_at":...}]` |

States: `unreviewed`, `reviewed`, `requested_changes`, `approved`, `unapproved`, `review_started`, `review_failed` [src, `app/models/concerns/merge_request_reviewer_state.rb`].

**`diff_refs` is null** just after the MR is created; it fills asynchronously [doc]. Other causes are not documented [try]. Retry with a delay, never build a position from it.

```json
"diff_refs":{"base_sha":"1162f719d711319a2efb2a35566f3bfdadee8bab","head_sha":"e82eb4a098e32c796079ca3915e07487fc4db24c","start_sha":"1162f719d711319a2efb2a35566f3bfdadee8bab"}
```

**Versions:** `GET .../versions` → newest first, paginated (20 by default) [src, `lib/api/merge_request_diffs.rb`]. One version per push, at most 1,000 per MR [doc]; a change of the target branch makes one too, so two versions can share a head. GitLab holds each version's head with a `refs/keep-around/` ref, so `git fetch <sha>` finds it after a force push [src]. `state` is `empty` for the version of an MR without commits. `GET .../versions/:version_id` adds `commits` and `diffs` (rever uses git instead). From 19.7 these count toward a diff read limit of 300 a minute, behind a flag that is off.

```json
[{"id":110,"head_commit_sha":"33e2ee85…","base_commit_sha":"eeb57dff…","start_commit_sha":"eeb57dff…",
  "created_at":"2016-07-26T14:44:48.926Z","state":"collected","real_size":"1","patch_id_sha":"d504412d…"}]
```

## 3. Code

| Question | Answer |
|---|---|
| `refs/merge-requests/N/head` | In the **target** project, also for forks, including private forks [doc, troubleshooting page] |
| After merge or close | Deleted 14 days later [doc]. `.../merge` and train refs go too [src, `app/models/merge_request.rb`]. A reopen or the source branch may still give the code |
| After the deletion | GitLab keeps commits that comments point to (keep-around refs) [src]. Whether `git fetch <remote> <sha>` works for `diff_refs` SHAs is not documented [try] |
| HTTPS auth | Password = token, user name = any non-empty string [doc, `doc/user/profile/personal_access_tokens.md`]. Classic scope `read_repository` (or `api`); fine-grained: Code: Download |
| ssh | The user's ssh key; the API token plays no part |
| Base vs `git merge-base` | `base_sha` is documented as the merge base of source and target; `start_sha` as the target head at version time. So `git merge-base start head` should equal `base`. With several merge bases, or after history rewrites, compare and use `base_sha` [try] |

Fetch limits on GitLab.com count Git over HTTPS as requests (100 a minute, its own bucket on Free).

## 4. Discussions

`GET .../discussions` (`doc/api/discussions.md`), paginated 20 by default, max 100. It returns general comments, diff threads and system notes. It needs a token even on a public project (401 without one). GitLab pages first and hides unreadable notes afterwards, so a page can be short or empty while more follow: go by the header `x-next-page` [src, `lib/api/discussions.rb`]. `GET .../discussions/:discussion_id` for one.

```json
[{"id":"87805b7c…","individual_note":false,"notes":[{"id":1128,"type":"DiffNote","body":"diff comment",
 "author":{"id":1,"username":"root","state":"active"},"system":false,"resolvable":true,"resolved":false,"resolved_by":null,
 "position":{"base_sha":"b5d6…","start_sha":"7c9c…","head_sha":"4803…","old_path":"package.json","new_path":"package.json",
   "position_type":"text","old_line":27,"new_line":27,
   "line_range":{"start":{"line_code":"588440f6…_10_10","type":"new","old_line":null,"new_line":10},
                 "end":{"line_code":"588440f6…_11_11","type":"old","old_line":11,"new_line":11}}},
 "suggestions":[{"id":1,"from_line":27,"to_line":27,"appliable":true,"applied":false,"from_content":"x","to_content":"b"}]}]}]
```

| Field | Meaning |
|---|---|
| `individual_note` | a plain comment, not a thread. A reply turns it into a thread. `type` is null |
| `type` | `DiscussionNote`, `DiffNote`, null |
| `resolvable`, `resolved`, `resolved_by`, `resolved_at` | per note; a thread is resolved when its resolvable notes are |
| `system` | "added 1 commit" and the like; hide or fold. The Discussions API has no `activity_filter` |
| `internal` (`confidential`) | visible from Planner or Reporter up. Never true on diff notes; replies inherit it |
| `position.position_type` | `text` (`old_line`/`new_line`, `line_range`), `image` (`x`, `y`, `width`, `height`), `file` (paths only) |
| `commit_id` | set when the thread was started on one commit |
| `suggestions[]` | `from_line`, `to_line`, `appliable`, `applied`, `from_content`, `to_content` |
| `author.state` | `active`, `blocked`, `deactivated`. A deleted user's notes move to the Ghost User (`@ghost1` on GitLab.com) [doc] |

**Outdated threads.** REST has no flag and no `original_position`. On each push GitLab moves `position` to the new SHAs when the line survives; when it changed, the old `position` stays and a system note "changed this line in version N" is added [src, `app/services/discussions/update_diff_position_service.rb`]. So: outdated when any of the position's three SHAs differs from the MR's `diff_refs` [src, `active?` in `app/models/concerns/diff_positionable_note.rb`]. Moving runs in the background, so right after a push a current thread can look outdated [try]. Projects can auto-resolve outdated threads [doc].

**Suggestion syntax:** a fenced block ` ```suggestion:-N+M ` with offsets from the commented line, up to 200 lines; `-0+0` for one line [doc, `doc/user/project/merge_requests/reviews/suggestions.md`].

## 5. Writing

| Action | Call | Returns |
|---|---|---|
| General comment or thread | `POST .../discussions` `body` | 201 discussion (`POST .../notes` also works, makes `individual_note`) |
| Diff or file thread | `POST .../discussions` `body`, `position[...]` | 201 |
| Reply | `POST .../discussions/:discussion_id/notes` `body` | 201 note |
| Edit | `PUT .../discussions/:discussion_id/notes/:note_id` `body` | 200 |
| Delete | `DELETE` same path | 204 |
| Resolve / unresolve thread | `PUT .../discussions/:discussion_id?resolved=true|false` | 200 discussion |

Always required in `position`: `base_sha`, `start_sha`, `head_sha` (from the latest version), `position_type`; for `text` and `file` both `old_path` and `new_path`.

| Line | `old_line` | `new_line` |
|---|---|---|
| added | omit | set |
| removed | set | omit |
| unchanged, also outside hunks | set | set |

The pair must match a diff line exactly [src].

**Multi-line:** `position[line_range][start]` and `[end]`, each `line_code`, `type` (`new` added, `old` removed, omit for unchanged), `old_line`, `new_line`. rever leaves out `line_code`: GitLab derives it. The documentation knows no `expanded` value. All are formally optional. Send the end line also as `position[old_line]`/`[new_line]` (GitLab's UI does; not documented) [try].

**`line_code` = `<sha1 hex of new_path, else old_path>_<old>_<new>`.** `old` and `new` are the running counters of the unified diff, both always present: on an added line `old` is the number the next old line would have; on a removed line `new` likewise [src]. The doc says only "line number before/after the change".

**Since 19.8** a `text` note without `line_range` gets a one-line range from the server.

**Outside the hunks:** for an unchanged line (`old_line` and `new_line`) of a modified or renamed file, GitLab unfolds the old blob and accepts it. It does not for new or deleted files, binary files, or beyond 1 MB of the old file [src]. A file that is not in the diff has no diff file, so it fails. How the web UI shows such comments, and on which old versions this works: [try]. The permalink image in the suggestions page is named "comment on any diff line" (16.6).

**Whole file:** `position_type=file` with the three SHAs and both paths, no lines. 16.4+ (drafts 17.2+).

**Bad position:** `400`, shaped like `{"message":"400 Bad request - Note {:line_code=>[\"can't be blank\", \"must be a valid line code\"]}"}`, or `position ... must be a commit SHA that exists in the repository`, or `position is incomplete` [src, `app/models/diff_note.rb`, `lib/api/helpers/notes_helpers.rb`]. The exact text depends on the Ruby version: show it, don't match on it [try].

**Quick actions:** GitLab runs and removes commands on their own line in bodies, then strips `\r` and trailing whitespace [doc, "Note body normalization"]. A body with only commands answers `202` with `commands_changes` and no note. rever puts a `\` before a `/` that starts a line outside a code block: the extractor looks for `^/` and a command, and `\/` renders as `/` [src, `lib/gitlab/quick_actions/extractor.rb`; on a real GitLab: [try]].

**Permissions for edit and resolve:** edit and delete own notes (or admin permission on the note). Resolve: Developer or higher, or the MR author [doc]. From 19.7, `PUT` on a note with `resolved` resolves the whole thread (flag, on for GitLab.com).

**Limits:** note about 1,000,000 characters; 5,000 comments per MR; position at most 100 KB on a draft.

## 6. Draft notes

`doc/api/draft_notes.md`, `lib/api/draft_notes.rb`. Own drafts only; no tier.

| Action | Call | Notes |
|---|---|---|
| List | `GET .../draft_notes` | not paginated [src]; includes drafts made in the web UI (same store) |
| Get | `GET .../draft_notes/:id` | |
| Create | `POST .../draft_notes` `note`, `position[...]`, `in_reply_to_discussion_id`, `resolve_discussion`, `commit_id` | same `position` rules as §5 |
| Update | `PUT .../draft_notes/:id` `note`, `position[...]` | the source rejects a request without `note` [src] |
| Delete | `DELETE .../draft_notes/:id` | 204 |
| Publish one | `PUT .../draft_notes/:id/publish` | 204; error 500 |
| Publish | `POST .../draft_notes/bulk_publish` | 204 |

```json
{"id":5,"author_id":23,"merge_request_id":11,"resolve_discussion":false,"discussion_id":null,"note":"Example title",
 "commit_id":null,"line_code":null,"position":{"position_type":"text","base_sha":null,"old_line":null,"new_line":null}}
```

A draft with a position that fits no line can be accepted at create time (no line code check) and fail at publish. Check that the returned `line_code` is not null [try].

| `bulk_publish` parameter | Since | Effect |
|---|---|---|
| none | - | publishes all your drafts, web ones too |
| `note`, `reviewer_state`, `internal` | 19.2 | summary comment; `requested_changes` or `reviewed`; no formal approval. `internal` applies to the summary |
| `ids[]` | 19.7 | only these; unknown ids are ignored; empty publishes none, but still sets state and summary |

Older instances ignore unknown parameters silently [try]: gate on the version (`GET /metadata` → `{"version":"18.1.1-ee",...}`).

- **Notification:** a review publish sends one email per notifiable user with all comments [doc]. The `note` summary is created after that publish, so it may notify separately [src, try].
- **Partial failure:** failed drafts stay, the response is still 204 (bot and service accounts: they are deleted). If `note` fails after publishing, the answer is 422 with the drafts already public. The reviewer state result is not checked [src].
- A draft with a disallowed quick action rejects the whole publish with 403 [src].
- Publishing costs one unit of the comment rate limit per draft, capped at the limit [src].
- Drafts are deleted after all notes are there, and nothing locks a second publish: two at once post everything twice [src]. Before 19.7 the end deletes all of your drafts on the MR, also one saved meanwhile [src].
- A request is worked on for up to 60 s, with the queue up to 150 s [src]: a `POST` waits 65 s in rever.
- At most 200 drafts per MR since 19.6 [src].

**Tried on 2026-12-27** on GitLab CE 19.6.4 and 19.7.0 in containers, with the same answers unless noted:

- `ids` is obeyed on 19.7 and `[]` publishes none. 19.6 ignores it and publishes every draft you have on the MR.
- The position comes back as sent, with `line_range` and for a file. A draft for an older version comes back with the newest version's SHAs and line if its line is unchanged, and as sent if it changed. A general draft has a position of nulls.
- The text is kept, except that a publish turns `\r\n` into `\n` and drops blanks at the end and lines with a known quick action. `/usr/bin` stays.
- 20 drafts take 9 to 11 s. The notes appear one after another, the drafts go together at the end. One email per recipient.
- A second draft reply to the same thread: 400. A reply with `resolve_discussion` leaves a resolved thread resolved; a Reporter gets 400 for it.
- Deleting a draft twice: 204, then 404.

## 7. Verdict

| Action | Call | Notes |
|---|---|---|
| State | `GET .../approvals` | EE: `approved`, `approvals_required`, `approvals_left`, `approved_by`, `user_can_approve`, `user_has_approved`, `require_password_to_approve`. CE: `approved`, `approved_by`, `user_can_approve`, `user_has_approved` |
| Approve | `POST .../approve` `sha`, `approval_password`, `publish_review` (18.6+) | 201 |
| Unapprove | `POST .../unapprove` | 201; 404 if not approved |
| Request changes | `bulk_publish` with `reviewer_state=requested_changes`, `ids[]` empty to publish nothing (19.7+) | before 19.2: GraphQL `mergeRequestRequestChanges(input:{projectPath,iid})` |
| Keep it after a comment: the first draft note already turns `requested_changes` into `review_started` [seen on 19.7.0], so read it before the first upload and send `requested_changes` again; your system note `requested changes` tells that a `review_started` may hide one | withdrawing a request or a re-request leaves no system note | |
| Clear it (a review with `reviewed` lifts your own block too) | approve; or `reviewer_state=reviewed` (19.2+, [src]); or GraphQL `mergeRequestDestroyRequestedChanges` (EE) | |

```json
{"approved":true,"approvals_required":2,"approvals_left":0,"user_can_approve":false,"user_has_approved":true,
 "approved_by":[{"user":{"id":1,"username":"root"},"approved_at":"2016-06-10T04:21:41.050Z"}]}
```

- Always send `sha`: `409` if the head moved ("SHA does not match HEAD of source branch") or the diff changed since [doc].
- Not eligible, wrong password, or already approved: **401** `{"message":"401 Unauthorized"}`, not 403 [src, `lib/api/merge_request_approvals.rb`]. Do not treat it as a bad token; check with `GET /user`.
- **Re-authentication** (Premium): with "require re-authentication to approve", `approval_password` is needed; with SAML enforced the API always fails [doc]. rever should send the user to the web page and never ask for the password.
- **Who may approve:** `user_can_approve` covers rules, author and committer prevention [src]. Planner and higher can be eligible in Premium rules [doc, permissions].
- **Request changes** needs the right to approve (19.6+ for the doc; in the current source too). Without it the state silently becomes `reviewed` [src]. It removes your own approval. Blocking the merge is Premium or Ultimate (GA 17.3) [doc]; the state itself is in the open-source code.
- If the MR already has as many reviewers as the tier allows (one on Free) and you are not one, setting a state may fail silently [src, try]. Read `GET .../reviewers` afterwards.
- No `mergeRequestSetReviewerState` mutation appears in the GraphQL permission list; the names above do.

## 8. My permissions

| Question | Source of truth |
|---|---|
| Approve | `user_can_approve` from `.../approvals` |
| Merge | MR `user.can_merge` (rever does not merge) |
| Comment | GraphQL `project{mergeRequest(iid){userPermissions{createNote canApprove updateMergeRequest}}}`; in REST infer: false only when `discussion_locked` and not a member [src] |
| Resolve | MR author, or access level ≥ 30 (Developer) from `GET /projects/:id` `permissions.project_access` / `group_access` |
| Edit a note | `note.author.id == me.id` |
| Request changes | same as approve |

```json
"permissions":{"project_access":{"access_level":10,"notification_level":3},"group_access":{"access_level":50,"notification_level":3}}
```

Levels: 10 Guest, 15 Planner, 20 Reporter, 25 Security Manager, 30 Developer, 40 Maintainer, 50 Owner. Both entries can be null; whether access through a shared group shows there: [try]. Falling back to "offer it, show the 403" is safer than hiding.

## 9. Limits and errors

GitLab.com limits (`doc/user/gitlab_com/rate_limits.md`); self-managed sets its own.

| Limit | Value |
|---|---|
| Authenticated, Free (in effect) | 5,000 an hour; API burst 100 a minute |
| Premium, Ultimate by plan | announced, not enforced yet |
| Every user | 2,000 API requests a minute |
| Note creation | 60 a minute (not in the headers) |
| `GET /projects/:id` | 400 a minute |

Headers on responses: `RateLimit-Limit`, `-Name`, `-Observed`, `-Remaining`, `-Reset` (unix time); on 429 also `Retry-After` (seconds) and `RateLimit-ResetTime`. Application limits (comments) are not in the headers, so a 429 can come with quota remaining [doc, `doc/administration/settings/user_and_ip_rate_limits.md`].

| Status | Body | Meaning |
|---|---|---|
| 400 | `{"message":"400 (Bad request) \"title\" not given"}` or `{"message":{"field":["..."]}}` | parse `message` as string or object |
| 401 | `{"message":"401 Unauthorized"}` | bad, expired or revoked token, **or** no permission on some calls |
| 403 | `{"error":"insufficient_scope","error_description":"The request requires higher privileges than provided by the access token.","scope":"api read_api"}` | any one listed scope |
| 403 | error `insufficient_granular_scope`, naming the permission (`[Merge Request: Approve]`) | fine-grained token; exact JSON [try]. On public projects a missing permission can instead give an anonymous view |
| 404 | `{"message":"404 Project Not Found"}` | missing **or** hidden from you |
| 409 | SHA mismatch (approve) | reload |
| 429 (app) | `{"message":{"error":"This endpoint has been requested too many times. Try again later."}}` [src] | wait `Retry-After` |
| 429 (Rack) | plain text [src] | same |
| 503 | | honor `Retry-After` |

`insufficient_scope` uses `error`, not `message` (`doc/api/rest/authentication.md`).

## 10. Markdown

`body` and `description` are raw GitLab Flavored Markdown (`doc/user/markdown.md`, `doc/api/markdown.md`).

| Item | Resolve as |
|---|---|
| `@user`, `@group`, `@all` | `<host>/<name>` |
| `!123`, `#123` | `<project web_url>/-/merge_requests/123`, `/-/issues/123`; also `group/project!123`. Not inside code; `\#123` is literal |
| relative links | against the project's web URL; exact base per context [try] |
| `/uploads/<secret>/<filename>` | the project is not in the link. Download with `GET /projects/:id/uploads/:secret/:filename` (17.4+, Guest up, fine-grained: Markdown Upload: Read) |
| `/-/project/<id>/uploads/...` in rendered HTML | same, via `/api/v4/projects/<id>/uploads/...` |

The web URL of an upload may need a session cookie; only the API form takes a token [doc, `doc/security/user_file_uploads.md`]. Group uploads (epics) use the group endpoint.

**Rendered text:** `render_html=true` gives MR `title_html`, `description_html`. REST notes have no HTML field. `POST /markdown` `{"text":..,"gfm":true,"project":"group/project"}` → `{"html":..}` (scope `read_api` or `api`), one request per body. rever renders Markdown itself and only links the references.

## 11. Token scopes

| Use | Classic token | Fine-grained token (19.2+) |
|---|---|---|
| Everything here | `api` (covers git over HTTPS) | Project: Read; Merge Request: Read, Create, Update, Delete, Approve; User: Read; Metadata: Read; Markdown Upload: Read; Code: Download |
| Read only | `read_api` + `read_repository` (ssh remote: `read_api` alone) | the Read ones and Code: Download |

- No classic scope narrower than `api` can write comments. `read_api` allows only `GET`/`HEAD`.
- Fine-grained "Merge Request: Delete" covers deleting your notes, and also deleting an MR. Create covers new threads and replies; Update covers drafts, publishing, edit, resolve. Source: `doc/auth/tokens/fine_grained_access_tokens_rest.md`.
- GraphQL fallback: `mergeRequestRequestChanges` is under Merge Request: Update. Fine-grained queries return null instead of an error.
- A group (19.6+) or self-managed instance can refuse classic tokens after a date, so the account page must accept both.
- `GET /personal_access_tokens/self` reports a token's scopes (`doc/api/personal_access_tokens.md`).

## To try on a real instance

1. Comments outside hunks and multi-line ranges: API accepts, web shows, on the oldest supported version.
2. `line_code` on added and removed lines, renamed files, and drafts (non-null `line_code`).
3. ~~Fetch by SHA after the head ref is deleted.~~ Works (tried 2026-12-24, anonymously, on `gitlab-org/cli` at gitlab.com): of 40 merged MRs from the autumn 33 had no head ref left; the three tried (!4517 to !4519) still came by `head_sha`, `base_sha` was an ancestor of the head in each of four others. `GET .../versions` answers 401 without a token, even on a public project.
4. ~~Which responses carry `ETag`, and whether a 304 counts against the limit.~~ A merge request has a weak `ETag` and answers 304, but the 304 counts against the limit and takes as long (tried 2026-12-24, anonymously, on a public MR at gitlab.com).
5. ~~Request changes on Free.~~ Works on CE when you are the reviewer (tried 2026-12-27): it removes your approval, and `reviewed` lifts it. Open: another reviewer assigned; notifications of a `bulk_publish` summary.
6. Quick action escaping.
7. Error JSON for a bad position and for fine-grained 403.
