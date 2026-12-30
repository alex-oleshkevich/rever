---
name: rever-ui
description: How rever looks and behaves on screen, and the design decisions already made with the user. Use before designing, building or reviewing any visible surface (view, panel, popover, menu, empty or error state, label, color, shortcut), before editing `mockups/index.html` or `.impeccable.md`, and when judging a screenshot.
---

# rever UI

rever is a native desktop app in Zed's manner. The first mockup read as a web dashboard, and the
user's correction ("it is a desktop gui app, but you build a typical web app; reduce noise") is the
bar every screen is held to: quiet chrome, the code loudest, keyboard for everything.

## Sources of truth

| What | Where |
|---|---|
| Users, personality, principles, anti-references | `.impeccable.md` |
| Every surface, state and interaction, both themes | `mockups/index.html` |
| Regions, menus, empty states, keymap, settings window | `PLAN.md` §3 |
| Which gpui-kit component builds each region | `docs/architecture.md` §4, reuse map |
| GPUI Kit's own design rules | `gpui-kit-design-guides` skill |
| `Diff` internals, costs and gaps | `diff-view` skill |
| Why a pattern was taken or refused | [references/review-patterns.md](references/review-patterns.md) |

A visible change matches the mockup, or updates the mockup in the same change with the user's
approval, checked in both themes. `PLAN.md`, `FEATURES.md` and the mockup never disagree. Editing
and checking the mockup: [references/mockup.md](references/mockup.md).

**Components before our own (user, 2026-12-08).** When gpui-kit, gpui-component or gpui-base
has a component for a surface (palette, menus, dialogs, lists), use it, even where it looks
different from the mockup; that difference is accepted, not a defect. Build our own only where no
component exists. The mockup still sets layout, tokens, labels and states. Exception (E28): the
settings window is ours, from kit controls, to look like rest-client's.

## Quiet by placement

Removing a label never removes a feature; the feature moves to its desktop place.

| Kind | Place |
|---|---|
| Actions on a line, file, commit or push | right-click menu (the lists are in `PLAN.md` §3) |
| Every other command | the command palette; icon buttons name themselves in a tooltip |
| Something that happened, a lasting filter (whitespace, viewed files or commits hidden) | status-bar text, clickable to undo, gone when the state ends |
| A choice tied to a button (Submit, pickers) | a popover anchored to it, no backdrop |
| Configuration | the separate, non-modal settings window |

The two counts on screen are the diff's +/− totals and the pending-draft count on Submit: a submit
that publishes an unknown number of comments is a correctness risk, which beat the "no counts"
rule. Any other count, tag or status needs the user's approval.

## Contrast

Every text and syntax token is at least 4.5:1, and field borders and focus rings at least 3:1, on
every surface it can sit on, tints stacked as they stack on screen. Check after any token change:

```bash
python3 -I .claude/skills/rever-ui/scripts/contrast.py mockups/index.html
```

- Dim with a token, never with `opacity`: expanded context rows at `opacity: .7` fell to 3.1:1.
- Tints stack: the line tint, the cursor over it, the word tint on top. A selection replaces the
  word tint and lies over the line. The script composites what the kit paints: the sign color at
  12 % for a line and 30 % for a word, so a stronger sign makes a stronger tint under the code.
- Field borders use `--line-strong`; `--line` (about 1.4:1) is for hairline separators only.
  Placeholders use `--faint`.
- The gpui `Theme` takes the mockup's oklch values converted to `Hsla`; a color change starts in the
  mockup and passes the script first.

## Measures

Sizes come from the mockup's CSS. The user took rest-client's Zed density (2026-12-22), which
replaced the earlier "more air" pass: title bar 34 px, panel heads 32, status bar 30, buttons 28,
tree rows 26, menu rows 24, palette rows 33 with a footer naming the Enter action. UI text is
14 px, code 13 px on 22 px rows, commit rows 30. A color or size change goes to both rever and
rest-client. Where a gpui-kit component fixes a size, the kit's size wins (the palette input).

No text under 12 px at the default UI font; names and labels at 14. The kit sizes its text in rems
and our rem is the UI font, so its `text_xs` is 10.5 px and `text_sm` 12.25: draw such a part in
`rem_scope(kit_rem(cx), ..)`. A tooltip names its key with `hint(label, action, cx)`, and text that
can be cut has a tooltip with the whole text (`text_tooltip`).

## Behavior decided so far

- **A control never silently does nothing.** Split in a pane narrower than its minimum (760 px in
  the mockup) hides the assistant panel when that makes room and says so in the status bar, with
  the click there undoing it; if it still can't fit, the status bar says why. `u` switches away
  from the mode on screen, not the stored one.
- **The keyboard is first.** The diff line cursor is a 2 px accent bar beside a brighter line
  number; a faint tint was invisible. A view that takes keys holds focus when it appears (the E0
  window ignored keys until clicked, bead rever-dr6).
- **Keys are the user's call.** Propose a new binding and wait. Submit review has no key, so a
  slipped chord posts at most one comment (D26). Terminal keys stay on Control on macOS, where
  ``Cmd-` `` cycles windows. Single-letter diff keys can be turned off. The `?` sheet groups keys
  by context, so a key reused across contexts reads as intended.
- **Drafts look unsent.** A pending draft has a "You · Pending" header with Edit and Delete always
  visible; posted comments look posted.
- **Viewed is explicit.** Only the toggle or `v` marks a file; scrolling past never does. `v`
  collapses the file and jumps to the next unviewed one.
- **Failure states are designed, not left out.** The first review scored 18/40, mostly for missing
  offline, expired-token, head-moved, agent-crashed and loading states and for a blind submit. A
  new surface lists its states before it is built (`states-first`).
- **Long lines stay reachable**: the mockup wraps them, `Diff` scrolls sideways; either is fine,
  clipping is not.
- **Chat follows the common shape**: agent, model and effort pickers sit in the composer bar and
  show the options the agent advertises; Send becomes Stop while it answers.

## Judging a screen

Judge the mockup in a browser and the app in the `live-run` sandbox, both themes, against the
mockup and `.impeccable.md`, never against the code that drew it. For a second opinion, give a
fresh reviewer the screenshots and `.impeccable.md`, not your conclusions.
