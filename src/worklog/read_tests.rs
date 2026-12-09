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
