use std::fs::{self, OpenOptions};
use std::io::Write;

use super::rotate::{rotate_dir, rotate_if_over};

#[test]
fn a_small_file_is_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("kanbot.log");
    fs::write(&log, "short\n").unwrap();
    assert!(!rotate_if_over(&log, 100).unwrap());
    assert_eq!(fs::read_to_string(&log).unwrap(), "short\n");
    assert!(!dir.path().join("kanbot.log.1").exists());
}

#[test]
fn a_big_file_is_copied_to_dot_one_and_emptied() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("review.log");
    let old = dir.path().join("review.log.1");
    fs::write(&old, "older run\n").unwrap();
    fs::write(&log, "x".repeat(150)).unwrap();
    assert!(rotate_if_over(&log, 100).unwrap());
    assert_eq!(fs::read_to_string(&old).unwrap(), "x".repeat(150));
    assert_eq!(fs::metadata(&log).unwrap().len(), 0);
}

#[test]
fn a_writer_that_appends_keeps_writing_from_the_start() {
    // launchd, systemd (`append:`) and detached review jobs hold the file open in append
    // mode: after the copy and truncation their next line starts the new file.
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("kanbot.log");
    let mut writer = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log)
        .unwrap();
    writer.write_all("y".repeat(200).as_bytes()).unwrap();
    assert!(rotate_if_over(&log, 100).unwrap());
    writer.write_all(b"after\n").unwrap();
    assert_eq!(fs::read_to_string(&log).unwrap(), "after\n");
}

#[test]
fn a_missing_file_is_not_an_error() {
    let dir = tempfile::tempdir().unwrap();
    assert!(!rotate_if_over(&dir.path().join("none.log"), 1).unwrap());
}

#[test]
fn the_dir_pass_rotates_only_big_dot_log_files() {
    let dir = tempfile::tempdir().unwrap();
    let p = |n: &str| dir.path().join(n);
    fs::write(p("kanbot.log"), "k".repeat(50)).unwrap();
    fs::write(p("review.log"), "r".repeat(5)).unwrap();
    fs::write(p("kanbot.log.1"), "o".repeat(50)).unwrap();
    fs::write(p("notes.txt"), "n".repeat(50)).unwrap();
    let rotated = rotate_dir(dir.path(), 10);
    assert_eq!(rotated, vec![p("kanbot.log")]);
    assert_eq!(fs::metadata(p("kanbot.log")).unwrap().len(), 0);
    assert_eq!(
        fs::read_to_string(p("kanbot.log.1")).unwrap(),
        "k".repeat(50)
    );
    assert_eq!(fs::metadata(p("notes.txt")).unwrap().len(), 50);
    assert_eq!(fs::metadata(p("review.log")).unwrap().len(), 5);
}

#[test]
fn a_missing_dir_rotates_nothing() {
    let dir = tempfile::tempdir().unwrap();
    assert!(rotate_dir(&dir.path().join("absent"), 10).is_empty());
}
