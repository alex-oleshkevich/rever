# rever features

| Status | Meaning |
|---|---|
| 📋 | todo |
| 🚧 | building |
| ✅ | done |
| ❌ | cancelled |

Epics are listed in build order. Each delivers one usable piece and needs only the epics listed under **Needs**, all of which come earlier. Size is a rough guide: S is days, M about a week, L two to three weeks, XL a month or more. Design lives in [PLAN.md](PLAN.md), [docs/architecture.md](docs/architecture.md) and [mockups/index.html](mockups/index.html); PLAN §11 groups the epics into milestones.

## E0. gpui spike, go/no-go (L)

Proves gpui-component's `Diff` and the toolchain before anything else is built. Creates the workspace and the `justfile`. Needs: nothing.

- ✅ Render the stress fixture (2,000 files, a 50k-line file, a 20k-character line) in `diff::Diff`, unified and split, fed from a stub of core state through `watch`
- ✅ Sticky file header, text selection, a composer annotation that grows while typing
- 📋 IME input in the composer
- ✅ Tree-sitter colors for both sides through `with_syntax_highlighter`, word diff on; memory and frame time measured (span highlights measured too, and rejected)
- ✅ Confirm the `DiffState` calls that keep scroll and selection (annotations, highlights, collapse), whether word diff runs off the main thread, and whether `Diff` has a leading slot for the Overview
- ✅ `state()` and `shutdown()` driven from `TestAppContext`
- ✅ Frame-time bench on Linux
- 📋 An unsigned build that starts on Windows
- ❌ The macOS build and the git version Xcode ships: left out of E0
- ✅ Go/no-go written into PLAN §13 (D27: go on Linux)

## E1. Core loop and settings (M)

The Elm-style core with nothing but settings in it. Needs: nothing.

- ✅ `rever-model` with `Msg`, `State`, `Effect` and a pure `update`; `rever-core` with `Core::start`, `send`, `state`, `shutdown` and the runtime on its own thread
- ✅ The UI channel polled first, a bounded results channel. Job cancellation lands with the first job (E5)
- ✅ `rever.lock`: one rever per user; a second launch exits and says why
- ✅ `settings.toml` read and written with comments kept, atomically, writes finished before exit; reload on request. Project values land with the scope switch (E4)
- ✅ Status-bar notices as state: dismissed, or cleared when their cause is fixed. Timed notices land with their first user
- ✅ The E0 diff spike moves to `just spike`; the app opens an empty window
- ✅ Logs: daily files, seven kept; panics logged with their backtrace
- ✅ Gates in `just verify`: no gpui in `rever-core`, clippy bans, `cargo deny` with the allow-list and its build-time exceptions. CI runs it on Linux for every pull request

## E2. App shell (S)

A window that looks and behaves like the mockup, with no data. Needs: E0, E1.

- ✅ Title bar with the project picker and window controls (the target picker arrives with E5, Submit with E17)
- ✅ Three resizable, collapsible panels; sizes and collapsed state saved, with the window's bounds
- ✅ Status bar with panel toggles and a place for notices and filters
- ✅ Dark and light themes from the mockup's oklch tokens, every text at least 4.5:1
- ✅ Zen mode (`Ctrl+K Z`)
- ✅ First-launch empty state

## E3. Commands and keys (S)

The plumbing every later surface hangs its actions on. Needs: E2.

- ✅ gpui actions with key contexts, loaded from `keymap.toml`
- ✅ Command palette (`Ctrl+Shift+P`) with the actions that exist so far
- ✅ `?` shortcut list
- ✅ Single-key shortcuts setting (user only), re-binding when a window regains focus
- ✅ Right-click menu plumbing; each surface's menu lands with its epic

## E4. Settings window (M)

The separate, non-modal settings window. Needs: E2.

- ✅ Own title bar, drag, falls behind the main window when that is clicked
- ✅ User / project scope switch, search, pages from one settings registry in the core; project values in the state directory
- ✅ Reset on each row where a project value overrides the user value; overridden rows are marked
- ✅ Appearance and Diff pages
- ✅ Edit in settings.toml; settings re-read when a window regains focus

## E5. Local changes (M)

Open a local repository and pick what to review. Needs: E2.

- ✅ Open a local repository from the project picker (Open folder…)
- ✅ Target picker in the title bar
- ✅ Targets: uncommitted changes with untracked files, branch against its base, one commit, a commit range; a repository with no commits
- ✅ Branch picker from `git status --porcelain=v2` and `git for-each-ref`, base from `origin/HEAD`
- ✅ git run directly, calls in parallel, each a job that opening another target cancels; renames, modes, symlinks, submodules, LFS pointers, binary, CRLF
- ✅ git log for History
- ✅ `git` missing or older than 2.40 explained at startup
- ✅ Windows: no console flashes (`CREATE_NO_WINDOW`), commands resolved through `PATHEXT`

## E6. Diff view (L)

Read a change comfortably. Needs: E3, E4, E5.

- ✅ Every file in one scrolling list, unified and split, sticky collapsible file headers
- ✅ `set_files` only when a review loads or reloads (a target, hiding whitespace, expanding a folded file); everything else through calls that keep the view
- ✅ Word-level highlighting inside changed lines
- ✅ Full context for files that start expanded, `-U3` for the rest with full context fetched on expand
- ✅ Hide whitespace changes, shown in the status bar while on and clickable to undo
- ✅ Split falls back to unified while the pane is too narrow
- ✅ Generated files from `.gitattributes` start collapsed; lockfiles and huge files too
- ✅ Placeholder rows for binary, submodule, LFS and symlink changes
- ✅ Long lines scroll sideways, shaped in chunks; no cut
- ✅ Right-click a line: Copy, Hide whitespace changes
- ✅ Empty states: no uncommitted changes, no changed files, no changes with whitespace hidden

## E7. Syntax highlighting (M)

Correct colors, never in the way. Needs: E6.

- ✅ Rust, TypeScript, TSX, JavaScript, Go, JSON, TOML, CSS and Bash; other files stay plain
- ✅ Markdown with its code fences, HTML with its scripts and styles, YAML and Python
- ✅ C, C++, C#, Java, Kotlin, Swift, PHP, Ruby, Lua, SQL and patches; with these, all 23 curated, permissively licensed tree-sitter grammars are in and listed in the asset manifest
- ✅ Both sides colored through `Diff`'s highlighter hook with the core's `Highlights`
- ✅ The same colors for a file opened from the Explorer
- ✅ Plain text first, colors within 100 ms; a text that takes over 5 s stays plain
- ✅ Diff tints and token colors at 4.5:1 on every surface, in both themes

## E8. Sidebar (M)

Find your way around the change and the repository. Needs: E6.

- ✅ Changes: changed files as a tree or a list
- ✅ Explorer: the whole repository from `git ls-files` or `git ls-tree`, changed files colored, unchanged files open in a read-only plain file view
- ✅ History: commits, checking commits sets the range
- ✅ Active file follows the scroll position
- ✅ Go to file (`Ctrl+P`)
- ✅ Right-click a file: Mark viewed, Copy path, Tree/list; right-click a commit: Select all

## E9. Viewed marks (S)

Track what you've read. Needs: E8.

- ✅ Viewed toggle in the file header and the sidebar, cleared when the file's blob changes; saved in the review's state file (the first state file, written atomically)
- ✅ Marking a file viewed collapses it
- ✅ `v` marks viewed and jumps to the next unviewed file
- ✅ Hide viewed files: they leave Changes and Go to file and stay in the diff as collapsed headers; shown in the status bar while on

## E10. Navigation and open in editor (S)

Move through a review without the mouse, and jump to the code. Needs: E6.

- ✅ `j` `k` lines, `n` `p` changes, `]` `[` files, across hunk and file boundaries
- ✅ Visible cursor line
- ✅ Open in editor (`Ctrl+O`, right-click): `$VISUAL` or Zed at the current file and line, `$EDITOR` split with `shlex`, for local sources

## E26. Daily use (S)

Come back to your work, and reach everything from the keyboard. Needs: E9, E10.

- ✅ Projects are remembered, the latest opened first, one per repository; `rever` without a folder opens the last one
- ✅ `Ctrl+Shift+E` focuses the sidebar and returns; History from the keyboard: arrows, `Space` checks a commit
- ✅ Palette rows Go to file, Switch project, Switch review; the shortcut list runs its rows
- ✅ One file order in Changes, the diff and Go to file: folders before files
- ✅ A missing folder, a git that can't run and a broken repository inside another one each say so

## E27. rest-client's look (M)

One look for both apps. Needs: E26.

- ✅ Title bar: app menu, project name, branch with an icon; round window buttons on Linux, rounded window corners
- ✅ Semibold names and titles, with a bundled face for Adwaita Sans on Linux
- ✅ The project button and the project list show the folder's name first, so two projects under one parent differ
- ✅ Panels, tabs, trees, menus, pickers, segmented controls, buttons and notes in rest-client's sizes and colors
- ✅ The selected row has a border while its list has the focus; a right-clicked row stays marked while its menu is open
- ✅ "Open a project" lists its commands with their keys; error screens name the problem first, in the error color
- ✅ Keys are written `Ctrl+Shift+P`, on macOS with its glyphs
- ✅ The theme follows the system by default; the UI font and the code font can be chosen

## E11. Local drafts and export (M)

Review a branch and hand it back to the coder. Needs: E6.

- ✅ Hover "+" in the gutter, `c`, right-click Comment; line and range comments, inside hunks only
- ✅ Suggest change (`s`) as a `suggestion` block; `c` and `s` take the lines you marked, by their numbers or their text
- ✅ File-level comments from the file header's right-click menu
- ✅ Edit and delete drafts, with the way back in the status bar; drafts look different from posted comments
- ✅ Drafts saved in the review's state file, safe across crashes; a draft whose lines changed moves under the file header, never away
- ✅ `Shift+N` / `Shift+P` and "Go to thread…" over drafts
- ✅ Export review: markdown, Copy or Save as; never written into the repository by itself

## E25. Stage, commit and push (L)

Finish local work without leaving the review. Needs: E11, E26.

- ✅ Staged and Unstaged groups in Changes once something is staged; a click on a row shows that group's diff
- ✅ Stage and unstage a file, or all, from the row, the group, the file header and the palette
- ✅ Only text that was on screen is staged; what changed since is refused and shown again
- ✅ Commit box: the message survives a restart and a failed commit; hooks and signing as in a terminal, with the end of a hook's output
- ✅ Push the current branch to its remote, never forced; a rejected push says what to do
- ✅ Stage and unstage a hunk; `Alt+Y` goes on to the next, `Alt+Shift+Y` back, `Shift+A` stages the file and goes on

## E28. Settings window like rest-client's (S)

The inside of the settings window in rest-client's layout and sizes. Needs: E11, E27.

- ✅ Search in the bar, our own page list and rows, fields in rest-client's sizes
- ✅ Reset on each overridden row, by itself
- ✅ Values outside their range in settings.toml are clamped
- ✅ The status bar says when Split is chosen but does not fit

## E12. Performance gate (M)

Keep it fast as features land. Needs: E7.

- 📋 Stress fixture in `rever-testkit`
- 📋 Headless CI bench: fails above 16 ms p99, warns above 8.3 ms
- 📋 Per-release bench on each OS's reference machine: the frame budget and a 20% regression limit
- 📋 Per-release real-GPU check on each OS
- 📋 Memory checked against the PLAN §8 targets

## E13. Forge accounts (M)

Connect to GitLab safely. Needs: E4.

- ✅ Accounts page: URL, token, custom CA; Test and Remove
- ✅ Tokens in the OS keyring through `keyring-core`, or in a `0600` file when that fails
- ✅ TLS through the OS store; custom CAs merged per account
- ✅ Instance version read on connect
- ✅ Wrong, expired and too narrow tokens, rate limits, certificates and wrong addresses explained

## E14. Open a merge request (M)

Review the MRs of an open repository. Needs: E8, E13.

- ✅ The project's account comes from its remotes' addresses
- ✅ Open by `!123`, `#123` or a pasted URL, merged and closed too; every failure says what to do
- ✅ The head is fetched by its commit into `refs/rever/mr/<N>/`, over https or ssh, hooks off; nothing else in the repository changes
- ✅ git gets the token from a credential helper set for that one command; never in argv or git config; certificates are always checked, with the account's CA
- ✅ Base commit exactly as GitLab computes it; rename threshold `-M50%`; generated files through `check-attr`
- ✅ The list in the target picker: review requested from you, yours, then all open, refreshed each time it opens

## E15. Threads and comment now (L)

Read and answer an MR's discussion. Needs: E11, E14.

- ✅ Overview: description, general discussion with replies, outdated threads with their file and line; sanitized markdown
- ✅ Changes sidebar: the Overview at the top
- ✅ The MR's title in the picker button, its title and state in the Overview header
- ✅ Existing threads inline: reply, resolve, unresolve
- ✅ **Comment now** (`Ctrl+Shift+Enter`): posts at once with a "Posting…" state; on failure the text returns to the composer
- ✅ Reply now (`Enter` in a reply field)
- ✅ Edit and delete your own posted comments, where the forge allows
- ✅ `Shift+N` / `Shift+P` and "Go to thread…" over unresolved threads

## E16. When the head moves (M)

Keep drafts valid while the coder keeps pushing. Needs: E15.

- ✅ Drafts remember their version and move with their lines through `git diff`; those whose line changed are marked outdated, stand at their file or on the Overview, and are posted on their own version
- ✅ A look on window focus, at most every 30 s; no polling
- ✅ A new push shows a note; a click on it or `Ctrl+Shift+R` loads the new version in place

## E17. Review submit (L)

Publish a review the way GitHub and GitLab do it. Needs: E16.

- ✅ **Add to review** (`Ctrl+Enter`), and `Ctrl+Enter` in reply fields and the Overview: the comment becomes a draft
- ✅ Submit with a verdict the forge, the MR's state and your permissions allow
- ✅ Submit button shows the number of pending drafts
- ✅ Submit popover lists every draft with its location; outdated drafts flagged, posted on their own version or deleted
- ✅ "Submitting…" state; summary and verdict kept on close or failure; Submit disabled while offline
- ✅ GitLab: the summary as a draft note, remote draft ids, `bulk_publish` with drafts made elsewhere listed first, resume after failure; the request-changes call checked against GitLab's current API docs
- ✅ Multi-line and file-level comments where the forge allows (capability matrix, PLAN §6), with the line range and suggestion syntax of GitLab

## E18. Since last review and pushes (L)

Follow a change across pushes, including force-pushes. Needs: E17.

- ✅ Last reviewed head stored per MR at each submit
- ✅ New commits marked in History; "Select new since last review", also on right-click
- ✅ Every push listed from GitLab's versions; History lists pushes above commits
- ✅ Compare any two pushes through `git merge-tree --write-tree`, hiding changes that come only from a rebase (right-click to show them); a conflicting replay shows the plain diff and says so
- ✅ Force push that breaks "since last review" falls back to the full diff and says so

## E30. MR checkout (M)

An MR's files on disk, for the editor and the agent. Needs: E18.

- ✅ A detached worktree per MR, made at the first Open in editor; hooks and filters off (D30)
- ✅ Removed when the review closes, unless it holds changes or a commit of yours
- ✅ The notice about a missing or rejected account opens Accounts

## E29. GitHub (L)

The steps of E13 to E18 and E30 for GitHub (D32). Needs: E30.

- ✅ Accounts with a kind: github.com, `*.ghe.com` and GitHub Enterprise Server; the token from `REVER_TOKEN_<HOST>`, the keyring or `gh`
- ✅ The list of pull requests, and opening one with its diff, checkout and "new since your review"
- ✅ Comments, replies, edits and resolving, in the diff and in the conversation
- ✅ Submit through one pending review, started over after a failure; your pending review from the browser goes along
- ✅ History lists the pushes, from the activity of the branch
- 📋 A run on real GitHub: needs a token and a test repository

## E19. Remote over ssh (L)

Review work where a coding agent runs on a server. Needs: E4, E11.

- ✅ Remotes page: host, path, Test, Remove; Add ssh remote… in the project picker
- ✅ System OpenSSH with `BatchMode=yes`, ControlMaster on Linux and macOS
- ✅ Git calls that wait together go out as one `ssh host sh -s`, on every OS
- ✅ Remote git older than 2.30 reported with the version found
- ✅ Host key, agent, passphrase and 2FA failures explained with fixes
- ✅ Offline host: the diff stays readable, drafts keep working, Retry in the status bar
- ✅ Stage, commit and push on the server, with its hooks; a lost answer is never repeated
- ✅ MRs of a server's repository, fetched with the server's own access; the token stays here
- ✅ Export review over ssh
- ✅ Open in editor for ssh sources (Zed, VS Code), with an MR's checkout on the server

## E20. Forgejo and Gitea (M)

The third forge family. Needs: E17.

- 📋 Forgejo and Codeberg through REST
- 📋 Gitea best effort through the same backend, version-gated features (resolve, edit and delete)
- 📋 Single-line comments with file line numbers; comment now and reply now as one-comment reviews

## E21. Assistant chat (L)

Bring your own ACP agent to explain the change. Needs: E4, E11.

- 📋 Agent pages: name, run on, command, arguments, environment with secrets in the keyring, add and remove
- 📋 Assistant page: Agent choice, user and project scope
- 📋 Session options (select, grouped select, boolean) cached from real sessions, Refresh on the page, stored per agent, overridable per project
- 📋 Chat panel with streamed answers, tokens coalesced per frame; Stop through `session/cancel`
- 📋 One conversation per review and agent; "New assistant conversation"
- 📋 Context chips from the selection; `Ctrl+Enter` asks about it
- 📋 "Draft comment" on an answer; the agent itself never posts
- 📋 Fixed permission policy: read, search, fetch and think allowed; edit, delete, move and execute denied
- 📋 Agent exit shows the code and stderr, with Restart; closing a chat ends the agent after its stdin closes
- 📋 ACP v1 only

## E22. MCP tools and remote agents (M)

Give agents the review, wherever they run. Needs: E15, E19, E21, E30.

- 📋 MCP server on `127.0.0.1` with a session token; the new console binary `rever-cli` with its `mcp` stdio bridge
- 📋 Tools: `get_review`, `get_diff`, `read_file`, `list_threads`, answered from core state or through git
- 📋 The agent's cwd is the MR's worktree
- 📋 Remote agents started through `ssh host sh -s` with an exporting start script that ends in `exec`

## E23. Terminal panel (M)

Run commands next to the diff without leaving rever. Needs: E3, E4; E19 for ssh tabs.

- ✅ `alacritty_terminal` 0.26 (Apache-2.0) approved
- 📋 `terminal` module: PTY or ConPTY per tab, output parsed into a grid off the main thread, title, bell and exit as messages
- 📋 Panel under the diff: tab bar, + for a new tab, × on hover, collapsible and resizable, saved
- 📋 ``Ctrl+` `` toggles the panel, ``Ctrl+Shift+` `` opens a tab; while a terminal has focus every key goes to the shell except Ctrl+Shift chords, ``Ctrl+` `` and `Ctrl+,`
- 📋 New tabs start in the project: the checkout, `ssh -t <host>` into the repo path
- 📋 Rendering with the code font and theme colors, 10,000 lines of scrollback, selection, copy, bracketed paste, mouse reporting
- 📋 Terminal settings page: shell and arguments, empty for the login shell or PowerShell
- 📋 Open in editor with a terminal editor opens it in a new tab, on the host for ssh sources
- 📋 Bench: `yes` in a tab while the diff scrolls the stress fixture, still within the frame budget
- ✅ Mockup updated with the panel

## E24. Packaging and release (L)

Ship it on three platforms. Needs: E0–E23.

- 📋 `cargo-packager` config for all three platforms
- 📋 AppImage and tarball on Linux
- 📋 Signed, notarized `.dmg` on macOS
- 📋 Signed MSI on Windows
- 📋 Notices file from `cargo about` plus the manifest for grammars, queries and icons

## Not in v1

- ❌ Merging
- ❌ CI logs
- ❌ Issues
- ❌ Editing code
- ❌ Amending, discarding changes, pulling and force pushing (a terminal does these)
- ❌ Blame
- ❌ Image diffs
- ❌ Inbox or dashboard (the MR picker covers "review requested" and "mine")
- ❌ Keymap editing UI (`keymap.toml` only)
- ❌ The assistant drafting or posting comments on its own
- ❌ License keys
- ❌ Full Gitea parity
- ❌ One-file-at-a-time mode for big MRs
- ❌ Marking files viewed on open
- ❌ Text-mode (TUI) and headless CLI frontends (the core leaves room for them)
- ❌ Comments on expanded context lines (no forge API accepts them)
- ❌ Background polling of forges
- ❌ Queued submit while offline
- ❌ ACP protocol v2 (until it leaves preview)
- ❌ More than one main window
- ❌ Native crash dumps
- ❌ Session replay
