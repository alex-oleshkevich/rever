# E0 follow-up findings (Linux, gpui-kit 0.13.0, rustc 1.100.0)

Numbers: `followup-bench.log` (release, headless TestAppContext, 1400x900, 24 cores) unless named otherwise. gpui-component paths are under `~/.cargo/registry/src/*/gpui-component-0.13.0/src/diff/`.

## 1. Highlighter

- `rever_core::highlight(language, text) -> Vec<(Range<usize>, Kind)>` (`crates/rever-core/src/lib.rs`), `Kind` = Keyword, String, Comment, Type, Function, Number, Other. Only `"rust"` is wired; other languages return an empty list. The tree-sitter config is a `OnceLock`, the `Highlighter` a thread-local, so every call on the background executor reuses both.
- GUI (`crates/rever/src/lib.rs`): `Kind` to `HighlightStyle` through `cx.theme().highlight_theme.style(name)` (Other has no style and is dropped), passed to `DiffState::with_syntax_highlighter` (state.rs:489). Signature is `Fn(&str, &str) -> Vec<(Range<usize>, HighlightStyle)> + Send + Sync`, language first, so the brief's premise holds.
- Called off the main thread: `ensure_presentation` (state.rs:1698-1715) spawns `FilePresentation::prepare` on `cx.background_executor()`, one file at a time, which calls the closure once per side per hunk (presentation.rs:111-141, 216). In the real window the closure ran on gpui background threads (heaptrack stack: `gpui-pre-linux dispatcher.rs:46` thread, `presentation.rs:118`, `rever/src/lib.rs` closure).
- Removed: span-highlight path, the +-3-file window, per-file span lists, `State.highlighted`, old/new text copies in `FileDiff` (core now holds only path and patch), the second publish of `State`.
- Bench switch: `Workspace::new(core, launched, highlights, word_diff, ..)`. Off = no custom highlighter. GPUI Kit's own highlighter is behind the `tree-sitter`/`syntect` features of gpui-kit (Cargo.toml:83-97), which this workspace does not enable, so off means no syntax coloring at all. Measured to confirm: a run with no custom highlighter settled in 2.9 s with 447 MB, the same as the empty-closure run. Both modes build the state before the first `set_files`, so a toggle never recomputes presentation.
- Default light theme returns a color for all six styled kinds (checked with a throwaway test).

## 2. Bench (2,000 files, whole-fixture scroll)

The whole-fixture scroll finished: the full run is 59 s, under the 5-minute threshold, so the cap is now 20,000 frames and the scroll stops at the last file (10,580 frames).

| | highlights + word on | off |
|---|---|---|
| scroll, 10,580 frames p50/p99/max | 1.81 / 3.71 / 35.6 ms | 1.67 / 3.59 / 21.7 ms |
| jump `scroll_to_file` x100 p50/p99/max | 1.85 / 2.61 / 2.67 ms | 2.12 / 2.93 / 2.97 ms |
| unified/split toggle p50/p99 | 105.4 / 112.7 ms | 100.8 / 116.5 ms |
| composer typing p50/p99 | 11.5 / 14.9 ms | 11.0 / 14.3 ms |
| settled frame | 2.8 ms | 2.6 ms |
| settled load (harness) | 9.9 s | 2.2 s |
| RSS after settle / peak (process, 2nd suite inherits the 1st's heap) | 761 / 829 MB | 855 / 855 MB |

Against PLAN section 8: scroll p99 3.7 ms is under the 8.3 ms warn line; typing 15 ms p99 is one frame at 60 Hz (the 12 ms p50 is a layout of the 2-12 row textarea plus the visible page, not highlighting). The max scroll frame is 36 ms once (the first frames after a file's presentation lands). Toggle misses (section 4). Highlighting now costs about 0.1 ms per frame, down from 76 ms; the earlier 679 ms/1074 ms results were entirely the per-render `SpanHighlights` index.

## 3. Per-hunk color error

`crates/rever-core/tests/hunk_colors.rs`. Each hunk (3 lines of context, hunks merged when contexts touch) of the old side is highlighted alone and compared per line, byte for byte, with the same line cut from highlighting the whole file.

- Stress fixture: 0 of 349,850 hunk lines differ (0.000%). The fixture has no construct spanning lines, so it cannot show the error.
- New `rever_testkit::multiline_literal_file()` (a block comment and a multi-line string, hunks starting inside each): 16 of 16 hunk lines differ (100%), e.g. `src/literal.rs:13: "    let in_comment_10 = \"not code\";"` is a comment in the file and code when its hunk starts inside the comment.
- Real code sits between: only hunks that begin inside a multi-line string, block comment or similar are wrong, and then for the whole hunk until the construct closes (gpui-component documents this, presentation.rs:195, state.rs:485). Note the fixture patch is one full-file hunk per file, so in the app each side is highlighted once per file, not per 3-context hunk; forge patches have 3-context hunks, where this error applies.

## 4. Toggle (profiler unavailable, timing split plus source)

`perf` cannot open any event here (`perf_event_paranoid=2`, no PMU access: "Failure to open any events"), `samply` needs the same, and my gdb-signal sampling attempts did not capture stacks (the process died or no stop event fired). So there is no sampling profile; the evidence is timing through public calls plus the source. State that plainly.

Highlights off, 10 toggles each, after settle (p50, total / `set_mode` call alone):

| setting | total | `set_mode` call |
|---|---|---|
| context 3 (app default) | 96 ms | 22 ms |
| context 0 | 59 ms | 12 ms |
| context none (every line) | 94 ms | 21 ms |
| all 2,000 files collapsed | 36 ms | 1.5 ms |

The frame right after a toggle costs about 70 ms; the next frames cost 1-3 ms. Highlights on or off changes nothing (105 vs 101 ms).

- ~22 ms in the call: `DiffState::set_mode` (state.rs:726) -> `rebuild_at_anchor` (1559) -> `rebuild` (1569): `project_rows` (1593-1640, `project_file` at 1985 builds rows for 2,000 files, 25 MB of row vectors by heaptrack), `source_rows`, `changed_groups`, the prefix/suffix row compare (1580-1590) and `list.splice` (1591).
- ~70 ms in the next frame: the list has lost its measured heights and is laid out again, with `keep_row_height_hint` (1654-1665, called from mod.rs:914) re-applying the height hint when the width changes; heaptrack shows 27 MB allocated there (33,486 allocations). Cost scales with rows (context 0 is 60% of context 3) with a floor of about 35 ms for 2,000 file headers alone, so it is not syntax or word diff.
- Names are from reading plus timing; I could not attribute the 70 ms below `render_frame` without a sampler. A sampling run on a machine with `perf_event_paranoid<=1` is the follow-up.

## 5. Load (phase timings)

Harness (test executor), highlights + word on / off:

| phase | on | off |
|---|---|---|
| fixture generation (`stress_fixture`, once, core thread) | 162-205 ms | same |
| core load (`to_files`, 2,000 `Arc<str>` copies) | inside the 0.2 s above, no separate timer | |
| `DiffFile` parse (2,000 patches, background) | 143 ms | 92 ms |
| `set_files` (main thread) | 47 ms | 20 ms |
| syntax + word diff (`ensure_presentation`) | ~9.7 s | ~2.1 s (empty work: line tables for 700k lines) |

Real window (`REVER_TIMINGS=1`, release binary run directly with scratch `XDG_*`, X11/Wayland :1; deviation: not `just run`, because redirecting `XDG_CONFIG_HOME` breaks mise inside `just`):

```
first frame painted: 251 ms
DiffFile parse: 160 ms
set_files: 42 ms
highlight calls 1000: 3150 ms  2000: 4673  3000: 6261  4000: 7984
```

So the diff is on screen at about 0.45 s, unhighlighted rows appear immediately, and colors finish after 8.0 s (4,000 calls = every side of every file; the word-diff pass of the last file follows). 2 s of that bench figure is the harness's own settle wait; the real settled time is 8.0 s.

Test executor and threads: no. In the harness the background work runs on the test thread inside `run_until_parked`: "launch to set_files done" equals "launch to presentation settled" (9857 vs 9861 ms), meaning one `run_until_parked` call blocked until all 4,000 highlight calls had run. Real windows use real background threads (heaptrack stacks), but the presentation chain is serial (one file at a time, state.rs:1698-1720), so it uses one core.

Split: syntax coloring is ~8 s of the 10 s (highlights on, word off: 10.7 s; highlights off, word on with the empty closure: 2.5 s; both off: 2.2 s). Word diff costs about 0.3 s total. The earlier 106-180 s was the old per-file whole-file tree-sitter pass in core plus the huge span index, both gone.
Why 8 s: 35 MB of text on 4,000 sides (the 50k-line file is 2 x 1.7 MB) through tree-sitter-highlight; heaptrack counts 15.3 M `ts_malloc` calls, 13.9 M from `stack__iter` array growth in `ts_parser__reduce` (tree-sitter-0.27.2 stack.c:345, array.h:220), reached from `highlight` (rever-core lib.rs:146 -> tree-sitter-highlight highlight.rs:605). It is parser-bound, not ours to fix cheaply.

## 6. Memory (heaptrack, real app, highlights + word on)

Peak heap 757.6 MB (peak RSS 1.02 GB with heaptrack overhead; plain run 975 MB RSS after load), 31.7 M allocations, 61.8 s. Top sites by peak bytes:

1. 386.5 MB, `LineSpans::from_lines` (presentation.rs:85, `spans.extend(line)`), from `prepare` (presentation.rs:141): the syntax spans, one `(Range<u32>, SyntaxPaint)` per span. 2.31 M styled spans (counted in a throwaway test: 3.29 M raw, 2.31 M after dropping Other, 2.24 M if adjacent same-kind spans merge) gives about 167 B per span: `SyntaxPaint::Style(HighlightStyle)` is a ~110 B inline style, plus `Vec` doubling slack. The built-in highlighter stores a 2-byte name index instead, which a custom highlighter cannot.
2. 117.6 MB, `DiffDocument` side line tables (document.rs:363, `finish::new`, 4,000 allocations).
3. ~82 MB, per-line and per-side `SharedString` source copies (document.rs:740 `source_line`, 20 + 20 MB for 270 k lines each; document.rs:366, 15 + 15 MB).
4. 27.3 MB, row-height list (state.rs:1657 `keep_row_height_hint`).
5. 25.2 MB, `project_rows` / `project_file` row vectors (state.rs:1985), then 21 MB for core's `to_files` patch copies (rever-core lib.rs:105; 2,000 x ~10 KB) and 20.5 MB `parse_hunk` (parser.rs:412).

Bytes per changed line: fixture has about 100 k changed lines (test asserts 90-110 k) and 700 k source lines, so 757.6 MB is about 7.6 KB per changed line, 1.1 KB per source line; syntax spans alone are 3.9 KB per changed line (550 B per source line). With highlights off the process settles near 450 MB (WORD-only run), so syntax is 310 MB of RSS.

## 7. Cheap wins

- Merging adjacent same-kind spans: 3% fewer spans (2.31 M to 2.24 M); not worth the code. Not applied.
- Dropping the core copies of old/new text: done (core holds path and patch only); 21 MB patch copy remains and is the one `State` needs.
- Context lines: `set_context_lines(Some(0))` cuts the toggle from 96 to 59 ms but removes the surrounding code; a UX decision, not applied.
- Word diff: 0.3 s total, nothing to gain. `syntax_max_line_length` (default 1000, state.rs:474) already skips the 20,000-char line.
- Realism note: the fixture patch holds all 150 lines of each small file; a forge patch with 3-context hunks around ~5% changed lines is about 10x smaller, so load time and the 386 MB span table shrink about 10x there. The stress fixture overstates syntax cost for typical MRs and is about right for a rewrite-everything MR.

## Verdict

GO WITH CONDITIONS: the container passes the frame budget once highlighting goes through `with_syntax_highlighter` (scroll p99 3.71 ms over the whole 2,000-file fixture, jump p99 2.6 ms, typing p99 14.9 ms, all with highlights on), but two things must be accepted or fixed: (1) unified/split toggle is still about 105 ms (about 25 ms in `set_mode`/`rebuild`, about 70 ms in the next layout; scales with row count; context 0 gives 59 ms), so it needs a different path or a no-op-looking transition, and (2) colors arrive after 8 s on a worst-case 2,000-file MR and cost 310 MB of RSS (386 MB of heap in gpui-component's per-span `HighlightStyle` storage); fine for typical MRs (about 10x smaller), but the plan should not promise instant syntax on a 2,000-file MR. Evidence: followup-bench.log, section 4 timing split, section 6 heaptrack.
