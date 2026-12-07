# E0 findings (Linux, gpui-kit 0.13.0, rustc 1.100.0)

Sources: `~/.cargo/registry/src/*/gpui-component-0.13.0/src/diff/` (`state.rs`, `mod.rs`). Numbers: `bench.log` (kept in the ignored `var/orchestration/E0/`) (release build, 24 cores, headless TestAppContext, 1400x900 window, `render_frame` timed per step). The bench uses gpui's test scheduler and test platform: it measures CPU-side layout and paint, not GPU or real-display frames.

## 1. Calls that keep scroll, selection and expanded context

- `set_files` (state.rs:696) resets: expanded ranges, selection, selected lines, annotations set, geometry, presentation, list (`rebuild(true)` calls `list.reset`), horizontal scroll. Only collapsed paths still present survive.
- Keep scroll (`rebuild_at_anchor`, state.rs:1559, splices only the changed middle and re-reveals the top row's anchor): `set_mode` (726), `set_file_collapsed` (811), `set_files_collapsed` (778), `set_all_files_collapsed` (804, one rebuild), `collapse_unchanged`/`expand_unchanged` (759/768). `set_context_lines` (748) keeps scroll but clears expanded context.
- Annotations and span highlights are not state: they are `Diff::annotations` (mod.rs:364) and `Diff::span_highlights` (mod.rs:401), rebuilt every render, so changing them touches no scroll, selection or expansion. `sync_annotations` (state.rs:1333) remeasures only rows whose annotation set changed.
- `set_inline_unit` resets only presentation (state.rs:546, 1670), not scroll or selection.
- Verified in the app: `set_files` is called once; `set_mode` is the only call during the bench toggles.

## 2. Word diff thread and cost

- Off the main thread: `ensure_presentation` (state.rs:1680) spawns per file on `cx.background_executor()` (state.rs:1715; the foreground spawn is wasm-only), installs the result under a generation check. `similar::TextDiff` runs in `FilePresentation::prepare` (presentation.rs).
- Duration on the fixture: not measured separately. In the bench, load (parse, tree-sitter, word diff) took 106-180 s before "settled", but the test scheduler runs everything in one process with my 2,000-file tree-sitter pass and cannot separate the parts. Treat as unknown; it needs a profile (see flamegraphs skill) before any claim.

## 3. Leading slot for the Overview

No. `Diff` has only header slots (`render_header*`, mod.rs:434-461) and per-file/per-line annotations. Rows are `DisplayRow::{File, Notice, Hunk, Fold, Conflict, Code}` (state.rs:28-52); nothing precedes the first file. A file annotation (`DiffAnnotation::file`) on the first file's header is the closest hack. Per architecture §4, the Overview becomes its own view.

## 4. Span-highlight cost at fixture scale

3.29M span highlights (both sides, 2,000 files).
- Passing all of them each render (first run): settled frame 679 ms, RSS 1.3 GB; the 20,000-frame scroll never finished (killed). Cause: `Diff::span_highlights` takes an iterator and rebuilds a `HashMap<DiffLinePosition, Vec<..>>` on every render (decoration.rs, `SpanHighlights::new`; `Rc` is private so it cannot be cached by the owner).
- Passing only files within +-3 of the top visible file (what is committed): see table. Highlights+word diff on vs off: scroll p50 78.7 vs 2.2 ms, p99 100.8 vs 5.5 ms; settled 94 vs 3.0 ms. Even a 7-file window costs ~75 ms per frame, so the per-render index build dominates; span highlights as designed in architecture §4 (whole-MR list) do not meet the budget. Not tried (told not to optimize): per-visible-line windowing, fewer spans (merge adjacent), or a `gpui-component` change that retains the index.
- The two suites differ in two switches together (highlights, word diff); the split between them is not measured.

## 5. Frame times and memory (`bench.log`)

| | highlights+word on | off |
|---|---|---|
| scroll, 400 wheel frames (800 px) p50/p99/max | 78.7 / 100.8 / 122.6 ms | 2.2 / 5.5 / 7.1 ms |
| jump `scroll_to_file`, 100 jumps | 3.9 / 9.6 / 93.7 ms | 1.9 / 3.3 / 3.3 ms |
| mode toggle unified<->split, 10 | 126.7 / 171.8 / 171.8 ms | 108.5 / 130.5 / 130.5 ms |
| composer typing, 20 frames | 1074 / 1179 / 1179 ms | 12.2 / 19.5 / 19.5 ms |
| peak RSS | 1198 MB | 1490 MB |

- Scroll covers only the first 400 frames (about the first part of the fixture), not the whole 2,000 files: the full scroll was impractical at 650 ms/frame in the first run. Jumps cover the whole fixture.
- Mode toggle misses the budget either way (>100 ms): it rebuilds all rows for 2,000 files, so this is inherent to `set_mode` + remeasure.
- RSS exceeds the 600 MB guess (PLAN §8) in both runs: the fixture holds old, new and patch text per file plus parsed `DiffFile`s plus spans (3.29M `Span`s in core plus 3.29M `DiffSpanHighlight`s in the GUI).
- Launch to first paint (`just run`, `REVER_TIMINGS=1`): 324 ms for the empty window (includes `Core::start`). Launch to diff loaded in the bench: 106-180 s, dominated by load (tree-sitter over 4,000 texts including two 50k-line files, parse, presentation), not by a frame; where exactly the time goes is not profiled. No loading state beyond an empty window.
- RSS is VmRSS/VmHWM of the whole test process, which includes the test harness.

## 6. Composer annotation remeasure

By construction yes: `sync_annotations` remeasures only rows in the symmetric difference of annotation sets (state.rs:1344-1358); visible rows are remeasured every frame, so growth inside an annotation needs no notification (state.rs:1331). Measured: with highlights off, typing 20 lines (Textarea `auto_grow(2, 12)`) cost p50 12.2 ms per frame, which is consistent with a one-row remeasure plus the visible page; with highlights on it was 1074 ms, i.e. the per-render span-index cost again, not remeasure. IME not exercised (see 7).

## 7. Not checked here

- IME inside the annotation: needs a human on a real display (and each OS). `TestInput` only drives the handler.
- Text selection by mouse, sticky header appearance, `u` toggle by hand: compiled and wired, bench exercises `set_mode` and wheel scroll but nobody looked at the window. Sticky headers and selection are `Diff` defaults; unverified visually.
- macOS and Windows builds, unsigned start-up; the git version Xcode ships (2.40 check).
- Real-GPU frame times: the bench is headless.
- Word-diff duration in isolation; first-load time profile.
- A full-fixture wheel scroll (capped at 400 frames).
- `bench-support`: not used; the `test-support` TestAppContext path is what the bench uses.

## 8. Suggestion (the user decides; PLAN.md untouched)

Conditional go on `Diff` as the container, no-go on the span-highlight design as written.
- Go-side: virtualization, sticky headers, folding, annotations, scroll-keeping calls and off-thread word diff exist and work; with highlights and word diff off, scroll p99 5.5 ms, jump 3.3 ms, composer typing 19.5 ms fit the 8.3 ms floor on this CPU.
- Against: whole-MR `span_highlights` rebuilds an index per render (about 75 ms/frame even windowed, 680 ms unwindowed); mode toggle is 110-170 ms; memory is 1.2-1.5 GB; no leading slot. Needed before committing: retain the span index (upstream change in gpui-component, or a hook into the per-file presentation, which already does syntax off thread via `with_syntax_highlighter`, state.rs:489, a likelier fit than span highlights), and a cheaper set-mode path. Re-measure word diff alone.
