use std::borrow::Cow;
use std::process::ExitCode;

use anyhow::Result;
use gpui_kit::assets::{Assets, icon_assets};
use gpui_kit::{App, AppContext, AssetSource, Menu, MenuItem, SharedString, TaskExt, px, size};
use mimalloc::MiMalloc;
use rever::{
    logs,
    settings::OpenSettings,
    targets,
    workspace::{
        OpenCommandPalette, OpenFolder, Quit, ShowKeyboardShortcuts, Workspace, apply_settings,
        bind_keys, bounds_from_layout, set_system_appearance,
    },
};
use rever_core::{Core, CoreConfig, StartError, UiMsg};
use rever_ui::Metrics;
use tracing::{error, info};

const METRICS: Metrics = Metrics {
    title_bar: px(34.),
    status_bar: px(30.),
    panel_head: px(32.),
    control: px(28.),
    window_control_width: px(46.),
    window_min: size(px(800.), px(500.)),
    window_initial: size(px(1280.), px(800.)),
};

// the kit's default icon set lacks these
icon_assets!(ExtraIcons, [GitBranch]);

struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match ExtraIcons.load(path)? {
            Some(bytes) => Ok(Some(bytes)),
            None => Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = Assets.list(path)?;
        paths.extend(ExtraIcons.list(path)?);
        Ok(paths)
    }
}

fn set_app_menu(cx: &mut App) {
    cx.set_menus([Menu {
        name: "rever".into(),
        items: vec![
            MenuItem::action("Open folder…", OpenFolder),
            MenuItem::separator(),
            MenuItem::action("Command palette", OpenCommandPalette),
            MenuItem::action("Settings", OpenSettings),
            MenuItem::action("Keyboard shortcuts", ShowKeyboardShortcuts),
            MenuItem::separator(),
            MenuItem::action("Quit", Quit),
        ],
        disabled: false,
    }]);
}

// glibc kept each reload's freed blocks in per-thread arenas: peak RSS grew 508 MB to 1.6 GB over four reloads
#[global_allocator]
static GLOBAL: MiMalloc = MiMalloc;

fn main() -> Result<ExitCode> {
    let argument = std::env::args_os().nth(1);
    if let Some((code, text)) = targets::option_answer(argument.as_deref()) {
        if code == 0 {
            println!("{text}");
        } else {
            eprintln!("{text}");
        }
        return Ok(ExitCode::from(code));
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

    let source = targets::start_source(argument, &core.state().borrow());
    if let Some(source) = source {
        core.send(UiMsg::OpenProject(source));
    }

    gpui_kit::application()
        .with_assets(AppAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            rever_ui::init(METRICS, cx);
            bind_keys(cx);
            // elsewhere the window knows at once, and the stored value could be older
            if cfg!(target_os = "linux")
                && let Some(appearance) = core.state().borrow().layout.appearance
            {
                set_system_appearance(appearance, cx);
            }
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
                let workspace = cx.new(|cx| Workspace::new(core, window, cx));
                // after `Workspace::new`, which binds the user's keymap: the menu shows its keys
                if cfg!(target_os = "macos") {
                    set_app_menu(cx);
                }
                workspace
            })
            .detach_and_log_err(cx);
        });

    info!("rever exited");
    Ok(ExitCode::SUCCESS)
}
