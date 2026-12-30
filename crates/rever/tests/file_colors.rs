use std::{
    io,
    sync::{Arc, Mutex},
};

use gpui_kit::test::{TestQueryExt, TestWindowExt};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Bounds, Entity, Role, TestAppContext, WindowBounds,
    WindowOptions, px, size,
};
use rever::file_view::FileView;
use rever::workspace::apply_settings;
use rever_core::{FileLoad, FileText, Highlights, JobId, OpenFile, ReviewId, Settings, Theme};
use rever_ui::Metrics;
use tracing::Level;

const METRICS: Metrics = Metrics {
    title_bar: px(34.),
    status_bar: px(30.),
    panel_head: px(32.),
    control: px(28.),
    window_control_width: px(46.),
    window_min: size(px(800.), px(500.)),
    window_initial: size(px(1280.), px(800.)),
};
const WIDE: f32 = 1400.;
const HEIGHT: f32 = 900.;

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl Log {
    fn count(&self, flags: &[&str]) -> usize {
        let text = String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned();
        text.lines()
            .filter(|line| {
                line.contains("highlighted") && flags.iter().all(|flag| line.contains(flag))
            })
            .count()
    }

    fn clear(&self) {
        self.0.lock().unwrap().clear();
    }
}

impl io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn open_file(path: &str, text: &str) -> OpenFile {
    OpenFile {
        path: path.into(),
        load: FileLoad::Ready(FileText::Text(text.into())),
    }
}

fn settle(cx: &mut TestAppContext, window: AnyWindowHandle) {
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| window.render_frame(cx))
        .unwrap();
}

fn show(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    view: &Entity<FileView>,
    review: u64,
    file: &OpenFile,
) {
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |view, cx| view.show(ReviewId(review), file, window, cx))
    })
    .unwrap();
}

fn editor_values(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<String> {
    cx.update_window(window, |_, window, _| {
        window
            .find_all_by_role(Role::MultilineTextInput)
            .iter()
            .filter_map(|text| text.value().map(str::to_string))
            .collect()
    })
    .unwrap()
}

// rever-fnn, AC 3 to 5
// GIVEN a FileView in a window and a DEBUG log subscriber without ANSI as this thread's default
// AND one text colored twice through a Highlights of its own, then the log emptied
// WHEN src/a.rs with fn main() {} is shown as review 1
// THEN the editor has fn main() {} before the frame runs
// AND no highlighted line is logged
// WHEN the frames run
// THEN one line is cached=false with language="rust", none cached=true
// WHEN the same file is shown again
// THEN still one cached=false and no cached=true
// WHEN the dark theme with ui_font_size 16 is applied
// THEN still one and none
// WHEN the light theme with ui_font_size 16 is applied
// THEN still one and none
// WHEN the same text is shown as a new Arc
// THEN still one and none
// WHEN the file is loading, then has the same text as a new Arc
// THEN one cached=true is added
// WHEN review 2 shows the same text
// THEN one cached=false is added
// WHEN notes with fn main() {} is shown
// THEN no line is added
#[gpui_kit::test]
async fn a_file_view_is_colored_once(cx: &mut TestAppContext) {
    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(move || writer.clone())
        .with_ansi(false)
        .with_max_level(Level::DEBUG)
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let own = Highlights::default();
    own.highlight("rust", "fn main() {}");
    own.highlight("rust", "fn main() {}");
    tracing::callsite::rebuild_interest_cache();
    log.clear();

    let dark = Settings {
        theme: Theme::Dark,
        ..Settings::default()
    };
    cx.update(|cx| {
        gpui_kit::init(cx);
        rever_ui::init(METRICS, cx);
        apply_settings(&dark, cx);
    });
    let (window, view) = cx
        .update(|cx| {
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    Default::default(),
                    size(px(WIDE), px(HEIGHT)),
                ))),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| FileView::new(window, cx))
            })
        })
        .await
        .unwrap();

    let counts = || (log.count(&["cached=false"]), log.count(&["cached=true"]));
    let src = open_file("src/a.rs", "fn main() {}");
    show(cx, window, &view, 1, &src);
    cx.update_window(window, |_, window, cx| window.render_frame(cx))
        .unwrap();
    assert_eq!(editor_values(cx, window), vec!["fn main() {}"]);
    assert_eq!(counts(), (0, 0));

    settle(cx, window);
    assert_eq!(counts(), (1, 0));
    assert_eq!(log.count(&["language=\"rust\"", "cached=false"]), 1);

    show(cx, window, &view, 1, &src);
    settle(cx, window);
    assert_eq!(counts(), (1, 0));

    let dark_large = Settings {
        theme: Theme::Dark,
        ui_font_size: 16,
        ..Settings::default()
    };
    cx.update(|cx| apply_settings(&dark_large, cx));
    settle(cx, window);
    settle(cx, window);
    assert_eq!(counts(), (1, 0));

    let light_large = Settings {
        theme: Theme::Light,
        ui_font_size: 16,
        ..Settings::default()
    };
    cx.update(|cx| apply_settings(&light_large, cx));
    settle(cx, window);
    settle(cx, window);
    assert_eq!(counts(), (1, 0));

    let again = open_file("src/a.rs", "fn main() {}");
    show(cx, window, &view, 1, &again);
    settle(cx, window);
    assert_eq!(counts(), (1, 0));

    let loading = OpenFile {
        path: "src/a.rs".into(),
        load: FileLoad::Loading { job_id: JobId(1) },
    };
    show(cx, window, &view, 1, &loading);
    show(cx, window, &view, 1, &again);
    settle(cx, window);
    assert_eq!(counts(), (1, 1));

    show(cx, window, &view, 2, &open_file("src/a.rs", "fn main() {}"));
    settle(cx, window);
    assert_eq!(counts(), (2, 1));

    show(cx, window, &view, 2, &open_file("notes", "fn main() {}"));
    settle(cx, window);
    assert_eq!(counts(), (2, 1));
    assert_eq!(log.count(&[]), 3);
}
