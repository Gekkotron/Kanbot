use super::*;
use crate::domain::usage::Window;

const WHAM: &str = include_str!("fixtures/usage/codex_wham.json");
const ROLLOUT: &str = include_str!("fixtures/usage/codex_rollout.jsonl");
const QUOTA: &str = include_str!("fixtures/usage/gemini_quota.json");
const RESET: i64 = 1_797_148_800;

fn w(pct: f64, resets_at: i64) -> Option<Window> {
    Some(Window { pct, resets_at })
}

#[test]
fn codex_windows_by_length() {
    let r = parse_codex(WHAM).unwrap();
    assert_eq!(r.five_hour, w(42.0, 1_765_560_000));
    assert_eq!(r.week, w(13.5, 1_765_960_000));
    assert_eq!(r.day, None);
}

#[test]
fn codex_windows_are_mapped_by_seconds_not_by_name() {
    let body = r#"{"rate_limit":{"primary_window":{"used_percent":9,"limit_window_seconds":604800,"reset_at":5},
        "secondary_window":{"used_percent":3,"limit_window_seconds":18000,"reset_at":6}}}"#;
    let r = parse_codex(body).unwrap();
    assert_eq!(r.five_hour, w(3.0, 6));
    assert_eq!(r.week, w(9.0, 5));
    let odd = r#"{"rate_limit":{"primary_window":{"used_percent":9,"limit_window_seconds":86400,"reset_at":5}}}"#;
    assert_eq!(parse_codex(odd).unwrap_err(), "no usage in the answer");
}

#[test]
fn codex_lenient_about_nulls_and_extras() {
    let one = r#"{"plan_type":"pro","extra":1,"rate_limit":{"primary_window":{"used_percent":7,"limit_window_seconds":18000,"reset_at":9,"x":1},"secondary_window":null}}"#;
    let r = parse_codex(one).unwrap();
    assert_eq!(r.five_hour, w(7.0, 9));
    assert_eq!(r.week, None);
    for none in [r#"{"rate_limit":null}"#, r#"{}"#] {
        assert_eq!(parse_codex(none).unwrap_err(), "no usage in the answer");
    }
}

#[test]
fn codex_malformed() {
    for bad in ["", "nope", "[]", "3"] {
        assert_eq!(parse_codex(bad).unwrap_err(), "unexpected usage answer");
    }
}

#[test]
fn rollout_line_gives_the_same_windows() {
    let last = ROLLOUT.lines().last().unwrap();
    let r = parse_codex_rollout(last).unwrap();
    assert_eq!(r.five_hour, w(42.0, 1_765_560_000));
    assert_eq!(r.week, w(13.0, 1_765_960_000));
    for skip in ROLLOUT.lines().take(2) {
        assert_eq!(parse_codex_rollout(skip), None);
    }
    assert_eq!(parse_codex_rollout("not json"), None);
}

#[test]
fn rollout_wrappers_and_window_minutes() {
    for wrap in ["/payload", "/msg", ""] {
        let inner = r#"{"rate_limits":{"primary":{"used_percent":1.5,"window_minutes":360,"resets_at":3},"secondary":{"used_percent":2,"window_minutes":8640,"resets_at":4}}}"#;
        let line = match wrap {
            "" => inner.to_string(),
            "/payload" => format!(r#"{{"payload":{inner}}}"#),
            _ => format!(r#"{{"msg":{inner}}}"#),
        };
        let r = parse_codex_rollout(&line).unwrap();
        assert_eq!(r.five_hour, w(1.5, 3), "{wrap}");
        assert_eq!(r.week, w(2.0, 4), "{wrap}");
    }
    let odd = r#"{"payload":{"rate_limits":{"primary":{"used_percent":1,"window_minutes":1000,"resets_at":3}}}}"#;
    assert_eq!(parse_codex_rollout(odd), None);
}

#[test]
fn parse_codex_accepts_a_rollout_line_too() {
    let last = ROLLOUT.lines().last().unwrap();
    let r = parse_codex(last).unwrap();
    assert_eq!(r.week, w(13.0, 1_765_960_000));
}

#[test]
fn gemini_picks_the_model_bucket() {
    let r = parse_gemini_quota(QUOTA, Some("gemini-2.5-flash")).unwrap();
    let d = r.day.unwrap();
    assert!((d.pct - 90.0).abs() < 1e-9);
    assert_eq!(d.resets_at, RESET);
    assert_eq!((r.five_hour, r.week), (None, None));
}

#[test]
fn gemini_falls_back_to_the_default_then_the_lowest() {
    let d = parse_gemini_quota(QUOTA, Some("unknown"))
        .unwrap()
        .day
        .unwrap();
    assert!((d.pct - 13.0).abs() < 1e-9, "default model");
    assert!((parse_gemini_quota(QUOTA, None).unwrap().day.unwrap().pct - 13.0).abs() < 1e-9);
    let no_default = r#"{"buckets":[{"modelId":"a","remainingFraction":0.7,"resetTime":"2026-12-13T08:00:00Z"},{"modelId":"b","remainingFraction":0.2,"resetTime":"2026-12-13T09:00:00Z"}]}"#;
    let d = parse_gemini_quota(no_default, None).unwrap().day.unwrap();
    assert!((d.pct - 80.0).abs() < 1e-9);
    assert_eq!(d.resets_at, RESET + 3600);
}

#[test]
fn gemini_errors() {
    for bad in ["", "x", "[]"] {
        assert_eq!(
            parse_gemini_quota(bad, None).unwrap_err(),
            "unexpected usage answer"
        );
    }
    for none in [
        r#"{}"#,
        r#"{"buckets":[]}"#,
        r#"{"buckets":[{"tokenType":"REQUESTS","remainingFraction":0.5}]}"#,
        r#"{"buckets":[{"modelId":"a"}]}"#,
    ] {
        assert_eq!(
            parse_gemini_quota(none, None).unwrap_err(),
            "no usage in the answer"
        );
    }
}
