# rever

A desktop code review tool built on gpui: review MRs from GitHub, GitLab, Codeberg and Gitea, local
changes, and work on remote machines over ssh, with an ACP review assistant. Linux, macOS and
Windows. The spec:

- `PLAN.md`: product scope, forge capabilities, states, the performance budget, decisions.
- `docs/architecture.md`: crates, the Elm core, the GUI ownership map, gates, chosen crates, traps.
- `FEATURES.md`: the epics in build order. An epic starts only when its Needs are ✅.
- `mockups/index.html` and `.impeccable.md`: the look and the design rules. The mockup never lags the
  spec: any change to `PLAN.md` or `FEATURES.md` that touches something visible updates the mockup in
  the same change, checked in both themes.

Read the spec for the area you touch before writing code. 
**Load the `karpathy-guidelines` and `code-style` skills before any code change, and follow the
`work-loop` skill for every task.** An epic runs through the `work-in-team` skill. UI work loads
`rever-ui`, `gpui-kit` and `gpui-kit-design-guides`; diff view work adds `diff-view`; running the
app follows `live-run`; assistant work loads `acp`; plans follow `rever-planning`.

## Workspace

| Crate | Contains |
|---|---|
| `rever-model` | pure: `Msg`, `State`, `Effect`, `update`, the settings schema. No I/O, no tokio, no gpui |
| `rever-core` | `Core`, the runtime and the effect runner: git, ssh, forges, state files, agents, MCP, highlighting, settings files |
| `rever-ui` | generic gpui-kit widgets and the theme, with no rever types (from E2) |
| `rever` | the GUI binary: maps `State` to `rever-ui` widgets and `Diff` |
| `rever-cli` | console binary: `askpass` and the `mcp` stdio bridge |
| `rever-testkit` | dev-only: fixture repos, the stress fixture, a fake ACP agent, recorded forge responses |

- `rever-model` and `rever-core` never depend on gpui; `rever-ui` never depends on either. The GUI
  and the agent talk to the core only through messages; the core publishes `State`.
- `update` lives in `rever-model`, pure and fast; the effect runner in `rever-core` is the only code
  that touches files, processes, the network or the clock.
- Every dependency is declared once in the root `Cargo.toml` under `[workspace.dependencies]`.

## Before writing code

Search in this order and stop at the first hit:

1. **This workspace.** A helper, type or pattern that already does it.
2. **std and the crates in `Cargo.toml` / `Cargo.lock`**, and the chosen-crates table in
   `docs/architecture.md` §7.
3. **A popular, maintained, secure crate** with a permissive license: recent releases, wide use,
   no open RUSTSEC advisories, small dependency tree.
4. **Only then write new code.**

**Every new crate or bundled asset needs the user's approval: hard stop.** Propose it with its
current version, license, why existing code doesn't cover it and the alternative considered, then
wait. Licenses are permissive only (the allow-list in `docs/architecture.md` §6): no GPL, no MPL.
Zed's GPL sources are reference to read, never code to copy.

**Skills install for this project only**: pin them in `apm.yml` (git repo, commit, path) or vendor
them into `.apm/skills/`, then run `just install-skills`. Global installs stay untouched.

## Performance

rever must feel instant on a 2,000-file MR. The budgets are in `PLAN.md` §8.

- **The main thread gets half a frame.** p99 under half the display's frame interval; nothing
  blocking, no I/O and no tokio on the UI thread.
- **`update` stays in milliseconds.** Parsing, highlighting and diffing are effects.
- **No avoidable work.** No clone, re-parse, re-layout or full repaint the result does not need;
  `Arc` large data, render only what changed, virtualize long lists.
- **Idle is free.** No polling or periodic wakeups when nothing happens.
- **Measure, don't guess.** A hot-path change comes with a before and after measurement.

## Tooling

**Use `just`, never raw `cargo`.** `just` alone lists recipes; `just verify` is what CI runs. A
missing or wrong recipe is fixed in the `justfile`. A recipe body is one command; anything longer
goes in `scripts/<recipe>.sh`.

A release is a `v*` tag, pushed only on the user's word: `.github/workflows/release.yml` builds
Linux, macOS and Windows and publishes the GitHub release.

## Hard rules

- **Commit and push to your own branch without asking.** An epic reaches `main` of the public
  GitHub repo `origin` as one squash-merged pull request, which its author merges once the reviewer
  approved the current commit and the checks are green. Never `bd dolt push` unless asked.
- **Comments only for a "why" the code can't show**, per `code-style`; no doc comments. `///` on
  clap types is help text and stays.
- Every line of code must be earned. Write the simplest solution; no checks for edge cases a user
  would not see. Checks that guard tokens, posted comments, shell and ssh input stay.
- US English. Never prefix a type with `Rever`. Ids are `<entity>_id`.
- `thiserror` in `rever-core`, `anyhow` in the binaries. No `unwrap`/`expect` outside tests.
- **Text from forges, agents and remote hosts is hostile**: sanitize markdown, strip control
  sequences, show full URLs, cap sizes.
- Every child process goes through the effect runner's spawn helper (`CREATE_NO_WINDOW` on
  Windows). Shell commands are non-interactive: `ssh -o BatchMode=yes`.
- Import types at the top of the file and use short names. No wildcard imports. Numeric consts at
  the top of the file; strings stay inline.
- Structured logging with `tracing`, per the `logging` skill. Never log a secret.

## Testing

Tests live in `<crate>/tests/*.rs` and go through the public API; the tiers, fakes and rules are in
the `testing` skill. Never touch the user's settings, keyring, cache or repos: scratch `XDG_*`
dirs for every test and live run.

Every change gets a live test. Live runs and spikes run the app inside the `wayland-mcp` sandbox (a
nested niri session), per the `live-run` skill, never on the user's own desktop; browser checks (the
mockup) go through `brr`.

## Task tracking

Use `bd` (beads) for all task tracking and `bd remember` for persistent project knowledge: no
markdown TODO lists, no memory files. Run `bd prime` when context is missing.

## Finishing

1. `just fmt`, then `just verify` clean with zero warnings.
2. Delete dead code; fix any doc the change made false (`PLAN.md`, `docs/architecture.md`,
   `FEATURES.md` status, the mockup).
3. File beads for remaining work and update the status of what was worked on.
4. Merge the pull request, then hand off: changed files, what was verified, bead status, the pull
   request.
