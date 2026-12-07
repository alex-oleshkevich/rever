---
name: code-style
description: How rever code reads and where it lives. Short, obvious code, realistic cases only, why-comments only where the code can't say it, blank lines between blocks, ids named `<entity>_id`, state as enum variants, the pure `update` and its effects, the UI fence, dependencies declared once in the workspace. Use whenever writing or reviewing Rust in this workspace, adding a crate, module, file, dependency or setting, and when tempted to add a check, branch, helper or comment "just in case".
---

# Code style

Write code the way a careful person would: someone reads a function once and knows what it does,
and never has to ask "what is this for?".

## Short and obvious

- **Prefer the plain version.** A `match` or an `if` beats a clever chain; two clear lines beat one
  dense line.
- **Name things so they need no comment.** A well-named local beats a comment on an expression.
- **No ceremony.** No helper called once, no trait with one impl, no wrapper that only forwards, no
  builder for two fields, no conversion the caller did not need.
- **The owner assigns values.** No hand-numbered ids or magic numbers at call sites: the counter,
  constant or type that owns the value produces it.
- **Constants are for numbers only.** Caps, limits, sizes and timeouts get a named `const` at the
  top of the file; text stays inline where it is used. Text built in two places becomes a small
  function, never a `const`. Tests assert the literal text or call that function.
- **Search the helpers before writing one.** `rg -n "pub fn"` over the crate you are in. The one
  process-spawn helper, the capped HTTP read and the forge clients already exist once in
  `rever-core`; extend them.
- **Separate logical blocks with empty lines**: parse, validate, build, return.

## Realistic cases only

- Handle what real repos, forges and users produce. Skip branches nobody will hit; write the
  one-line fallback instead (`dirs.home().unwrap_or_default()`).
- **Never cut a check that guards security or data**: anything passed to `git`, `ssh` or a shell,
  tokens, trust decisions, text from a forge, an agent or a remote host, anything that could post
  a comment the user did not send or lose a draft. Those stay, however unlikely.
- When unsure whether a case is realistic, leave it out and let it fail with a clear error.

## Comments

- Names and structure carry the meaning; most code has no comments.
- **Write a `//` comment where the reason isn't in the code**: a forge quirk, an order that
  matters, a deliberate omission, a platform flag. One to three lines with the concrete fact
  (`GitLab returns 404 for a deleted note, not 410`), never a restatement of the code.
- No `///` doc comments, no TODOs. A shortcut with a known limit says so:
  `// shortcut: <limit>, <when to upgrade>`. `///` on clap types in `rever-cli` is help text and
  stays. GIVEN/WHEN/THEN blocks on tests stay (`testing` skill).

## Names

- **An id says it is an id.** Every field, variant field, parameter or local holding an id is
  `<entity>_id`: `review_id`, `draft_id`, `thread_id`, `note_id`, `file_id`, `request_id`. No bare
  `id` field anywhere, wire types included (rename with serde).
- Never prefix a type with `Rever`; the crate already says whose it is.
- One type per concept. No `Draft` and `DraftInfo` for the same thing.

## The Elm core

- **`update` is pure and fast.** `update(&mut State, Msg) -> Vec<Effect>` reads no clock, file,
  process or network (the clippy fence in `rever-core` enforces it). Time, ids and results arrive
  as `Msg` fields. Anything heavier than a few milliseconds is an `Effect`.
- **State is a variant, not a flag.** In-flight and failed work is an enum holding its data
  (`Load::Failed(error)`, `SubmitState::Posting { request_id }`), never a bool or an `Option`
  "pending" field beside the state. Anything the user must see once stays in `State` until the
  user acts on it.
- **Closed sets are enums** dispatched with `match` (`Msg`, `Effect`, `Anchor`, forge kinds). A
  trait is for an open set with several impls or a seam a test fills (`Forge`, a fake ACP agent).
- **The effect runner is the only place that touches the world.** Every `git`, `ssh` and agent
  process goes through its one spawn helper (`CREATE_NO_WINDOW` on Windows). Results come back as
  `Msg`s.
- **Share, don't copy.** Large read-only data (patches, highlights, file lists) is `Arc`; `State`
  clones are pointer copies.

## The GUI

- **The UI never blocks and never touches tokio.** Views send `UiMsg`; they never call reqwest,
  `tokio::process`, timers, `std::fs` or `std::process` (clippy fence in `rever`).
- **Presentation state stays in gpui entities**: cursor, scroll, folds, typed-but-unsaved text.
  Domain state lives in the core's `State` only.
- Components, layout and design follow the `gpui-kit` and `gpui-kit-design-guides` skills and
  `.impeccable.md`. Reuse a gpui-kit component before writing an element.

## Errors, text and files

- `thiserror` in `rever-core` where a caller branches on the error; `anyhow` in the binaries.
- No `unwrap`/`expect` outside tests and startup. Explicit `Result` with a helpful message.
- **Text from forges, agents and remote hosts is hostile.** Markdown is sanitized before render,
  links show their full URL and never auto-open, control sequences are stripped.
- **Every network body is capped** through the shared capped read; never an unbounded `.text()`.
- **Never lose the only good copy.** Replace files by temp file, fsync and rename; shared files
  follow the `locks` skill.
- Paths stay `PathBuf`/`&Path`. Order comes from the owner (`BTreeMap`, the forge's order), never
  from `HashMap` iteration.

## Imports and layout

- Types imported at the top of the file and used by their short name. No wildcard imports.
- Crates, what each owns and which way dependencies point are in `docs/architecture.md`. Code goes
  in the lowest crate whose boundary allows it; `rever-core` never depends on gpui.
- **Tests live in `<crate>/tests/*.rs`**, through the public API. No `#[cfg(test)]` in `src/`.
- **Dependencies are declared once** in the root `Cargo.toml` `[workspace.dependencies]` and used
  as `name = { workspace = true }`. Test helpers live in `rever-testkit`, never in the normal
  build. A new external crate needs the user's approval first (AGENTS.md).
- Settings are read in one place and passed down as values; library code never reads the
  environment or settings files itself.

## Review question

Read the change as a stranger: is there a line you would have to stop and decode, a branch you
cannot imagine running, or an item you would ask "what is this for?" about? Simplify or delete it.
