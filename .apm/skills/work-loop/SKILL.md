---
name: work-loop
description: How to carry a change from start to hand-back in rever. Group related tasks into batches, build and verify each batch together, lint and test what it touches, run the real app, fix findings, iterate at most three times, then stop for the user or ask for review. Use for every implementation task, bead or epic, before writing the first line and before saying anything is done.
---

# Work loop

## 1. Batch

Group related tasks into batches: tasks that touch the same crate or module, share a contract, or
can only be verified together. A batch is the unit you build, verify and report.

Before starting, check beads (`bd show`, `bd memories`) for decisions already agreed, and record
every new decision in beads the moment it is made. The spec is `PLAN.md`, `docs/architecture.md`
and the epic in `FEATURES.md`; the look is `mockups/index.html` and `.impeccable.md`. An epic or a
new mechanism starts from a plan per the global `planning` skill plus `rever-planning`.

## 2. Build the batch

Do every task in the batch before verifying any of it. Make surgical edits to the lines that
change; rewrite a file only when most of it changes.

## 3. Verify the batch

Every round runs all of these against the whole batch:

1. **Lint and tests.** `just fmt`, `just lint`, then the tests covering what changed (`just test`,
   or `just test-one <crate> <test>` while iterating). Zero warnings.
2. **Run the app. Always, for every change with a visible surface or a new effect.** In the
   `wayland-mcp` sandbox per the `live-run` skill, against a fixture repo from `rever-testkit` with scratch `XDG_*` dirs and a fake forge or fake
   ACP agent where the change reaches them. Exercise every key, click, popover and state the
   change touches, in dark and light themes. Judge the result against the epic, the mockup and
   `.impeccable.md`, never against the code you just wrote. Attach a screenshot.
3. **Performance** for a change on a hot path (diff render, scroll, highlighting, `update`,
   streaming): measure against the frame budget in `PLAN.md` §8 before and after.
4. **Security review** for every change to tokens, forges, ssh, git invocation, agents, MCP or
   rendering of remote text. Write the result to `var/reports/<epic>-security.md`: scope, each
   finding with severity, `file:line`, the probe and its output, and its fix or bead.
5. **Record findings**: every failure, warning, wrong output, rough edge, or gap against the
   epic's acceptance criteria.

## 4. Fix and iterate

Fix every finding, then run step 3 again on the whole batch. **At most three rounds.**

## 5. Hand back

- **Still failing after three rounds → stop.** Report what fails, what was tried each round and
  your best hypothesis. Wait for the user.
- **Clean round → ask the user to review.** Report changed files, what each round found and
  fixed, and the evidence from the final round (commands, output, screenshots). Do not close
  beads or start the next batch until the user has reviewed.
- When the user asks "why", answer with concrete examples: the actual messages, inputs and
  outputs, before and after.
