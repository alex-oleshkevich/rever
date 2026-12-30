# rever: plan

A fast desktop code review tool built on gpui. You review MRs from GitHub, GitLab and Forgejo (Codeberg), local branches, uncommitted work, and work on remote machines. A review assistant agent that you bring yourself, over ACP, explains the changes.

Status: design approved for planning. Reviewed by Gemini 4 Neon twice on 2026-12-07, and checked against the crate research in `docs/research/crates.md` (log in §14). Interactive mockup: `mockups/index.html`.

## 1. Product

### Participants

| Role | Who | What they do |
|---|---|---|
| Reviewer | the user | reads the diff, writes comments, submits the review |
| Coder | a human or an agent (for example a dev agent on a server) | produces the branch, MR or uncommitted work, and addresses the review |
| Assistant | any ACP agent the user configures | explains the changes and answers questions; it cannot post or edit (§7) |

### Platforms and license

- v1 targets **Linux, macOS and Windows**.
- The product is commercial, either closed source or BSD-3. Either way:
  - No GPL code. That rules out all Zed code except `gpui` and Zed's assets (themes, icons). Zed's GPL sources, its tree-sitter queries included, are reference to read, not code to copy.
  - Every dependency **and every bundled asset** (grammars, highlight queries, fonts, icons) must have a permissive license (the allow-list in docs/architecture.md §6; fonts also OFL-1.1).
  - Each release ships a notices file. `cargo-about` covers crates; a checked-in manifest covers bundled assets.
- License keys are out of scope until the commercial model is chosen.

## 2. Scope

### v1 features

1. **Sources**
   - A local repository.
   - A repository on a remote host over ssh.
   - A project is a repository folder you open, as in Zed. Its MRs come from the forge its remote points to, through the account for that host.
2. **Targets**
   - Uncommitted changes: the working tree compared with HEAD, untracked files included as added files. A repository with no commits yet compares with the empty tree. Local or over ssh.
   - A branch (base…head).
   - An MR or PR.
   - A single commit, or a commit range picked from the history.
3. **Forges**
   - GitHub (github.com and GHES).
   - GitLab (gitlab.com and self-managed).
   - Forgejo, including Codeberg.
   - Gitea gets best-effort support through the Forgejo backend. Each forge's features follow the capability matrix in §6.
4. **MR overview**
   - The first row of Changes, and what an MR opens on: the description and the general discussion, with replies, in place of the diff. Any move into the diff leaves it. Its header names the MR's state when it isn't open: Draft, Merged or Closed.
   - Threads left outdated by earlier pushes are listed here after the discussion, each with its file and line. A resolved thread is one row that opens on a click, here and in the diff.
   - The comment field works like a thread's reply field: `Enter` posts now, `Ctrl+Enter` adds the comment to your review.
5. **File list**
   - Shown as a tree or a flat list, with a viewed mark per file.
   - Each file shows its status: renamed, mode change, symlink, submodule, LFS pointer, binary.
6. **Diff view**
   - Unified and split modes.
   - Every file in one virtualized, scrolling list, with sticky file headers and a collapse control per file.
   - Word-level highlighting inside changed lines.
   - Syntax highlighting of both sides.
   - Expandable context around hunks. Expanded lines are read-only on every forge: the forges' APIs take comments only on lines inside their hunks.
   - A whitespace toggle. While whitespace is hidden, the status bar says so, and clicking it shows whitespace again.
   - Split falls back to unified while the diff pane is narrower than the split minimum (for example with the assistant panel open), and returns when it widens. Asking for split (the toolbar switch or `u`) while the pane is too narrow hides the assistant panel when that makes enough room, and the status bar offers to show it again; otherwise the status bar says the pane is too narrow.
   - Generated files are detected from `.gitattributes` (`linguist-generated`, `gitlab-generated`) and start collapsed.
7. **Comments**
   - Single-line comments, and multi-line comments where the forge supports them.
   - File-level comments from a file header's right-click menu, where the forge supports them.
   - `suggestion` blocks, written in each forge's syntax (GitLab's `suggestion:-N+0` for multi-line ones).
   - Existing threads shown inline: reply, resolve, unresolve.
   - You can edit or delete your own posted comments, where the forge allows it. An edit that isn't saved yet stands in the place of its comment; if the comment changed on the forge meanwhile, both show, so nothing is overwritten unseen.
   - `Shift+N` / `Shift+P` jump to the next or previous unresolved thread or draft; "Go to thread…" in the palette lists them.
8. **Two ways to publish, as on GitHub and GitLab**
   - **Add to review** (`Ctrl+Enter`): the comment becomes a local draft. **Submit** later posts all drafts as one review with a verdict: approve, request changes, or comment. Only verdicts the forge, the MR's state and your permissions allow are offered.
   - **Comment now** (`Ctrl+Shift+Enter` in the composer): the comment posts at once, outside any review. It waits while some commits are unchecked, and for a comment whose line isn't in the merge request: the number would belong to another diff. The block shows "Posting…" until the forge answers, and an error keeps the text in the composer.
   - In a thread's reply field, `Enter` replies now and `Ctrl+Enter` adds the reply to your review. A pending reply is edited in the normal composer, where `Enter` is a new line.
   - Drafts look different from posted comments, survive a crash and work offline.
   - Only Cancel and `Esc` throw away what you typed, and the status bar offers it back. Every other way out of the composer (another line, another target, closing the window) keeps the text as a draft.
   - The Submit button shows how many drafts are pending. The Submit popover lists every draft with its location; clicking one jumps to it. Outdated drafts are flagged there; Submit never posts them silently.
   - Submit shows "Submitting…" and keeps the summary and verdict if you close the popover. If the submit fails, the verdict stays and the summary becomes a draft in the list, where a second try can't post it twice. While the forge is offline, Submit is disabled and the drafts wait.
   - Non-MR targets have only drafts, which go to Export review.
9. **Viewed marks**
   - Kept per file and cleared when that file's blob changes.
   - Marking a file viewed collapses it. "Hide viewed files" in the palette removes viewed files from the Changes list and Go to file and keeps them collapsed in the diff; the status bar says so while it's on.
10. **Changes since my last review, and between pushes**
    - A diff from the last head you reviewed to the current head. In History, the new commits carry a dot, and "Select new since last review" picks them.
    - History lists every push above the commits, newest first. Checking two pushes compares them, hiding changes that only come from a rebase onto a newer base (right-click to show them). This is what keeps force-pushes from agents reviewable. On GitLab the list is the merge request's versions, so it is complete, also for the time rever was closed. On GitHub it is the activity of the branch, up to its last 100 entries; a deleted fork has none. Where a forge has no such list, rever keeps the heads it has seen: best effort.
11. **Hand-back to the coder**
    - An MR gets the forge review: any human or agent coder reads the comments there.
    - A branch or uncommitted work gets **Export review**: a markdown task copied to the clipboard or saved to a file you pick. Rever never writes into the repository on its own.
12. **Assistant chat**
    - Any ACP agent can be the assistant.
    - It knows the current review and the current selection.
    - Send turns into Stop while the agent answers; Stop cancels the turn.
    - Each review keeps its own conversation per agent. "New assistant conversation" in the palette starts over.
    - "Draft comment" on an answer opens the composer at the cursor with the answer's text. Only you can turn it into a draft or post it; the agent never posts.
13. **Settings window**
    - A separate window, laid out like Zed's: User / project scope, search, pages for Appearance, Diff, Assistant, Accounts, Remotes, Terminal, and one page per agent.
    - User values live in `settings.toml`, which you can also edit by hand; project values live in rever's state directory; tokens and secret environment values live in the OS keyring (a token also in a file, when the keyring can't store it, §6).
14. **Keyboard first**
    - A command palette and keys for navigation, commenting and marking files viewed.
    - `?` opens the shortcut list. A Diff setting turns off single-key shortcuts for people who prefer only modified keys.
15. **Open in editor**
    - `Ctrl+O` opens the current file at the current line, or at the first selected one, for local and ssh sources. In a merge request it opens the file of the MR's head, in a checkout made for it (D30).
    - A GUI editor (`$VISUAL`, else Zed when installed, else a GUI editor in `$EDITOR`) starts directly. A terminal editor (`$EDITOR` set to vim, Neovim, Helix, nano, micro, Kakoune or `emacs -nw`) opens in a new terminal tab; for an ssh source that tab runs the host's `$EDITOR` there. For an ssh source the GUI editor must be one that opens files on a server itself: Zed, or VS Code and its relatives; another one gets a message that names it.
16. **Terminal panel**
    - A panel under the diff with tabs, one shell per tab, as many as you open. A tab's title comes from the shell (its OSC title), else the shell's name; a tab closes when its shell exits.
    - A new tab starts in the project: your checkout for a local source; for an ssh source an interactive `ssh -t <host>` that changes to the repo path and starts the login shell (the one ssh call without `BatchMode`, so password and 2FA prompts work).
    - Scrollback of 10,000 lines, selection, copy and paste with bracketed paste, mouse reporting, and the code font and theme colors.
    - While a terminal has focus every key goes to the shell, `Esc` and `Ctrl+R`, `Ctrl+B`, `Ctrl+P` included, except Ctrl+Shift chords, ``Ctrl+` `` and `Ctrl+,`. Copy and paste are `Ctrl+Shift+C` / `Ctrl+Shift+V` (`Cmd+C` / `Cmd+V` on macOS, where no Cmd chord reaches the shell). ``Ctrl+` `` focuses an open but unfocused terminal before it hides the panel.
    - Tabs live as long as the window; they are not restored after a restart.
    - Commands you type are yours: rever itself writes to your repositories only to check out an MR (D30) and when you stage, commit or push (D31), and the assistant can neither see nor type into the terminal.
17. **Stage, commit and push**
    - Uncommitted changes can be staged and unstaged by hunk, by file or all at once. Once something is staged, Changes shows two groups, Staged and Unstaged, and a click on a row shows that group's diff.
    - A commit box under the list takes the message. Commit runs your git with your hooks and signing; Push sends the current branch to its remote.
    - Rever stages only text it has shown: when the branch, the index or the file changed since, it refuses and shows the new diff (D31).

### Cut from v1

- Merging.
- Staging single lines, amend, discard, force push, pull, rebase and new branches: they stay in the terminal.
- CI logs.
- Issues.
- Editing code.
- Blame.
- Image diffs.
- An inbox or dashboard (the MR picker lists "review requested" and "mine" instead).
- Keymap editing.
- The assistant drafting comments on its own (only the user's "Draft comment" exists).
- License keys.
- Full Gitea parity.
- More than one main window.
- Background polling of forges (§6, Refreshing).
- Native crash dumps; panics go to the log.

## 3. UI

The app looks and behaves like a native desktop app, Zed-style. Design rules are in `.impeccable.md`:
- Only the surfaces listed below are visible. Everything else lives in the command palette, right-click menus or tooltips.
- No tags, timestamps, hint text, banners or toasts. The only counts are the diff's +/− totals and the number of pending drafts on Submit, because publishing an unknown number of comments is a correctness risk.
- No status that never changes.
- Text from forges, agents and remote hosts is hostile. Markdown renders without raw HTML, which shows as text; remote images are not loaded and show as their full URL; a link shows its full URL before it opens.

```
┌────────────────────────────────────────────────────────────────────────┐
│ acme/api ▾ / !482 Fix token refresh race ▾    [Submit review] ⚙  ─ □ × │
├─────────────────┬──────────────────────────────────┬───────────────────┤
│ Explorer Changes│ +49 −9                     ▤ ▥   │ Claude Code ▾     │
│ History         │──────────────────────────────────│                   │
│   Overview      │ ▾ refresh.rs  src/auth        ◉  │ ┌─────────────┐   │
│ ▾ src/auth      │   46   − if t.expired()          │ │ Summarize   │   │
│     refresh.rs  │   50   + if t.expires_in() < SKEW│ └─────────────┘   │
│     token.rs  ✓ │   ░ Dan Hale                     │ It fixes a        │
│ ▾ tests         │   ░ Should SKEW come from config?│ race where…       │
│     auth_refr…  │   ░ Reply                Resolve │                   │
│ Cargo.lock      │ ▸ token.rs  src/auth          ✓  │ [           ]     │
├─────────────────┴──────────────────────────────────┴───────────────────┤
│ ▣                                                                    ▣ │
└────────────────────────────────────────────────────────────────────────┘
```

### Regions

| Region | Contents |
|---|---|
| Title bar | The app menu (Open folder…, Command palette, Settings, Keyboard shortcuts, Quit; in the menu bar on macOS), project picker (the button shows the folder's name and, for a project on a server, the host beside it; its tooltip the path; rows show the name, then the folder it is in; ssh remotes and local repos, the latest opened first, then Open folder… and Add ssh remote…; a typed `host:path` opens it), target picker ("Uncommitted changes", then the repository's MRs when its remote is on a forge with an account, then its branches, under "Local" when there are MRs; loading, an error and "Only the latest 100 are listed" stand in one line under the list), Submit review with the number of your drafts (Export review for targets that aren't merge requests), window controls (round buttons on Linux) |
| Sidebar | Three views: **Explorer** (the whole repository; changed files are colored, and an unchanged file opens read-only in a plain file view), **Changes** (the changed files as a tree, with the MR Overview at the top; in uncommitted changes with something staged, the groups Staged and Unstaged, and under the list the commit box with the message, Commit and Push), **History** (pushes, then commits; checking two pushes compares them, checking commits sets the range, and commits new since your last review carry a dot) |
| Diff header | +/− totals and the Unified / Split switch |
| Diff view | The files, or an MR's Overview in their place. File headers are sticky and collapsible, with a viewed toggle. Hovering a line inside a hunk shows a + in the gutter that opens the composer for that line, or for the selection if the line is in it. Threads, drafts and the composer are inline blocks under their lines |
| Terminal panel | Under the diff view: a tab bar (tabs, + for a new tab, × on hover) above the selected tab's terminal |
| Assistant panel | Transcript, then the composer: context chips from selected lines, the input, and a bar with the agent, model and effort pickers (one picker per session option the agent advertises) and Send, which turns into Stop while the agent answers |
| Status bar | Panel toggles. Text appears only for exceptional state: offline, errors, background work, results of an action, and lasting filters (whitespace hidden, viewed files hidden, some commits hidden, only staged or only unstaged changes shown), each clickable to undo |

- **File order:** Changes, the diff and Go to file list files in one order: folders before files, names compared without case.
- All panels collapse and resize. Panel sizes and collapsed state, and the window's size, position and maximized state, are saved (`layout.json` in the state directory); zen mode is not.
- **Right-click a line:** Comment, Suggest change, Ask assistant, Copy, Open in editor, Hide whitespace changes; in uncommitted changes also Stage hunk or Unstage hunk, by the view. On selected lines they act on the selection, and the editor opens at its first line. In an unchanged file opened from Explorer: Copy, Open in editor.
- **The cursor:** a motion always leaves it in view. On a file without lines, or a collapsed one, it is drawn in the file's header. The wheel leaves it where it is, and the next key goes on from there. While viewed files are hidden, every motion skips them.
- **Right-click a file** (in the sidebar or its header): Comment on file, Mark viewed, Open in editor, Copy path; Tree/list in the sidebar. In uncommitted changes also Stage file or Unstage file, by the group or view it is in, and Stage all while there are no groups. **Right-click a group:** Stage all or Unstage all.
- **Right-click a commit:** Select new since last review (while there is something new that isn't shown), Select all. **Right-click a push:** Show or hide rebase-only changes, while two pushes on different bases are compared.
- **Composer:** Add to review (primary) and Comment now, for MRs; Comment for other targets.
- **Assistant answer:** Draft comment, on hover.
- **Submit review** opens a popover anchored to the button: verdict (only if there is a choice), summary, your drafts made in the browser, your drafts in rever, the reason of a failure, Submit. `Export review` isn't offered on a merge request.
- **Export review** opens the same kind of popover with the markdown, plus Copy and Save as. Drafts whose file isn't in the diff are listed under the markdown, each with Delete; while only the staged or only the unstaged changes are shown, that list stays empty, and the markdown still has every draft.

### Empty states

Each has one line and one action, nothing else, except the first launch, which lists the commands with their keys. `rever <folder>` opens that folder as a project at launch, skipping the empty state; `rever` without a folder opens the project opened last.

| State | Diff view shows |
|---|---|
| First launch, no projects | "Open a project" with rows Open folder… and Add ssh remote…, then Command palette, Settings and Keyboard shortcuts with their keys |
| No uncommitted changes | "No uncommitted changes" with Pick a branch |
| Only staged changes shown, nothing staged | "Nothing is staged" with Show all changes |
| Only unstaged changes shown, everything staged | "Everything is staged" with Show all changes |
| All changes shown, and what is staged is undone on disk | "The staged changes are undone on disk" |
| An MR with no changed files | "No changed files" |
| Two pushes with the same changes | "No changes between push 2 and push 3", with "Show all changes" |
| The list of pushes doesn't load | A row above the commits: "Couldn't load the pushes: " and the reason, with Retry |

### Keymap (Ctrl on Linux and Windows, Cmd on macOS)

Every key can be rebound in `keymap.toml` next to `settings.toml`, read again when a window regains focus (`docs/architecture.md` §4 Keys). The terminal keys stay on Control on macOS, where ``Cmd+` `` cycles an app's windows. Submit review has no key: publishing every draft takes the button or the palette, so a slipped `Ctrl+Shift+Enter` can only ever post one comment.

The Diff keys that are a single letter or bracket work while the sidebar has the focus too; the trees themselves use only the arrows and `Enter`, and History the arrows and `Space`.

| Key | Context | Action |
|---|---|---|
| `Ctrl+B` / `Ctrl+R` | Workspace | Toggle the sidebar / the assistant panel |
| ``Ctrl+` `` / ``Ctrl+Shift+` `` | Workspace | Toggle the terminal panel / open a new terminal tab |
| `Ctrl+Shift+E` | Workspace | Focus the sidebar, showing it if needed; again: back to the diff |
| `Ctrl+K Z` | Workspace | Zen mode (diff only) |
| `Ctrl+Shift+P` / `Ctrl+P` | Workspace | Command palette / go to file |
| `Ctrl+Shift+R` | Workspace | Refresh the review |
| `Ctrl+,` | Workspace | Settings |
| `?` | Workspace | Shortcut list |
| `j` `k` | Diff | Next / previous line |
| `n` `p` | Diff | Next / previous change |
| `]` `[` | Diff | Next / previous file |
| `Enter` on a file header | Diff | Collapse or expand |
| `c` / `s` | Diff | Comment / suggest a change on the line or selection |
| `Shift+N` `Shift+P` | Diff | Next / previous unresolved thread or draft |
| Shift-click a line number | Diff | Select a range |
| `v` | Diff | Mark the file viewed and jump to the next unviewed file |
| `Shift+A` | Diff | Stage the file and jump to the next; where only staged changes are shown, unstage it |
| `Alt+Y` / `Alt+Shift+Y` | Diff | Stage the hunk and jump to the next / previous change; where only staged changes are shown, unstage it |
| `u` | Diff | Switch between unified and split |
| `Ctrl+O` | Diff | Open in editor |
| `Ctrl+Enter` | Diff | Ask the assistant about the selection |
| `Space` | History | Check or uncheck the highlighted commit or push |
| `Ctrl+K C` | Workspace | Write the commit message |
| `Ctrl+Enter` | Commit message | Commit |
| `Ctrl+Enter` / `Ctrl+Shift+Enter` | Composer | Add to review / comment now |
| `Enter` / `Ctrl+Enter` | Reply | Reply now / add the reply to your review |
| `Esc` | any | Close the topmost popover, palette, composer or preview, or leave the sidebar; in the settings window, close it |

### Settings window

`Ctrl+,` or the app menu opens settings in a separate, non-modal window with its own title bar, in the manner of Zed's settings window (and the sibling rest-client app). Under the title bar, a bar holds the User / project scope switch (only while a project is open) and the search field. Notices sit in a strip below it, each with Dismiss. On the left is the list of pages with "Edit in settings.toml" at its bottom, on the right the selected page. Each row has a label, one line of description and its control on the right. Search shows the matching rows of every page in the scope (accounts aren't searched). In project scope, a row whose project value overrides the user value shows "Set for this project" instead of its description, and a button that goes back to the user value. User values live in `settings.toml` in the platform config directory, re-read when a rever window regains focus; project values live in rever's state directory, keyed by project, never in your repository.

| Page | Scope | Contents |
|---|---|---|
| Appearance | user | Theme (System, Dark, Light; System follows the desktop and is the default), UI font and code font (System or an installed one) with their sizes, status bar |
| Diff | user, project | Diff view, hide whitespace, context lines, collapse generated files; single-key shortcuts (user only, applied at once) |
| Assistant | user, project | Agent. In project scope also the agent's session options (model, effort), overriding the agent page |
| Accounts | user | GitLab and GitHub accounts: URL, service, token (keyring), custom CA certificate, Test, Remove |
| Remotes | user | The projects on servers that rever remembers, each with Test and Remove; a form that connects to a host and folder and opens it, with the hosts of `~/.ssh/config` as suggestions |
| Terminal | user | Shell and its arguments; empty means the login shell (`$SHELL`), or PowerShell on Windows |
| Agents → *each agent* | user | Name, Run on (this computer or a remote), Command, Arguments, Environment (secret values go to the keyring), then the agent's session options with Refresh (see §7). Remove agent |
| Agents → Add agent | user | Creates an empty agent page |

## 4. Architecture

The full design is in [docs/architecture.md](docs/architecture.md), including the data model (§3), which is the one copy. In short: the core is an Elm-style loop with no UI dependency. The UI, the ACP agent and MCP tool calls send messages; a pure `update` turns them into state changes and effects; the effect runner does all I/O; the GUI observes immutable state snapshots. Cursor, scroll, folds and typing stay in gpui.

### Crates

| Crate | Contents |
|---|---|
| `rever-core` | `Core::send(UiMsg)`, `Core::state() -> watch<Arc<State>>`, `update`, effect runner, git and ssh, forges, store, agents and MCP, highlighting, settings. No UI dependency |
| `rever` | the gpui app on `gpui-kit`: title bar, sidebar, review pane with gpui-component's `Diff`, assistant panel, terminal panel, status bar, settings window. One main window |
| `rever-cli` | console helper driven over stdio: the `mcp` bridge (from E22) |
| `rever-testkit` | dev-only: fixture repos, stress fixture, fake ACP agent, recorded forge responses |

- CI fails if `rever-core` pulls in gpui.
- The UI crate's `clippy.toml` bans `std::fs`, `std::process` and blocking network calls through `disallowed-methods`; `update` is also banned from reading clocks.
- `gpui-kit` pins `gpui-pre` exactly; both change only on purpose, with the M0 spike re-run after each change (§11).

### `rever-core` modules

| Module | Responsibility |
|---|---|
| `git` | Runs git directly for local sources and as `sh -s` batches over ssh (§5). Parses `--raw -z`, `--numstat` and unified patches, including renames, modes, symlinks, submodules and LFS pointers |
| `diff` | `FileDiff` and hunks from git's patches, which lines take comments, per-file patch text for the GUI's `Diff`. Git's own line diff moves drafts to a new version |
| `forge` | `enum Forge { GitHub, GitLab, Forgejo }` with a `Capabilities` struct per instance. HTTP calls go through `reqwest` with pagination, conditional requests and rate-limit backoff. GitHub uses REST plus GraphQL |
| `review` | `State`, `Msg`, `Effect` and the pure `update`: target, pushes, SHAs, files, threads, drafts, pending posts, submit state, viewed marks |
| `store` | JSON files in the state directory, one per review, project and agent, each replaced atomically: drafts, remote draft ids, viewed marks, last reviewed head, agent options. Plus `layout.json` (panels and window bounds), `projects.json` (the projects' paths, the latest opened first, at most 50) and `project-settings.json` (project setting overrides, keyed by project path). No database (D28) |
| `settings` | Loads and saves `settings.toml` with comments kept; re-reads it when a window regains focus |
| `highlight` | tree-sitter with a curated set of permissively licensed grammars. `Highlights`, one per shown review, colors a text within 5 s or leaves it plain, and caches the result; the diff view calls it on its background executor, once per hunk side |
| `agent` | Spawns ACP agents, enforces the permission policy, and runs the MCP tool server on `127.0.0.1` |
| `terminal` | Opens shells in a PTY (ConPTY on Windows) and parses their output into a terminal grid with `alacritty_terminal`, one reader thread per tab |

### Data flow

```mermaid
flowchart LR
  UI[gpui views] -->|UiMsg| U[update]
  AG[ACP agent] -->|AgentEvent| U
  MCP[MCP tool call] -->|McpRequest| U
  U -->|Effect| R[effect runner]
  R -->|git, ssh, http, store results| U
  U -->|watch Arc&lt;State&gt;| W[Workspace sync]
  W -->|show changed review| UI
```

- `update` is the only code that changes domain state, and it does no I/O. Results come back as messages.
- The GUI's `Workspace` reads the `watch` receiver and pushes each changed review to its views; a view skips work when nothing it draws changed.
- Syntax colors are computed by the diff view on gpui's background executor through the core's `Highlights` and cached per text for as long as the review is open; they never pass through `update`.
- Agent tokens are coalesced in the agent task, at most one message per frame, before they reach `update`.
- Terminal bytes are the one stream that bypasses `update`: the tab list, titles and exits are `State`, keystrokes are messages, but output is parsed into a grid the GUI reads directly and repaints from at most once per frame (docs/architecture.md, A8).

## 5. Git and sources

### When rever writes to your repositories

| Target | Where git runs |
|---|---|
| Branch, commit, range | Your checkout (local or over ssh), with read-only commands only |
| Uncommitted changes | Your checkout, with read-only commands, and `update-index`, `apply --cached`, `reset`, `commit` and `push`, each only when you ask (D31) |
| MR / PR | The project's repository (on this computer or over ssh), where the fetched commits are diffed like a branch. Opening a file in the editor makes a detached worktree of the MR head beside it (D30). Comparing two pushes fetches the old commits and stores the replayed tree, as objects without a ref: `git gc` may drop them |

- **Versions:** git on this computer must be 2.41 or newer, for `merge-tree --write-tree` and `GIT_ATTR_SOURCE`, which keeps an MR from choosing a program of yours. A remote host needs 2.30 or newer to look at changes, branches and commits, and 2.41 to review an MR or compare pushes. Below 2.40 the generated files of a branch come from the attributes of the server's working tree.
- **Local sources** run `git` directly, several calls in parallel; nothing goes through a shell, so Windows needs no POSIX `sh`.
- **Trust:** opening a folder trusts its `.git`: git runs the clean filters its config names (LFS, git-crypt) on `status` and `diff`, as any shell prompt or editor showing git status does. When it reads, rever turns off external diff, textconv, fsmonitor and signature checks. Clone a repository from an untrusted archive with `git clone --no-local` first. Commit and Push also run the repository's hooks, as in a terminal; staging runs only `post-index-change`.
- **Untracked files** come from `git status --porcelain=v2` and are diffed with `git diff --no-index` against an empty file. A repository with no commits diffs against git's empty tree.
- **Generated files:** `git check-attr -z --stdin linguist-generated gitlab-generated`.

### Where the picker lists come from

**MR picker** (projects whose remote is on a forge). The list is cached and shows immediately, then refreshes in the background each time the picker opens. Sections run in order: review requested from you, yours, then all other open MRs with the most recently updated first. Typing filters by title, number or author. Typing `#123`, `!123` or pasting an MR URL opens that MR even if it is closed or merged.

| Forge | Calls |
|---|---|
| GitHub | GraphQL `search(type: ISSUE)` with `is:pr is:open repo:o/r review-requested:@me`, then `author:@me`, then `repository.pullRequests(states: OPEN, orderBy: UPDATED_AT)` |
| GitLab | `GET /projects/:id/merge_requests?state=opened&order_by=updated_at` with `reviewer_id=<you>`, then `scope=created_by_me`, then unfiltered; the latest 100 of each. MRs you already reviewed stay under "Review requested": the answer can't tell them apart |
| Forgejo / Gitea | One `GET /repos/{o}/{r}/pulls?state=open&sort=recentupdate`, sorted into sections client-side from `requested_reviewers` and the author |

**Branch picker** (local and ssh projects). One batch of git calls in the checkout, local or on the server:
- "Uncommitted changes" is always at the top, also in a clean repository: Push is there. `git status --porcelain=v2` decides whether a project opens on it.
- `git for-each-ref --sort=-committerdate refs/heads refs/remotes` lists local branches, then remote-tracking branches that have no local branch.
- The base defaults to the upstream's default branch (`refs/remotes/origin/HEAD`, else `main` or `master`). "Compare against…" in the palette and on right-click changes it. The diff is `merge-base(base, branch)..branch`.
- Remote-tracking branches are as fresh as your last `git fetch`.

### MR heads are git refs

- **Opening an MR fetches it** into the project's repository, `git fetch --no-tags <remote> +<MR head>:refs/rever/mr/<N>/head`, and the diff reads the commits like any branch diff.
- **The first Open in editor checks it out** into a detached worktree in rever's state directory on the machine that holds the repository (`<state>/rever/worktrees/<repo>-<hash>/<N>`), not in the cache: a checkout you worked in is your work (D30). After a refresh the next Open in editor moves it to the new head, or leaves it where it is and says so if you worked in it.
- rever writes only that ref, the worktree entry and the fetched objects: never your branches, index, working tree or config.

  | Forge | MR head |
  |---|---|
  | GitHub | the commit `head.sha`, fetched from the account's address or the ssh remote: `refs/pull/N/head` can move between the answer and the fetch |
  | Forgejo, Gitea | `refs/pull/N/head` |
  | GitLab | the commit `diff_refs.head_sha`, fetched from the account's address or the ssh remote. `refs/merge-requests/N/head` is deleted 14 days after a merge or close. No base ref: the base is an ancestor of the head |

- **Hooks never run:** every fetch and checkout runs with `-c core.hooksPath=<an empty directory>`, since a repository can point its hooks into its own tree (husky) and an MR would then run its code on checkout. Hooks that a git config defines (`hook.<name>.command`) ignore that option, so fetch and checkout also switch off each event they can fire: `reference-transaction`, `post-checkout` and `post-index-change`. Every git command about a checkout reads no attributes, so an MR can't choose a filter, and LFS files stay pointers. A git command that *you* run in the checkout runs your hooks as anywhere; with a relative `core.hooksPath` those are the MR's files.
- **Leaving the MR** or quitting removes the checkout if you didn't touch it: no changed or new file, no commit, branch switch or rebase, no submodule in use. Ignored files, such as a build folder, go with it. Otherwise it stays, a notice names its folder, and the next Open in editor in that MR uses it; `git worktree remove <folder>` removes it for good. After a crash the next open of the project does this. The refs stay: moving drafts and "since last review" need the old heads.
- **Auth:** git gets the token from a credential helper that rever sets for that one command, for the account's scheme, host and port only. The helper prints an environment variable, the way git's FAQ describes it. The user's own helpers are off for that command, so none of them stores the token, and it never appears in argv or in git config.

### The base SHA must match the forge exactly

| Forge | Diff | Comment anchor |
|---|---|---|
| GitHub | `merge-base(base, head)..head` | `commit_id = head`, `path`, `line`, `side`, plus `start_line`/`start_side` for ranges |
| GitLab | latest MR version `diff_refs`: `base_sha..head_sha` | `position { position_type: "text", base_sha, start_sha, head_sha, old_path, new_path, old_line / new_line }`, plus `line_range` for multi-line comments, whose ends carry their line numbers and side; `line_code` (`sha1(path)_old_new`) is optional |
| Forgejo / Gitea | `merge-base(base, head)..head` | `{ path, new_position / old_position }`: 1-based file line numbers, the other side `0`; `commit_id = head` goes on the review, not the comment; single line only |

### Matching the forge's diff

- Rename detection uses `-M50%`, the same threshold as the forges.
- Only lines inside the forge's hunks can take comments. Lines revealed by expanding context are read-only.
- Line endings and path separators are normalized on Windows.

### When the head moves

- The shown diff stays until the user asks for the new version with a click on `New push: refresh to see it` or with `Ctrl+Shift+R`, as on GitHub and GitLab. The refresh keeps the file and line at the top, the cursor and an open comment box, and checks all commits again.
- Every draft on a line or a file remembers the version it was written for. A refresh moves it: new and unchanged lines through `git diff <old head> <new head>`, removed lines through `git diff <old base> <new base>`.
- A draft whose line, or any line of its range, changed is **outdated**. It stands at its file's header with its text and its old place, or at the end of the Overview when the diff has no such file any more. It can still be edited, deleted and posted, and outside a merge request exported: it goes to the version it was written for, and the forge lists it as an outdated thread. While another draft has the same text neither is sent, because rever couldn't tell afterwards which of them arrived. The status bar then says `Outdated comments go to the Overview`.
- A draft without a version (written while some commits were unchecked) never moves.
- Submit loads the newest version first: after a push nothing is sent until you have seen it. Then every comment goes to the current head, and an outdated one to its own version.

### Comparing two pushes

- For an old push `O` on base `Bo` and a new push `N`, rever replays `O`'s changes onto `N`'s base with `git merge-tree --write-tree --merge-base=Bo <N's base> O` and diffs that tree against `N`. What remains is what the author changed; what came from the newer base is gone. On the same base there is nothing to replay.
- Exit code 0 is a clean replay, 1 a conflict, anything else an error. `GIT_ATTR_SOURCE` with the empty tree, `core.attributesFile=/dev/null` and an empty `merge.default` keep merge drivers from running.
- Old commits that the repository doesn't have are fetched by their SHA when you compare them. GitLab keeps them; if one is gone, the page says so.
- If the replay conflicts, rever shows the plain `O..N` diff and the status bar says rebase changes are included.
- While two pushes are compared no commit is checked, and the status bar names the pushes; a click on it shows all changes.

### ssh

- rever uses the system OpenSSH client with `BatchMode=yes`, so `~/.ssh/config`, ProxyJump and the ssh agent work unchanged.
- **Linux and macOS:** commands after the first skip the handshake. rever joins a connection you hold open yourself (`ssh -O check`) and never becomes the master of your socket; without one it shares its own (`ControlMaster=auto`, `ControlPersist=10m`) and stops it when it quits.
- **Batching on every platform:** git calls that wait at the same time go out as one `ssh host sh -s`, with the script sent over **stdin** and the length of each output sent **ahead of it**. A load takes at most three round trips: the status, the diffs, then the attributes of the files.
  - The remote login shell only ever runs `sh -s`, so fish, csh and zsh are all fine.
  - Nothing has to be quoted through Windows `CreateProcess`.
  - Windows OpenSSH has no ControlMaster, so there each round trip is a handshake.
  - An answer that is cut off or whose lengths don't add up is an error, never part of a diff.
- **Your forge token never goes to a server.** Only six named variables, for git's language and locks, can be set there. An MR's commits are fetched with the server's own access.
- The remote only needs git and a POSIX `sh`.
- ssh failures (unknown host key, no agent, passphrase or 2FA prompts) come with fixes in §9.

## 6. Forges and auth

### Capability matrix

| Capability | GitHub | GitLab | Forgejo / Codeberg | Gitea (best effort) |
|---|---|---|---|---|
| List MRs, overview, threads | REST + GraphQL | REST | REST | REST |
| Multi-line comments | yes | yes (`line_range`) | no | no |
| Resolve threads | GraphQL `resolveReviewThread` | REST (discussion `resolved`) | version-gated | version-gated (≥ 1.26) |
| Verdict: approve | review event | `POST /approve` | review event | review event |
| Verdict: request changes | review event | `reviewer_state` of `bulk_publish` from GitLab 19.2, otherwise hidden | review event | review event |
| Edit / delete own comments | yes | yes | version-gated | version-gated |
| Comment now (outside a review) | `POST /pulls/{n}/comments` | `POST /merge_requests/:iid/discussions` with a `position` | a one-comment review with event `COMMENT` | same as Forgejo |
| Reply now | `POST /pulls/{n}/comments/{root id}/replies`, with the thread's first comment | `POST /discussions/:id/notes` | a one-comment review on the thread's line; outdated threads take no replies | same as Forgejo |
| File-level comments | `subjectType: FILE` | `position_type: "file"`, version-gated separately for drafts and for comment now | no | no |
| Comments outside hunks | no | no | no | no |

Rever reads the instance version when connecting and turns capabilities off rather than failing.

Rever's drafts are local until Submit, so "Comment now" never collides with a review in progress. The exception is a GitHub pending review started in the browser, handled as described below.

### Submitting a review

| Forge | How the review is submitted |
|---|---|
| GitHub | GraphQL, because REST can't carry replies or file-level comments: `addPullRequestReview`, then `addPullRequestReviewThread` (line or file) and `addPullRequestReviewThreadReply` for each draft, then `submitPullRequestReview` with the verdict and one text: the summary, then your general drafts. Until that last call the review is pending and only you can see it, so the review appears whole or not at all. What a failed submit left there rever deletes, by the ids it saved, and starts over. Each user can have only one pending review: if you started one in the browser, the popover shows its comments and they go along; rever never deletes them. A review has one commit, so drafts written on an older version stay out: Comment now sends them |
| GitLab | The summary becomes a general draft note, then each draft becomes a draft note, then one `bulk_publish`; an approval is a separate call afterwards. Your drafts made in the browser are listed first and go along. The ids of the draft notes, the upload on its way and a mark for the running publish are in a file next to the review's, so a failed submit resumes and a lost answer posts nothing twice: while the last publish may still be running, rever sends nothing for up to 150 s. Before GitLab 19.7 `bulk_publish` can't be told which drafts to publish: rever stops if one is there that the popover didn't show. What stays open there, as on GitLab's own page: a draft you save in the browser in the moment of the submit can be published unseen, or deleted without being published |
| Forgejo / Gitea | One `POST /pulls/{n}/reviews` call with its comments, `commit_id` and the event |

### Refreshing

- Rever looks at the open MR when its window regains focus, at most every 30 seconds: new comments appear, a new push only shows a note. "Refresh" (`Ctrl+Shift+R`) and Submit load the new version. It never polls in the background, so idle costs nothing.
- GitHub requests send `If-None-Match` with the last `ETag`; an unchanged answer costs no rate limit there. GitLab counts a 304 like any other answer, so its requests send none.
- A look that fails says nothing. A refresh that fails says why, and the diff stays.

### HTTP behavior

- Every list call follows pagination, except the list of MRs in the target picker: the latest 100 of each group.
- A 429 or a secondary rate limit backs off according to `Retry-After`. The status bar shows the wait, and drafts stay safe.
- GraphQL answers HTTP 200 with an `errors` list for rate limits and missing scopes; rever reads that list like an error status.
- Permissions and the MR's state shape the UI: Approve is offered only if the forge lets you, and a merged or closed MR offers only Comment.

### Auth and TLS

- Tokens live in the OS keyring: Secret Service on Linux, Keychain on macOS, Credential Manager on Windows.
- When the keyring can't store a token (there is none, it is locked, or it fails), rever says so and offers a file that only your user can read: `tokens.json` in the state directory, mode `0600`. A token comes from `REVER_TOKEN_<HOST>` (`REVER_TOKEN_GITHUB_COM`; `-` becomes `__`, so that no two hosts share a name), then the stored one, then for GitHub the sign-in of `gh` (`gh auth token`), which is asked each time and never stored. The account's row names the source when it isn't the stored one, and so does a refusal.
- GitHub (github.com, `*.ghe.com`, GitHub Enterprise Server): a classic token with the scope `repo`, or `public_repo` for public repositories only, or a fine-grained one with at least Pull requests: Read and Contents: Read.
- GitLab: a personal access token with the scope `api`, or a fine-grained one with at least Metadata: Read; opening a merge request also needs Merge Request: Read and Code: Download, and listing them and telling your own comments apart User: Read; answering also needs Merge Request: Create and Update, and deleting your comments Merge Request: Delete. Submitting a review needs User: Read and Merge Request: Read and Update, and an approval Merge Request: Approve.
- One account per URL; connecting it again replaces token and CA. `http://` only to this computer and never through a proxy; redirects aren't followed.
- Tokens never go in `settings.toml`.
- A token that lacks a scope fails with an error naming the scopes rever needs.
- TLS uses reqwest's rustls with the platform verifier, which trusts the OS store. Each account can add a custom CA for self-managed instances. The fetch of a merge request over https checks certificates too, with the account's CA, even when the user's git config turns that off.

## 7. Assistant (ACP)

### Configuration

- An agent is a command that speaks ACP over stdio.
- The config shape mirrors Zed's `agent_servers` (`command`, `args`, `env`), so users can copy their existing entries.
- **Run on** picks this computer or one of the configured remotes. A remote agent starts as `ssh host sh -s` over the connection rever already holds for that host. Rever writes a short script on stdin that exports the environment (single-quoted), changes to the repo path and `exec`s the agent. dash and busybox read ahead of the line they run, so the script prints a marker just before `exec`, and the agent's ACP traffic follows on the same stdin only after rever has read it. Secrets never appear in argv.
- Closing a chat closes the agent's stdin and waits two seconds before ending the process, so remote agents don't linger.

### Model, effort and other session options

ACP agents advertise their own options; rever doesn't hard-code model lists.
- After `session/new`, the agent returns `configOptions`: each has an `id`, a display `name`, a `category` (`model`, `thought_level`, `mode`, `model_config`, or `_custom`), and a type: `select` (flat or grouped values) or `boolean`. Rever shows them in the agent's order, under the agent's own labels, as dropdown or switch rows on the agent's settings page. So Claude Code shows Model and Effort, Codex shows Model and Reasoning effort.
- The page shows the options from the last real session, cached in the store, so it renders at once. Refresh starts the agent, opens a session, reads the options and closes it. An agent never used yet shows only Refresh. If the agent can't start, its error output replaces the options.
- Rever stores the chosen value per agent and option `id`; a project can override it (Assistant page, project scope).
- At the start of every assistant session rever calls `session/set_config_option` for each stored value the agent still offers, in the agent's order, and uses the full option list each response returns, since changing the model can change the effort choices. A stored value the agent no longer offers is skipped and the agent's default applies; the status bar says so once. The session's list updates the cache.
- `config_option_update` notifications from the agent update the cache.
- Agents that predate config options and only send `modes` get a Mode row from `session/set_mode`; model and effort rows appear only when the agent advertises them.

### Context the assistant gets

- **Every prompt includes the context inline:** the review summary, the selected lines with their path and line numbers, and the relevant threads. This alone works for any agent, wherever it runs.
- **Agents spawned locally also get rever's MCP server:**
  - Tools: `get_review`, `get_diff(path?)`, `read_file(rev, path)`, `list_threads`.
  - Transport: the session config lists `rever-cli mcp --port <port>` as a stdio MCP server, which every ACP agent must support. The bridge connects to the core's MCP server on `127.0.0.1` and presents the session token, which is passed in that MCP server's `env`, never in argv.
- **The agent's cwd** is your checkout, the MR's worktree, or, for remote agents, the repo path on the server.

### The assistant can't change anything

- Rever doesn't advertise the ACP client capabilities for writing files or opening terminals, and no MCP tool reads the terminal panel. No MCP tool stages, commits or pushes.
- Every `session/request_permission` for a tool of kind `edit`, `delete`, `move` or `execute` is denied automatically. `read`, `search`, `fetch` and `think` are allowed.
- The policy is fixed; there is no setting for it.
- Rever speaks ACP protocol v1. v2 waits until it leaves preview.

### Behavior

- Streamed tokens are coalesced to one repaint per frame, and only the chat view re-renders.
- Stop sends `session/cancel`; the partial answer stays in the transcript.
- A conversation belongs to one review and one agent. Switching MRs switches conversations; a new head doesn't end one.

## 8. Performance budget

### Frame budget

- 120 Hz is the aim, but the budget is not tied to it. The main thread gets **half of the display's frame interval**:

  | Display | Main-thread target (p99) |
  |---|---|
  | 120 Hz | ≤ 4.2 ms, the aim |
  | 60 Hz | ≤ 8.3 ms, the floor, checked on reference machines each release |

- **The main thread never waits.** Git, ssh, HTTP, diffing, parsing and markdown parsing run in the core's effect runner. Syntax highlighting and word diffs run on gpui-component's background executor; E0 confirmed both stay off the main thread.

### Interaction targets

| Action | Target |
|---|---|
| Keypress → paint (navigate, collapse, toggle, jump to file) | the next frame |
| Unified/split switch | the next frame on a typical MR; about 105 ms on the stress fixture, inside `Diff` (accepted, D27) |
| Scroll, resize a panel | no dropped frames on the stress fixture |
| Cold start → window painted | aim for ≤ 250 ms. GPU init on Windows and Linux can dominate, so this is measured, not gated. Grammars load lazily, never at startup |
| Reopen the last review from cache → diff visible | ≤ 150 ms after the window is painted |
| Syntax colors | async: plain text first, colors within 100 ms on a typical MR. The diff view colors files one at a time, so the stress fixture takes about 8 s to color fully |
| Network, git and ssh calls | never block; a spinner appears after 150 ms |
| Terminal flooded with output (`yes`, a large `cat`) | the diff still scrolls with no dropped frames; only the visible terminal tab repaints, at most once per frame |

### Stress fixture

- 2,000 files and 100k changed lines.
- One file with 50k lines and one line with 20k characters.
- 200 threads.

Memory: ≤ 150 MB idle on a typical MR (a guess until measured), ≤ 1 GB on the stress fixture. E0 measured 829 MB peak; about half is the diff view's per-span style storage (about 167 bytes per span). The GUI uses mimalloc, which peaks at about 950 MB over repeated reloads where glibc with one arena peaked at about 805 MB; the user chose mimalloc anyway (2026-12-08). With syntax colors (E7, 2026-12-23) the stress fixture is over the limit: 1.12 to 1.24 GB after opening, 1.57 GB peak over repeated reloads.

### Techniques

| Area | Technique |
|---|---|
| Diff list | gpui-component's `Diff`: one virtualized list with sticky file headers. `set_files` runs only when a target or head loads; threads, drafts and collapse go through calls that keep scroll and selection. If `Diff` fails M0, the fallback is a gpui `list` with `ListState::splice` and a header overlay |
| Context | Files that start expanded get full-file context, so expanding needs no second git call. Files that start collapsed (generated, lockfiles, over 5k changed lines) get `-U3`, and their full context is fetched when expanded |
| File tree | `uniform_list` over the flattened visible nodes |
| Text shaping | A stable `SharedString` and stable runs per row, so shaping hits `LineLayoutCache` |
| Long lines | `Diff` scrolls sideways and shapes long lines in chunks; nothing is cut (E0 measured a 20k-character line inside the budget) |
| Large files | Lockfiles, generated files and files over 5k changed lines start collapsed |
| Word diff | gpui-component's inline diff, skipped for lines over 1k characters |
| Panels | Each panel is a separate entity rendered with `.cached()`. It needs a definite size, which panels have |
| Highlighting | tree-sitter through `Diff`'s highlighter hook, per hunk side, cached. Full-context files are one hunk, so multi-line strings and comments color correctly on both sides |

### Checks

- **CI bench (CPU side):** gpui headless with `bench-support`, scripted scroll, jump and toggle over the stress fixture.
  - Fails above 16 ms p99, a ceiling that shared runners' jitter can't trip.
  - Warns above 8.3 ms.
- **Reference-machine bench per release:** the same script on each OS's reference machine, held to the frame budget above and to a 20% regression limit against the previous release.
- **Real-GPU check per release:** the profiler overlay on each reference machine, scrolling the stress fixture. The headless bench can't see GPU or shaping costs.
- **Dev builds:** gpui's `profiler` hang detector, with `frame_budget` taken from the display's refresh rate.

## 9. Error handling

| Failure | Behavior |
|---|---|
| ssh: unknown or changed host key | Unknown: the message says to connect once with `ssh <host>` in a terminal. Changed: to find out why first, then the `ssh-keygen -R` line |
| ssh: no agent or passphrase-protected key | Message with the fix for each OS. On Windows that means enabling the `ssh-agent` service |
| ssh: password or 2FA | The message holds the `ssh -fNM -S …` line that opens a session rever can use (Linux and macOS) |
| ssh connection drops | The diff stays on screen and drafts keep working. The status bar says why the server can't be reached, with Retry; coming back to the window tries once more. No timer (D18). A stage, commit or push whose answer was lost is never sent again: the message says to look whether it went through |
| Token invalid or expired (401/403) | A status-bar error links to Accounts, and a page that couldn't load has an Open Accounts button. Drafts stay saved on disk |
| Token lacks a scope | The error names the scopes rever needs and links to Accounts |
| Rate limited (429, or GraphQL `RATE_LIMITED`) | Backoff using `Retry-After`, with the wait shown in the status bar |
| Offline | Cached reviews open read-only and drafting works. Submit is disabled until the forge answers again |
| Submit fails partway | GitHub's comments sit in a pending review only you can see, and the retry replaces them. GitLab resumes from the uploaded draft notes, and waits while the last submit may still be arriving. Forgejo submits in one call. Nothing is half-posted for others |
| GitHub: a pending review already exists | The Submit popover shows its comments, and they go along. Comment now says that GitHub refuses it until then |
| The MR is merged or closed | The Overview header says so; only Comment is offered |
| GitLab: no `diff_refs` yet, or the fork's branch is gone | The review shows "Couldn't load" with the forge's reason and Retry |
| The head moves during a review | The status bar offers the new version, the diff stays until the click. Then drafts move with their lines, and those whose line changed are marked outdated (§5) |
| Leaving an MR whose checkout has your changes | `Kept the checkout of !482 with your changes: ` and the folder |
| A push, and the checkout has your changes | The file opens from the old checkout, and the status bar says at which commit it stays |
| The checkout can't be made | `Couldn't check out !482: ` and git's reason. The review goes on |
| Force push breaks "since last review" | The last reviewed head is no longer an ancestor, so rever shows the full diff and the status bar says the history was rewritten. The dots stay on the commits that the reviewed head doesn't have; comparing the two pushes shows the difference |
| Comment now or reply now fails | The text goes back into the composer or reply field, and the forge's error shows in the status bar. Nothing is lost |
| Agent exits | The chat shows the exit code and the end of stderr, with a Restart button. The transcript stays |
| Agent asks to edit or run something | Denied automatically, with a line in the chat |
| Binary, submodule, LFS, symlink | A dedicated placeholder row with the old and new pointer or SHA |
| `git` missing or older than 2.41 on this computer | Checked at startup; a blocking message explains how to install it |
| `git` older than 2.30 on a remote host | The remote's project shows the version found and the one needed |
| Staging: the branch, the index or the file changed since you read it | Nothing is written. The status bar says so and the new diff is shown |
| Another git holds `index.lock` | The status bar names the file. Rever never deletes it |
| A commit hook fails, or git has no user name | "Commit failed" with the last lines git or the hook printed, in the commit box; the message stays |
| A hook, signing key or push takes long | Reading goes on; after 10 s the commit box says what it waits for. Rever never stops it, also not when you quit |
| A hook changes the commit | "The commit differs from what was staged"; nothing is undone |
| Push rejected, or it needs a password or an unknown host key | The commit box says why and what to do in a terminal. Rever never forces a push and never asks for a password |
| A panic | The panic and its backtrace go to the log; the log path is in "Open log" in the palette |

## 10. Testing

| Layer | How |
|---|---|
| `git`, `diff` | Fixture repositories built by a script into a temp dir. Golden snapshots (`insta`) of rows for unified and split mode, renames, modes, symlinks, submodules, LFS pointers, CRLF, binary and huge files, untracked files and a repository with no commits |
| Moving drafts | Every edit of a five-line file: a draft moves exactly if all its lines survive, and then holds the same text |
| Push compare | Fixture repositories with a rebase onto a newer base, with and without conflicts |
| `forge` | `httpmock` with recorded JSON per forge and version, covering pagination, 429, GraphQL `errors`, GitHub's `ETag`, the pending-review conflict, a resumed GitHub submit and GitLab's remote drafts. Anchor positions are checked against the forge documentation examples |
| ssh | A fake `ssh` runs the batch script in a local `sh -s`, dash, bash and busybox where installed. A live run against a real sshd container covers sh, bash, zsh and fish as login shells |
| `agent` | A small fake ACP agent built as a test binary. It checks the handshake, prompt, streaming, cancel, MCP tool calls, the remote start script and that edit/execute permission requests are denied |
| `update` | Pure tests: feed messages, assert state and effects, with no runtime. Most domain behavior is tested here |
| UI | gpui `TestAppContext`, only for what gpui itself can get wrong: panel toggles, sidebar views, navigation, collapse, composer, context menus, settings window and scopes, empty states |
| Performance | The CI bench and the per-release checks from §8 |
| Platforms | CI matrix: Linux, macOS, Windows. The bench gate runs on Linux; the other two run the test suite. |

## 11. Milestones

Each milestone groups epics from FEATURES.md and produces something you can use. FEATURES.md's order is the build order.

| # | Epics | Delivers |
|---|---|---|
| M0 | E0 | **gpui spike, about 2 weeks, go/no-go.** Unsigned builds on all three OSes that render the stress fixture: unified and split, sticky headers, text selection, the inline composer with IME input, highlighting of both sides. The diff is gpui-component's `Diff` fed from a stub of `rever-core` state, so the spike also proves the core/UI seam and the component's scale; the frame bench runs on this real diff. If gpui fails here, we know before writing forge, ssh or ACP code |
| M1 | E1–E12, E25 | Local review: uncommitted changes, branch, commit or range; stage, commit and push; file tree, viewed marks, drafts, export, command palette, open in editor, the CI bench |
| M2 | E13–E18, E30 | GitLab: accounts, MR picker, overview, threads, comment now, re-anchoring, submit, "since last review", push compare |
| M2b | E29 | GitHub: the same steps as M2 |
| M3 | E19 | Remote sources over ssh |
| M4 | E21, E22 | Assistant: ACP agents, agent settings pages with session options, MCP tools, remote agents, permission policy |
| M5 | E20, E23, E24 | Forgejo/Codeberg (Gitea best effort), terminal panel, packaging: AppImage and tarball on Linux, a notarized `.dmg` on macOS, a signed MSI on Windows |

## 12. Stack

| Concern | Choice | License |
|---|---|---|
| UI | `gpui-kit` 0.13, which brings gpui-component and `gpui-pre =0.3.16` (a gpui snapshot) with its platform crates | Apache-2.0 |
| Runtime | `tokio`, owned by the core on its own thread; no gpui bridge | MIT |
| HTTP | `reqwest` 0.13 with its default rustls, which includes the platform verifier | MIT/Apache |
| Storage | JSON files through `serde_json`, no database (D28) | MIT/Apache |
| Syntax highlighting | `tree-sitter`, with 23 curated MIT/Apache grammars. Highlight queries come from the grammar crates or nvim-treesitter (Apache-2.0), **not** from Zed | MIT, Apache-2.0 |
| Agents | `agent-client-protocol` (v1) and `rmcp` | Apache-2.0 |
| Terminal | `alacritty_terminal` 0.26 (PTY, ConPTY and VT parsing) | Apache-2.0 |
| Keyring | `keyring-core` with one store crate per OS (pure-Rust D-Bus on Linux) | MIT/Apache |
| Logs | `tracing` with `tracing-subscriber` and `tracing-appender`: daily files, seven kept | MIT |
| Git | the system `git` CLI: ≥ 2.41 on this computer, ≥ 2.30 on remote hosts | — |
| Notices | `cargo-about` for crates, plus a manifest for bundled grammars, queries and icons | — |
| Packages | `cargo-packager`: AppImage, `.dmg` and MSI from one config | — |
| Everything else | persistent data, settings, fuzzy filter, paths, time, CLI helpers, tests and license gates, with versions and rejected alternatives: [docs/architecture.md §7](docs/architecture.md#7-crates) | permissive only (docs/architecture.md §6) |

## 13. Decisions

| # | Decision |
|---|---|
| D1 | Linux, macOS and Windows for v1 |
| D2 | Commercial (closed or BSD-3). No GPL code or assets |
| D3 | The assistant is any ACP agent; there is no built-in LLM |
| D4 | The assistant explains, and the permission policy enforces that it can't change anything. Hand-back is the forge review for MRs and an export for everything else |
| D5 | The git CLI is used for every source. Local sources run git directly; ssh means `sh -s` batches sent over stdin |
| D6 | The frame budget is half the display's frame interval: 120 Hz is the aim, 60 Hz the floor on reference machines. CI fails above a 16 ms ceiling |
| D7 | All panels collapse |
| D8 | Rever writes to your repositories in two cases only: to check out an MR (D30), and when you press Stage, Unstage, Commit or Push on your uncommitted changes (D31). Comparing two pushes only adds objects, never a ref. Rever itself never changes a file in your working tree and never forces a push; the assistant has none of these actions |
| D9 | tree-sitter replaces syntect/two-face, for clear grammar licenses and whole-file highlighting |
| D10 | M0 is a gpui go/no-go spike on all three OSes, run before any forge, ssh or ACP work |
| D11 | Native desktop UI. Only the requested surfaces are visible; there are no tags, banners or toasts, and the only counts are the diff's +/− totals and the pending drafts on Submit. Settings live in a separate Zed-style window shared with rest-client, and the sidebar has Explorer, Changes and History |
| D12 | Elm-style core with no UI dependency: the UI and the agent send messages, a pure `update` returns effects, the GUI observes immutable state. The diff view is gpui-component's `Diff` (docs/architecture.md, A1–A8) |
| D13 | Comments publish two ways, as on GitHub and GitLab: Add to review (drafts, posted together on Submit) or Comment now |
| D14 | Adopted from the UI research (docs/research/review-ui-patterns.md): draft list and count on Submit, push-to-push compare without rebase noise, thread navigation, file-level comments, narrow-pane split fallback, collapse on viewed and hide viewed, status-bar filters, answer to draft, `?` sheet with a single-key switch, generated files from `.gitattributes` |
| D15 | A terminal panel with tabs under the diff, one shell per tab, opened in the project (over ssh for remote sources). Not shared with the assistant, not restored after a restart |
| D16 | Comments only on lines inside the forge's hunks, on every forge; expanded context is read-only |
| D17 | GitHub reviews submit through GraphQL as a pending review; after a failure rever deletes what it added and starts over |
| D18 | No background polling: a review looks for news on window focus, and refreshes on Refresh and before Submit; `ETag` where the forge doesn't count a 304 (GitHub) |
| D19 | Rever speaks ACP v1 only. Agent options are cached from real sessions and refreshed on request, never by opening a settings page |
| D20 | MCP runs on `127.0.0.1` with a session token, reached through the `rever-cli mcp` stdio bridge on every OS |
| D21 | git ≥ 2.41 on this computer; on remote hosts ≥ 2.30 to look, ≥ 2.41 for MRs and comparing pushes |
| D22 | Raw HTML in forge and agent markdown shows as text, remote images are not loaded, links show their full URL |
| D23 | Offline, Submit waits: no queued submit. Drafts are already safe |
| D24 | One main window in v1, one `Core` per process |
| D25 | Panic logs only; no native crash dumps in v1 |
| D26 | Keymap: vim-style single keys in the diff (with a setting to turn them off), no key for Submit review, Control-based terminal keys on macOS |
| D27 | E0 go on Linux: keep gpui-component's `Diff`, syntax colors through its highlighter hook. Accepted: the 105 ms unified/split switch and 8 s full coloring on the stress fixture. Open: the Windows build, IME. The macOS build and the Xcode git version are left out of E0 |
| D28 | No database. Each review, project and agent has one JSON file in the state directory, loaded when it opens and replaced atomically on save; new fields take serde defaults, so there are no migrations. `rever.lock` keeps one rever per user: a second launch exits and says why |
| D29 | Settings and the keymap are TOML (`settings.toml`, `keymap.toml`), edited in place with comments kept; `toml_edit` approved |
| D30 | A project is a repository folder you open, as in Zed, on this computer or over ssh; there are no forge-only projects and no managed cache. An MR review is a detached worktree of the MR head, fetched into the project's repository under `refs/rever/mr/<N>/` and diffed like a branch; hooks are off on checkout; the worktree is removed when the review closes (user, 2026-12-08). Since E30 it is made at the first Open in editor, lives in the state directory and stays if you worked in it (lead, 2026-12-27). For a project on a server it lives there, in `~/.local/state/rever/worktrees/<id>/`, where the id names this computer's rever, so that two never remove each other's (lead, 2026-12-30) |
| D31 | Staging works on files and hunks, and only on text rever has shown: if the branch, the index or the file changed since, rever refuses and shows the new diff. Commit and push run your git with your hooks, signing and credentials; rever never asks for a password. A hook or another program can still change a commit while it is made; rever then says so. A push sends the current branch to the same name on its configured remote, and sets the upstream when there is none. Single lines, amend, discard, force push, pull, merge, rebase and new branches stay in the terminal (user, 2026-12-22) |
| D32 | GitLab first: E13 to E18 are built for GitLab, then the same steps for GitHub (E29), then Forgejo and Gitea (E20) (user, 2026-12-24) |

## 14. Review log

### Gemini 4 Neon, plan review, 2026-12-07

| # | Finding | Outcome |
|---|---|---|
| 1 | Scope on a git-pinned gpui is the biggest risk | **Accepted:** M0 is a go/no-go spike on three OSes (D10). **Rejected:** cutting ssh, which is the core remote-agent use case |
| 2 | Forge API errors: GitHub resolve is GraphQL-only; comments outside hunks get a 422; GitLab `bulk_publish` publishes every draft and needs `line_range`; Gitea comments are single-line | **Accepted:** capability matrix (§6), read-only expanded context, re-anchoring, remote draft ids, pending-review handling |
| 3 | Partial clone, git auth and mutating user repos | **Accepted:** managed cache with alternates (D8), `GIT_ASKPASS`, filter fallback. **Corrected:** git fetches missing blobs in one batch per diff command, not one per blob |
| 4 | Grammars bundled by two-face have mixed licenses | **Accepted:** switched to tree-sitter with curated grammars and an asset manifest (D9) |
| 5 | MCP token visible in argv, bare-repo cwd, read-only claim not enforced | **Accepted:** token in env, detached worktree, permission policy (§7) |
| 6 | ssh `sh -c` breaks with some login shells; separator framing; no working-tree target | **Accepted:** `sh -s` over stdin with length-prefixed output, `Target::WorkingTree`, ssh fixes in §9 |
| 7 | gpui `list` has no sticky headers; the headless bench misses GPU cost; cold start; hunk-only highlighting | **Accepted:** gpui-component's `Diff` with its sticky headers, per-release GPU check, cold start measured rather than gated, whole-file highlighting |
| 8 | Keyring on minimal Linux setups; corporate CAs | **Accepted:** env/file fallback, platform verifier, custom CA per account |
| 9 | Missing states: overview, edit/delete, pagination, 429, pending review, offline, renames, submodules, LFS, CRLF | **Accepted:** all added (§2, §5, §6, §9) |
| 10 | Cut Forgejo, ssh, expandable context, `.rever/review.md`, dual context paths, the M0 bench | **Partly accepted:** Forgejo moves to M5; the two context paths merge into one (inline context, plus MCP for local agents); the M0 bench runs on a real diff. **Rejected:** cutting ssh, Codeberg (both requested), expandable context (now read-only) and the review file (one command, and it matters for remote agents) |

### Gemini 4 Neon, review of the three documents, 2026-12-07

| Area | Outcome |
|---|---|
| Contradictions | **Accepted:** `Diff` replaces the hand-rolled list everywhere, with the list as the M0 fallback; outside-hunk comments are off on every forge (D16); Zed queries removed from §1; one data model in docs/architecture.md; milestones group epics; word diff is gpui-component's with a core fallback; the settings stores named; queued submit cut (D23); D11 names its counts; single-key shortcuts are user-only and apply at once; the keymap has a context column with `Ctrl+O` and the reply keys |
| `Diff` usage | **Accepted:** `set_files` only when a target or head loads; both sides highlighted, in batches; full context only for files that start expanded. E0 checks the `Diff` calls that keep scroll and selection, a leading slot for the Overview (else the Overview becomes its own view from the sidebar) and the span-highlight cost at scale |
| Processes | **Accepted:** local git runs without `sh`; remote agents start through an `sh -s` script; MCP on `127.0.0.1` (D20); MCP replies are effects; the runtime owns its thread; `UiMsg` gets its own channel |
| Forge APIs | **Accepted:** GitHub submit through GraphQL (D17) with the root comment id for replies; GitLab summary note, `line_code`, file comments gated per path; Forgejo listing per repo, line-number semantics, edit and delete gated |
| Epics | **Accepted:** E0 resized and stripped of signing and the gpui 0.2.2 view; the core comes before the shell; commands after the shell; the MR comment epic split in three with head movement before submit; the assistant split in two; missing Needs added; open in editor merged into navigation; `rever-cli` created with the MR cache |
| Missing states | **Accepted:** adding a forge repository, refreshing (D18), empty states, untracked files and unborn HEAD, MR states, cache repair and cleanup, outdated threads in the Overview, GitLab suggestion syntax, hostile markdown (D22), Stop and per-review conversations, GraphQL errors and scopes, one main window (D24) |
| Over-engineering | **Accepted:** replay cut; `rpds` dropped; settings re-read on focus instead of watched; CI gates on a 16 ms ceiling (D6); ACP v2 dropped (D19). **Rejected:** deferring MCP (kept, over TCP), cutting push compare (the force-push use case), and moving Settings into the main window (a decided design) |

### Crate research, 2026-12-07 (docs/research/crates.md)

| Question | Outcome |
|---|---|
| License allow-list | 0BSD and BSL-1.0 join the allow-list (gpui-component and `notify` need them; both ask less than MIT). `cbindgen` (MPL-2.0) is allowed as a build-time-only exception. `dwrote` (MPL-2.0, gpui's Windows font backend) is allowed unmodified, decided 2026-12-07. Correction, 2026-12-07: `option-ext` (MPL-2.0) ships too, through gpui's zed-font-kit → `dirs` on Linux and macOS (`cargo tree -e normal -i option-ext --target all`), so it stands on the same unmodified-dependency footing as `dwrote` |
| git minimum | 2.41 on this computer, 2.30 on remote hosts (D21); no `gix-attributes` |
| Raw HTML and images in markdown | Shown as text, images not loaded (D22) |
| ACP v2 | v1 only (D19) |
| New crates | Approved: `gpui-kit`, `serde`, `serde_json`, `anyhow`, `tracing-subscriber`, `tracing-appender`, `tempfile`, `which`, `shlex`, `keyring-core` and its three store crates, `vte`, `alacritty_terminal`, and `cargo-packager` as a build tool. `keyring`, `rpds` and the separate `rustls-platform-verifier` entry are dropped |
| Terminal editors | Open in a terminal tab (§2.15) |
| Native crash dumps | No; panics are logged (D25) |
| Zed's queries | Removed from §1 |
