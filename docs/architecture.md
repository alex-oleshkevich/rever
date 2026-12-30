# rever: architecture

The core is an Elm-style loop with no UI dependency. The UI and the assistant talk to it through messages, and the GUI is gpui with gpui-component, brought in through `gpui-kit`. PLAN.md §4 points here. Crate versions were checked on crates.io on 2026-12-07 (docs/research/crates.md).

## 1. Shape

```
  gpui UI           ACP agent           MCP tool call
     │ UiMsg           │ AgentEvent         │ McpRequest
     ▼                 └─────────┬──────────┘
  ui channel              results channel (bounded)
     └────────┬──────────────────┘
              ▼   biased: UI first
     ┌─────────────────────────┐
     │ update(&mut State, Msg) │   pure, one task
     │        → Vec<Effect>    │
     └─────┬─────────────┬─────┘
           │             ▼
           │      effect runner      git, ssh, http, store, agent, MCP
           │      (tokio tasks)  ── results come back as Msg
           ▼
  watch<Arc<State>> ──► gpui: Workspace pushes each changed review ──► views
```

Rules:

1. **`rever-core` has no UI dependency.** CI fails if it pulls in gpui. A text-mode (TUI) frontend could be added later on the same `Core` interface; nothing is built for it now.
2. **Everything that changes domain state is a message.** The UI, the ACP agent and MCP tool calls all send `Msg`s. `update` is the only code that changes `State`.
3. **`update` does no I/O.** It returns `Effect`s; the effect runner performs them on tokio and turns each result into a `Msg`. Replies to MCP calls are effects too.
4. **The UI only sends and observes.** `Core::send` returns nothing. Results, including "posting", "failed" and "offline", come back as state, so every in-flight and error state has to exist in `State` and on screen.
5. **Presentation state stays in gpui.** Cursor, scroll, folds, text being typed, hover and selection live in gpui entities (mostly gpui-component's `DiffState`). The test: if it matters after a restart or to the agent, it is domain state.

## 2. Crates

| Crate | Kind | Contents |
|---|---|---|
| `rever-model` | lib, pure | `Msg`, `UiMsg`, `State`, `Effect`, `update`, the settings schema, re-anchoring. No tokio, files, processes, network, clock or gpui |
| `rever-core` | lib, no UI | `Core`, the runtime thread and the effect runner: git and ssh, forges, state files, agents and MCP, terminals, keyring, settings files, highlighting |
| `rever-ui` | lib, gpui | generic widgets on `gpui-kit` with no rever types: window shell with three resizable, collapsible panels, title bar, status bar, panel header, icon button, menus and popovers, empty state, shortcut sheet, settings scaffold, chat transcript and composer, terminal view, the theme. Starts in E2 |
| `rever` | bin, GUI subsystem on Windows | the app: maps `State` to `rever-ui` widgets and `Diff`; one main window and the settings window |
| `rever-cli` | bin, console | from E22: `mcp` (a stdio bridge to the core's MCP server on `127.0.0.1`), driven over stdio, which a Windows GUI-subsystem binary can't offer |
| `rever-testkit` | dev-only | fixture repo builder, stress fixture, fake ACP agent, recorded forge responses |

`rever-model` never depends on `rever-core`, and `rever-ui` on neither. Split further only when compile times call for it. One process runs one `Core`.

## 3. The core

### Interface

```rust
pub struct Core;                                       // Clone + Send + Sync handle

impl Core {
    pub fn start(config: CoreConfig) -> Result<Core, StartError>;   // CoreConfig::from_platform() for the real dirs
    pub fn send(&self, msg: UiMsg);
    pub fn state(&self) -> watch::Receiver<Arc<State>>;
    pub fn shutdown(&self);                            // finishes queued settings writes, joins the thread
}
```

- `start` spawns an OS thread that owns a small tokio runtime, the `update` task and the effect runner, takes `rever.lock` and loads settings, and returns at once. If another rever holds the lock, `start` returns an error and the binary exits saying so. `shutdown` stops the tasks and joins that thread; the runtime is never dropped from inside an async context.
- `send` never blocks and never fails. `UiMsg`s go on their own unbounded channel, which `update` polls first; a person can't flood it. If the core has stopped, the message is dropped and `State::core` already says so.
- Effect results go on a bounded channel that effect tasks `await`, so a noisy agent waits instead of growing memory.
- `state()` works on any executor (`tokio::sync::watch`). A slow reader skips intermediate states; it never sees a stale one. E0 tests `state()` and `shutdown()` from gpui's `TestAppContext`.

### Messages, state, effects

```rust
pub enum Msg {
    Ui(UiMsg),
    Git(JobId, Result<GitOutput, GitError>),
    Forge(JobId, Result<ForgeReply, ForgeError>),
    Account(Result<AccountReply, AccountError>),              // the one running account call
    Store(JobId, Result<StoreReply, StoreError>),
    Agent(ChatId, AgentEvent),                                // tokens coalesced in the agent task
    Mcp(McpReqId, McpRequest),
    Terminal(TerminalId, TerminalEvent),                      // title, bell, exit(code); never output bytes
    Settings(Arc<Settings>),
    Tick(Instant),
}

pub enum UiMsg {
    OpenProject(Source), OpenReview(ProjectId, Target), OpenMr(ProjectId, String), ListMrs(ProjectId), CloseReview(ReviewId), Look(ReviewId), Refresh(ReviewId),
    SaveDraft(ReviewId, DraftInput), DeleteDraft(ReviewId, DraftId), RestoreDraft(ReviewId, Draft), PostNow(ReviewId, DraftInput), DismissPost(JobId),   // a reply is a PostNow with the anchor Reply
    Resolve(ReviewId, Arc<str>, bool), DeleteNote(ReviewId, Arc<str>, u64),   // an edit is a PostNow with the anchor Edit
    MarkViewed(ReviewId, Arc<str>, bool), CheckSubmit(ReviewId), Submit(ReviewId, SubmitInput), Export(PathBuf, Arc<str>),
    ExpandFile(ReviewId, Arc<str>),
    StartChat(ReviewId, AgentId), Prompt(ChatId, String, PromptContext), CancelPrompt(ChatId), RefreshAgentOptions(AgentId),
    ConnectAccount(AccountInput), TestAccount(String), RemoveAccount(String),
    SetSetting(Scope, SettingKey, Value), ReloadSettings, DismissNotice(NoticeId), ClearCache, LoadThreads(ReviewId),
    OpenTerminal(ProjectId), TerminalInput(TerminalId, Bytes), ResizeTerminal(TerminalId, Size), CloseTerminal(TerminalId),
}

pub enum Effect {
    Git(JobId, GitJob), Forge(JobId, ForgeCall), Store(JobId, StoreOp),
    Post(JobId, PostCall, Arc<[Draft]>),               // saves the drafts first; one post at a time, never cancelled
    Account(AccountCall), SaveAccount(Account), RemoveAccount(String),
    Agent(ChatId, AgentCall), McpReply(McpReqId, McpReply), Terminal(TerminalId, TerminalCall), Cancel(JobId),
    LeaveMr(Arc<Path>, Forge, u64),                    // removes an MR's checkout unless you worked in it; opening the repository does it for what a crash left
}

pub struct State {
    pub core: CoreStatus,                              // running, offline, stopping
    pub settings: Arc<Settings>,                       // with `accounts`; tokens are never in State
    pub account_check: AccountCheck,                   // the running account call, or how the last one ended
    pub projects: Arc<[Project]>,                      // with `work`: the one stage, commit or push that runs, or how the last one ended
    pub reviews: Arc<BTreeMap<ReviewId, Arc<Review>>>,
    pub mr_lists: Arc<BTreeMap<ProjectId, MrList>>,    // the open MRs per project, loaded when the target picker opens
    pub chats: Arc<BTreeMap<ChatId, Arc<Chat>>>,       // one per (review, agent)
    pub agent_options: Arc<BTreeMap<AgentId, Arc<AgentOptions>>>, // cached, or the agent's start error
    pub posts: Arc<BTreeMap<JobId, Post>>,             // what is on its way to the forge, or was refused; its text is a draft
    pub submission: Submission,                        // the Submit popover: the check, your drafts in the browser, the last reason; whether a submit runs is in `posts`
    pub terminals: Arc<[Terminal]>,                    // terminal_id, project_id, title, running or exited(code), grid handle
    pub opening: Option<Opening>,                      // the file that waits for its MR's checkout
    pub notices: Arc<[Notice]>,                        // status-bar messages with ids, cleared by Tick or DismissNotice
    pub layout: Layout,                                // panels' open and size, window bounds; zen is not saved
}

pub struct Review {
    pub source: Source, pub target: Target, pub mr: Option<Arc<MrInfo>>, // title, state (open, draft, merged, closed), author, description ready to draw, the project's address
    pub past: Past,                                    // the head you reviewed last, the commits new since then, the pushes
    pub diff_refs: Option<DiffRefs>, // an MR's base_sha, start_sha and head_sha, none before the forge answered
    pub files: Arc<[Arc<FileDiff>]>,
    pub threads: Threads,                              // their own `Load`, and what the last list found: none before one arrived
    pub drafts: Arc<[Draft]>, pub viewed: Arc<BTreeMap<Arc<str>, Arc<str>>>,  // path to blob sha
    pub load: Load,                                    // loading, ready, failed(error); a newer version on the forge is State.newer
    pub staging: Arc<Staging>, pub part: Part,         // uncommitted changes: what `git status` lists as staged and unstaged; the group on screen
    pub load_id: JobId, pub message: SavedMessage,     // the load the screen shows, sent back with every write; the commit message
    pub caps: Capabilities,
}

pub enum Source { Local { path }, Ssh { host, path } }   // as a path everywhere else: `ssh://host/path`, from `Source::address`; never joined or opened as a file
pub enum Target { WorkingTree, Branch { base, head }, Mr { project, number }, Commit { sha }, Range { from, to }, Pushes { from: Push, to: Push, rebase } }   // rebase: what only the newer base changed is hidden, shown, or part of the diff because the replay conflicts
pub struct FileDiff { old_path: Arc<str>, new_path: Arc<str>, status, old_mode: u32, new_mode: u32, kind /* text|binary|symlink|submodule|lfs */, added: u32, removed: u32, patch: Arc<str>, generated: bool, full_context: bool }
pub enum Anchor { Line { path, start: LineRef, end: LineRef }, File { path }, Reply { thread_id }, Edit { thread_id, note_id }, General }   // LineRef { side, line }: a range can start on the old side
pub struct Draft { draft_id, anchor: Anchor, quote: Arc<str>, body: Arc<str>, sent: Option<u64>, at: Option<DiffRefs>, outdated: bool }   // quote: the patch lines as they were; sent: the newest note when it was posted, so a list can tell that it arrived; at: the version its line numbers belong to. What a submit has on GitLab is in `<review>.uploads`, not on the draft

pub fn update(state: &mut State, msg: Msg) -> Vec<Effect>;
```

- **Every user-visible async state is a field.** `Load`, `Submission` and `posts` exist so the UI must draw loading, in-flight and failed states. A text on its way is a saved draft, and `State.posts` says that it is on its way or failed; on a failure the UI puts it back in the composer and sends `DismissPost`.
- **Structural sharing.** `Arc` everywhere and `Arc<BTreeMap>` for the few reviews and chats, so publishing a new `Arc<State>` after a message copies a few pointers. Files that didn't change keep their `Arc<FileDiff>`, and the UI compares pointers to see what changed.
- **Jobs are cancellable.** Each review owns its `JobId`s. `CloseReview`, or opening another target, emits `Effect::Cancel` for every job still running, and late results for unknown jobs are dropped in `update`. **A write (stage, unstage, commit, push) is never cancelled:** it isn't among those jobs, and rever quitting doesn't stop it. Each write names the load the user saw; the core compares branch, head and staged files with it before it writes, and the review reloads after every write, also a refused one.
- **Time is a message.** `update` never reads a clock; `Tick` carries one. That keeps `update` deterministic in tests.
- **MCP calls are answered from `State`** when it holds the answer, so the agent sees what the user sees. `read_file` for a revision or file not in `State` emits `Effect::Git`, and its result becomes `Effect::McpReply`. The reply channel stays in the effect runner, keyed by `McpReqId`.

### Effect runner

| Effect | Runs as | Notes |
|---|---|---|
| `Git` | local: `git` run directly, calls in parallel; ssh: one `ssh host sh -s` per batch | ssh batches send the script over stdin and read length-prefixed output blocks (PLAN §5). One spawn helper for every child process |
| `Account` | `reqwest`, then the keyring in `spawn_blocking` | one at a time; a token comes from `REVER_TOKEN_<HOST>` (`.` and `:` as `_`, `-` as `__`), `tokens.json` (`0600`), the keyring, then `gh auth token` for GitHub |
| `Forge` | `reqwest` on the runtime | one `Http` client: auth, pagination, GitHub's `ETag`, GraphQL `errors`, `Retry-After`, backoff |
| `Store` | `spawn_blocking`: read one JSON file, or replace it atomically (`tempfile`, fsync, rename) | one file per review, project and agent, plus `project-settings.json`, every project's setting overrides keyed by project path; saves to the same file queue on its mutex, and the newest `State` is what gets written (D28) |
| `Agent` | one task per ACP process (`agent-client-protocol`, v1) | tokens coalesced to one `Msg::Agent` per frame; the permission policy is applied here, before `update` sees anything. Remote agents start as `ssh host sh -s` with a start script on stdin (PLAN §7) |
| MCP | `rmcp` server over `transport-async-rw` on a `127.0.0.1` TCP listener | the `rever-cli mcp` bridge connects and presents the session token; each tool call becomes `Msg::Mcp`, each answer an `Effect::McpReply` |
| `Terminal` | `alacritty_terminal`'s PTY and event loop, one OS thread per tab | output goes into the tab's `Arc<FairMutex<Term>>` and bumps a per-tab frame counter the GUI watches; only title, bell and exit become `Msg::Terminal` |

Settings: `toml_edit` reads and writes `settings.toml`, keeping comments; writes are atomic through `tempfile` in the same directory, after resolving a symlinked file. The GUI sends `ReloadSettings` when a window regains focus; changes arrive as `Msg::Settings`. No file watcher. Project values live in `project-settings.json` in the state directory, a JSON object from project path to its overrides, read in `Core::start` and replaced atomically like `layout.json`. "Edit in settings.toml" creates the file if it is missing and opens it with the platform opener (`xdg-open`, `open`, `explorer`) through the spawn helper, the path as one argument and no shell; a failure becomes a notice.

Layout: `layout.json` in the state directory holds each panel's open state and size, the window's bounds and maximized state, and the last light or dark setting the system reported: Linux reports light until the desktop portal answers, about 150 ms after the window opens, so the first frames use the stored one. `Core::start` reads it (a missing or broken file gives the defaults, logged, no notice); `UiMsg::SetLayout` and `UiMsg::SetWindow` write it through `Effect::SaveLayout` with the same atomic replace as settings. The window sends its bounds once, when it closes; at launch, bounds off every display are centered on the primary one.

Projects: `projects.json` in the state directory is an array of paths, the latest opened first. `Core::start` reads it into `Msg::Projects` before it publishes the first `State`; `Effect::SaveProjects` writes it after each project that opened. A broken file or a failed write is only logged.

File order: the core sorts every list of files with the model's `tree_order`; the GUI's trees keep the order they are given.

Logs: `tracing-subscriber` with `tracing-appender`, daily files in the state directory (the data directory on macOS and Windows, where `etcetera` has no state directory), seven kept. A panic hook writes the panic and backtrace through `tracing`.

## 4. The GUI

### Window

```
┌ Root (gpui-component) ─────────────────────────────────────────────┐
│ TitleBar   project ▾  /  target ▾                   Submit review 2 │
├────────────┬────────────────────────────────────┬──────────────────┤
│ Sidebar    │ ReviewPane                         │ AssistantPanel   │
│ Explorer   │  Overview: description, threads    │  ChatView        │
│ Changes    │  Diff (gpui-component)             │  (markdown)      │
│ History    │   annotation ► ThreadView          │                  │
│            │   annotation ► Composer            │  PromptInput     │
│            ├────────────────────────────────────┤                  │
│            │ TerminalPanel: TabBar, TerminalView│                  │
├────────────┴────────────────────────────────────┴──────────────────┤
│ StatusBar   notices · filters (whitespace, viewed, commits hidden) │
└─────────────────────────────────────────────────────────────────────┘
 overlays: Picker · Palette · Submit popover · menus     own window: Settings
```

The three columns sit in `h_resizable`, and every panel collapses (D7). `DockArea` would add tabs and drag-docking that the design doesn't use. v1 has one main window.

### Reuse map (gpui-kit 0.13: gpui-component, gpui-base, Lucide icons)

| Region | Built from | What rever writes |
|---|---|---|
| Diff | `diff::Diff` and `DiffState`: unified and split, sticky file headers, file collapse, line-range selection events, `on_add_annotation` (the hover "+"), annotation slots, gutter markers, span highlights, word diff (`with_inline_unit`), folding unchanged lines, `next_change`, `scroll_to_file`, `scroll_to_line` | `ThreadView`, `Composer`, mapping drafts and threads to `DiffAnnotation`s, width-based split fallback, empty states |
| Plain file view | `input` in read-only mode with the code font | Explorer's unchanged files |
| Sidebar | `tree`, `list`, `tab` | Explorer, Changes and History (pushes, commits) |
| Pickers, palette | `searchable_list`, `command` | MR, branch, file, thread and shortcut sources |
| Markdown | `TextView` with `markdown_extensions(MarkdownExtensions::default().raw_html(false))`, `link`, `on_link_click` and `image_source` | the text, prepared in the core: control characters out, images as a line with their URL, too long or too deeply nested text cut or as code; showing the full URL before a link opens; refusing remote images |
| Assistant | `MessageScroller` (virtualized transcript that follows the tail, with a jump-to-latest button), `Message` and `MessageGroup`, `TextViewState::push_str` for streamed markdown (stream fade set to zero, no decorative motion), `input` for the composer, `popover` for the agent, model and effort pickers in the composer bar | context chips, tool-call rows, "Draft comment", Stop |
| Settings window | `base::Tabs`, `select`, `checkbox`, `NumberInput`, `input` | the bar, page list, rows, override reset; later the Accounts, Remotes and Agents pages |
| Chrome | `title_bar`, `status_bar`, `popover`, `menu`, `kbd`, `tooltip` | the Submit popover with its draft list |
| Theme | `Theme` | the mockup's oklch tokens converted to `Hsla` |

Not used: `notification` (no toasts, D11), `dock`, the built-in syntax highlighter.

### Who owns what

```mermaid
flowchart TD
  C[Core: watch Arc&lt;State&gt;] --> W[Workspace]
  W -->|show| SB[Sidebar]
  W -->|show| RP[ReviewPane]
  RP --> DS[DiffState entity]
  RP --> TV[ThreadView entities]
  RP --> CP[Composer entities]
  W --> AM[ChatModel entity] -.observe.-> AP[AssistantPanel]
  W --> TP[TerminalPanel] --> TE[TerminalView entities]
  CP -->|Core::send| C
  SB -->|scroll_to_file| DS
```

- `Workspace` holds the `Core` handle and one `cx.spawn` loop on `state()`. When a review's `Arc` changes, its `sync` calls each view's `show` with it; a view returns early when nothing it draws changed, and never touches channels. `observe_window_activation` sends `ReloadSettings` and `ReloadKeymap`.
- `ReviewPane` calls `DiffState::set_files` only when a target or head loads, because it replaces every file and resets scroll, selection and expanded context. On a reload it builds a new `DiffState` with the same collapsed files and puts the file or line at the top back: a painted state's `scroll_to_line` lands one pinned header lower. Threads, drafts, pending posts and collapse go through the calls that keep that state. E0 confirmed them: `set_mode`, `set_file_collapsed`, `set_all_files_collapsed`, `collapse_unchanged` and `expand_unchanged` keep scroll and selection, annotations are passed per render, and `set_context_lines` keeps scroll but clears expanded context.
- Repaints are coalesced to one per frame; streamed agent tokens only re-render `AssistantPanel`.
- `TerminalView` repaints when its tab's frame counter moves: it locks the grid only to copy the visible cells, batches same-style cells into one shaped run per row, and draws with the code font. Keys go out as `TerminalInput`; in its key context `Terminal` every key goes to the shell except Ctrl+Shift chords, ``Ctrl+` `` and `Ctrl+,` (on macOS every Cmd chord stays with the app, and the terminal keys are Control chords, since ``Cmd+` `` cycles windows).
- The Overview is the first entry of the diff list when `Diff` has a leading slot that scrolls with it. E0 checks; without one, the Overview is its own view, opened from the Changes sidebar.

### Feeding the diff

```
 git diff -U<whole file> (files that start expanded) ─┐
 git diff -U3 (generated, lockfiles, > 5k changed)  ──┴► per-file patch ──► DiffFile::parse_with (background)
 core: forge hunks decide which lines take comments; drafts re-anchor across heads
 DiffState::with_syntax_highlighter(core Highlights) ──► tree-sitter per hunk side, gpui background executor
```

- Files that start expanded get full-file context, and `with_context_lines(Some(3))` folds it, so expanding needs no second git call. Both sides of the file are in that patch, and a full-context patch is one hunk, so highlighting sees the whole file.
- Files that start collapsed get `-U3`. Expanding one sends `ExpandFile`, which fetches its full-context patch and resets that file through `set_files` once.
- Commentable lines come from the forge's own hunks; expanded context is read-only (PLAN D16).
- Syntax colors go through `DiffState::with_syntax_highlighter`, which calls the core's `Highlights::highlight(language, text)` once per hunk side off the main thread. It walks the query's captures itself, because `tree-sitter-highlight` cannot stop a slow query; a text over 2 MiB or 5 s stays plain, and after four such texts so does the rest of the review. The hook sees one hunk at a time, so a `-U3` hunk that starts inside a multi-line string or comment colors wrongly (E0: every line of such a hunk); full-context files are one hunk and color correctly. Span highlights are only for a few spans, such as search matches: `Diff` rebuilds their index on every render, and E0 measured 79 ms per frame when syntax colors went that way.
- Split falls back to unified while the pane is narrower than the split minimum, and the toolbar shows the effective mode. Asking for split in a narrow pane hides the assistant panel when that makes room (PLAN §2.6).

### Keys

- gpui `actions!` in the `rever` namespace, with key contexts `Workspace`, `Sidebar`, `CommitBox`, `History`, `Diff`, `Composer`, `Reply`, `Chat`, `Picker`, `Terminal`.
- `keymap.toml` sits next to `settings.toml`. Each table is a gpui context predicate (`[Workspace]`, `["Workspace && !Input"]`), each entry a keystroke and a namespaced action (`"ctrl-alt-b" = "rever::ToggleSidebar"`). The core reads it at start and when a window regains focus and publishes it as `State.keymap`; a broken file keeps the previous keys and shows `keymap.toml line N: …`, and an entry that can't bind shows `keymap.toml: unknown action "…"` (or invalid keystroke or context) in the status bar.
- The GUI binds in this order: gpui-kit's own bindings (captured once after `gpui_kit::init`, since `clear_key_bindings` wipes them), rever's defaults, then the user's entries, so a user entry wins in the same context and `"zed::NoAction"` unbinds a default. User tables bind in table-name order. Every rever binding is a `DEFAULT_KEYMAP` row in `crates/rever/src/keymap.rs`: a `cx.bind_keys` elsewhere is wiped by the next re-bind, so later epics add their keys there.
- Key names on screen come from the kit's `Kbd` (`Ctrl+Shift+P`, glyphs on macOS): `key_text` in menus and lists, `tooltip_with_action` in tooltips, which needs a context (`TOOLTIP_CONTEXT`), or it finds no binding.
- The component's own `Diff` context keeps its scrolling and copy keys; rever adds `j k n p N P ] [ c s v u` on top. `?` lives in `Workspace && !Input`, so it works before a diff exists.
- The "single-key shortcuts" setting (`single_key_shortcuts`, user-only, default on). Off drops every binding, rever's or the user's, whose first keystroke is one character without Ctrl, Alt, Cmd or Fn. On, every such binding gets the context `(<context>) && !Input`, so it never fires while a text field has focus. A change re-binds when the window regains focus.

## 5. Testing

| Tier | Covers | How |
|---|---|---|
| `update` | every domain rule: drafts, comment now, submit and resume, outdated drafts, push compare, viewed marks, refresh, cancellation, MCP answers | pure tests: feed `Msg`s built in Rust, assert `State` and the returned `Effect`s. `proptest` for re-anchoring. No runtime |
| Effect runner | git, parsers, forges, store, agents, MCP bridge | fixture repos, `httpmock` with recorded JSON, the fake ACP agent, a temp state directory, `insta` |
| GUI | mapping state to annotations, focus, popovers, settings window, split fallback, empty states | gpui `TestAppContext` |
| Performance | frame budget | the bench in PLAN §8 |

## 6. Gates

| Gate | Check |
|---|---|
| UI fence | `cargo tree -e normal` lists no `gpui` for `rever-core` and `rever-model`, and no `tokio` for `rever-model` |
| Pure update | `rever-model` depends on nothing but `serde`; its `clippy.toml` bans files, processes, sockets, `Instant::now` and `SystemTime::now` |
| UI never blocks | `clippy.toml` in `rever` bans `std::fs`, `std::process` and blocking network calls |
| Licenses | `cargo deny check licenses bans advisories sources`, over the three shipped targets. Allow-list: MIT, Apache-2.0, BSD-2-Clause, BSD-3-Clause, ISC, Zlib, Unicode-3.0, CC0-1.0, Unlicense, 0BSD, BSL-1.0. Exceptions, each with its reason: `cbindgen` (MPL-2.0, runs only at build time); `dwrote` and `option-ext` (MPL-2.0, in gpui's font stack: `dwrote` is the Windows font backend, `option-ext` comes through zed-font-kit → `dirs` on Linux and macOS; both shipped unmodified, their source available upstream). Unmaintained-crate advisories in the gpui stack get an `ignore` entry with a reason until gpui-kit moves. Bundled fonts may also be OFL-1.1, with the license text beside the file. `cargo about` writes the notices file |
| Tests | `cargo nextest run --workspace` on Linux, macOS, Windows |

## 7. Crates

| Concern | Choice | Version | License | Instead of |
|---|---|---|---|---|
| GUI | `gpui-kit`: gpui-component, gpui-base, the platform crates and Lucide icons, pinning `gpui-pre`. Features `gpui-pre`, `component`, `assets`, `web-threads` with defaults off, shared with rest-client, which depends on `rever-ui` through git; the `rever` binary adds `x11` | 0.13.0, `gpui-pre =0.3.16` | Apache-2.0 | `gpui-component` alone: no platform crate, so no window; official `gpui` 0.2.2: gpui-component doesn't build on it |
| Elm loop | our own `update` in `rever-core` | — | — | `crux_core` 0.20: built for shells that perform the effects; `gpui_tea` 0.1: too young; `iced`: a different toolkit |
| Collections | `Arc<BTreeMap>` and `Arc<[T]>` from std | — | — | `rpds`: structural sharing for maps that hold a handful of entries |
| Runtime | `tokio`, owned by the core | ≥ 1.54.1 | MIT | `gpui_tokio`: not on crates.io, and unneeded |
| Serialization | `serde`, `serde_json` | 1.0.229, ≥ 1.0.157 | MIT/Apache | — |
| HTTP | `reqwest` with its default rustls (aws-lc-rs and the platform verifier), `http2`, `socks`, `system-proxy`; custom CAs through `tls_certs_merge` | 0.13.5 | MIT/Apache | `octocrab`, `gitlab`: three auth, retry and error models over about 20 endpoints |
| GitHub GraphQL | query strings and serde structs | — | — | `graphql_client`: codegen for about five queries |
| Storage | JSON files through `serde_json`, replaced atomically with `tempfile` | — | — | `rusqlite`: a database for per-review documents nobody queries across (PLAN D28) |
| Git | the system `git` CLI (≥ 2.41 here, ≥ 2.30 on remotes); paths as lossy UTF-8, so a non-UTF-8 name shows U+FFFD (bead rever-6eo) | — | — | `gix`: can't serve the ssh path (D5); `gix-attributes`: replaced by `check-attr --source` |
| Highlighting | `tree-sitter`, one crate per curated grammar (docs/research/crates.md lists the 23) | 0.27.2, from `vendor/` (A14) | MIT | `tree-sitter-language-pack`: mixed grammar licenses behind one label; `tree-sitter-highlight`: a query cannot be stopped |
| Markdown depth and images | `markdown`, the parser the kit draws with, used in the core to measure nesting and to find images | 1.0.0 | MIT | a scanner of our own: 4 KB of `*` count as depth 1 for it and nest 1,003 deep in the kit |
| Word diff | gpui-component's inline diff | - | - | `similar` for moving drafts: git's line diff already does it |
| Agents | `agent-client-protocol` (v1, no `process` feature), `rmcp` (`server`, `transport-async-rw`) | 5.6.1, ≥ 3.12.1 | Apache-2.0 | — |
| Terminal | `alacritty_terminal`, with its `tty` module for PTY and ConPTY | 0.26.0 | Apache-2.0 | `portable-pty` plus `vte`: two crates and our own grid, scrollback and selection; `wezterm-term`: not published on crates.io |
| Escape sequences | `vte`, stripping control sequences from agent stderr and remote output | 0.15.0 | Apache-2.0/MIT | `strip-ansi-escapes`: pins a second `vte` |
| Secrets | `keyring-core` with `zbus-secret-service-keyring-store` (`rt-tokio-crypto-rust`), `apple-native-keyring-store`, `windows-native-keyring-store` | 1.1.0; 1.0.1, 1.0.3, 1.1.0 | MIT/Apache | `secrecy`: `UiMsg` needs `Eq`, so our own `Secret`; `keyring` 4: a sample wrapper over the same crates, per its README |
| Settings | `toml_edit` (`serde`), `tempfile` for atomic writes | 0.25.21, 3.27.0 | MIT/Apache | `toml`: drops comments on write; `jsonc-parser`: settings are TOML (PLAN D29); `notify`: a watcher, replaced by re-reading on focus |
| Commands | `which` for `PATHEXT` on Windows, `shlex` for `$EDITOR` with arguments | 8.0.7, 2.0.1 | MIT, MIT/Apache | — |
| Fuzzy filter | `frizbee` | 0.13.0 | MIT | `fuzzy-matcher`: unmaintained since 2020; `nucleo-matcher`: MPL-2.0 |
| Paths, time | `etcetera`, `jiff` | 0.11.0, 1.1.0 | MIT/Apache, MIT/Unlicense | `dirs`, `directories`: chosen against for `option-ext` (MPL-2.0), which gpui's font stack ships anyway (§6); no gain in switching back |
| Errors, logs | `thiserror` (core), `anyhow` (binaries), `tracing`, `tracing-subscriber`, `tracing-appender` | 2.0, 1.0.105, 0.1, 0.3.23, 0.2.5 | MIT/Apache, MIT | `human-panic`, `sentry`: stderr reports, or data leaving the machine |
| CLI helpers | `clap` | 4.6 | MIT/Apache | — |
| Allocator | `mimalloc`, the GUI binary's global allocator | 0.1.52 | MIT | glibc malloc kept each reload's freed blocks in per-thread arenas (peak RSS 508 MB to 1.6 GB over four reloads); `mallopt(M_ARENA_MAX, 1)` fixed it with the workspace's only `unsafe` and peaked about 145 MB lower than mimalloc (805 vs 950 MB over 8 reloads); the user chose mimalloc (2026-12-08) |
| Tests | `insta`, `proptest`, `httpmock` (with `record`), `tempfile`, `cargo-nextest` | 1.49, 1.12, 0.9, 3.27, 0.9 | MIT/Apache | `wiremock`, `mockito`: no recording |
| License gates | `cargo-deny`, `cargo-about` | 0.22, 0.9 | MIT/Apache | — |
| Packages | `cargo-packager` (build tool) | 0.11.8 | MIT/Apache | `cargo-bundle`: no `.dmg`, experimental MSI |

## 8. Traps

1. **Tokio code outside the runtime panics.** reqwest, `tokio::process` and timers need the core's reactor. GUI code must never call them; it sends a `UiMsg`. The UI clippy ban enforces most of this.
2. **Child processes flash console windows on Windows.** Spawn every `git`, `ssh` and agent process with `CREATE_NO_WINDOW` (`creation_flags(0x0800_0000)`), in the one spawn helper in the effect runner. Resolve the program with `which` first: `Command` finds `.exe` but not `npx.cmd`.
3. **`gpui-pre` is a snapshot published by gpui-component's maintainer**, not by Zed. `gpui-kit` pins it exactly; bump them together. There is no drop-in fallback: losing gpui-component means losing `Diff`, `input`, `TextView`, `tree`, `setting` and the rest, so a failed E0 means re-planning, not switching crates.
4. **`diff::Diff` at our scale.** E0 on the stress fixture (2,000 files, a 50k-line file, a 20k-character line), Linux, headless: scroll p99 3.7 ms, jump 2.6 ms, composer typing 11.5 ms, peak RSS 829 MB. The unified/split switch takes about 105 ms inside `Diff` (`rebuild_at_anchor` and the relayout after it), growing with row count; accepted (PLAN D27). If a later release misses the frame budget, the fallback is our own `list`-based view over the same core.
5. **`DiffState::set_files` resets the view.** It replaces every file and resets scroll, selection and expanded context. Call it only when a target or head loads, or when one collapsed file gets its full context.
6. **Annotation height changes while typing.** The composer grows inside a virtualized list; M0 checks that the list re-measures only that item and that IME works inside an annotation.
7. **Watch receivers drop intermediate states.** That's intended. Anything the user must see once, such as a failed submit, stays in `State` until the user acts on it; it is never a transient value that a skipped state could hide.
8. **`update` must stay fast.** It runs on one task. Anything heavier than a few milliseconds, such as parsing a patch, is an effect, not work inside `update`.
9. **Terminal output must not reach `update`.** A `yes` in a tab would flood the one `update` task and every `State` publish. Bytes stay in the effect runner's grid; the GUI holds the grid lock only while copying the visible cells. Shells run through `alacritty_terminal`'s `tty`, not the spawn helper; ConPTY opens no console window.
10. **The remote agent's start script must end in `exec`.** dash and busybox read stdin in blocks, ahead of the line they run: bytes sent with the script never reach the agent. The script prints a marker as the last thing before `exec`; rever sends nothing until it has read it, and drops everything up to it.
11. **GitHub's REST review endpoint rejects replies and file-level comments with 422.** Submit through GraphQL (PLAN §6). A REST reply needs the thread's root comment id.
12. **Grammar licenses.** Every grammar crate and highlight query goes through `cargo deny` and the asset manifest, `docs/assets.md`. Ten grammar crates ship no license text and need a `clarify` entry for `cargo about`. nvim-treesitter queries use Neovim-only predicates; check each before copying. A grammar's external scanner that saves more than 1,024 bytes ends the whole process, in release too: read every new or updated scanner, and give it a guard in `highlight.rs` when nesting can overflow it (YAML, Python, Ruby and Kotlin have one). tree-sitter itself takes gigabytes at the end of some crafted texts, out of reach of the time limit (bead rever-q45).
13. **A change made in a focus listener isn't drawn.** gpui runs `on_focus`, `on_blur`, `on_focus_in` and `on_focus_out` at the end of `Window::draw`, where `cx.notify` marks the view but asks for no frame: the change shows only after the next input. Make it in `cx.defer_in`. A test helper that draws a frame itself hides the fault, so such a test sends the key with `simulate_keystrokes` and draws nothing.

## 9. Decisions

| # | Decision |
|---|---|
| A1 | Elm-style core: `Msg` in, `update` → `Effect`s, `watch<Arc<State>>` out. The UI, the ACP agent and MCP calls are all message sources |
| A2 | Every in-flight and failed state is a `State` field; `Core::send` returns nothing |
| A3 | Presentation state (cursor, scroll, folds, typing, hover) stays in gpui entities |
| A4 | GUI on `gpui-kit` 0.13 / `gpui-pre =0.3.16`, with `diff::Diff` for the diff view; a `list`-based view is the M0 fallback for the diff only |
| A5 | Crates: pure `rever-model`, `rever-core` with the runtime and no UI, generic `rever-ui` with no rever types, the `rever` app; `rever-cli` holds only `mcp` (§2) |
| A6 | No TUI or headless frontend now; the `Core` interface leaves room for one |
| A7 | License allow-list is permissive only (§6). MPL-2.0 stays out of anything that ships, which rules out `nucleo`, `cynic`, `imbl` and `dirs`; build-time-only tools and the unmodified `dwrote` and `option-ext` in the gpui stack are listed exceptions |
| A8 | Terminal output is the one stream outside `update`: the effect runner owns each PTY and its grid, the GUI reads the grid and repaints at most once per frame, and only tab lifecycle (open, title, exit) and keystrokes are messages |
| A9 | Two channels into `update`: unbounded for `UiMsg`, polled first; bounded for effect results, which wait when full |
| A10 | MCP is an `rmcp` server on `127.0.0.1` with a session token, reached through `rever-cli mcp`; replies are `Effect::McpReply` |
| A11 | The tokio runtime lives on its own OS thread, started by `Core::start` and joined by `shutdown` |
| A12 | Rust 1.100.0, pinned in `rust-toolchain.toml`: gpui-kit 0.13 needs `str::trim_prefix`, stable since 1.100 |
| A13 | Syntax colors reach `Diff` through `with_syntax_highlighter` with the core's `Highlights`, never as span highlights (E0, E7) |
| A14 | tree-sitter is built from `vendor/tree-sitter`: the published 0.27.2 with one changed line in `src/stack.c`. The parser copies every reading of a text when the text ends and bounds only the unfinished ones, so 6 KB of crafted Kotlin took 900 MB. For a new version copy the release and change the line again; `highlight_memory` fails without it |
