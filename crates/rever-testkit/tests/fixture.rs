use rever_testkit::{
    BIG_FILE_INDEX, BIG_FILE_LINES, FILE_COUNT, LONG_LINE_CHARS, LONG_LINE_FILE_INDEX,
    stress_fixture,
};

#[test]
fn fixture_has_the_stress_shape() {
    let files = stress_fixture();
    assert_eq!(files.len(), FILE_COUNT);
    assert_eq!(files[BIG_FILE_INDEX].old.lines().count(), BIG_FILE_LINES);
    assert!(
        files[LONG_LINE_FILE_INDEX]
            .old
            .lines()
            .any(|line| line.len() >= LONG_LINE_CHARS)
    );
    let changed: usize = files.iter().map(|file| file.changed_lines).sum();
    assert!((90_000..=110_000).contains(&changed), "{changed}");
}

#[test]
fn fixture_is_deterministic() {
    assert_eq!(
        stress_fixture()[17].patch,
        rever_testkit::stress_file(17).patch
    );
}
