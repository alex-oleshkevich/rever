---
name: rever-planning
description: Use when planning, reviewing or dispatching a rever epic or step (any change to the rever workspace); adds rever specifics to the global planning skill.
---

# Rever planning

Use the global `planning` skill (or `plan-precision`) for the method and plan format. This adds
rever specifics only.

## The spec

- `PLAN.md` is the product spec: scope, capability rows per forge, states, budgets, decisions
  (D-numbers).
- `docs/architecture.md` is the technical spec: crates, the Elm core (`Msg`, `State`, `Effect`),
  the GUI ownership map, gates, chosen crates, traps, decisions (A-numbers).
- `FEATURES.md` holds the epics in build order, each with size, status and Needs. An epic starts
  only when its Needs are ✅.
- `mockups/index.html` and `.impeccable.md` are the look. A visible change matches the mockup;
  a spec change that touches anything visible updates the mockup in the same change.

A plan names the epic it implements, uses exactly the names those documents define, and changes
one of them only in its Changed section with a Decision. A decision that holds for every epic goes
into `PLAN.md` or `docs/architecture.md`; per-epic decisions go into the epic's bead.

## Reuse lookup

| Need | Look at first |
|---|---|
| a domain rule | a new `Msg` arm and `State` field in `update`; never logic in a view |
| any I/O | an `Effect` and its arm in the effect runner |
| a process (`git`, `ssh`, agent) | the effect runner's one spawn helper |
| a forge call | the forge module's client and capability table |
| a view | a gpui-kit component (`gpui-kit` skill, the reuse map in `docs/architecture.md` §4) |
| a fixture, fake forge, fake agent | `rever-testkit` |
| logs, locks | the `logging` and `locks` skills |

## Gates for Verification

- `just fmt`, `just verify`; `just test-one <crate> <test>` while iterating.
- The UI fence and pure-update fence from `docs/architecture.md` §6.
- `cargo deny` with the permissive allow-list for any new dependency or bundled asset.
- The frame-budget bench for any change to the diff, scrolling, highlighting or `update`.
- A live run and screenshot per `work-loop`; the security report for forge, token, ssh, agent or
  MCP changes.

## Standing user rules for every plan

- **Touch-only:** touch only the code a change needs; never rename, restructure or restyle;
  extend existing types; refactors need explicit approval.
- **New crates and assets:** the chosen-crates table in `docs/architecture.md` §7 covers what it
  names, at the version it names. Anything else needs the user's approval first; the plan proposes
  it with its current version, license and the alternative, then stops.
- **No GPL or MPL code or assets.** Zed's GPL sources are reference to read, never to copy.
- **Ids as `<entity>_id`, state as variants** (`code-style` skill).
- **Every feature and field has a reader,** or it goes.
- **The UI never blocks**; behavior lives in the core, views stay thin.
