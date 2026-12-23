---
name: diff-view
description: What gpui-component's `diff::Diff` and `DiffState` do in rever, measured in E0. Use before touching `ReviewPane` or the diff view, syntax colors, annotations (threads, drafts, the composer), file collapse, unified/split, context lines, scroll position, or the diff's frame time or memory.
---

# The diff view

rever's diff is gpui-component 0.13's `diff::Diff`, kept after E0 (PLAN D27). The source is under
`~/.cargo/registry/src/*/gpui-component-0.13.0/src/diff/` (`state.rs`, `mod.rs`,
`presentation.rs`, `document.rs`); line numbers below are for 0.13.0, so grep again after a
gpui-kit bump. Full evidence: `docs/research/e0-diff-findings.md` and
`docs/research/e0-diff-followup-findings.md`.

## What each call keeps

| Call | Effect |
|---|---|
| `set_files` (state.rs:696) | resets everything: scroll, selection, expanded context, geometry, horizontal scroll. Call only when a target or head loads, or once when a collapsed file gets its full context, on a new `DiffState`: once painted, `scroll_to_line` scrolls up by the pinned header, so a restored line drifts |
| `top_visible_line` | answers which line is at the top, never which file: it skips collapsed headers and files without lines on that side. `ReviewPane` records the header drawn at the top instead |
| `DiffEvent::FileExpanded`, `FileCollapsed` | only on a click on the kit's chevron, never for `set_file_collapsed` |
| `set_mode`, `set_file_collapsed`, `set_files_collapsed`, `set_all_files_collapsed`, `collapse_unchanged`, `expand_unchanged` | keep scroll and selection (`rebuild_at_anchor`, state.rs:1559) |
| `set_context_lines` (state.rs:748) | keeps scroll, clears expanded context |
| `set_inline_unit` (word diff) | resets only the presentation |
| annotations (`Diff::annotations`, mod.rs:364) | a render-time prop, not state: pass threads, drafts and the composer every render. `sync_annotations` remeasures only rows whose set changed, so a growing composer costs one row |
| `scroll_to_file`, `scroll_to_line`, `next_change` | navigation; a jump costs about 2.6 ms p99 |

There is no leading slot above the first file, so the Overview is its own view.

## Syntax colors

- `ReviewPane::new_diff` passes `syntax::highlighter(highlights, palette)` to
  `DiffState::with_syntax_highlighter` (state.rs:489), a
  `Fn(&str language, &str text) -> Vec<(Range<usize>, HighlightStyle)> + Send + Sync`. The core's
  `Highlights` is one per shown review: 5 s per text, a cache of kinds, not colors. A theme switch
  calls `set_syntax_highlighter` with the same `Highlights`, which keeps scroll, selection and folds.
- The kit draws `+` and `−` in `theme.success` and `theme.danger` and derives the tints from them, so
  both are the `Palette`'s `diff_add` and `diff_del`. Errors use `Palette.error`.
- It runs on the background executor, once per hunk side, one file at a time, and caches the
  result. The first paint shows uncolored rows; colors arrive as files finish.
- Syntax colors never go through `span_highlights`: `Diff` rebuilds that index every render, which
  cost about 75 ms per frame even with only seven files' spans, and 679 ms for the whole MR. Span
  highlights are for a handful of spans, such as search matches.
- A hunk that starts inside a multi-line string or block comment colors wrongly to the end of the
  construct. Files that start expanded get a full-context patch, which is one hunk, so they color
  correctly; `-U3` files can show it.
- Lines over `syntax_max_line_length` (default 1000) stay uncolored, which keeps the 20,000-char
  line cheap.
- gpui-kit's own highlighter features are off; without our closure there is no color.

## Costs on the stress fixture

Linux, release, headless bench, 2,000 files with highlights and word diff on:

| | Result | Budget (PLAN §8) |
|---|---|---|
| Scroll, whole fixture, p99 | 4.5 ms in the pane, colors on (E7) | ≤ 4.2 ms aim, ≤ 8.3 ms floor |
| Composer typing, p99 | 14.9 ms | over the 8.3 ms floor: laying out the textarea and the visible page |
| Unified/split switch | about 105 ms | accepted (D27) |
| All colors done (real window) | about 12 s on a busy machine, 10 s in the bench; the diff itself shows after about 1 s | about 8 s accepted; 100 ms on a typical MR (first file: 18 ms, 20 files: 76 ms) |
| RSS (real window, E7) | 1.12 to 1.24 GB after opening, 1.36 to 1.55 GB between reloads, 1.82 GB peak | ≤ 1 GB: over, bead rever-iri |

- The switch is about 22 ms in `set_mode`'s rebuild plus about 70 ms laying the list out again in
  the next frame (`keep_row_height_hint`, state.rs:1654). It scales with rows: 59 ms with 0 context
  lines, 36 ms with every file collapsed. Any fix belongs upstream (bead rever-x87).
- `show to ready` in `just bench` counts the colors too (about 15 s): the test executor runs every
  background task before it parks. The app's own log line `diff shown` has the real time.
- Colors take that long because tree-sitter parsing 35 MB is parser-bound. Memory is dominated by
  `LineSpans` at about 167 B per span (386 MB): a custom highlighter stores a full
  `HighlightStyle` per span. A typical MR's 3-line hunks are about ten times smaller.
- Word diff is cheap (0.3 s for the whole fixture) and runs off the main thread.

## Known gaps

- The diff doesn't take keyboard focus when the window opens, so keys do nothing until it is
  clicked (bead rever-dr6).
- In split mode a row is clipped under the sticky file header (seen in the sandbox).
- IME inside an annotation is unverified (bead rever-nmf).
- Code size is `rem × mono_font_size / 16` and rows are 1.6 × that (`diff/mod.rs:594-597`). `Diff`
  is drawn in `rem_scope(kit_rem(cx), ..)`, 16/14 of the UI font, so its fold rows and notes are 12 px,
  and `apply_settings` passes `code × 16 / kit_rem` (20.8 px rows at 13 px, bead rever-3g2). Outside
  the scope `code_size(cx)` gives the same size; our annotations go back to the window's rem in
  `block()`. The body background is the `Diff` element's own `.bg`, else the theme
  `background`; the selected-line fill is the theme `selection`.

## Measuring a change

A change to the diff, scrolling, highlighting or annotations comes with before and after numbers:

- `just bench`: headless `TestAppContext`, CPU-side layout and paint only. Its load times include
  the harness's own wait, so read colors-done from a real window.
- A real window: `REVER_TIMINGS=1` prints first paint and highlight progress; run it per the
  `live-run` skill.
- Memory: `heaptrack` works here. `perf` and `samply` don't (`perf_event_paranoid=2`), so time
  phases by splitting public calls.
