use chrono::{TimeZone, Utc};
use tracing::Level;

use super::line::*;

fn at() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 9, 8, 5, 3).unwrap()
}

#[test]
fn a_stamp_is_iso_8601_utc_to_the_second() {
    assert_eq!(stamp(at()), "2026-12-09T08:05:03Z");
}

#[test]
fn a_service_line_has_the_time_and_the_level() {
    assert_eq!(
        service_line(at(), Level::INFO, "dispatch: T-1: worker started"),
        "2026-12-09T08:05:03Z INFO dispatch: T-1: worker started\n"
    );
    assert_eq!(
        service_line(at(), Level::WARN, "sync: T-2: PR lookup failed"),
        "2026-12-09T08:05:03Z WARN sync: T-2: PR lookup failed\n"
    );
}

#[test]
fn a_review_line_has_the_time_and_the_card() {
    assert_eq!(
        review_line(at(), "T-447", "review: claude timed out"),
        "2026-12-09T08:05:03Z T-447 review: claude timed out\n"
    );
}

#[test]
fn every_line_of_a_multi_line_message_gets_the_prefix() {
    let hook = "git push failed:\nremote: hook said no\r\n  at line 3\n";
    assert_eq!(
        review_line(at(), "T-9", hook),
        "2026-12-09T08:05:03Z T-9 git push failed:\n\
         2026-12-09T08:05:03Z T-9 remote: hook said no\n\
         2026-12-09T08:05:03Z T-9   at line 3\n"
    );
}

#[test]
fn an_empty_message_is_one_prefixed_line() {
    assert_eq!(
        service_line(at(), Level::ERROR, ""),
        "2026-12-09T08:05:03Z ERROR\n"
    );
}

#[test]
fn tokens_are_masked() {
    let cases = [
        (
            "push with ghp_abcdefghijklmnopqrstuvwxyz0123456789",
            "push with ***",
        ),
        (
            "GH_TOKEN=gho_ABCDEFGHIJKLMNOPQRSTUV0123 failed",
            "GH_TOKEN=*** failed",
        ),
        ("pat github_pat_11ABCDEFG0123456789_abcdefXYZ", "pat ***"),
        ("key sk-ant-api03-AbC_dEf-123", "key ***"),
        (
            "fatal: https://x-access-token:s3cr3t@github.com/o/r.git",
            "fatal: https://***@github.com/o/r.git",
        ),
        (
            "Authorization: Bearer abc.def-123",
            "Authorization: Bearer ***",
        ),
    ];
    for (raw, want) in cases {
        assert_eq!(redact(raw), want, "{raw}");
    }
}

#[test]
fn ordinary_text_is_kept() {
    let text = "sync: T-12: worktree kb-t-12 removed: PR merged (https://github.com/o/r/pull/3)";
    assert_eq!(redact(text), text);
}

#[test]
fn lines_are_redacted() {
    assert_eq!(
        review_line(
            at(),
            "T-1",
            "token ghp_abcdefghijklmnopqrstuvwxyz0123456789"
        ),
        "2026-12-09T08:05:03Z T-1 token ***\n"
    );
}

#[test]
fn phone_access_tokens_are_masked() {
    let t = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let cases = [
        (
            format!("GET http://192.168.1.20:7777/pair?token={t} failed"),
            "GET http://192.168.1.20:7777/pair?token=*** failed".to_string(),
        ),
        (
            format!("cookie: a=1; kb_phone={t}; b=2"),
            "cookie: a=1; kb_phone=***; b=2".to_string(),
        ),
        (
            format!("Authorization: Bearer {t}"),
            "Authorization: Bearer ***".to_string(),
        ),
        (
            format!("/pair?x=1&token={t}#top"),
            "/pair?x=1&token=***#top".to_string(),
        ),
    ];
    for (raw, want) in cases {
        assert_eq!(redact(&raw), want, "{raw}");
    }
}
