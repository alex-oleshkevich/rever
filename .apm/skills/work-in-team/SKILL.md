---
name: work-in-team
description: "Runs a rever epic with worker agents: lead and worker roles, plan review, dispatch, briefs, verification, code review and hand-back. Use when starting or resuming an epic, dispatching or briefing a worker or reviewer, or when more than one rever task is in flight."
---

# Work in team

The main session is the **lead**: it talks with the user, decides scope
and design (asking only at hard stops such as a new crate), plans, dispatches, verifies and
adjudicates. It writes no production code.

1. **Plan** per the `planning` skill: the plan of record goes in the epic bead's design field,
   with a working copy in `var/orchestration/<epic-id>/plan.md`. Acceptance criteria hold every
   literal a test asserts, written as the Rust literal to paste.
2. **Plan review:** a fresh Opus agent, read-only, recomputes the literals and checks the plan
   against the tree. Apply its findings and record them under Decisions before dispatch.
3. **Dispatch:** one bead per worker with its acceptance criteria; claim without `--assignee`.
   - Haiku at high or xhigh effort writes well-specified code and tests.
   - Sonnet at high effort writes the complex parts.
   - Tests come from a different worker than the code, written from the criteria alone.
   - Each brief: hard constraints first and last, exact files, one model file, the traps, and
     "stop and report a contradiction: the spec is more likely wrong than you are".
   - Workers sharing a crate only edit; the lead runs every gate.
4. **Verify:** `just fmt`, `just lint`, `just test`, plus `just bench` and a live run where they
   apply (the app in the wayland-mcp sandbox per `live-run`, the mockup through `brr`). Break every guard on purpose; a break no test catches
   is a missing criterion, added to the plan first.
5. **Code review:** a fresh Sonnet agent at high effort, read-only, gives a criterion table with
   evidence. The lead sorts each finding into defect, spec defect or taste. A spec defect is fixed
   in the plan first, then relayed to the same worker. A worker gets at most two rounds, then a
   fresh one. A trivial delta is verified by the lead without a new review.
6. **Land and hand back:** commit the epic, open its pull request, get the reviewer's approval of
   the current commit, merge once the checks are green, close the beads, then hand back to the user
   with the evidence.

Text sent through tool calls can lose JSON `\uXXXX` escapes: write a literal backslash from
Python with `chr(92)`, describe escapes to agents in words, and grep the file to confirm.
