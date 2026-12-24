#![cfg(target_os = "linux")]

use std::fs;
use std::time::Duration;

use rever_core::Highlights;

const LIMIT: Duration = Duration::from_secs(5);
const KOTLIN_BYTES: usize = 6 * 1024;
const OTHER_BYTES: usize = 24 * 1024;
const PEAK_KIB: u64 = 400 * 1024;

fn peak_kib() -> u64 {
    let status = fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|line| line.starts_with("VmHWM:"));
    let digits = line.unwrap().split_whitespace().nth(1);
    digits.unwrap().parse().unwrap()
}

// Text made to branch the parser without end takes little memory.
// GIVEN short texts that end while tree-sitter follows many readings of them at once
// WHEN each is highlighted
// THEN the test's process never held more than 400 MB
// This is the only test in the file: the peak belongs to the whole process.
#[test]
fn text_with_many_readings_takes_little_memory() {
    let texts = [
        ("kotlin", ";+\"\"<(", KOTLIN_BYTES),
        ("java", " constructor=[&", OTHER_BYTES),
        ("tsx", "(&def ", OTHER_BYTES),
        ("typescript", "(&def ", OTHER_BYTES),
        ("javascript", "(|\"\"", OTHER_BYTES),
        ("bash", "-|", OTHER_BYTES),
        ("cpp", ";-", OTHER_BYTES),
    ];

    for (language, piece, bytes) in texts {
        let text = piece.repeat(bytes / piece.len());
        Highlights::new(LIMIT).highlight(language, &text);
        let peak = peak_kib();
        assert!(peak < PEAK_KIB, "{language}: {} MB", peak / 1024);
    }
}
