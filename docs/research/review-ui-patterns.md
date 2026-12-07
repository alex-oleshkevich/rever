# Review UI patterns: established tools compared with rever

Researched 2026-12-07. Every claim links to a primary source: official docs, official changelogs and blogs, or source code. "Not documented" means no primary source was found. It does not mean the feature is absent.

A few sources needed workarounds:
- graphite.com/blog posts return 404, so they are cited through Wayback copies.
- we.phorge.it returned 403. Phorge facts come from the Phabricator book and the Phorge source.
- blog.jetbrains.com returned 403, so JetBrains facts come from jetbrains.com/help only.

rever's design is taken from `PLAN.md` §2–3 and `mockups/index.html`.

## rever, as designed

- **Layout:**
  - Title bar: project picker, target picker, Submit review (Export review for non-MR targets), settings.
  - Sidebar: Explorer / Changes / History.
  - Centre: one scrolling diff.
  - Right: assistant panel.
  - Status bar: shows only exceptional state.
- **File list:** tree or flat list, viewed mark, file status. §2.5 also lists +/− and comment counts per file, but §3 says "no tags, counts", and the mockup tree shows no counts.
- **Diff:**
  - The MR Overview comes first, then every file in one virtualized list.
  - Sticky, collapsible file headers with a viewed toggle.
  - Unified/split switch (`u`), word diff, whitespace toggle.
  - Expand-context separators; expanded lines are read-only.
  - Generated files are hidden behind "Show generated diff" (mockup).
- **Comments:**
  - `c` comments and `s` suggests; Shift-click selects a range.
  - Every comment is a local draft. There is no "post now".
  - Threads and drafts are inline blocks.
- **Submit:** a popover on the button with a verdict (Comment / Approve / Request changes), a summary and Submit. The mockup popover does not list the drafts.
- **Iterations:**
  - History has commit checkboxes for picking a range, and dots on commits new since your last review.
  - "Show changes since last review" diffs the last reviewed head against the current head.
  - Drafts are re-anchored through `git diff old new`; drafts that can't be mapped become outdated.
- **Keyboard:**
  - `j/k` line, `n/p` change, `]/[` file, `v` viewed then next unviewed file, `u` unified/split.
  - `Ctrl-Shift-P` palette, `Ctrl-P` go to file, `Ctrl-Enter` ask the assistant, `Ctrl-Shift-Enter` submit.
- **AI:** any ACP agent in the right panel. Selected lines become context chips. It is read-only and cannot draft comments.
- **Settings:** a modal dialog (Accounts, Remotes, Agents, Appearance) backed by `settings.json`.

---

## GitHub pull request "Files changed" (new experience)

The new page has been the default since 2026-01-22; classic is still available as an opt-out ([gh-0122]).

- **Layout:**
  - Tabs: review happens in "Files changed".
  - Resizable file tree on the left; a comments side panel and an annotations panel ([gh-0626]).
  - A header progress bar counts viewed files ([gh-rev]).
  - Docked panels beside the diff: Overview (the description), Comments, Merge status, Alerts ([gh-0319]).
- **File list:**
  - A file tree with filters that apply to both the tree and the diffs ([gh-0626]). Folders come before files ([gh-0731]).
  - The tree marks files with comments, errors or warnings ([gh-0626]). A/M/D status markers in the tree: not documented.
  - "Viewed" checkbox in each file header. Checking it collapses the file, and it is cleared if the file changes afterwards ([gh-rev]).
  - In single-file mode, marking a file viewed advances to the next file ([gh-0925]).
  - `linguist-generated` files are respected ([gh-1211]).
- **Diff:**
  - All files are stacked. Single-file mode turns on automatically for large PRs ([gh-0911]).
  - Split/unified sits in the gear menu and applies to every PR ([gh-rev]).
  - Hide whitespace applies to the current PR only and is remembered ([gh-rev]).
  - Hunks expand ([gh-0821]).
  - Word-level highlight: not documented.
- **Comments:**
  - Click `+` on a line; click a line number, then Shift-click or drag for a range ([gh-com]).
  - Since 2025-09-25 you can comment on any line of a changed file, including expanded unchanged lines ([gh-0925]).
  - File-level comments ([gh-com]).
  - Suggestion blocks; `Ctrl/Cmd+G` inserts one ([gh-com], [gh-kb]).
  - Unsent draft comments survive a refresh ([gh-0122]).
- **Pending review:**
  - "Comment" posts one comment immediately. "Start a review" makes it pending; later comments use "Add review comment" ([gh-com]).
  - The submit panel lists the pending comments, with a summary field and a verdict: Comment / Approve / Request changes ([gh-0821], [gh-rev]).
  - `Ctrl/Cmd+Enter` submits ([gh-0821]).
- **Iterations:**
  - The commit selector (`C`) offers all commits, "commits since last review", a subset, or one commit ([gh-1211]).
  - Refresh loads new pushes without reloading the page ([gh-1211]).
  - Viewed resets when the file changes ([gh-rev]).
- **Keyboard:**
  - `?` lists shortcuts. Single-key shortcuts can be turned off in accessibility settings ([gh-kb]).
  - `C` commits, `T` filter, `J/K` next/previous file in single-file mode ([gh-0925]), `P/N` move between commits ([gh-0122]), `i` comments panel, `a` annotations ([gh-kb]).
  - Command palette: `Ctrl/Cmd+K`, with PR-specific commands ([gh-pal]).
  - Key to toggle Viewed: not documented.
- **AI:** Copilot (see below). Copilot change groups cluster a PR's changes (preview, Enterprise and Pro+ only) ([gh-1028]).
- **Settings:** the page's gear menu (diff view, whitespace, minimize comments, compact line height) ([gh-rev], [gh-0626]) plus account settings ([gh-kb]).

[gh-rev]: https://docs.github.com/en/pull-requests/how-tos/review-pull-requests/reviewing-proposed-changes-in-a-pull-request
[gh-com]: https://docs.github.com/en/pull-requests/collaborating-with-pull-requests/reviewing-changes-in-pull-requests/commenting-on-a-pull-request
[gh-kb]: https://docs.github.com/en/get-started/accessibility/keyboard-shortcuts
[gh-pal]: https://docs.github.com/en/get-started/accessibility/github-command-palette
[gh-0626]: https://github.blog/changelog/2025-06-26-improved-pull-request-files-changed-experience-now-in-public-preview/
[gh-0731]: https://github.blog/changelog/2025-07-31-pull-request-files-changed-public-preview-experience-july-31-updates/
[gh-0821]: https://github.blog/changelog/2025-08-21-pull-request-files-changed-public-preview-experience-august-21-updates/
[gh-0911]: https://github.blog/changelog/2025-09-11-pull-request-files-changed-public-preview-experience-september-11-updates/
[gh-0925]: https://github.blog/changelog/2025-09-25-pull-request-files-changed-public-preview-now-supports-commenting-on-unchanged-lines/
[gh-1028]: https://github.blog/changelog/2025-10-28-grouping-changes-in-a-pull-request-with-copilot-in-public-preview/
[gh-1211]: https://github.blog/changelog/2025-12-11-review-commit-by-commit-improved-filtering-and-more-in-the-pull-request-files-changed-public-preview/
[gh-0122]: https://github.blog/changelog/2026-01-22-improved-pull-request-files-changed-page-on-by-default/
[gh-0319]: https://github.blog/changelog/2026-03-19-view-code-and-comments-side-by-side-in-pull-request-files-changed-page/

## GitLab merge request Changes tab

- **Layout:**
  - Overview and Changes tabs. Changes has a file browser, the diff, a **Compare** version control and a **Preferences** menu ([gl-chg], [gl-ver]).
  - Rapid Diffs (server-rendered and streamed) became the default on GitLab.com in 19.4 and went GA in 19.6 ([gl-chg]).
- **File list:**
  - The file browser (`Shift+F`) has Tree view and List view ([gl-chg]).
  - The **Viewed** checkbox (`v`) hides the file until its contents change ([gl-chg]).
  - Lock files, minified files, generated Go and similar files are collapsed by default; the `gitlab-generated` attribute controls this ([gl-chg]).
  - A/M/D icons in the tree: not documented.
- **Diff:**
  - All files are stacked by default. "Show one file at a time" is a preference ([gl-chg]).
  - Inline/side-by-side: `Shift+D` ([gl-sc]).
  - "Show whitespace changes" checkbox ([gl-chg]).
  - Context: "Previous/Next 20 lines" ([gl-chg]).
  - Word-level highlight: not documented.
- **Comments:**
  - Click the comment icon at a line number, or drag for a range. "Comment on this file" in the file header ([gl-sug], [gl-chg]).
  - Suggestions: ` ```suggestion:-0+0 `, up to 100 lines above and below ([gl-sug]).
- **Pending review:**
  - The first comment offers **Start a review** or **Add comment now**; later ones offer **Add to review** ([gl-rev]).
  - `Ctrl+Enter` adds a pending comment; `Shift+Ctrl+Enter` publishes now ([gl-sc]).
  - **Your review** lets you edit drafts, add a summary and choose Comment / Approve / Request changes. Submitting sends one email ([gl-rev]).
  - A pending comment can carry a resolve action that runs on submit ([gl-rev]).
- **Iterations:**
  - Each push creates a diff version, and **Compare** picks any two ([gl-ver]).
  - "Changes since last review" does not exist; the feature request is open ([gl-25559]).
  - `c`/`x` move to the next or previous commit ([gl-sc]).
- **Keyboard:** `]`/`j`, `[`/`k` file; `n`/`p` next or previous open thread; `Ctrl+P` file finder; `v` viewed; `;` expand all; `Shift+D` layout ([gl-sc]).
- **AI:**
  - GitLab Duo Code Review is triggered by assigning `@GitLabDuo` as a reviewer, or runs automatically. It posts inline comments and a summary ([gl-duo]).
  - Duo Chat lives in a right-hand sidebar ([gl-side]).
  - "Explain code" works from a line selection ([gl-chg]).
  - Rules go in `.gitlab/duo/mr-review-instructions.yaml` ([gl-rules]).
- **Settings:** a web Preferences page (whitespace, one file at a time, diff colours) ([gl-pref]) and the in-MR Preferences menu ([gl-chg]).

[gl-chg]: https://docs.gitlab.com/user/project/merge_requests/changes/
[gl-ver]: https://docs.gitlab.com/user/project/merge_requests/versions/
[gl-rev]: https://docs.gitlab.com/user/project/merge_requests/reviews/
[gl-sug]: https://docs.gitlab.com/user/project/merge_requests/reviews/suggestions/
[gl-sc]: https://docs.gitlab.com/user/shortcuts/
[gl-25559]: https://gitlab.com/gitlab-org/gitlab/-/work_items/25559
[gl-duo]: https://docs.gitlab.com/user/duo_agent_platform/flows/foundational_flows/code_review/
[gl-side]: https://docs.gitlab.com/tutorials/left_sidebar/
[gl-rules]: https://docs.gitlab.com/user/gitlab_duo/customize_duo/review_instructions/
[gl-pref]: https://docs.gitlab.com/user/profile/preferences/

## Gerrit (PolyGerrit 3.x)

- **Layout:**
  - The change screen has metadata (including the attention set), submit requirements, actions, and Files / Comments / Checks tabs ([ge-ui]).
  - The header has a "Patchset A vs B" selector ([ge-ui]).
- **File list:**
  - Flat. "Commit Message" is listed first as a file ([ge-ui]).
  - Each row shows status, line counts and comments ([ge-ui]).
  - Reviewed checkbox (`r`); the flag is stored per revision ([ge-rest]).
  - Rows expand to inline diffs: `i` toggles one, `I` toggles all ([ge-keys]).
  - Files whose edits come only from a rebase are skipped, and rebase edits get their own colour ([ge-ui]).
- **Diff:**
  - The diff screen shows one file at a time; `[`/`]` move between files ([ge-keys]).
  - Side-by-side/unified: `m` ([ge-keys]).
  - Context: a preference from 3 lines to the whole file, expandable skipped sections, and `X` to toggle all context ([ge-ui], [ge-dprefs]).
  - Ignore Whitespace: None / Trailing / Leading+Trailing / All ([ge-ui]).
  - Intraline: in the REST API ([ge-diff]); the user docs don't describe it.
- **Comments:**
  - Select code and press `c`, or click a line number ([ge-ui]).
  - File-level comments through the File header ([ge-ui]).
  - "Suggest fix" blocks; the author applies them as a change edit ([ge-sugg]).
  - Comments are resolved or unresolved ([ge-ui]).
- **Drafts:**
  - Every inline comment is a draft. The Reply dialog (`a`) holds the summary, label votes, a list of the pending drafts with links, and attention-set controls. SEND publishes everything ([ge-ui]).
- **Iterations:**
  - Any pair of patchsets can be compared ([ge-ui]).
  - `v`-chords switch the base (`v b` base vs latest, and so on); `R` reloads at the latest patchset ([ge-keys]).
  - "Since my last review": not documented.
  - Attention set: users are added when a new patchset outdates their vote ([ge-att]).
- **Keyboard:**
  - Change screen: `j/k` file, `o`/Enter open, `r` reviewed, `a` reply ([ge-keys]).
  - Diff: `j/k` line, `n/p` chunk, `N/P` thread, `J/K` file with comments, `c` comment, `M` mark reviewed and go to the next unreviewed file, `m` layout, `,` preferences, `?` help ([ge-keys]).
  - A preference disables shortcuts ([ge-prefs]).
- **AI:**
  - Core Gerrit shows plugin-provided suggested fixes while you type a comment ([ge-sugg]), with user toggles in preferences ([ge-prefs]).
  - The ai-code-review plugin posts as a bot user ([ge-aiplug]).
- **Settings:** a Diff Preferences dialog (`,`) ([ge-dprefs]) and a Settings page ([ge-prefs]).

[ge-ui]: https://gerrit-review.googlesource.com/Documentation/user-review-ui.html
[ge-att]: https://gerrit-review.googlesource.com/Documentation/user-attention-set.html
[ge-sugg]: https://gerrit-review.googlesource.com/Documentation/user-suggest-edits.html
[ge-rest]: https://gerrit-review.googlesource.com/Documentation/rest-api-changes.html#set-reviewed
[ge-diff]: https://gerrit-review.googlesource.com/Documentation/rest-api-changes.html#get-diff
[ge-keys]: https://gerrit.googlesource.com/gerrit/+/refs/heads/master/polygerrit-ui/app/services/shortcuts/shortcuts-config.ts
[ge-dprefs]: https://gerrit.googlesource.com/gerrit/+/refs/heads/master/polygerrit-ui/app/elements/shared/gr-diff-preferences/gr-diff-preferences.ts
[ge-prefs]: https://gerrit.googlesource.com/gerrit/+/refs/heads/master/polygerrit-ui/app/elements/settings/gr-preferences/gr-preferences.ts
[ge-aiplug]: https://gerrit.googlesource.com/plugins/ai-code-review/

## Phorge / Phabricator Differential

- **Layout:**
  - The revision page has a "Revision Contents" box (Files, History, Commits, Stack tabs), then every changeset stacked, then the timeline and the comment form ([ph-view]).
  - Above 100 files, files without inlines collapse ([ph-view]).
- **File list:** the Files tab is the table of contents, and a paths panel toggles with `f` ([ph-js]). Per-file reviewed state: not documented.
- **Diff:**
  - All files are stacked ([ph-view]).
  - Side-by-side, switching to unified on small screens (setting: On Small Screens / Always) ([ph-uni]). There is also a per-file menu toggle ([ph-js]).
  - Context links: "Show N Line(s)" and "Show All" ([ph-rend]).
  - Intraline highlighting is always on ([ph-parse]).
  - Whitespace changes are always shown, at low visual weight; there is no mode to pick ([ph-ws]).
- **Comments:**
  - Click a line number, or drag for a range ([ph-inl]).
  - A suggest-edit toggle on the inline ([ph-inline-js]).
  - A "Done" checkbox; for others' inlines, only the revision author can tick it ([ph-done]).
- **Drafts:**
  - Inlines are "Unsubmitted" drafts. One form at the page bottom publishes them all with an optional action such as Accept or Request Changes ([ph-inl], [ph-form]).
  - A floating counter shows "N Unsubmitted" ([ph-js]).
- **Iterations:**
  - The History tab compares any two diffs ([ph-hist]).
  - `/D123/new/` shows "changes since the last action you took" ([ph-view]).
  - Inlines carry forward to new diffs as "ghost" comments ([ph-inl]).
- **Keyboard:** `j/k` change, `J/K` file, `n/p` inline, `c` new inline, `r` reply, `w` Done, `f` paths panel, `h` hide file, `\` open in editor ([ph-js]).
- **AI:** not documented.
- **Settings:** a web Settings app with a Diff Preferences panel (unified mode, older inlines, editor link) ([ph-set]).

[ph-view]: https://github.com/phorgeit/phorge/blob/master/src/applications/differential/controller/DifferentialRevisionViewController.php
[ph-js]: https://github.com/phorgeit/phorge/blob/master/webroot/rsrc/js/application/diff/DiffChangesetList.js
[ph-inline-js]: https://github.com/phorgeit/phorge/blob/master/webroot/rsrc/js/application/diff/DiffInline.js
[ph-uni]: https://github.com/phorgeit/phorge/blob/master/src/applications/settings/setting/PhabricatorUnifiedDiffsSetting.php
[ph-rend]: https://github.com/phorgeit/phorge/blob/master/src/applications/differential/render/DifferentialChangesetHTMLRenderer.php
[ph-parse]: https://github.com/phorgeit/phorge/blob/master/src/applications/differential/parser/DifferentialChangesetParser.php
[ph-ws]: https://github.com/phacility/phabricator/commit/3f8eccdaec
[ph-inl]: https://secure.phabricator.com/book/phabricator/article/differential_inlines/
[ph-done]: https://github.com/phorgeit/phorge/blob/master/src/applications/differential/controller/DifferentialChangesetViewController.php
[ph-form]: https://github.com/phorgeit/phorge/blob/master/src/applications/transactions/view/PhabricatorApplicationTransactionCommentView.php
[ph-hist]: https://github.com/phorgeit/phorge/blob/master/src/applications/differential/view/DifferentialRevisionUpdateHistoryView.php
[ph-set]: https://github.com/phorgeit/phorge/tree/master/src/applications/settings/setting

## Reviewable

- **Layout:** a status bar (Publish), a dockable right sidebar (file matrix, discussion matrix, drafts), stacked per-file diff panels, and a Conclusion panel at the bottom ([rv-rev]).
- **File list:**
  - The file matrix is a tree with one cell per revision ([rv-files]).
  - Renamed-only, vendored and reverted files are grouped automatically ([rv-files]).
  - A per-file Reviewed button records the mark at a specific revision. Marks stay drafts until published ([rv-files]).
- **Diff:**
  - Stacked panels; above "Max diffs displayed" it switches to one file at a time ([rv-files]).
  - Side-by-side or unified, chosen automatically from window width ([rv-files]).
  - Per-file diff bounds: click or drag across revision cells ([rv-files]).
  - Whitespace-only changes can collapse ([rv-files]).
  - Intraline highlight: not documented.
- **Comments:**
  - Click any line, changed or not. File-level and top-level discussions ([rv-disc], [rv-files]).
  - Editing a quoted code block turns it into a suggestion ([rv-files]).
  - Dispositions (Discussing / Satisfied / Blocking / Working / Informing) decide when a discussion is resolved ([rv-disc]).
- **Drafts:**
  - Drafts autosave. Publish sends drafts, review marks and dispositions as one GitHub review ([rv-rev]).
  - The approval level defaults from your marks and dispositions and can be overridden ([rv-rev]).
  - A single draft can be sent alone ([rv-rev]).
- **Iterations:**
  - Each push is an immutable revision ([rv-rev]).
  - On load, "Show Diffs to Review" diffs, per file, from the last revision you reviewed to the latest ([rv-files]).
  - Rebased revisions are matched, and base changes collapse ([rv-files]).
  - Discussions carry forward to the nearest line ([rv-files]).
- **Keyboard:** `?` lists keys. Defaults: `n/p` next unreviewed file, `x` toggle reviewed, `j/k` unreplied comment, `J/K` unresolved comment, `/` filter ([rv-keys]). Users can load a custom JSON keymap ([rv-acct]).
- **AI:** browser-local discussion summaries ([rv-rev]); an MCP server and CLI with agent identities ([rv-agents]). No built-in AI reviewer.
- **Settings:** an account settings dropdown ([rv-acct]) and per-repo `.reviewable/settings.yaml` ([rv-yaml]).

[rv-rev]: https://docs.reviewable.io/reviews
[rv-files]: https://docs.reviewable.io/files
[rv-disc]: https://docs.reviewable.io/discussions
[rv-acct]: https://docs.reviewable.io/accountsettings
[rv-agents]: https://docs.reviewable.io/agents
[rv-keys]: https://reviewable.io/bindings.json
[rv-yaml]: https://github.com/Reviewable/Reviewable/blob/master/docs/admincenter.md

## Graphite

Diamond plus Chat became "Graphite Agent" on 2025-10-07 ([gt-agent]). The PR page was redesigned on 2025-11-19 ([gt-nov]).

- **Layout:**
  - Metadata on top, the file tree on the left of the diff, versions above it, and comments floating to the right of the code ([gt-nov], [gt-redesign]).
  - The Stack section shows the neighbouring PRs; `S` toggles it ([gt-review]).
- **Inbox:** six default sections (Needs your review, Returned to you, …) plus custom filtered sections ([gt-inbox]).
- **File list:**
  - A tree; clicking a file scrolls the stacked diff to it. Added and deleted files are coloured ([gt-review]).
  - `F` toggles the tree ([gt-page]).
  - `linguist-generated` files are hidden by default ([gt-page]).
  - Viewed: `Cmd+Enter` marks a file viewed (changelog, 2024-04) ([gt-0410]); no docs page describes it.
- **Diff:**
  - All files are stacked ([gt-page]).
  - Unified/split and whitespace settings ([gt-eval]).
  - Context expansion and word highlight: not documented.
- **Comments:**
  - Click or drag line numbers, on changed or unchanged lines ([gt-page]).
  - Line menu: Add comment, Suggest change, **Add to chat**, Copy ([gt-page]).
- **Pending review:**
  - `Cmd+Enter` posts a comment now; ticking "Add to review" makes it pending ([gt-page]).
  - The pending count shows on the "Finish review" button ([gt-page]).
  - Verdict keys: `R C` comment, `R N` request changes, `R A` approve ([gt-page]).
- **Iterations:**
  - Each submit is a version. `V` and the Compare dropdown pick any two ([gt-ver]).
  - After an update, a banner offers "hide reviewed changes", which switches to last-reviewed vs latest ([gt-ver]).
- **Keyboard:** `F`, `S`, `V`, `R`-chords, `Cmd+K` search ([gt-page], [gt-inbox]). A complete list: not documented.
- **AI:**
  - Graphite Agent posts inline comments with committable suggestions ([gt-aic]).
  - The Chat panel is on the right of the PR page, and highlighted lines can be asked about ([gt-chat]).
  - Code Tours give a narrated walkthrough beside the diff ([gt-tours]).
- **Settings:** web settings pages ([gt-setup]). Where per-user diff preferences live: not documented.

[gt-agent]: https://web.archive.org/web/2026/https://graphite.com/blog/introducing-graphite-agent-and-pricing
[gt-nov]: https://web.archive.org/web/2026/https://graphite.com/blog/changelog-nov-20
[gt-redesign]: https://web.archive.org/web/2026/https://graphite.com/blog/pr-page-redesign
[gt-0410]: https://web.archive.org/web/2026/https://graphite.com/blog/graphite-updates-4-10-2024
[gt-tours]: https://web.archive.org/web/2026/https://graphite.com/blog/code-tours
[gt-page]: https://graphite.com/docs/pr-page-overview
[gt-review]: https://graphite.com/docs/review-pull-requests
[gt-inbox]: https://graphite.com/docs/use-pr-inbox
[gt-eval]: https://graphite.com/docs/evaluating-tools
[gt-ver]: https://graphite.com/docs/pull-request-versions
[gt-aic]: https://graphite.com/docs/ai-review-comments
[gt-chat]: https://graphite.com/docs/graphite-chat
[gt-setup]: https://graphite.com/docs/ai-reviews-setup

## JetBrains IDEs (IntelliJ IDEA 2026.3): Pull Requests and Merge Requests tool windows

- **Layout:**
  - The tool window has a filterable list. Opening a request shows an overview with the file list and a Timeline tab for top-level comments ([jb-gh], [jb-gl]).
  - Checking out enters Review mode, with gutter markers in the normal editor; "Open in Worktree" is also available ([jb-gh]).
- **File list:**
  - Tree or flat: not documented.
  - GitHub shows a dot on unviewed files ([jb-gh]).
  - Viewed checkbox: synced with GitHub, local only for GitLab, and reset when a later commit changes the file (GitLab) ([jb-gh], [jb-gl]).
  - Setting: "Automatically mark opened files as viewed" ([jb-ghset]).
- **Diff:**
  - One file per diff by default; `Alt+Left/Right` move between files ([jb-diff]).
  - The advanced setting "All-in-One Diff for Code Reviews" puts every file in one scrolling view ([jb-adv]).
  - The generic viewer offers side-by-side/unified, whitespace ignore modes, highlighting by Words / Lines / Characters, and collapse of unchanged fragments ([jb-diff]).
- **Comments:**
  - Click the gutter; drag to make a range. GitLab multi-line comments need GitLab 18.6+ ([jb-gh], [jb-gl]).
  - GitHub suggestions are a ` ```suggestion ` block ([jb-gh]).
- **Pending review:**
  - GitHub: "Add Single Comment" or "Start Review", then Submit with Approve / Request changes / Comment ([jb-gh]).
  - GitLab: "Save as draft", then Submit Review with Approve or Submit ([jb-gl]).
- **Iterations:** "Changes from" filters to one commit ([jb-gl]). Version compare or "since last review": not documented.
- **Keyboard:** `Ctrl+D` diff, `F4` source, `Ctrl+Alt+Up/Down` previous/next comment ([jb-gh]); `F7`/`Shift+F7` next/previous difference ([jb-diff]); `Ctrl+Shift+A` Find Action ([jb-find]).
- **AI:**
  - AI Assistant can summarise a GitHub PR when you open it ([jb-ai]).
  - Self-Review covers local changes only ([jb-ai]).
  - AI inside the review UI: not documented.
- **Settings:** the Settings dialog (`Ctrl+Alt+S`): Diff & Merge, GitHub, GitLab and Advanced Settings pages ([jb-dm], [jb-ghset], [jb-adv]).

[jb-gh]: https://www.jetbrains.com/help/idea/work-with-github-pull-requests.html
[jb-gl]: https://www.jetbrains.com/help/idea/work-with-gitlab-merge-requests.html
[jb-diff]: https://www.jetbrains.com/help/idea/comparing-file-versions.html
[jb-adv]: https://www.jetbrains.com/help/idea/advanced-settings.html
[jb-dm]: https://www.jetbrains.com/help/idea/settings-tools-diff-and-merge.html
[jb-ghset]: https://www.jetbrains.com/help/idea/settings-version-control-github.html
[jb-ai]: https://www.jetbrains.com/help/ai-assistant/ai-in-vcs-integration.html
[jb-find]: https://www.jetbrains.com/help/idea/searching-everywhere.html

## VS Code GitHub Pull Requests extension (v0.184.0)

- **Layout:**
  - A GitHub activity-bar container with PR query trees ([vs-pkg]).
  - A checked-out PR adds "Changes in Pull Request" and a Description webview ([vs-pkg], [vs-gh]).
- **File list:**
  - `githubPullRequests.fileListLayout`: tree (default) or flat ([vs-pkg]).
  - Viewed checkboxes in the tree, including whole folders; the state is synced with GitHub ([vs-cl], [vs-model]).
  - `hideViewedFiles` setting ([vs-pkg]).
- **Diff:**
  - On checkout the multi-diff editor opens with all files stacked (`focusedMode: multiDiff`). A per-file diff editor is also available ([vs-pkg]).
  - Inline / Side by Side / Automatic (inline below a width breakpoint) ([vs-stage]).
  - "Collapse Unchanged Regions" ([vs-stage]).
  - `diffEditor.ignoreTrimWhitespace` ([vs-193]).
- **Comments:**
  - Gutter `+` on a line or selection ([vs-sugg]).
  - "Make a Suggestion" (`Ctrl/Cmd+K M`) ([vs-sugg], [vs-pkg]).
  - File comments ([vs-pkg]).
- **Pending review:**
  - "Start Review", "Add Review Comment", or a single "Add Comment"; `defaultCommentType` picks the default ([vs-pkg]).
  - Submit from the Description with Comment / Approve / Request Changes ([vs-gh]).
- **Iterations:** "Show Changes Since Last Review" / "Show All Changes" on the PR node. The button appears when there are commits newer than your review ([vs-pkg], [vs-cl]).
- **Keyboard:** few default bindings. Commands such as `pr.markFileAsViewed` and `pr.goToNextDiffInPr` are unbound and run from the command palette ([vs-pkg]).
- **AI:**
  - Copilot Chat tools `#activePullRequest` / `#openPullRequest` ([vs-cl]).
  - "Apply Suggestion Using AI" ([vs-pkg]).
  - Copilot can be requested as a reviewer ([vs-cl]).
- **Settings:** `settings.json` / Settings UI, `githubPullRequests.*` keys ([vs-pkg]).

[vs-pkg]: https://github.com/microsoft/vscode-pull-request-github/blob/main/package.json
[vs-cl]: https://github.com/microsoft/vscode-pull-request-github/blob/main/CHANGELOG.md
[vs-model]: https://github.com/microsoft/vscode-pull-request-github/blob/main/src/github/pullRequestModel.ts
[vs-sugg]: https://github.com/microsoft/vscode-pull-request-github/blob/main/documentation/suggestAChange.md
[vs-gh]: https://code.visualstudio.com/docs/sourcecontrol/github
[vs-stage]: https://code.visualstudio.com/docs/sourcecontrol/staging-commits
[vs-193]: https://code.visualstudio.com/updates/v1_93

## Zed: git panel and project diff

- **Layout:**
  - Panels sit in docks, and the Project Diff is an editor tab ([zd-git]).
  - Since 2026-04-22 the agent panel defaults to the left dock and the project and git panels to the right. Existing users must opt in to this layout ([zd-par], [zd-def]).
- **File list (git panel):**
  - Staging checkboxes and Tracked/Untracked sections ([zd-git]).
  - Flat by default, with an optional tree (`git_panel.tree_view`) ([zd-tree]).
  - Status shown by icon or label colour; per-file +/− counts (`diff_stats`, on by default) ([zd-def]).
  - "Compare Against Base" lists files changed since a base branch (2026-11-05) ([zd-base]).
  - Viewed mark: not documented.
- **Diff:**
  - The Project Diff stacks every changed file as excerpts in one multibuffer, with per-hunk staging ([zd-git]).
  - Split is the default since v0.224, falling back to unified below `minimum_split_diff_width` ([zd-split], [zd-def]).
  - Word diff is on by default ([zd-git]).
  - Excerpt context expands (`excerpt_context_lines`, `editor::ExpandExcerpts`) ([zd-def], [zd-act]).
  - Whitespace toggle: not documented.
  - `git::DiffBranch` opens "Changes since {branch}" ([zd-bd]).
- **Comments:** none in shipped builds. Behind the `diff-review` flag, which is off even for staff, there are local hunk comments and "Send Review to Agent" ([zd-flag], [zd-46669]).
- **Keyboard:** `ctrl-g d` diff, `space` stage, `cmd-y`/`alt-y` stage and next, `shift-enter` expand excerpts ([zd-git], [zd-km]); `Ctrl/Cmd-Shift-P` command palette ([zd-start]).
- **AI:**
  - "Review Changes" opens agent edits as a multibuffer with keep/reject per hunk ([zd-agent]).
  - `git::ReviewDiff` starts an agent thread on the branch diff ([zd-pd]).
- **Settings:** the Settings Editor UI (`Ctrl/Cmd-,`) or `settings.json` ([zd-git], [zd-all]).

[zd-git]: https://zed.dev/docs/git
[zd-par]: https://zed.dev/blog/parallel-agents
[zd-def]: https://github.com/zed-industries/zed/blob/main/assets/settings/default.json
[zd-tree]: https://github.com/zed-industries/zed/pull/44089
[zd-base]: https://github.com/zed-industries/zed/pull/66482
[zd-split]: https://zed.dev/blog/split-diffs
[zd-act]: https://github.com/zed-industries/zed/blob/main/crates/editor/src/actions.rs
[zd-bd]: https://github.com/zed-industries/zed/blob/main/crates/git_ui/src/branch_diff.rs
[zd-flag]: https://github.com/zed-industries/zed/blob/main/crates/feature_flags/src/flags.rs
[zd-46669]: https://github.com/zed-industries/zed/pull/46669
[zd-km]: https://github.com/zed-industries/zed/blob/main/assets/keymaps/default-macos.json
[zd-start]: https://zed.dev/docs/getting-started
[zd-agent]: https://zed.dev/docs/ai/agent-panel.md
[zd-pd]: https://github.com/zed-industries/zed/blob/main/crates/git_ui/src/project_diff.rs
[zd-all]: https://zed.dev/docs/reference/all-settings.md

## Desktop git clients: Sublime Merge, Fork, Tower

None of the three has inline review comments. Tower supports only general PR comments ([tw-pr]).

**Sublime Merge**
- **Layout:** Locations / Commits / Files columns, plus a Details pane ([sm-gs]).
- **Files:** the sidebar switches between changed files and all files ([sm-dl]).
- **Diff:**
  - A commit shows "all changed files and their associated diffs" in one view ([sm-gs]).
  - Side-by-side and character diffs ([sm-home]).
  - Drag a hunk edge to change context, or toggle the full file ([sm-ctx]).
  - Ignore whitespace ([sm-dl]).
- **History:** select two or more commits to diff the first against the last ([sm-faq]).
- **Staging:** file, hunk or lines ([sm-gs]).
- **Keyboard:**
  - `Ctrl/Cmd+P` command palette ([sm-gs]).
  - Keymaps and palette entries are JSON files under `Packages/User` ([sm-kb], [sm-cp]).
- **Settings:** a preferences dialog ([sm-dl]).
- **AI:** not documented.

**Fork**
- **Layout:** a sidebar, the commit list, and commit details with Changes / File Tree tabs ([fk-rn]).
- **Files:** tree or combined list ([fk-rn], [fk-rnw]).
- **Diff:**
  - Side-by-side, and token-based intraline highlighting ([fk-rnw]).
  - A context-size dropdown and "show entire file" ([fk-rn]).
  - Ignore whitespace ([fk-rn]).
  - Stacked vs per-file: not documented.
- **History:** select two commits, or two branches, to compare ([fk-rn], [fk-rnw]).
- **Keyboard:** Quick Launch palette, `Ctrl/Cmd+P` ([fk-ql]).
- **AI:** branch and SHA-range code review with Claude Code or Codex, with prompts set in Integration preferences ([fk-rn]).
- **Settings:** a Preferences window ([fk-rn]).

**Tower**
- **Layout:** sidebar views (Working Copy, History, Pull Requests, Branches Review), each a list with details ([tw-ov], [tw-kb]).
- **Files:**
  - Modified files flat, modified files as a tree, or all files as a tree.
  - Status letters (M/D/A/R…) ([tw-insp]).
- **Diff:**
  - Working copy: one file at a time ([tw-ov]).
  - A commit changeset is a stack of collapsible files, collapsed by default ([tw-cd]).
  - Word highlighting and a Show/Ignore Whitespace button ([tw-insp]).
  - A built-in split view: not documented.
- **History:** select two commits, then Compare. The result opens in an external diff tool ([tw-cmp]).
- **Keyboard:** Quick Actions palette, `Cmd+Shift+A` / `Alt+Shift+A` ([tw-qa]).
- **AI:** AI commit messages through the installed Claude Code or Codex CLI ([tw-16]). AI review: not documented.
- **Settings:** a Settings window with tabs ([tw-16]).

[sm-gs]: https://www.sublimemerge.com/docs/getting_started
[sm-dl]: https://www.sublimemerge.com/download
[sm-home]: https://www.sublimemerge.com/
[sm-ctx]: https://www.sublimemerge.com/docs/diff_context
[sm-faq]: https://www.sublimemerge.com/docs/faq
[sm-kb]: https://www.sublimemerge.com/docs/key_bindings
[sm-cp]: https://www.sublimemerge.com/docs/command_palette
[fk-rn]: https://git-fork.com/releasenotes
[fk-rnw]: https://git-fork.com/releasenoteswin
[fk-ql]: https://fork.dev/blog/posts/quick-launch/
[tw-ov]: https://www.git-tower.com/help/guides/first-steps/tower-overview/mac
[tw-kb]: https://www.git-tower.com/help/mac/faq-and-tips/keyboard-shortcuts
[tw-insp]: https://www.git-tower.com/help/guides/working-copy/inspect-changes/mac
[tw-cd]: https://www.git-tower.com/help/guides/commit-history/commit-details/mac
[tw-cmp]: https://www.git-tower.com/help/mac/commit-history/compare-branches-revisions
[tw-qa]: https://www.git-tower.com/help/guides/manage-repositories/quick-actions/mac
[tw-pr]: https://www.git-tower.com/help/guides/pull-requests/working-with-prs/mac
[tw-16]: https://www.git-tower.com/blog/tower-mac-16

## AI review assistants with a chat surface

**GitHub Copilot code review and Copilot Chat**
- **Review:**
  - Requested as a reviewer from the PR sidebar ([cp-how]).
  - Posts a normal review of type "Comment" with inline comments and suggested changes, which can be batched into one commit ([cp-how]).
  - Copilot does not see replies ([cp-how]).
- **Iterations:** no automatic re-review on push, unless a ruleset sets "Review new pushes" ([cp-how]).
- **Chat:**
  - The Copilot icon at the top right of the PR opens a chat panel with the PR as context ([cp-chat]).
  - "Ask about this diff" from a file's actions menu scopes the chat to that file, or to a Shift-clicked line range ([cp-chat]).
- **Config:** repo files `.github/copilot-instructions.md` and `AGENTS.md`, plus rulesets ([cp-how], [cp-con]).

**CodeRabbit**
- **In the PR:**
  - A walkthrough comment and inline comments with severity and committable `suggestion` blocks ([cr-walk], [cr-ov], [cr-rev]).
  - Chat by mentioning `@coderabbitai` ([cr-chat]).
  - Incremental reviews on each push ([cr-when]).
- **CodeRabbit Explain (preview web workspace):**
  - Left rail in Layers or Files mode; a right panel that shows review context or chat, one at a time ([cr-nav]).
  - Viewed marks, synced to GitHub ([cr-nav]).
  - Split (default) or unified; context in steps of 20 lines; a whitespace filter ([cr-diff]).
  - Pending review with Approve / Comment / Request changes ([cr-rev]).
  - Snapshots per review run, and per-finding remains/addressed status on re-review ([cr-snap], [cr-find]).
  - Keys: `J/K` layer, `L/H` file, `C` comment, `U` unified/split, `Z` focus, `Cmd/Ctrl+K` palette ([cr-nav]).
- **Settings:** `.coderabbit.yaml` and the web app; the repo file takes precedence ([cr-conf]).

[cp-how]: https://docs.github.com/en/copilot/how-tos/copilot-on-github/use-copilot-agents/copilot-code-review
[cp-con]: https://docs.github.com/en/copilot/concepts/agents/code-review
[cp-chat]: https://docs.github.com/en/copilot/tutorials/explore-pull-requests
[cr-walk]: https://docs.coderabbit.ai/pr-reviews/walkthroughs.md
[cr-ov]: https://docs.coderabbit.ai/guides/code-review-overview.md
[cr-chat]: https://docs.coderabbit.ai/guide/chat.md
[cr-when]: https://docs.coderabbit.ai/pr-reviews/when-reviews-run.md
[cr-nav]: https://docs.coderabbit.ai/change-stack/navigation.md
[cr-diff]: https://docs.coderabbit.ai/change-stack/reading-diffs.md
[cr-rev]: https://docs.coderabbit.ai/change-stack/reviewing.md
[cr-snap]: https://docs.coderabbit.ai/change-stack/snapshots.md
[cr-find]: https://docs.coderabbit.ai/change-stack/findings.md
[cr-conf]: https://docs.coderabbit.ai/configuration/index.md

---

## 1. Comparison table

Key: Y = yes, N = no, ? = not documented, — = not applicable. Sources are in the sections above. "CR" means CodeRabbit Explain. Sublime Merge, Fork and Tower share one column (SM / Fork / Tower).

| Pattern | GitHub | GitLab | Gerrit | Phorge | Reviewable | Graphite | JetBrains | VS Code ext | Zed | SM / Fork / Tower | Copilot | CR | **rever** |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| All files in one scroll | Y | Y | inline expand | Y | Y | Y | opt-in setting | Y (multi-diff) | Y | Y / ? / collapsed | — | ? | **Y** |
| One-file mode | auto for big PRs | pref | Y (diff screen) | ? | auto above limit | ? | default | Y | Y | ? / ? / working copy | — | ? | **N** |
| Unified + split | Y | Y | Y | Y | Y | Y | Y | Y | Y | Y / Y / external | — | Y | **Y** |
| Auto-unified when narrow | ? | ? | ? | Y | Y | ? | ? | Y | Y | ? | — | ? | **N** |
| Word / intraline highlight | ? | ? | API only | Y | ? | ? | Y | ? | Y | Y / Y / Y | — | ? | **Y** |
| Whitespace toggle | Y (per PR) | Y | Y (4 modes) | N | Y | Y | Y | Y | ? | Y / Y / Y | — | Y | **Y** |
| Context expansion | Y | 20 lines | Y + whole file | Y | Y | ? | Y | Y | Y | Y / Y / full file | — | 20 lines | **Y (read-only)** |
| Comment on expanded or unchanged lines | Y (2025-09) | ? | ? | ? | Y | Y | ? | ? | — | — | — | ? | **N** |
| Tree / flat toggle | tree | Y | flat | panel | tree | tree | ? | Y | Y | ? / Y / Y | — | Y | **Y** |
| Per-file viewed | Y | Y (hides file) | Y (per patchset) | ? | Y (per revision) | Y | Y | Y | ? | — | — | Y | **Y** |
| Viewed resets on change | Y | Y | per patchset | — | per revision | ? | GitLab Y | ? | — | — | — | ? | **Y** |
| Generated files collapsed | Y | Y | ? | ? | vendored group | Y | ? | ? | ? | — | — | ? | **Y (mockup)** |
| Multi-line comments | Y | Y | Y | Y | ? | Y | Y | Y | — | — | Y | Y | **Y** |
| Suggestion blocks | Y | Y | Y | Y | Y | Y | GitHub | Y | — | — | Y | Y | **Y** |
| File-level comments | Y | Y | Y | ? | Y | ? | ? | Y | — | — | — | Y | **N** |
| Batched review with verdict | Y | Y | Y (votes) | Y (actions) | Y | Y | Y | Y | — | — | Comment only | Y | **Y** |
| "Post now" single comment | Y | Y | N | N | Y | Y | Y | Y | — | — | — | ? | **N** |
| Drafts listed or counted at submit | Y (list) | Y (edit) | Y (list) | counter | Drafts panel | count on button | ? | ? | — | — | — | ? | **N** |
| Compare pushes / versions | N (commits) | Y | Y | Y | Y | Y | N | N | N | — | — | snapshots | **N (commits)** |
| Changes since last review | Y | N | ? | Y | Y | Y | ? | Y | — | — | — | incremental | **Y** |
| Pick commit or range | Y | per commit | — | ? | Y | ? | one commit | Y | ? | Y / Y / Y | — | ? | **Y** |
| Next/previous thread keys | ? | n/p | N/P | n/p | j/k, J/K | ? | Ctrl+Alt+↑/↓ | ? | — | — | — | ? | **N** |
| List of unresolved threads | Conversations menu | ? | Comments tab | List Inlines | Discussion matrix | ? | ? | ? | — | — | — | Comments tab | **N** |
| Single-key shortcuts | Y (can disable) | Y (can disable) | Y (can disable) | Y | Y (JSON remap) | Y | N | N | N | ? | — | Y | **Y** |
| Command palette | Ctrl+K | ? | ? | ? | Y | Cmd+K search | Ctrl+Shift+A | Y | Y | Y / Y / Y | — | Cmd+K | **Y** |
| `?` shortcut help | Y | ? | Y | ? | Y | footer list | — | — | — | ? | — | Y | **N** |
| AI chat placement | right panel (Copilot) | right sidebar (Duo) | — | — | — | right panel | PR summary | Copilot Chat view | left dock (new default) | — / settings-driven review / — | right panel | right panel | **right panel** |
| AI posts review comments | Copilot | Duo | plugin | N | N | Y | N | via Copilot | N | — / ? / — | Y | Y | **N (by design)** |
| Settings model | gear menu + account | web prefs + MR menu | dialog + page | web page | dropdown + YAML | web pages | dialog | settings.json | UI + settings.json | dialog + JSON / window / window | repo files | YAML + web | **dialog + settings.json** |

## 2. Assessment

### Where rever matches the norm

- **Every file in one scrolling diff.** GitHub ([gh-0911]), GitLab ([gl-chg]), Phorge ([ph-view]), Reviewable ([rv-files]), Graphite ([gt-page]), Zed ([zd-git]), the VS Code multi-diff editor ([vs-pkg]) and Sublime Merge ([sm-gs]).
- **Viewed toggle in the file header that resets when the file changes.** GitHub ([gh-rev]), GitLab ([gl-chg]) and JetBrains with GitLab ([jb-gl]). Gerrit ([ge-rest]) and Reviewable ([rv-files]) tie the mark to a revision.
- **`v` marks viewed and moves to the next unviewed file.** Gerrit `M` ([ge-keys]), GitHub single-file mode ([gh-0925]), Reviewable `n` ([rv-keys]).
- **Batched review with a Comment / Approve / Request changes verdict.** GitHub ([gh-rev]), GitLab ([gl-rev]), Reviewable ([rv-rev]), Graphite ([gt-page]), JetBrains ([jb-gh]), VS Code ([vs-gh]), CodeRabbit Explain ([cr-rev]).
- **Changes since my last review.** GitHub's commit selector ([gh-1211]), the VS Code extension ([vs-pkg]), Graphite ([gt-ver]), Reviewable ([rv-files]), Phorge `/new/` ([ph-view]). GitLab lacks it and has an open request ([gl-25559]), so rever is on the better side here.
- **Commit checkboxes to pick a range.** The GitHub commit selector ([gh-1211]), Sublime Merge ([sm-faq]), Fork ([fk-rn]), Tower ([tw-cmp]).
- **Word diff on by default.** Zed ([zd-git]), Phorge ([ph-parse]), Sublime Merge ([sm-home]), Fork ([fk-rnw]), Tower ([tw-insp]).
- **Overview as the first item in the diff.** Gerrit lists "Commit Message" first ([ge-ui]); Phorge puts revision contents above the changesets ([ph-view]); GitHub has a docked Overview panel ([gh-0319]).
- **Generated files hidden behind a reveal.** GitHub ([gh-1211]), GitLab ([gl-chg]), Graphite ([gt-page]).
- **The assistant in a right-hand panel, fed selected lines.** Copilot "Ask about this diff" ([cp-chat]), Graphite Chat and "Add to chat" ([gt-chat], [gt-page]), CodeRabbit Explain ([cr-nav]), GitLab Duo sidebar ([gl-side]). Zed is the outlier: it moved its agent panel to the left in 2026 ([zd-par]).
- **Command palette and keys over visible buttons.** Sublime Merge ([sm-gs]), Fork ([fk-ql]), Tower ([tw-qa]), Zed ([zd-start]), JetBrains Find Action ([jb-find]), GitHub `Ctrl+K` ([gh-pal]), CodeRabbit Explain ([cr-nav]).
- **Settings dialog backed by a JSON file.** Zed (Settings UI and `settings.json`) ([zd-git]), the VS Code extension ([vs-pkg]), Sublime Merge (dialog and JSON keymaps) ([sm-kb], [sm-dl]).
- **Explorer that shows the whole repo, not just changed files.** Tower's "all files as a tree" ([tw-insp]), Sublime Merge's "all files" sidebar mode ([sm-dl]).

### Where rever differs on purpose (and whether that's justified)

- **Every comment is a draft; there is no "post now".**
  - Gerrit ([ge-ui]) and Phorge ([ph-inl]) work the same way. GitHub ([gh-com]), GitLab ([gl-rev]), Graphite ([gt-page]), JetBrains ([jb-gh]) and Reviewable ([rv-rev]) offer both.
  - Justified: it is simpler, and it gives atomic GitHub submits.
  - The cost: a quick reply in an existing thread waits for Submit.
- **Expanded context is read-only.**
  - GitHub has allowed comments on any line of a changed file since 2025-09-25 ([gh-0925]). Reviewable ([rv-disc]) and Graphite ([gt-page]) allow comments on unchanged lines too.
  - Partly justified. It is still right for forges whose APIs reject such lines. For GitHub, the premise in PLAN §5 should be re-checked against the current API.
- **No push or version picker; commits only.**
  - Gerrit ([ge-ui]), GitLab ([gl-ver]), Graphite ([gt-ver]), Reviewable ([rv-rev]), Phorge ([ph-hist]) and CodeRabbit ([cr-snap]) all compare iterations.
  - Weakly justified. Agents often force-push or rebase, and then the commit list no longer shows what changed between pushes. rever's head-to-head "since last review" diff covers only the most recent case. Gerrit hides edits that come only from a rebase ([ge-ui]), and Reviewable collapses base changes ([rv-files]).
- **No counts anywhere.**
  - Graphite counts pending comments on its Finish button ([gt-page]); Phorge shows "N Unsubmitted" ([ph-js]); GitHub has a viewed-progress bar ([gh-rev]); Zed shows per-file +/− ([zd-def]).
  - Not justified for drafts. A submit that silently publishes an unknown number of comments, some possibly in collapsed files, is a correctness risk, not visual noise.
  - PLAN §2.5 (per-file +/− and comment counts) also contradicts §3 ("no counts").
- **The assistant cannot draft comments.**
  - Copilot ([cp-how]), Graphite Agent ([gt-aic]), CodeRabbit ([cr-ov]) and GitLab Duo ([gl-duo]) all post review comments.
  - Justified by D4: the reviewer owns the review. GitLab Duo can even approve in beta ([gl-duo]), which is the failure mode rever avoids.
- **No one-file-at-a-time mode.**
  - GitHub switches to it for large PRs ([gh-0911]), and Reviewable does above its limit ([rv-files]). Both did it for rendering cost.
  - Justified, provided rever meets its virtualization budget (PLAN §8). Zen mode and `]`/`[` cover the focus use case.
- **Hand-back to agents through Export review.**
  - Zed's flagged "Send Review to Agent" ([zd-46669]) and Fork's agent-run branch reviews ([fk-rn]) point the same way.
  - Justified. No forge tool covers branches that are not MRs.

### Patterns rever is missing that it should adopt

1. **List the pending drafts in the Submit popover**, each linking to its location, and flag outdated ones. Gerrit's Reply dialog ([ge-ui]), GitHub's submit panel ([gh-0821]), GitLab's "Your review" ([gl-rev]). At the least, show that drafts exist on the Submit button, as Graphite ([gt-page]) and Phorge ([ph-js]) do.
2. **A list of previous heads ("versions") with an any-two compare that hides rebase-only changes.** Gerrit ([ge-ui]), GitLab ([gl-ver]), Graphite ([gt-ver]), Reviewable ([rv-files]), Phorge ([ph-hist]).
3. **Next/previous thread keys and a jump list of unresolved threads.**
   - Keys: Gerrit `N/P` ([ge-keys]), GitLab `n/p` ([gl-sc]), Phorge `n/p` ([ph-js]), Reviewable `J/K` ([rv-keys]), JetBrains `Ctrl+Alt+↑/↓` ([jb-gh]).
   - Lists: Gerrit's Comments tab ([ge-ui]), GitHub's Conversations menu ([gh-com]), Reviewable's discussion matrix ([rv-rev]).
   - A palette entry "Go to thread…" fits rever's no-visible-buttons rule.
4. **File-level comments** from the file right-click menu. GitHub ([gh-com]), GitLab ([gl-chg]), Gerrit ([ge-ui]), Reviewable ([rv-files]), VS Code ([vs-pkg]), CodeRabbit ([cr-rev]).
5. **Comments on expanded lines where the forge accepts them.** GitHub ([gh-0925]). Keep them read-only for Forgejo and Gitea until verified.
6. **Fall back to unified when the diff pane is narrow**, which matters because the assistant panel takes 340 px. Phorge ([ph-uni]), Reviewable ([rv-files]), Zed `minimum_split_diff_width` ([zd-def]), VS Code "Automatic" ([vs-stage]).
7. **Collapse a file when it is marked viewed, plus a "hide viewed" option.** GitHub collapses ([gh-rev]), GitLab hides ([gl-chg]), the VS Code extension has `hideViewedFiles` ([vs-pkg]).
8. **Show in the status bar when whitespace is hidden.** It is an exceptional, persistent state, which fits rever's status-bar rule. The mockup has only "Hide whitespace changes" in the palette, with no "Show" entry. GitHub remembers the choice per PR ([gh-rev]); Tower uses a visible toggle ([tw-insp]).
9. **Turn an assistant answer into a draft comment, by user action only.** It keeps D4: the agent never posts. It mirrors how Graphite ([gt-chat]) and Copilot ([cp-how]) land AI output as review comments.
10. **`?` shortcut sheet and a switch to turn off single-key shortcuts.** `?`: GitHub ([gh-kb]), Gerrit ([ge-keys]), Reviewable ([rv-keys]), CodeRabbit ([cr-nav]). Off switch: GitHub ([gh-kb]), GitLab ([gl-sc]), Gerrit ([ge-prefs]). rever's `j/k/c/s/v/u` are single keys, and keymap editing is cut from v1.
11. **Decide "generated" from `.gitattributes`** (`linguist-generated`, `gitlab-generated`) rather than a hard-coded list. GitHub ([gh-1211]), GitLab ([gl-chg]), Graphite ([gt-page]).

### Patterns to avoid

- **Marking files viewed just because they were opened.** JetBrains option ([jb-ghset]), Gerrit "Mark Reviewed" preference ([ge-dprefs]). In a stacked, scrolling diff, scrolling past a file would mark it, which makes the mark meaningless.
- **One diff window per file by default, with stacking hidden in an advanced setting.** JetBrains ([jb-diff], [jb-adv]).
- **Switching layout automatically because the renderer can't cope.** GitHub's large-PR single-file mode ([gh-0911]) and Reviewable's max-diffs limit ([rv-files]). rever should meet PLAN §8 instead.
- **AI that approves, or whose verdict looks like a human's.** GitLab Duo beta can approve or request changes ([gl-duo]); Copilot can be configured to approve ([cp-con]).
- **AI reviews pinned to a stale snapshot while actions go to the live PR.** CodeRabbit needed a freshness indicator and a merge refusal for this ([cr-snap]). rever's "Submit always uses the current head" plus draft re-anchoring is the safer model.
- **Publishing drafts you didn't make here.** GitLab `bulk_publish` sends all of your drafts on the MR ([gl-rev]). PLAN §6 already lists them before submit; keep that.
- **Banners for state changes.** Graphite's "hide reviewed changes" banner ([gt-ver]). rever's no-banner rule is right; put the same action in History ("Select new since last review") and the palette, as planned.
- **Diff views that hand off to an external tool.** Tower's commit and branch compare ([tw-cmp]). Keep every comparison inside the review surface.
