use std::process::ExitCode;

use anyhow::Result;
use gpui_kit::{AppContext, TaskExt, px, size};
use rever::{
    logs, targets,
    workspace::{Workspace, apply_settings, bind_keys, bounds_from_layout},
};
use rever_core::{Core, CoreConfig, Source, StartError, UiMsg};
use rever_ui::Metrics;
use tracing::{error, info};

#[cfg(all(target_os = "linux", target_env = "gnu"))]
const M_ARENA_MAX: i32 = -8;

const METRICS: Metrics = Metrics {
    title_bar: px(38.),
    status_bar: px(28.),
    panel_head: px(36.),
    control: px(26.),
    window_control_width: px(44.),
    window_min: size(px(800.), px(500.)),
    window_initial: size(px(1280.), px(800.)),
};

#[cfg(all(target_os = "linux", target_env = "gnu"))]
unsafe extern "C" {
    fn mallopt(param: i32, value: i32) -> i32;
}

fn main() -> Result<ExitCode> {
    // glibc's per-thread arenas keep each reload's freed blocks: peak RSS grew 508 MB to 1.6 GB over four reloads
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        mallopt(M_ARENA_MAX, 1);
    }

    let config = CoreConfig::from_platform()?;
    let _logs = logs::init(&config.state_dir)?;
    info!(
        version = env!("CARGO_PKG_VERSION"),
        os = std::env::consts::OS,
        "rever started"
    );

    let core = match Core::start(config) {
        Ok(core) => core,
        Err(error @ StartError::AlreadyRunning(_)) => {
            error!(error = %error, "start refused");
            eprintln!("rever: {error}");
            return Ok(ExitCode::FAILURE);
        }
        Err(error) => {
            error!(error = %error, "start failed");
            return Err(error.into());
        }
    };

    if let Some(path) = targets::folder_argument(std::env::args_os().nth(1)) {
        core.send(UiMsg::OpenProject(Source::Local { path }));
    }

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            rever_ui::init(METRICS, cx);
            bind_keys(cx);
            let settings = core.state().borrow().settings.clone();
            apply_settings(&settings, cx);
            let mut options = rever_ui::window_options("rever", "rever", cx);
            if let Some(saved) = core.state().borrow().layout.window {
                options.window_bounds =
                    Some(rever_ui::restored_bounds(bounds_from_layout(saved), cx));
            }
            gpui_kit::open_window(options, cx, move |window, cx| {
                let main_window_id = window.window_handle().window_id();
                cx.on_window_closed(move |cx, window_id| {
                    if window_id == main_window_id {
                        cx.quit();
                    }
                })
                .detach();
                cx.new(|cx| Workspace::new(core, window, cx))
            })
            .detach_and_log_err(cx);
        });

    info!("rever exited");
    Ok(ExitCode::SUCCESS)
}
