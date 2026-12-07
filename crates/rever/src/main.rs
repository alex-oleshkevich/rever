use std::{process::ExitCode, sync::Arc};

use anyhow::Result;
use gpui_kit::{
    AppContext, Context, IntoElement, Render, Styled, Subscription, TaskExt, Window, WindowOptions,
    component::ActiveTheme, div,
};
use rever::logs;
use rever_core::{Core, CoreConfig, Settings, StartError, UiMsg};
use tracing::{error, info};

struct Main {
    core: Core,
    _activation: Subscription,
}

impl Main {
    fn new(core: Core, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut state = core.state();
        cx.spawn(async move |_, _| {
            let mut applied: Option<Arc<Settings>> = None;
            loop {
                let settings = state.borrow().settings.clone();
                if applied
                    .as_ref()
                    .is_none_or(|old| !Arc::ptr_eq(old, &settings))
                {
                    info!(
                        theme = ?settings.theme,
                        ui_font_size = settings.ui_font_size,
                        code_font_size = settings.code_font_size,
                        "settings applied"
                    );
                    applied = Some(settings);
                }
                if state.changed().await.is_err() {
                    break;
                }
            }
        })
        .detach();
        let _activation = cx.observe_window_activation(window, |this, window, _| {
            if window.is_window_active() {
                this.core.send(UiMsg::ReloadSettings);
            }
        });
        Self { core, _activation }
    }
}

impl Render for Main {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().bg(cx.theme().background)
    }
}

impl Drop for Main {
    fn drop(&mut self) {
        self.core.shutdown();
    }
}

fn main() -> Result<ExitCode> {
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

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            gpui_kit::open_window(WindowOptions::default(), cx, move |window, cx| {
                cx.new(|cx| Main::new(core, window, cx))
            })
            .detach_and_log_err(cx);
        });

    info!("rever exited");
    Ok(ExitCode::SUCCESS)
}
