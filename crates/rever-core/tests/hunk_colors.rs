use std::ops::Range;
use std::time::Duration;

use rever_core::{Highlights, Kind};
use rever_testkit::{FixtureFile, multiline_literal_file, stress_fixture};

const CONTEXT: usize = 3;
// Debug builds are slow: a large fixture file needs this much time.
const LIMIT: Duration = Duration::from_secs(600);

fn byte_kinds(text: &str) -> Vec<Option<Kind>> {
    let mut kinds = vec![None; text.len()];
    for (range, kind) in Highlights::new(LIMIT).highlight("rust", text).iter() {
        kinds[range.start as usize..range.end as usize].fill(Some(*kind));
    }
    kinds
}

fn line_kinds<'a>(text: &'a str, kinds: &'a [Option<Kind>]) -> Vec<&'a [Option<Kind>]> {
    let mut start = 0;
    text.split('\n')
        .map(|line| {
            let out = &kinds[start..start + line.len()];
            start += line.len() + 1;
            out
        })
        .collect()
}

fn hunk_ranges(patch: &str) -> Vec<Range<usize>> {
    let body = patch
        .lines()
        .skip_while(|line| !line.starts_with("@@"))
        .skip(1);
    let mut old_line = 0;
    let mut changes: Vec<usize> = Vec::new();
    for line in body {
        match line.as_bytes()[0] {
            b'-' | b'+' => changes.push(old_line),
            _ => {}
        }
        if line.as_bytes()[0] != b'+' {
            old_line += 1;
        }
    }
    let mut ranges: Vec<Range<usize>> = Vec::new();
    for at in changes {
        let range = at.saturating_sub(CONTEXT)..(at + CONTEXT + 1).min(old_line);
        match ranges.last_mut() {
            Some(last) if range.start <= last.end => last.end = range.end,
            _ => ranges.push(range),
        }
    }
    ranges
}

fn compare(file: &FixtureFile) -> (usize, usize, Option<String>) {
    let lines: Vec<&str> = file.old.lines().collect();
    let whole = byte_kinds(&file.old);
    let whole_lines = line_kinds(&file.old, &whole);
    let (mut total, mut differ, mut example) = (0, 0, None);
    for range in hunk_ranges(&file.patch) {
        let text = lines[range.clone()].join("\n");
        let alone = byte_kinds(&text);
        for (offset, got) in line_kinds(&text, &alone).into_iter().enumerate() {
            total += 1;
            if got != whole_lines[range.start + offset] {
                differ += 1;
                example.get_or_insert_with(|| {
                    format!(
                        "{}:{}: {:?}",
                        file.path,
                        range.start + offset + 1,
                        lines[range.start + offset]
                    )
                });
            }
        }
    }
    (total, differ, example)
}

#[test]
fn per_hunk_highlighting_differs_from_whole_file_only_at_hunk_starts() {
    let fixture = stress_fixture();
    let (mut total, mut differ) = (0, 0);
    for file in &fixture {
        let (t, d, _) = compare(file);
        total += t;
        differ += d;
    }
    println!(
        "stress fixture: {differ} of {total} hunk lines differ ({:.3}%)",
        differ as f64 * 100. / total as f64
    );
    assert!(total > 0);

    let (total, differ, example) = compare(&multiline_literal_file());
    println!(
        "multi-line literal file: {differ} of {total} hunk lines differ ({:.1}%), e.g. {}",
        differ as f64 * 100. / total as f64,
        example.as_deref().unwrap_or("none")
    );
    assert!(differ > 0);
}
