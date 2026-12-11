use std::fs;
use std::path::Path;

use serde_json::json;

use super::*;

const WT: &str = "/work/trees/Repo/kb-t-1-fix.it";

fn write_session(claude: &Path, name: &str, lines: &[serde_json::Value]) {
    let dir = transcript_dir(claude, WT);
    fs::create_dir_all(&dir).unwrap();
    let body: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
    fs::write(dir.join(name), body.join("\n") + "\n").unwrap();
}

fn said(at: &str, text: &str) -> serde_json::Value {
    json!({"type": "assistant", "timestamp": at,
           "message": {"content": [{"type": "text", "text": text}]}})
}

#[test]
fn the_folder_name_replaces_every_non_alphanumeric_char() {
    assert_eq!(folder_name(WT), "-work-trees-Repo-kb-t-1-fix-it");
    assert_eq!(folder_name("/a/.b_c"), "-a--b-c");
}

#[test]
fn no_transcript_folder_is_an_empty_log() {
    let tmp = tempfile::tempdir().unwrap();
    let log = read(tmp.path(), WT, "2026-12-09T00:00:00+00:00", 10).unwrap();
    assert_eq!(log, Log::default());
}

#[test]
fn sessions_are_merged_by_time_from_the_start_onwards() {
    let tmp = tempfile::tempdir().unwrap();
    let c = tmp.path();
    write_session(
        c,
        "bbbbbbbb-2222.jsonl",
        &[
            said("2026-12-09T10:05:00Z", "resumed"),
            json!({"type": "mode"}),
        ],
    );
    write_session(
        c,
        "aaaaaaaa-1111.jsonl",
        &[
            said("2026-12-09T09:00:00Z", "an older worker"),
            said("2026-12-09T10:00:00Z", "first"),
            said("2026-12-09T10:10:00Z", "last"),
        ],
    );
    fs::write(transcript_dir(c, WT).join("notes.txt"), "ignored").unwrap();
    fs::create_dir_all(transcript_dir(c, WT).join("aaaaaaaa-1111")).unwrap();

    let log = read(c, WT, "2026-12-09T10:00:00+00:00", 10).unwrap();
    let texts: Vec<&str> = log.entries.iter().map(|e| e.text.as_str()).collect();
    assert_eq!(texts, ["first", "resumed", "last"]);
    assert_eq!(log.sessions, ["aaaaaaaa", "bbbbbbbb"]);
    assert_eq!(log.total, 3);
    assert_eq!(log.entries[1].session, "bbbbbbbb");
}

#[test]
fn only_the_newest_entries_are_kept_up_to_the_limit() {
    let tmp = tempfile::tempdir().unwrap();
    let lines: Vec<_> = (0..5)
        .map(|i| said(&format!("2026-12-09T10:00:0{i}Z"), &format!("m{i}")))
        .collect();
    write_session(tmp.path(), "aaaaaaaa.jsonl", &lines);
    let log = read(tmp.path(), WT, "2026-12-09T00:00:00+00:00", 2).unwrap();
    let texts: Vec<&str> = log.entries.iter().map(|e| e.text.as_str()).collect();
    assert_eq!(texts, ["m3", "m4"]);
    assert_eq!(log.total, 5);
}

#[test]
fn a_session_with_nothing_since_the_start_is_not_listed() {
    let tmp = tempfile::tempdir().unwrap();
    write_session(
        tmp.path(),
        "cccccccc.jsonl",
        &[said("2026-12-09T08:00:00Z", "old")],
    );
    write_session(
        tmp.path(),
        "dddddddd.jsonl",
        &[said("2026-12-09T11:00:00Z", "new")],
    );
    let log = read(tmp.path(), WT, "2026-12-09T10:00:00+00:00", 10).unwrap();
    assert_eq!(log.sessions, ["dddddddd"]);
}

#[test]
fn a_line_that_is_not_utf8_does_not_hide_the_others() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = transcript_dir(tmp.path(), WT);
    fs::create_dir_all(&dir).unwrap();
    let mut body = said("2026-12-09T10:00:00Z", "before")
        .to_string()
        .into_bytes();
    body.extend_from_slice(b"\n\xff\xfe broken\n");
    body.extend_from_slice(said("2026-12-09T10:00:01Z", "after").to_string().as_bytes());
    fs::write(dir.join("eeeeeeee.jsonl"), body).unwrap();
    let log = read(tmp.path(), WT, "2026-12-09T00:00:00+00:00", 10).unwrap();
    assert_eq!(log.total, 2);
}

#[test]
fn the_claude_dir_is_claude_config_dir_else_dot_claude_in_home() {
    let home = Path::new("/h");
    let env = |v: Option<&'static str>| {
        move |k: &str| {
            (k == "CLAUDE_CONFIG_DIR")
                .then_some(v)
                .flatten()
                .map(String::from)
        }
    };
    assert_eq!(
        claude_dir(env(Some("/cfg/claude")), Some(home)),
        Some(Path::new("/cfg/claude").to_path_buf())
    );
    assert_eq!(
        claude_dir(env(Some("~/alt")), Some(home)),
        Some(home.join("alt"))
    );
    assert_eq!(
        claude_dir(env(None), Some(home)),
        Some(home.join(".claude"))
    );
    assert_eq!(claude_dir(env(None), None), None);
}

const SINCE: &str = "2026-12-09T00:00:00+00:00";

fn texts(log: &Log) -> Vec<&str> {
    log.entries.iter().map(|e| e.text.as_str()).collect()
}

/// `n` messages a second apart from 10:00:00, each padded to about `pad` bytes.
fn messages(n: usize, pad: usize) -> Vec<serde_json::Value> {
    (0..n)
        .map(|i| {
            let at = format!(
                "2026-12-09T{:02}:{:02}:{:02}Z",
                10 + i / 3600,
                i / 60 % 60,
                i % 60
            );
            let mut m = said(&at, &format!("m{i}"));
            m["pad"] = json!("x".repeat(pad));
            m
        })
        .collect()
}

fn listed(claude: &Path, names: &[&str]) -> Vec<Listed> {
    names
        .iter()
        .map(|n| Listed {
            path: transcript_dir(claude, WT).join(n),
            modified: None,
        })
        .collect()
}

const SMALL: Caps = Caps {
    chunk: 4096,
    max_line: 64 * 1024,
    count_bytes: 64 * 1024,
    max_bytes: 1024 * 1024,
};

#[test]
fn a_long_session_is_read_only_from_its_end() {
    let tmp = tempfile::tempdir().unwrap();
    // About 8 MiB: 8000 lines of 1 KiB.
    write_session(tmp.path(), "aaaaaaaa.jsonl", &messages(8000, 1000));
    let files = listed(tmp.path(), &["aaaaaaaa.jsonl"]);
    let log = read_files(&files, SINCE, 10, SMALL).unwrap();
    let want: Vec<String> = (7990..8000).map(|i| format!("m{i}")).collect();
    assert_eq!(texts(&log), want);
    assert!(log.partial);
    assert!(
        log.bytes_read <= SMALL.count_bytes + SMALL.chunk as u64,
        "{}",
        log.bytes_read
    );
    assert!(log.total >= 10 && log.total < 8000);
    assert_eq!(log.sessions, ["aaaaaaaa"]);
}

#[test]
fn the_default_caps_read_a_bounded_tail_of_a_large_session() {
    let tmp = tempfile::tempdir().unwrap();
    // About 12 MiB, three times the counted part.
    write_session(tmp.path(), "aaaaaaaa.jsonl", &messages(6000, 2000));
    let log = read(tmp.path(), WT, SINCE, 200).unwrap();
    assert_eq!(log.entries.len(), 200);
    assert_eq!(log.entries[199].text, "m5999");
    assert!(log.partial);
    let cap = Caps::DEFAULT;
    assert!(
        log.bytes_read <= cap.count_bytes + cap.chunk as u64,
        "{}",
        log.bytes_read
    );
}

#[test]
fn reading_stops_at_the_byte_cap_even_without_entries() {
    let tmp = tempfile::tempdir().unwrap();
    let mut lines = messages(3, 10);
    lines.extend((0..3000).map(|_| json!({"type": "progress", "pad": "y".repeat(1000)})));
    write_session(tmp.path(), "aaaaaaaa.jsonl", &lines);
    let files = listed(tmp.path(), &["aaaaaaaa.jsonl"]);
    let log = read_files(&files, SINCE, 10, SMALL).unwrap();
    assert!(log.entries.is_empty());
    assert!(log.partial);
    assert!(log.bytes_read <= SMALL.max_bytes + SMALL.chunk as u64);
}

#[test]
fn a_line_over_the_cap_is_skipped() {
    let tmp = tempfile::tempdir().unwrap();
    let mut huge = said("2026-12-09T10:00:01Z", "huge");
    huge["pad"] = json!("z".repeat(100_000));
    write_session(
        tmp.path(),
        "aaaaaaaa.jsonl",
        &[
            said("2026-12-09T10:00:00Z", "before"),
            huge,
            said("2026-12-09T10:00:02Z", "after"),
        ],
    );
    let files = listed(tmp.path(), &["aaaaaaaa.jsonl"]);
    let log = read_files(&files, SINCE, 10, SMALL).unwrap();
    assert_eq!(texts(&log), ["before", "after"]);
    assert!(!log.partial);
}

#[test]
fn a_file_gone_since_the_listing_is_skipped() {
    let tmp = tempfile::tempdir().unwrap();
    write_session(
        tmp.path(),
        "bbbbbbbb.jsonl",
        &[said("2026-12-09T10:00:00Z", "still here")],
    );
    let files = listed(tmp.path(), &["aaaaaaaa.jsonl", "bbbbbbbb.jsonl"]);
    let log = read_files(&files, SINCE, 10, SMALL).unwrap();
    assert_eq!(texts(&log), ["still here"]);
    assert_eq!(log.sessions, ["bbbbbbbb"]);
}

#[test]
fn a_small_log_is_read_and_counted_in_full() {
    let tmp = tempfile::tempdir().unwrap();
    write_session(tmp.path(), "aaaaaaaa.jsonl", &messages(300, 10));
    write_session(
        tmp.path(),
        "bbbbbbbb.jsonl",
        &[said("2026-12-09T09:59:00Z", "earlier session")],
    );
    let log = read(tmp.path(), WT, SINCE, 5).unwrap();
    assert_eq!(texts(&log), ["m295", "m296", "m297", "m298", "m299"]);
    assert_eq!(log.total, 301);
    assert!(!log.partial);
    assert_eq!(log.sessions, ["bbbbbbbb", "aaaaaaaa"]);
}

#[test]
fn equal_times_keep_the_file_and_line_order() {
    let tmp = tempfile::tempdir().unwrap();
    let at = "2026-12-09T10:00:00Z";
    write_session(
        tmp.path(),
        "bbbbbbbb.jsonl",
        &[said(at, "b1"), said(at, "b2")],
    );
    write_session(
        tmp.path(),
        "aaaaaaaa.jsonl",
        &[said(at, "a1"), said(at, "a2")],
    );
    let log = read(tmp.path(), WT, SINCE, 3).unwrap();
    assert_eq!(texts(&log), ["a2", "b1", "b2"]);
    assert_eq!(log.total, 4);
    assert_eq!(log.sessions, ["aaaaaaaa", "bbbbbbbb"]);
}

#[test]
fn the_last_written_session_is_read_before_an_old_long_one() {
    let tmp = tempfile::tempdir().unwrap();
    write_session(tmp.path(), "aaaaaaaa.jsonl", &messages(3000, 1000));
    let mut late = said("2026-12-09T12:00:00Z", "resumed");
    late["pad"] = json!("");
    write_session(tmp.path(), "bbbbbbbb.jsonl", &[late]);
    let dir = transcript_dir(tmp.path(), WT);
    let old = SystemTime::now() - std::time::Duration::from_secs(60);
    File::options()
        .write(true)
        .open(dir.join("aaaaaaaa.jsonl"))
        .unwrap()
        .set_modified(old)
        .unwrap();
    let files = list(&dir, SINCE).unwrap();
    let caps = Caps {
        max_bytes: 512 * 1024,
        count_bytes: 0,
        ..SMALL
    };
    let log = read_files(&files, SINCE, 1000, caps).unwrap();
    assert_eq!(log.entries.last().unwrap().text, "resumed");
    assert!(log.partial);
}

#[test]
fn an_out_of_order_line_does_not_drop_a_newer_entry() {
    // T-586: the newest entries by time are kept, not the last ones by line position.
    let tmp = tempfile::tempdir().unwrap();
    write_session(
        tmp.path(),
        "aaaaaaaa.jsonl",
        &[
            said("2026-12-09T10:00:10Z", "newest"),
            said("2026-12-09T10:00:01Z", "m1"),
            said("2026-12-09T10:00:02Z", "m2"),
        ],
    );
    let log = read(tmp.path(), WT, "2026-12-09T00:00:00+00:00", 2).unwrap();
    let texts: Vec<&str> = log.entries.iter().map(|e| e.text.as_str()).collect();
    assert_eq!(texts, ["m2", "newest"]);
}

#[test]
fn a_shuffled_session_keeps_its_newest_entries_by_time() {
    let tmp = tempfile::tempdir().unwrap();
    let lines: Vec<_> = (0..50)
        .map(|i| {
            let s = (i * 7) % 50;
            said(&format!("2026-12-09T10:00:{s:02}Z"), &format!("m{s:02}"))
        })
        .collect();
    write_session(tmp.path(), "aaaaaaaa.jsonl", &lines);
    let log = read(tmp.path(), WT, "2026-12-09T00:00:00+00:00", 3).unwrap();
    let texts: Vec<&str> = log.entries.iter().map(|e| e.text.as_str()).collect();
    assert_eq!(texts, ["m47", "m48", "m49"]);
}
