---
name: testing
description: Testing in rever, covering which tier a test belongs to (pure `update`, effect runner, GUI, performance), where test code lives (`<crate>/tests/*.rs`, through the public API), fixtures and fakes from rever-testkit, keeping tests away from real config, tokens and repos, the mutation check that decides whether an assertion is load-bearing, deterministic races, and the manual list for what no test reaches. Use when writing or judging any test, when a change has no obvious place to be tested, and before claiming a change is verified.
---

# Testing

The spec is `PLAN.md`, `docs/architecture.md` and the epic in `FEATURES.md`: every message text,
state and behavior a test asserts is written there. Test what the spec says, and fix the spec when
a test shows it is wrong.

**Tests live in `<crate>/tests/*.rs` and go through the crate's public API.** No `#[cfg(test)]`
module in `src/`. Runner: `just test` (cargo-nextest).

## Which tier

| The code touches | Tier |
| --- | --- |
| A domain rule: drafts, comment now, submit, outdated drafts, push compare, viewed marks, cancel, MCP answers | pure `update` test: feed `Msg`s, assert `State` and the returned `Effect`s. No runtime, no files. `proptest` for draft re-anchoring |
| Git batches and their parsers | a fixture repo built by `rever-testkit` in a temp dir; parsers get plain tests on captured output |
| A forge (GitHub, GitLab, Forgejo, Gitea) | `httpmock` with recorded JSON from `rever-testkit`; `insta` for request bodies we send |
| State files | a temp state directory |
| The assistant | the fake ACP agent from `rever-testkit` over real stdio |
| Mapping state to views, focus, popovers, settings, split fallback | gpui `TestAppContext` |
| Frame budget | the bench in `PLAN.md` §8 on the stress fixture |
| A real window, a real forge, a real ssh host | live run (`work-loop` step 3), reported as a manual list |

Forges are faked at the HTTP layer with recorded responses; agents are faked with the testkit
agent. Nothing in a test talks to a real forge, keyring or remote host.

## Split pure logic out of coupled code

If a property needs a window, a socket or a process to assert, move the arithmetic or bookkeeping
into `update` or a free function and test that: anchor math, hunk mapping, viewed-mark resets,
narrow-split fallback, ordering. What remains is wiring, covered by a live run or stated as
uncovered.

## Never touch the user's state

Every test and live run uses scratch `XDG_CONFIG_HOME`, `XDG_STATE_HOME`, `XDG_DATA_HOME` and
`XDG_RUNTIME_DIR` (and a scratch `HOME` on macOS and Windows runs). Never read or write the real
settings, MR cache, keyring entries or the user's repos. Pass paths and values in; never mutate the
process environment in a test.

## Races, deterministically

A race between effects (a submit while a refresh lands, a head move while a draft is open) is an
ordering of `Msg`s. Feed them to `update` in the racing order and assert the resulting `State`.
Never sleep or loop until it flakes. For the effect runner, hold a fake's reply back with a
channel, send the racing message, then release it.

## The mutation check

For a security- or behavior-critical decision (what gets posted, outdated-draft handling, token
scope, markdown sanitizing, a lock's re-read), break the decision and watch the test fail:

```bash
cp -f <crate>/src/<file>.rs /tmp/f.bak
# invert the condition, delete the guard, drop the filter
just test 2>&1 | grep -E "FAIL|panicked"
cp -f /tmp/f.bak <crate>/src/<file>.rs
```

If nothing fails, the test asserts less than it appears to. That is the finding.

## Every test states its acceptance criterion

Each test is preceded by a comment block stating the criterion it proves: a one-line description,
then `GIVEN`, `WHEN`, `THEN`, and `AND` for each further condition. Short lines, plain words, the
reviewer's point of view, the test's literal values.

```rust
// A draft whose line is gone stays unposted.
// GIVEN a draft on refresh.rs line 52
// WHEN the author pushes a commit that deletes that line
// AND we submit the review
// THEN the other drafts are posted
// AND this draft stays in the list marked outdated
#[test]
fn outdated_draft_is_kept_on_submit() {
```

## Test behavior, not implementation

Assert what a caller sees: messages in, state and effects out, requests a forge receives. Never
private fields, call counts or internal ordering. A refactor that keeps the behavior keeps every
test green. No tests of wiring, forwarding, std or gpui behavior, or incidental defaults.

## What only a human can check

A change that can only be confirmed in a real window or against a real forge ends with a numbered
manual list in the reply: what to do, what to expect, what counts as failure.

## Definition of done

- `just verify` clean: fmt-check, lint (`-D warnings`), deny, test.
- Every new decision has a test; every critical one survived the mutation check.
- Anything no test reaches is in a manual list, never implied to be covered.
