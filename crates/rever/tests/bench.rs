#![allow(clippy::disallowed_methods, clippy::disallowed_types)]

use std::{
    collections::BTreeMap,
    fs,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui_kit::{
    AppContext, Bounds, Context, Entity, IntoElement, Modifiers, ParentElement, Pixels,
    PlatformInput, Point, Render, Role, ScrollDelta, ScrollEvent, ScrollSource, Styled,
    Subscription, TestAppContext, TouchPhase, Window, WindowBounds, WindowHandle, WindowOptions,
    base::test_support::texts,
    component::button::Button,
    component::diff::{DiffMode, DiffSide},
    div, px, size,
    test::{TestQueryExt, TestWindowExt},
};
#[cfg(unix)]
use gpui_kit::{FutureExt as _, MouseButton, MouseDownEvent, MouseUpEvent};
use mimalloc::MiMalloc;
use rever::{
    drafts::{Place, place_drafts, place_threads},
    history::HistoryView,
    review_pane::ReviewPane,
    spike::SpikeView,
    workspace::apply_settings,
};
#[cfg(unix)]
use rever::{
    targets::active_review,
    workspace::{Workspace, bind_keys},
};
use rever_core::{
    Anchor, Commit, DiffRefs, Draft, DraftId, FileDiff, FileKind, FileStatus, Forge, Highlights,
    JobId, LineRef, LineSide, Listing, Load, MrInfo, MrState, Note, Past, ProjectId, Push, Pushes,
    Review, ReviewId, Settings, Spot, Stored, Target, Thread, ThreadList, ThreadSource, Threads,
};
#[cfg(unix)]
use rever_core::{Core, CoreConfig, DraftInput, Source, UiMsg};
use rever_testkit::{FILE_COUNT, FixtureFile};
#[cfg(unix)]
use rever_testkit::{FakeGitLab, build_mr_origin, own_git};
use rever_ui::{Metrics, PickerItem, PickerRows, PickerSection, PickerState, picker_popover};
#[cfg(unix)]
use tempfile::TempDir;

const WINDOW_WIDTH: f32 = 1400.;
const WINDOW_HEIGHT: f32 = 900.;
const SCROLL_STEP: f32 = 800.;
const SCROLL_FRAME_CAP: usize = 20_000;
const SETTLE_QUIET: Duration = Duration::from_secs(2);
const JUMPS: usize = 100;
const JUMP_STRIDE: usize = 37;
const TOGGLES: usize = 10;
const VIEWED_MARKS: usize = 50;
const VIEWED_FILES: usize = 100;
const TYPED_LINES: usize = 20;
const DRAFT_FILES: usize = 200;
const HISTORY_COMMITS: usize = 1_000;
const HISTORY_PUSHES: u32 = 100;
const PLACE_RUNS: usize = 20;
const FRAME_FLOOR_MS: f64 = 8.3;
const TYPICAL_FIRST: usize = 2;
const TYPICAL_FILES: usize = 20;
const FIRST_FILE_MS: f64 = 100.;
const MOTIONS: usize = 200;
const PICKER_SECTION_ROWS: usize = 100;
const PICKER_REFILTERS: usize = 20;
const PICKER_AUTHOR_EVERY: usize = 10;
const PICKER_MOVES: usize = 100;
const LOAD_TIMEOUT: Duration = Duration::from_secs(300);
const SUBMIT_DRAFTS: usize = 200;
const SUBMIT_OPENS: usize = 100;
const SUBMIT_SCROLL_STEP: f32 = 100.;
const SUBMIT_FRAME_MS: f64 = 8.0;
const METRICS: Metrics = Metrics {
    title_bar: px(34.),
    status_bar: px(30.),
    panel_head: px(32.),
    control: px(28.),
    window_control_width: px(46.),
    window_min: size(px(800.), px(500.)),
    window_initial: size(px(1280.), px(800.)),
};

#[global_allocator]
static GLOBAL: MiMalloc = MiMalloc;

type Motion = fn(&mut ReviewPane, bool, &mut Context<ReviewPane>);

struct Stats(Vec<Duration>);

impl Stats {
    fn at(&self, p: f64) -> f64 {
        let mut ms: Vec<f64> = self.0.iter().map(|d| d.as_secs_f64() * 1000.).collect();
        ms.sort_by(f64::total_cmp);
        ms[((ms.len() - 1) as f64 * p).round() as usize]
    }

    fn line(&self, name: &str) -> String {
        format!(
            "{name:<34} n={:<6} p50={:>8.2} ms  p99={:>8.2} ms  max={:>8.2} ms",
            self.0.len(),
            self.at(0.50),
            self.at(0.99),
            self.at(1.)
        )
    }
}

fn rss_mb(field: &str) -> f64 {
    let status = fs::read_to_string("/proc/self/status").unwrap_or_default();
    status
        .lines()
        .find(|line| line.starts_with(field))
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|kb| kb.parse::<f64>().ok())
        .map_or(0., |kb| kb / 1024.)
}

fn wheel(window: &mut gpui_kit::Window, dy: f32, cx: &mut gpui_kit::App) {
    let middle = Point::new(px(WINDOW_WIDTH / 2.), px(WINDOW_HEIGHT / 2.));
    wheel_at(window, middle, dy, cx);
}

fn wheel_at(
    window: &mut gpui_kit::Window,
    position: Point<Pixels>,
    dy: f32,
    cx: &mut gpui_kit::App,
) {
    let event = ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(Point::new(px(0.), px(-dy))),
        modifiers: Modifiers::default(),
        touch_phase: TouchPhase::Moved,
        source: ScrollSource::Pointer,
    };
    window.dispatch_event(PlatformInput::Scroll(event), cx);
}

fn timed(
    cx: &mut TestAppContext,
    handle: WindowHandle<gpui_kit::component::Root>,
    f: impl FnOnce(&mut gpui_kit::Window, &mut gpui_kit::App),
) -> Duration {
    let mut elapsed = Duration::ZERO;
    cx.update_window(handle.into(), |_, window, cx| {
        let start = Instant::now();
        f(window, cx);
        window.render_frame(cx);
        elapsed = start.elapsed();
    })
    .unwrap();
    elapsed
}

async fn suite(cx: &mut TestAppContext, label: &str, highlights: bool, word: bool) {
    let generated = Instant::now();
    let fixture = rever_testkit::stress_fixture();
    println!(
        "[{label}] fixture generation: {:.0} ms",
        generated.elapsed().as_secs_f64() * 1000.
    );
    drop(fixture);
    let launch = Instant::now();
    let (handle, workspace): (_, Entity<SpikeView>) = cx
        .update(|cx| {
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        Default::default(),
                        size(px(WINDOW_WIDTH), px(WINDOW_HEIGHT)),
                    ))),
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    cx.new(|cx| {
                        SpikeView::new(
                            || {
                                rever_testkit::stress_fixture()
                                    .into_iter()
                                    .map(|file| file.patch)
                                    .collect()
                            },
                            launch,
                            highlights,
                            word,
                            window,
                            cx,
                        )
                    })
                },
            )
        })
        .await
        .unwrap();
    let handle: WindowHandle<gpui_kit::component::Root> = handle.downcast().unwrap();

    let first = timed(cx, handle, |_, _| {});
    println!(
        "[{label}] first empty frame: {:.1} ms",
        first.as_secs_f64() * 1000.
    );

    let wait = |cx: &mut TestAppContext, done: &dyn Fn(&SpikeView) -> bool| {
        let start = Instant::now();
        loop {
            cx.run_until_parked();
            if cx.read_entity(&workspace, |w, _| done(w)) {
                return start.elapsed();
            }
            assert!(start.elapsed() < LOAD_TIMEOUT, "load timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    cx.executor().allow_parking();
    let ready = wait(cx, &|w| w.is_ready());
    println!(
        "[{label}] launch to set_files done: {:.0} ms",
        launch.elapsed().as_secs_f64() * 1000.
    );
    let _ = ready;
    let first_diff = timed(cx, handle, |_, _| {});
    println!(
        "[{label}] first frame with the diff: {:.1} ms",
        first_diff.as_secs_f64() * 1000.
    );
    let mut calls = 0;
    let mut quiet = Instant::now();
    loop {
        cx.run_until_parked();
        let now = cx.read_entity(&workspace, |w, _| w.highlight_calls());
        if now != calls {
            calls = now;
            quiet = Instant::now();
        } else if quiet.elapsed() > SETTLE_QUIET {
            break;
        }
        assert!(launch.elapsed() < LOAD_TIMEOUT, "presentation timed out");
        std::thread::sleep(Duration::from_millis(5));
    }
    println!(
        "[{label}] launch to presentation settled: {:.0} ms, {calls} highlight calls",
        (launch.elapsed() - SETTLE_QUIET).as_secs_f64() * 1000.
    );
    let settled = timed(cx, handle, |_, _| {});
    println!(
        "[{label}] settled frame: {:.1} ms; RSS {:.0} MB",
        settled.as_secs_f64() * 1000.,
        rss_mb("VmRSS")
    );

    let diff = cx.read_entity(&workspace, |w, _| w.diff().clone());
    let last_path = cx
        .read_entity(&diff, |d, _| d.files().last().map(|f| f.path().clone()))
        .unwrap();

    let mut scroll = Vec::new();
    for _ in 0..SCROLL_FRAME_CAP {
        scroll.push(timed(cx, handle, |window, cx| {
            wheel(window, SCROLL_STEP, cx)
        }));
        let top = cx.read_entity(&diff, |d, _| d.top_visible_line(DiffSide::Modified));
        if top.is_some_and(|p| *p.path() == last_path) {
            break;
        }
    }
    println!(
        "[{label}] {}",
        Stats(scroll).line("scroll (wheel, whole fixture)")
    );

    let paths: Vec<_> = cx.read_entity(&diff, |d, _| {
        d.files().iter().map(|f| f.path().clone()).collect()
    });
    let mut jumps = Vec::new();
    for i in 0..JUMPS {
        let path = paths[(i * JUMP_STRIDE) % FILE_COUNT].clone();
        jumps.push(timed(cx, handle, |_, cx| {
            diff.update(cx, |d, cx| d.scroll_to_file(&path, cx))
        }));
    }
    println!("[{label}] {}", Stats(jumps).line("jump (scroll_to_file)"));

    let mut toggles = Vec::new();
    let mut calls = Vec::new();
    for _ in 0..TOGGLES {
        let mut call = Duration::ZERO;
        toggles.push(timed(cx, handle, |_, cx| {
            let start = Instant::now();
            workspace.update(cx, |w, cx| w.toggle_mode(cx));
            call = start.elapsed();
        }));
        calls.push(call);
    }
    println!(
        "[{label}] {}",
        Stats(calls).line("  of which set_mode call")
    );
    println!(
        "[{label}] {}",
        Stats(toggles).line("mode toggle (unified/split)")
    );
    println!("[{label}] peak RSS {:.0} MB", rss_mb("VmHWM"));

    let composer_path = paths[rever::spike::COMPOSER_FILE_INDEX].clone();
    cx.update(|cx| {
        diff.update(cx, |d, cx| {
            d.set_mode(gpui_kit::component::diff::DiffMode::Unified, cx)
        })
    });
    timed(cx, handle, |_, cx| {
        diff.update(cx, |d, cx| d.scroll_to_file(&composer_path, cx))
    });
    cx.update_window(handle.into(), |_, window, cx| {
        let focus = workspace.read(cx).composer_focus(cx);
        window.focus(&focus, cx);
    })
    .unwrap();
    let mut typed = Vec::new();
    for _ in 0..TYPED_LINES {
        typed.push(timed(cx, handle, |window, cx| {
            window.input("typed line\n", cx)
        }));
    }
    println!(
        "[{label}] {}",
        Stats(typed).line("composer typing (grows 2 to 12 rows)")
    );

    cx.update_window(handle.into(), |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
}

async fn review_suite(cx: &mut TestAppContext) {
    cx.update(|cx| {
        rever_ui::init(METRICS, cx);
        apply_settings(&Settings::default(), cx);
    });
    let files: Arc<[Arc<FileDiff>]> = rever_testkit::stress_fixture()
        .into_iter()
        .map(|file| {
            let path: Arc<str> = Arc::from(file.path);
            Arc::new(FileDiff {
                old_path: path.clone(),
                new_path: path,
                status: FileStatus::Modified,
                old_mode: 0o100644,
                new_mode: 0o100644,
                kind: FileKind::Text,
                added: file.changed_lines as u32,
                removed: 0,
                patch: Arc::from(file.patch),
                generated: false,
                full_context: true,
                blob: "".into(),
            })
        })
        .collect();
    let review = Review {
        review_id: ReviewId(1),
        project_id: ProjectId(0),
        target: Target::WorkingTree,
        load: Load::Ready,
        loaded: true,
        offline: None,
        files,
        commits: Arc::from([]),
        expanded: Arc::from([]),
        history: Target::WorkingTree,
        viewed: Arc::default(),
        listing: Listing::Idle,
        open_file: None,
        drafts: Arc::default(),
        stored: Stored::Loaded,
        staging: Arc::default(),
        part: Default::default(),
        shown: Default::default(),
        diff_refs: None,
        mr: None,
        threads: Default::default(),
        load_id: JobId(0),
        message: Default::default(),
        past: Default::default(),
    };

    let (handle, pane): (_, Entity<ReviewPane>) = cx
        .update(|cx| {
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        Default::default(),
                        size(px(WINDOW_WIDTH), px(WINDOW_HEIGHT)),
                    ))),
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    let focus = cx.focus_handle();
                    cx.new(|cx| ReviewPane::new(focus, window, cx))
                },
            )
        })
        .await
        .unwrap();
    let handle: WindowHandle<gpui_kit::component::Root> = handle.downcast().unwrap();

    cx.executor().allow_parking();
    let shown = Instant::now();
    cx.update_window(handle.into(), |_, window, cx| {
        pane.update(cx, |p, cx| {
            p.show(&review, &Settings::default(), false, false, window, cx)
        });
    })
    .unwrap();
    loop {
        cx.run_until_parked();
        if cx.read_entity(&pane, |p, _| p.is_ready()) {
            break;
        }
        assert!(shown.elapsed() < LOAD_TIMEOUT, "review pane load timed out");
        std::thread::sleep(Duration::from_millis(5));
    }
    println!(
        "[review pane] show to ready: {:.0} ms",
        shown.elapsed().as_secs_f64() * 1000.
    );

    let first_diff = timed(cx, handle, |_, _| {});
    println!(
        "[review pane] first frame with the diff: {:.1} ms",
        first_diff.as_secs_f64() * 1000.
    );
    cx.run_until_parked();
    let settled = timed(cx, handle, |_, _| {});
    println!(
        "[review pane] settled frame: {:.1} ms; RSS {:.0} MB",
        settled.as_secs_f64() * 1000.,
        rss_mb("VmRSS")
    );

    let diff = cx.read_entity(&pane, |p, _| p.diff().clone());
    let last_path = cx
        .read_entity(&diff, |d, _| d.files().last().map(|f| f.path().clone()))
        .unwrap();

    let mut scroll = Vec::new();
    for _ in 0..SCROLL_FRAME_CAP {
        scroll.push(timed(cx, handle, |window, cx| {
            wheel(window, SCROLL_STEP, cx)
        }));
        let top = cx.read_entity(&diff, |d, _| d.top_visible_line(DiffSide::Modified));
        if top.is_some_and(|p| *p.path() == last_path) {
            break;
        }
    }
    println!(
        "[review pane] {}",
        Stats(scroll).line("scroll (wheel, whole fixture)")
    );

    let paths: Vec<_> = cx.read_entity(&diff, |d, _| {
        d.files().iter().map(|f| f.path().clone()).collect()
    });
    let mut jumps = Vec::new();
    for i in 0..JUMPS {
        let path = paths[(i * JUMP_STRIDE) % FILE_COUNT].clone();
        jumps.push(timed(cx, handle, |_, cx| {
            diff.update(cx, |d, cx| d.scroll_to_file(&path, cx))
        }));
    }
    println!(
        "[review pane] {}",
        Stats(jumps).line("jump (scroll_to_file)")
    );

    let mut toggles = Vec::new();
    for i in 0..TOGGLES {
        let mode = if i % 2 == 0 {
            DiffMode::Split
        } else {
            DiffMode::Unified
        };
        toggles.push(timed(cx, handle, |_, cx| {
            pane.update(cx, |p, cx| p.ask_mode(mode, cx))
        }));
    }
    println!(
        "[review pane] {}",
        Stats(toggles).line("mode toggle (unified/split)")
    );
    refresh_in_place(cx, handle, &pane, &review);
    println!("[review pane] peak RSS {:.0} MB", rss_mb("VmHWM"));

    let motions: [(&str, DiffMode, Motion); 4] = [
        ("j (move_line)", DiffMode::Unified, ReviewPane::move_line),
        (
            "n (move_change)",
            DiffMode::Unified,
            ReviewPane::move_change,
        ),
        ("] (move_file)", DiffMode::Unified, ReviewPane::move_file),
        (
            "j (move_line, split)",
            DiffMode::Split,
            ReviewPane::move_line,
        ),
    ];
    for (name, mode, motion) in motions {
        timed(cx, handle, |_, cx| {
            pane.update(cx, |p, cx| p.ask_mode(mode, cx))
        });
        let presses = (0..MOTIONS)
            .map(|_| {
                timed(cx, handle, |_, cx| {
                    pane.update(cx, |p, cx| motion(p, true, cx))
                })
            })
            .collect();
        println!("[review pane] {}", Stats(presses).line(name));
    }

    cx.update_window(handle.into(), |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
}

// AC 44
// GIVEN the stress fixture in the review pane
// WHEN it is shown again with the same review_id and one changed file
// THEN the time until the diff is ready and its longest frame are printed
fn refresh_in_place(
    cx: &mut TestAppContext,
    handle: WindowHandle<gpui_kit::component::Root>,
    pane: &Entity<ReviewPane>,
    review: &Review,
) {
    let mut files = review.files.to_vec();
    let file = Arc::make_mut(&mut files[TYPICAL_FIRST]);
    let (header, hunks) = file.patch.split_at(file.patch.find("\n@@").unwrap());
    file.patch = format!("{header}{}", hunks.replacen("\n+", "\n+// ", 1)).into();
    file.blob = "changed".into();
    let changed = Review {
        files: files.into(),
        load_id: JobId(1),
        ..review.clone()
    };

    let started = Instant::now();
    let show = timed(cx, handle, |window, cx| {
        pane.update(cx, |p, cx| {
            p.show(&changed, &Settings::default(), false, false, window, cx)
        })
    });
    let install = loop {
        let tick = Instant::now();
        let ran = cx.executor().tick();
        let tick = tick.elapsed();
        if cx.read_entity(pane, |p, _| p.shown() == Some(changed.load_id)) {
            break tick + timed(cx, handle, |_, _| {});
        }
        assert!(started.elapsed() < LOAD_TIMEOUT, "refresh timed out");
        if !ran {
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    println!(
        "[review pane] refresh in place: {:.0} ms to ready, longest frame {:.1} ms",
        started.elapsed().as_secs_f64() * 1000.,
        show.max(install).as_secs_f64() * 1000.
    );
    cx.run_until_parked();
}

fn stress_files() -> Arc<[Arc<FileDiff>]> {
    rever_testkit::stress_fixture()
        .into_iter()
        .enumerate()
        .map(|(index, file)| {
            let path: Arc<str> = Arc::from(file.path);
            Arc::new(FileDiff {
                old_path: path.clone(),
                new_path: path,
                status: FileStatus::Modified,
                old_mode: 0o100644,
                new_mode: 0o100644,
                kind: FileKind::Text,
                added: file.changed_lines as u32,
                removed: 0,
                patch: Arc::from(file.patch),
                generated: false,
                full_context: true,
                blob: format!("s{index}").into(),
            })
        })
        .collect()
}

fn review_with(files: &Arc<[Arc<FileDiff>]>, viewed: Arc<BTreeMap<Arc<str>, Arc<str>>>) -> Review {
    Review {
        review_id: ReviewId(1),
        project_id: ProjectId(0),
        target: Target::WorkingTree,
        load: Load::Ready,
        loaded: true,
        offline: None,
        files: files.clone(),
        commits: Arc::from([]),
        expanded: Arc::from([]),
        history: Target::WorkingTree,
        viewed,
        listing: Listing::Idle,
        open_file: None,
        drafts: Arc::default(),
        stored: Stored::Loaded,
        staging: Arc::default(),
        part: Default::default(),
        shown: Default::default(),
        diff_refs: None,
        mr: None,
        threads: Default::default(),
        load_id: JobId(0),
        message: Default::default(),
        past: Default::default(),
    }
}

async fn open_pane(
    cx: &mut TestAppContext,
    files: Arc<[Arc<FileDiff>]>,
    viewed: Arc<BTreeMap<Arc<str>, Arc<str>>>,
    hide: bool,
) -> (WindowHandle<gpui_kit::component::Root>, Entity<ReviewPane>) {
    let (handle, pane): (_, Entity<ReviewPane>) = cx
        .update(|cx| {
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        Default::default(),
                        size(px(WINDOW_WIDTH), px(WINDOW_HEIGHT)),
                    ))),
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    let focus = cx.focus_handle();
                    cx.new(|cx| ReviewPane::new(focus, window, cx))
                },
            )
        })
        .await
        .unwrap();
    let handle: WindowHandle<gpui_kit::component::Root> = handle.downcast().unwrap();

    let review = review_with(&files, viewed);
    let settings = Settings::default();
    cx.executor().allow_parking();
    let shown = Instant::now();
    cx.update_window(handle.into(), |_, window, cx| {
        pane.update(cx, |p, cx| {
            p.show(&review, &settings, false, hide, window, cx)
        });
    })
    .unwrap();
    loop {
        cx.run_until_parked();
        if cx.read_entity(&pane, |p, _| p.is_ready()) {
            break;
        }
        assert!(shown.elapsed() < LOAD_TIMEOUT, "review pane load timed out");
        std::thread::sleep(Duration::from_millis(5));
    }
    cx.run_until_parked();
    timed(cx, handle, |_, _| {});
    (handle, pane)
}

fn marked_path(
    cx: &mut TestAppContext,
    pane: &Entity<ReviewPane>,
    files: &Arc<[Arc<FileDiff>]>,
) -> Arc<str> {
    cx.read_entity(pane, |p, _| {
        p.active_file()
            .map(|path| Arc::<str>::from(path.to_string()))
    })
    .unwrap_or_else(|| files[0].new_path.clone())
}

async fn viewed_suite(cx: &mut TestAppContext) {
    let files = stress_files();
    let settings = Settings::default();
    for (hide, label) in [(false, "hide off"), (true, "hide on")] {
        let (handle, pane) = open_pane(cx, files.clone(), Arc::default(), hide).await;
        let mut viewed = BTreeMap::new();
        let mut marks = Vec::new();
        for _ in 0..VIEWED_MARKS {
            let path = marked_path(cx, &pane, &files);
            let blob = files
                .iter()
                .find(|file| file.new_path == path)
                .unwrap()
                .blob
                .clone();
            viewed.insert(path, blob);
            let review = review_with(&files, Arc::new(viewed.clone()));
            marks.push(timed(cx, handle, |window, cx| {
                pane.update(cx, |p, cx| p.mark_viewed_and_next(None, cx));
                pane.update(cx, |p, cx| {
                    p.show(&review, &settings, false, hide, window, cx)
                });
            }));
        }
        println!(
            "[viewed] {}",
            Stats(marks).line(&format!("mark viewed and next ({label})"))
        );
        cx.update_window(handle.into(), |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
    }

    let viewed: BTreeMap<Arc<str>, Arc<str>> = files
        .iter()
        .take(VIEWED_FILES)
        .map(|file| (file.new_path.clone(), file.blob.clone()))
        .collect();
    let viewed = Arc::new(viewed);
    let (handle, pane) = open_pane(cx, files.clone(), viewed.clone(), false).await;
    let mut toggles = Vec::new();
    for i in 0..TOGGLES {
        let review = review_with(&files, viewed.clone());
        let hide = i % 2 == 0;
        toggles.push(timed(cx, handle, |window, cx| {
            pane.update(cx, |p, cx| {
                p.show(&review, &settings, false, hide, window, cx)
            });
        }));
    }
    println!("[viewed] {}", Stats(toggles).line("hide toggle"));
    cx.update_window(handle.into(), |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
}

fn drafts_of(fixture: &[FixtureFile]) -> Vec<Draft> {
    fixture
        .iter()
        .take(DRAFT_FILES)
        .enumerate()
        .map(|(index, file)| {
            let row = file
                .old
                .lines()
                .zip(file.new.lines())
                .position(|(old, new)| old != new)
                .unwrap_or_default();
            let line = LineRef {
                side: LineSide::New,
                line: row as u32 + 1,
            };
            let text = file.new.lines().nth(row).unwrap_or_default();
            Draft {
                draft_id: DraftId(index as u64 + 1),
                anchor: Anchor::Line {
                    path: file.path.as_str().into(),
                    start: line,
                    end: line,
                },
                quote: format!("+{text}").into(),
                body: "Why?".into(),
                sent: None,
                at: None,
                outdated: false,
            }
        })
        .collect()
}

async fn drafts_suite(cx: &mut TestAppContext) {
    let fixture = rever_testkit::stress_fixture();
    let drafts = drafts_of(&fixture);
    let files = stress_files();

    let mut placing = Vec::new();
    for _ in 0..PLACE_RUNS {
        let start = Instant::now();
        place_drafts(&files, &drafts);
        placing.push(start.elapsed());
    }
    println!("[drafts] {}", Stats(placing).line("place 200 drafts"));
    let placed = place_drafts(&files, &drafts);
    assert_eq!(placed.len(), DRAFT_FILES);
    assert!(
        placed
            .iter()
            .all(|item| matches!(item.place, Place::Line(_)))
    );

    let (handle, pane) = open_pane(cx, files.clone(), Arc::default(), false).await;
    cx.update(|cx| pane.update(cx, |p, cx| p.show_drafts(placed, cx)));
    timed(cx, handle, |_, _| {});

    let diff = cx.read_entity(&pane, |p, _| p.diff().clone());
    let last_path = cx
        .read_entity(&diff, |d, _| d.files().last().map(|f| f.path().clone()))
        .unwrap();
    let mut scroll = Vec::new();
    for _ in 0..SCROLL_FRAME_CAP {
        scroll.push(timed(cx, handle, |window, cx| {
            wheel(window, SCROLL_STEP, cx)
        }));
        let top = cx.read_entity(&diff, |d, _| d.top_visible_line(DiffSide::Modified));
        if top.is_some_and(|p| *p.path() == last_path) {
            break;
        }
    }
    let scroll = Stats(scroll);
    println!("[drafts] {}", scroll.line("scroll with 200 drafts"));
    assert!(scroll.at(0.99) <= FRAME_FLOOR_MS);

    cx.update_window(handle.into(), |_, window, cx| {
        pane.update(cx, |p, cx| {
            p.move_change(true, cx);
            p.comment(false, window, cx);
        })
    })
    .unwrap();
    assert!(cx.read_entity(&pane, |p, _| p.composer_text().is_some()));
    let mut typed = Vec::new();
    for _ in 0..TYPED_LINES {
        typed.push(timed(cx, handle, |window, cx| {
            window.input("typed line\n", cx)
        }));
    }
    println!("[drafts] {}", Stats(typed).line("composer typing"));

    cx.update_window(handle.into(), |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
}

fn note_markdown(name: &str) -> String {
    format!(
        "**{name}** reads the [token](https://gitlab.com/acme/api) with `retry`.\n\n- one\n- two\n\n```rust\nfn refresh() {{}}\n```\n\n{}",
        "The retry reads the token again after a failed refresh. ".repeat(16)
    )
}

fn bench_thread(number: usize, spot: Spot) -> Arc<Thread> {
    let note = |note_id: usize, name: &str| Note {
        note_id: note_id as u64,
        author_id: 9,
        author: "devbot".into(),
        internal: false,
        shown: note_markdown(&format!("{name} {number}")).into(),
        body: note_markdown(&format!("{name} {number}")).into(),
    };
    Arc::new(Thread {
        thread_id: format!("{number:040x}").into(),
        source: ThreadSource::Discussion,
        spot,
        resolved: Some(false),
        can_resolve: true,
        notes: vec![note(2 * number, "note"), note(2 * number + 1, "reply")],
    })
}

fn mr_review(files: &Arc<[Arc<FileDiff>]>, threads: Vec<Arc<Thread>>) -> Review {
    let mr = Target::Mr {
        forge: Forge::GitLab,
        project: "gitlab.com/acme/api".into(),
        number: 482,
    };
    let sha: Arc<str> = "1".repeat(40).into();
    Review {
        target: mr.clone(),
        history: mr,
        diff_refs: Some(DiffRefs {
            base_sha: sha.clone(),
            start_sha: sha.clone(),
            head_sha: sha,
        }),
        mr: Some(Arc::new(MrInfo {
            title: "Fix token refresh race".into(),
            state: MrState::Open,
            author: "devbot".into(),
            description: "".into(),
            project_url: "https://gitlab.com/acme/api".into(),
        })),
        threads: Threads {
            load: Load::Ready,
            found: Some(ThreadList {
                me: Some(7),
                threads: threads.into(),
            }),
        },
        ..review_with(files, Arc::default())
    }
}

// AC 29
// GIVEN 200 threads of two notes with 1 KB of Markdown in 200 files of the stress fixture
// AND 200 such general threads on the Overview
// WHEN the threads are placed, then the diff and the Overview are scrolled
// THEN the time to place 200 threads is printed
// AND the p99 frame of each scroll takes at most 8.3 ms
async fn threads_suite(cx: &mut TestAppContext) {
    let fixture = rever_testkit::stress_fixture();
    let files = stress_files();
    let on_lines: Vec<_> = drafts_of(&fixture)
        .into_iter()
        .enumerate()
        .map(|(number, draft)| bench_thread(number, Spot::Diff(draft.anchor)))
        .collect();

    let diff_only = mr_review(&files, on_lines.clone());
    let mut placing = Vec::new();
    for _ in 0..PLACE_RUNS {
        let start = Instant::now();
        place_threads(&diff_only);
        placing.push(start.elapsed());
    }
    println!("[threads] {}", Stats(placing).line("place 200 threads"));

    let general = (DRAFT_FILES..2 * DRAFT_FILES).map(|number| bench_thread(number, Spot::General));
    let review = Arc::new(mr_review(
        &files,
        on_lines.into_iter().chain(general).collect(),
    ));
    let placed = place_threads(&review);
    let on_a_line = placed
        .iter()
        .filter(|item| matches!(item.place, Place::Line(_)))
        .count();
    assert_eq!(on_a_line, DRAFT_FILES);

    let (handle, pane) = open_pane(cx, files.clone(), Arc::default(), false).await;
    let settings = Settings::default();
    cx.update_window(handle.into(), |_, window, cx| {
        pane.update(cx, |p, cx| {
            p.show(&review, &settings, false, false, window, cx);
            p.show_threads(&review, placed, cx);
            p.jump(&files[0].new_path, cx);
        })
    })
    .unwrap();
    cx.run_until_parked();
    timed(cx, handle, |_, _| {});
    assert!(!cx.read_entity(&pane, |p, _| p.on_overview()));

    let diff = cx.read_entity(&pane, |p, _| p.diff().clone());
    let last_path = cx
        .read_entity(&diff, |d, _| d.files().last().map(|f| f.path().clone()))
        .unwrap();
    let mut in_diff = Vec::new();
    for _ in 0..SCROLL_FRAME_CAP {
        in_diff.push(timed(cx, handle, |window, cx| {
            wheel(window, SCROLL_STEP, cx)
        }));
        let top = cx.read_entity(&diff, |d, _| d.top_visible_line(DiffSide::Modified));
        if top.is_some_and(|p| *p.path() == last_path) {
            break;
        }
    }
    let top = cx.read_entity(&diff, |d, _| d.top_visible_line(DiffSide::Modified));
    assert!(top.is_some_and(|p| *p.path() == last_path));
    let in_diff = Stats(in_diff);
    println!("[threads] {}", in_diff.line("scroll the diff, 200 threads"));

    cx.update_window(handle.into(), |_, window, cx| {
        pane.update(cx, |p, cx| p.open_overview(window, cx))
    })
    .unwrap();
    timed(cx, handle, |_, _| {});
    assert!(cx.read_entity(&pane, |p, _| p.on_overview()));

    let last_note = note_markdown(&format!("reply {}", 2 * DRAFT_FILES - 1));
    let mut overview = Vec::new();
    let mut at_end = false;
    while !at_end && overview.len() < SCROLL_FRAME_CAP {
        overview.push(timed(cx, handle, |window, cx| {
            wheel(window, SCROLL_STEP, cx)
        }));
        cx.update_window(handle.into(), |_, window, _| {
            at_end = texts(window)
                .iter()
                .any(|shown| shown.visible() && shown.text() == last_note);
        })
        .unwrap();
    }
    // a list that never moved would time still frames
    assert!(at_end);
    let overview = Stats(overview);
    println!(
        "[threads] {}",
        overview.line("scroll the Overview, 200 threads")
    );

    assert!(in_diff.at(0.99) <= FRAME_FLOOR_MS);
    assert!(overview.at(0.99) <= FRAME_FLOOR_MS);

    cx.update_window(handle.into(), |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
}

// E18, step 2
// GIVEN an MR with 1,000 commits and 100 pushes
// WHEN History shows it and is scrolled to the end
// THEN the times are printed
async fn history_suite(cx: &mut TestAppContext) {
    let commits: Arc<[Commit]> = (0..HISTORY_COMMITS)
        .map(|number| Commit {
            sha: format!("{number:040x}").into(),
            subject: format!("Commit {number}").into(),
        })
        .collect();
    let pushes: Arc<[Push]> = (1..=HISTORY_PUSHES)
        .rev()
        .map(|number| {
            let sha: Arc<str> = format!("{number:040x}").into();
            Push {
                number,
                at: "2026-01-07 14:05".into(),
                diff_refs: DiffRefs {
                    base_sha: sha.clone(),
                    start_sha: sha.clone(),
                    head_sha: sha,
                },
            }
        })
        .collect();
    let review = Arc::new(Review {
        commits,
        past: Past {
            pushes: Pushes::Listed(pushes),
            ..Past::default()
        },
        ..mr_review(&Arc::from([]), Vec::new())
    });

    let (handle, history): (_, Entity<HistoryView>) = cx
        .update(|cx| {
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        Default::default(),
                        size(px(WINDOW_WIDTH), px(WINDOW_HEIGHT)),
                    ))),
                    ..Default::default()
                },
                cx,
                |_, cx| cx.new(HistoryView::new),
            )
        })
        .await
        .unwrap();
    let handle: WindowHandle<gpui_kit::component::Root> = handle.downcast().unwrap();
    let shown = timed(cx, handle, |_, cx| {
        history.update(cx, |view, cx| view.show(&review, cx))
    });
    cx.run_until_parked();
    timed(cx, handle, |_, _| {});

    let last = format!("Commit {}", HISTORY_COMMITS - 1);
    let mut frames = Vec::new();
    let mut at_end = false;
    while !at_end && frames.len() < SCROLL_FRAME_CAP {
        frames.push(timed(cx, handle, |window, cx| {
            wheel(window, SCROLL_STEP, cx)
        }));
        cx.update_window(handle.into(), |_, window, _| {
            at_end = texts(window)
                .iter()
                .any(|shown| shown.visible() && shown.text() == last);
        })
        .unwrap();
    }
    assert!(at_end);
    println!(
        "[history] 1,000 commits, 100 pushes: shown in {:.2} ms",
        shown.as_secs_f64() * 1000.
    );
    println!(
        "[history] {}",
        Stats(frames).line("1,000 commits, 100 pushes")
    );

    cx.update_window(handle.into(), |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
}

// E7, AC 13
// GIVEN fixture files 2 to 21, both sides of each, through one Highlights::default()
// WHEN the 20 files are colored as rust, the first one first
// THEN the first file is colored in at most 100 ms
fn typical_suite() {
    let fixture = rever_testkit::stress_fixture();
    let typical = &fixture[TYPICAL_FIRST..TYPICAL_FIRST + TYPICAL_FILES];
    let own = Highlights::default();
    let color = |file: &FixtureFile| {
        assert!(!own.highlight("rust", &file.old).is_empty());
        assert!(!own.highlight("rust", &file.new).is_empty());
    };

    let start = Instant::now();
    color(&typical[0]);
    let first = start.elapsed();
    for file in &typical[1..] {
        color(file);
    }
    let all = start.elapsed();

    println!(
        "[typical] first file colored: {:.1} ms",
        first.as_secs_f64() * 1000.
    );
    println!(
        "[typical] 20 files colored: {:.1} ms",
        all.as_secs_f64() * 1000.
    );
    assert!(first.as_secs_f64() * 1000. <= FIRST_FILE_MS);
}

#[gpui_kit::test]
#[ignore]
async fn bench_scroll_jump_toggle(cx: &mut TestAppContext) {
    typical_suite();
    cx.update(|cx| {
        gpui_kit::init(cx);
        rever::spike::bind_keys(cx);
    });
    review_suite(cx).await;
    viewed_suite(cx).await;
    drafts_suite(cx).await;
    threads_suite(cx).await;
    history_suite(cx).await;

    suite(cx, "highlights on, word diff on", true, true).await;
    suite(cx, "highlights off, word diff off", false, false).await;
}

struct PickerHost {
    picker: Entity<PickerState>,
    rows: PickerRows,
    _subscription: Subscription,
}

impl Render for PickerHost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(picker_popover(
            "bench-picker",
            Button::new("trigger").label("pick"),
            &self.picker,
            self.rows.clone(),
            cx,
        ))
    }
}

fn mr_rows() -> PickerRows {
    let sections = ["Review requested", "Mine", "Open"]
        .into_iter()
        .enumerate()
        .map(|(section, heading)| PickerSection {
            heading: Some(heading.into()),
            items: (section * PICKER_SECTION_ROWS..(section + 1) * PICKER_SECTION_ROWS)
                .map(|number| {
                    let author = if number % PICKER_AUTHOR_EVERY == 0 {
                        "Priya Raman"
                    } else {
                        "Dan Hale"
                    };
                    PickerItem {
                        label: format!("!{number} Change number {number}").into(),
                        detail: Some(author.into()),
                        current: false,
                    }
                })
                .collect(),
        })
        .collect();
    PickerRows {
        sections,
        note: None,
    }
}

// E14, step 2
// GIVEN picker_popover with 300 rows with details under three headings
// WHEN Down is pressed 100 times, then "priya" is typed letter by letter
// THEN the p99 frame takes at most 8.3 ms
// WHEN "a", which is in every row, is typed and deleted 20 times
// THEN the median frame takes at most 8.3 ms
#[gpui_kit::test]
#[ignore]
async fn bench_picker(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        rever_ui::init(METRICS, cx);
        apply_settings(&Settings::default(), cx);
    });
    let (handle, host): (_, Entity<PickerHost>) = cx
        .update(|cx| {
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        Default::default(),
                        size(px(WINDOW_WIDTH), px(WINDOW_HEIGHT)),
                    ))),
                    ..Default::default()
                },
                cx,
                |window, cx| {
                    cx.new(|cx| {
                        let picker = cx.new(|cx| PickerState::new(window, cx));
                        let _subscription = cx.observe(&picker, |_, _, cx| cx.notify());
                        PickerHost {
                            picker,
                            rows: mr_rows(),
                            _subscription,
                        }
                    })
                },
            )
        })
        .await
        .unwrap();
    let handle: WindowHandle<gpui_kit::component::Root> = handle.downcast().unwrap();
    let picker = cx.read_entity(&host, |host, _| host.picker.clone());
    cx.update_window(handle.into(), |_, window, cx| {
        picker.update(cx, |picker, cx| picker.set_open(true, window, cx));
    })
    .unwrap();
    cx.run_until_parked();
    timed(cx, handle, |_, _| {});
    cx.update_window(handle.into(), |_, window, _| {
        assert!(!window.find_all_by_role(Role::ListBoxOption).is_empty());
    })
    .unwrap();

    let mut frames = Vec::new();
    for _ in 0..PICKER_MOVES {
        frames.push(timed(cx, handle, |window, cx| window.press("down", cx)));
        cx.run_until_parked();
    }
    for letter in ["p", "r", "i", "y", "a"] {
        frames.push(timed(cx, handle, |window, cx| window.input(letter, cx)));
        cx.run_until_parked();
    }

    for _ in 0..5 {
        cx.update_window(handle.into(), |_, window, cx| window.press("backspace", cx))
            .unwrap();
        cx.run_until_parked();
    }
    let mut refilters = Vec::new();
    for _ in 0..PICKER_REFILTERS {
        refilters.push(timed(cx, handle, |window, cx| window.input("a", cx)));
        cx.run_until_parked();
        refilters.push(timed(cx, handle, |window, cx| {
            window.press("backspace", cx)
        }));
        cx.run_until_parked();
    }

    let frames = Stats(frames);
    let refilters = Stats(refilters);
    println!("[picker] {}", frames.line("down and filter, 300 rows"));
    println!("[picker] {}", refilters.line("a letter in every row"));
    assert!(frames.at(0.99) <= FRAME_FLOOR_MS);
    assert!(refilters.at(0.5) <= FRAME_FLOOR_MS);
}

#[cfg(unix)]
fn submit_text(window: &gpui_kit::Window, text: &str) -> Option<Bounds<Pixels>> {
    let below = window.try_find_by_label("Summary")?.bounds().bottom();
    texts(window)
        .iter()
        .find(|shown| shown.visible() && shown.text() == text && shown.bounds().top() > below)
        .map(|shown| shown.bounds())
}

#[cfg(unix)]
fn mouse_down(window: &mut gpui_kit::Window, at: Point<Pixels>, cx: &mut gpui_kit::App) {
    let event = MouseDownEvent {
        button: MouseButton::Left,
        position: at,
        modifiers: Modifiers::default(),
        click_count: 1,
        first_mouse: false,
    };
    window.dispatch_event(PlatformInput::MouseDown(event), cx);
}

#[cfg(unix)]
fn mouse_up(window: &mut gpui_kit::Window, at: Point<Pixels>, cx: &mut gpui_kit::App) {
    let event = MouseUpEvent {
        button: MouseButton::Left,
        position: at,
        modifiers: Modifiers::default(),
        click_count: 1,
    };
    window.dispatch_event(PlatformInput::MouseUp(event), cx);
}

// AC 53
// GIVEN !482 with 200 drafts
// WHEN the submit popover is opened and its list is scrolled to its end
// THEN the p99 frame of each takes less than 8 ms
#[cfg(unix)]
#[gpui_kit::test]
#[ignore]
async fn bench_submit_popover(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        rever_ui::init(METRICS, cx);
        apply_settings(&Settings::default(), cx);
        bind_keys(cx);
    });

    let dir = TempDir::new().unwrap();
    let origin = build_mr_origin(dir.path());
    let server = FakeGitLab::start(origin.answer("glpat-e17-bench"));
    let url = &server.url;
    origin.set_origin(&format!("{url}/acme/api.git"));
    own_git(&dir.path().join("bin"));
    fs::create_dir_all(dir.path().join("config")).unwrap();
    fs::write(
        dir.path().join("config/settings.toml"),
        format!("[[accounts]]\nurl = \"{url}\"\n"),
    )
    .unwrap();
    fs::create_dir_all(dir.path().join("state")).unwrap();
    fs::write(
        dir.path().join("state/tokens.json"),
        format!(r#"{{"{url}":"glpat-e17-bench"}}"#),
    )
    .unwrap();

    let core = Core::start(CoreConfig {
        config_dir: dir.path().join("config"),
        state_dir: dir.path().join("state"),
        search_path: Some(dir.path().join("bin").into()),
        home_dir: None,
        visual: None,
        editor: None,
        keyring: None,
        ssh: rever_core::SshConfig::default(),
    })
    .unwrap();
    core.send(UiMsg::OpenProject(Source::Local {
        path: origin.repo.clone(),
    }));
    let mut state = core.state();
    let project_id = state
        .wait_for(|s| s.reviews.values().any(|review| review.load == Load::Ready))
        .with_timeout(LOAD_TIMEOUT, &cx.executor())
        .await
        .unwrap()
        .unwrap()
        .active_project_id
        .unwrap();
    core.send(UiMsg::OpenMr(project_id, "!482".into()));
    let review_id = state
        .wait_for(|s| {
            active_review(s).is_some_and(|review| {
                matches!(review.target, Target::Mr { .. })
                    && review.load == Load::Ready
                    && review.stored == Stored::Loaded
                    && review.threads.load == Load::Ready
            })
        })
        .with_timeout(LOAD_TIMEOUT, &cx.executor())
        .await
        .unwrap()
        .map(|s| active_review(&s).unwrap().review_id)
        .unwrap();
    for number in 0..SUBMIT_DRAFTS {
        let draft = DraftInput {
            draft_id: None,
            anchor: Anchor::General,
            quote: "".into(),
            body: format!("Why? {number}").into(),
            at: None,
        };
        core.send(UiMsg::SaveDraft(review_id, draft));
    }
    state
        .wait_for(|s| active_review(s).is_some_and(|review| review.drafts.len() == SUBMIT_DRAFTS))
        .with_timeout(LOAD_TIMEOUT, &cx.executor())
        .await
        .unwrap()
        .unwrap();

    let (handle, _workspace) = cx
        .update(|cx| {
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    Default::default(),
                    size(px(WINDOW_WIDTH), px(WINDOW_HEIGHT)),
                ))),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| Workspace::new(core, window, cx))
            })
        })
        .await
        .unwrap();
    let handle: WindowHandle<gpui_kit::component::Root> = handle.downcast().unwrap();
    cx.run_until_parked();
    timed(cx, handle, |_, _| {});
    let mut button = Point::default();
    cx.update_window(handle.into(), |_, window, _| {
        button = window.find("submit-review").bounds().center();
    })
    .unwrap();

    let mut opens = Vec::new();
    for _ in 0..SUBMIT_OPENS {
        opens.push(timed(cx, handle, |window, cx| {
            mouse_down(window, button, cx)
        }));
        cx.run_until_parked();
        cx.update_window(handle.into(), |_, window, cx| {
            mouse_up(window, button, cx);
            window.render_frame(cx);
            assert!(window.try_find_by_label("Summary").is_some());
            window.press("escape", cx);
            assert!(window.try_find_by_label("Summary").is_none());
        })
        .unwrap();
        cx.run_until_parked();
    }

    timed(cx, handle, |window, cx| mouse_down(window, button, cx));
    cx.run_until_parked();
    timed(cx, handle, |window, cx| mouse_up(window, button, cx));
    let mut row = Point::default();
    cx.update_window(handle.into(), |_, window, _| {
        row = submit_text(window, "Why? 0")
            .expect("the first row")
            .center();
    })
    .unwrap();
    let last = format!("Why? {}", SUBMIT_DRAFTS - 1);
    let mut scroll = Vec::new();
    let mut at_end = false;
    while !at_end && scroll.len() < SCROLL_FRAME_CAP {
        scroll.push(timed(cx, handle, |window, cx| {
            wheel_at(window, row, SUBMIT_SCROLL_STEP, cx)
        }));
        cx.update_window(handle.into(), |_, window, _| {
            at_end = submit_text(window, &last).is_some();
        })
        .unwrap();
    }
    assert!(at_end);

    let opens = Stats(opens);
    let scroll = Stats(scroll);
    println!("[submit] {}", opens.line("open with 200 drafts"));
    println!("[submit] {}", scroll.line("scroll 200 drafts"));
    assert!(opens.at(0.99) < SUBMIT_FRAME_MS);
    assert!(scroll.at(0.99) < SUBMIT_FRAME_MS);

    cx.update_window(handle.into(), |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();
}
