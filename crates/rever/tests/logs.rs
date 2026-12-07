#![allow(clippy::disallowed_methods)]

use std::{fs, thread};

use rever::logs;
use tempfile::TempDir;
use tracing::info;

// GIVEN an empty logs dir
// WHEN an info line is logged
// AND a spawned thread panics and is joined
// AND the log guard is dropped
// THEN the dir holds exactly one file named rever.<date>.log
// AND the file contains "probe line", "panicked" and "backtrace"
#[test]
fn logs_go_to_a_daily_file_with_panics() {
    let dir = TempDir::new().unwrap();
    let guard = logs::init(dir.path()).unwrap();

    info!("probe line");
    thread::spawn(|| panic!("probe panic")).join().ok();
    drop(guard);

    let files: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(files.len(), 1);
    let name = files[0].file_name().unwrap().to_string_lossy().into_owned();
    let parts: Vec<&str> = name.split('.').collect();
    assert!(matches!(parts.as_slice(), ["rever", date, "log"] if date.len() == 10));

    let text = fs::read_to_string(&files[0]).unwrap();
    assert!(text.contains("probe line"));
    assert!(text.contains("panicked"));
    assert!(text.contains("backtrace"));
    assert!(text.contains("probe panic"));
    assert!(text.contains("logs_go_to_a_daily_file_with_panics"));
}
