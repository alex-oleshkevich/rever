use std::{backtrace::Backtrace, path::Path};

use anyhow::{Result, anyhow};
use tracing::{Level, error};
use tracing_appender::{
    non_blocking::WorkerGuard,
    rolling::{RollingFileAppender, Rotation},
};

const LOG_FILES_KEPT: usize = 7;

pub fn init(dir: &Path) -> Result<WorkerGuard> {
    let appender = RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix("rever")
        .filename_suffix("log")
        .max_log_files(LOG_FILES_KEPT)
        .build(dir)?;
    let (writer, guard) = tracing_appender::non_blocking(appender);
    tracing_subscriber::fmt()
        .with_writer(writer)
        .with_ansi(false)
        .with_max_level(Level::INFO)
        .try_init()
        .map_err(|error| anyhow!(error))?;

    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        error!(panic = %info, backtrace = %Backtrace::force_capture(), "panicked");
        previous(info);
    }));
    Ok(guard)
}
