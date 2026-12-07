use std::{
    fs,
    io::{self, ErrorKind, Write},
    path::Path,
};

use rever_model::Layout;
use tempfile::NamedTempFile;
use tracing::{info, warn};

pub fn replace(target: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = target.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let mut file = NamedTempFile::new_in(parent)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(target).map_err(|error| error.error)?;
    Ok(())
}

pub fn load_layout(path: &Path) -> Layout {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            warn!(error = %error, "layout read failed");
            Layout::default()
        }),
        Err(error) => {
            if error.kind() != ErrorKind::NotFound {
                warn!(error = %error, "layout read failed");
            }
            Layout::default()
        }
    }
}

pub fn save_layout(path: &Path, layout: Layout) {
    let result = serde_json::to_vec(&layout)
        .map_err(io::Error::other)
        .and_then(|bytes| replace(path, &bytes));
    match result {
        Ok(()) => info!(path = ?path, "layout written"),
        Err(error) => warn!(error = %error, "layout write failed"),
    }
}
