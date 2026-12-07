use std::time::Instant;

use anyhow::Result;
use gpui_kit::{AppContext, TaskExt, WindowOptions};
use rever::spike::{self, SpikeView};

fn main() -> Result<()> {
    let launched = Instant::now();
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            spike::bind_keys(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
                cx.new(|cx| {
                    SpikeView::new(
                        || {
                            rever_testkit::stress_fixture()
                                .into_iter()
                                .map(|file| file.patch)
                                .collect()
                        },
                        launched,
                        true,
                        true,
                        window,
                        cx,
                    )
                })
            })
            .detach_and_log_err(cx);
        });
    Ok(())
}
