use super::*;

const NOW: i64 = 1_800_000_000;

fn win(pct: f64, resets_in: i64) -> Window {
    Window {
        pct,
        resets_at: NOW + resets_in,
    }
}

fn limits(h5: i64, hw: i64, pace: bool) -> Limits {
    Limits {
        hold_5h: h5,
        hold_week: hw,
        pace,
    }
}

fn reading(five: Option<Window>, week: Option<Window>) -> Reading {
    Reading {
        five_hour: five,
        week,
    }
}

const SAMPLE: &str = r#"{
  "five_hour": {"utilization": 7, "utilization_precise": 7.5, "resets_at": "2026-12-10T19:30:00.123456+00:00"},
  "seven_day": {"utilization": 18.0, "resets_at": "2026-12-11T00:00:00Z"},
  "seven_day_opus": null
}"#;

#[test]
fn parse_sample() {
    let r = parse(SAMPLE).unwrap();
    let f = r.five_hour.unwrap();
    assert_eq!(f.pct, 7.5);
    assert_eq!(f.resets_at, 1_796_931_000);
    let w = r.week.unwrap();
    assert_eq!(w.pct, 18.0);
    assert_eq!(w.resets_at, 1_796_931_000 + 4 * 3600 + 30 * 60);
}

#[test]
fn parse_falls_back_to_utilization() {
    let r = parse(r#"{"five_hour":{"utilization_precise":null,"utilization":12,"resets_at":"2026-12-10T19:30:00Z"}}"#)
        .unwrap();
    assert_eq!(r.five_hour.unwrap().pct, 12.0);
    assert!(r.week.is_none());
}

#[test]
fn parse_drops_bad_windows() {
    let r = parse(
        r#"{"five_hour":null,
            "seven_day":{"utilization":"x","resets_at":"2026-12-10T19:30:00Z"}}"#,
    );
    assert_eq!(r, Err("no usage in the answer".into()));
    let r = parse(
        r#"{"five_hour":{"utilization":5,"resets_at":"nope"},
            "seven_day":{"utilization":5}}"#,
    );
    assert_eq!(r, Err("no usage in the answer".into()));
    let r = parse(
        r#"{"five_hour":{"utilization":5,"resets_at":"2026-12-10T19:30:00Z"},"seven_day":3}"#,
    )
    .unwrap();
    assert!(r.five_hour.is_some() && r.week.is_none());
}

#[test]
fn parse_error_answers() {
    let e = parse(r#"{"type":"error","error":{"type":"x","message":"token revoked"}}"#);
    assert_eq!(e, Err("token revoked".into()));
    let e = parse(r#"{"type":"error"}"#);
    assert_eq!(e, Err("usage request refused".into()));
}

#[test]
fn parse_junk() {
    for body in ["", "not json", "[1]", "null", "3", "\"x\""] {
        assert_eq!(parse(body), Err("unexpected usage answer".into()), "{body}");
    }
    assert_eq!(parse("{}"), Err("no usage in the answer".into()));
}

#[test]
fn limits_any() {
    assert!(!limits(0, 0, false).any());
    assert!(limits(1, 0, false).any());
    assert!(limits(0, 1, false).any());
    assert!(limits(0, 0, true).any());
}

#[test]
fn pct_at_resets_to_zero() {
    let w = win(80.0, 100);
    assert_eq!(w.pct_at(NOW), 80.0);
    assert_eq!(w.pct_at(NOW + 99), 80.0);
    assert_eq!(w.pct_at(NOW + 100), 0.0);
    assert_eq!(w.pct_at(NOW + 500), 0.0);
}

#[test]
fn hold_five_hour_first() {
    let r = reading(Some(win(92.0, 3600)), Some(win(99.0, 3600)));
    assert_eq!(
        hold(&r, &limits(90, 98, false), NOW).as_deref(),
        Some("held: 5-hour usage 92% >= 90%")
    );
}

#[test]
fn hold_weekly() {
    let r = reading(Some(win(10.0, 3600)), Some(win(99.0, 3600)));
    assert_eq!(
        hold(&r, &limits(90, 98, false), NOW).as_deref(),
        Some("held: weekly usage 99% >= 98%")
    );
}

#[test]
fn hold_boundaries_and_off() {
    let r = reading(Some(win(90.0, 3600)), Some(win(98.0, 3600)));
    assert!(hold(&r, &limits(90, 0, false), NOW).is_some());
    assert!(hold(&r, &limits(0, 98, false), NOW).is_some());
    assert!(hold(&r, &limits(91, 99, false), NOW).is_none());
    assert!(hold(&r, &limits(0, 0, true), NOW).is_none());
    assert!(hold(&r, &limits(-1, -5, false), NOW).is_none());
    assert!(hold(&Reading::default(), &limits(90, 98, false), NOW).is_none());
}

#[test]
fn hold_ignores_a_window_that_reset() {
    let r = reading(Some(win(95.0, -1)), Some(win(99.0, 0)));
    assert!(hold(&r, &limits(90, 98, false), NOW).is_none());
}

#[test]
fn projected_rules() {
    // 2h into the window, 60% used -> 150%.
    assert_eq!(projected(&win(60.0, 3 * 3600), NOW), Some(150.0));
    // Grace period: 29 min in is too early, 30 min is fine.
    assert_eq!(projected(&win(5.0, WINDOW_SECS - 29 * 60), NOW), None);
    assert_eq!(projected(&win(5.0, WINDOW_SECS - 30 * 60), NOW), Some(50.0));
    // Window not started yet (resets more than 5 h away).
    assert_eq!(projected(&win(5.0, WINDOW_SECS + 60), NOW), None);
    // Reset passed.
    assert_eq!(projected(&win(60.0, 0), NOW), None);
    assert_eq!(projected(&win(60.0, -10), NOW), None);
    // Last second of the window.
    assert!(projected(&win(60.0, 1), NOW).is_some());
}

#[test]
fn pace_cap_text_and_value() {
    let r = reading(Some(win(60.0, 3 * 3600)), None);
    let c = pace_cap(4, &r, &limits(0, 0, true), NOW).unwrap();
    assert_eq!(c.cap, 2);
    assert_eq!(c.of, 4);
    assert_eq!(c.projected, 150.0);
    assert_eq!(
        c.text,
        "5-hour usage on pace for 150% (60% used, 2h00 into the window): at most 2 of 4 workers"
    );
}

#[test]
fn pace_cap_minutes_are_padded() {
    let r = reading(Some(win(60.0, WINDOW_SECS - (2 * 3600 + 5 * 60))), None);
    let c = pace_cap(4, &r, &limits(0, 0, true), NOW).unwrap();
    assert!(c.text.contains("2h05 into"), "{}", c.text);
}

#[test]
fn pace_cap_floor_is_one() {
    let r = reading(Some(win(95.0, 2 * 3600)), None);
    let c = pace_cap(2, &r, &limits(0, 0, true), NOW).unwrap();
    assert_eq!(c.cap, 1);
    let r = reading(Some(win(400.0, 2 * 3600)), None);
    assert_eq!(pace_cap(10, &r, &limits(0, 0, true), NOW).unwrap().cap, 1);
}

#[test]
fn pace_cap_none_cases() {
    let on = reading(Some(win(60.0, 3 * 3600)), None);
    assert!(pace_cap(4, &on, &limits(0, 0, false), NOW).is_none());
    assert!(pace_cap(4, &Reading::default(), &limits(0, 0, true), NOW).is_none());
    let week_only = reading(None, Some(win(99.0, 3 * 3600)));
    assert!(pace_cap(4, &week_only, &limits(0, 0, true), NOW).is_none());
    // On or under pace: projected 100% exactly, and 50%.
    let exact = reading(Some(win(40.0, 3 * 3600)), None);
    assert!(pace_cap(4, &exact, &limits(0, 0, true), NOW).is_none());
    let low = reading(Some(win(20.0, 3 * 3600)), None);
    assert!(pace_cap(4, &low, &limits(0, 0, true), NOW).is_none());
    // Grace period and reset.
    let early = reading(Some(win(50.0, WINDOW_SECS - 60)), None);
    assert!(pace_cap(4, &early, &limits(0, 0, true), NOW).is_none());
    let reset = reading(Some(win(90.0, -5)), None);
    assert!(pace_cap(4, &reset, &limits(0, 0, true), NOW).is_none());
}

#[test]
fn pace_cap_none_when_cap_reaches_total() {
    // projected 101% on 4 workers -> floor(3.96) = 3 < 4 still caps ...
    let r = reading(Some(win(40.4, 3 * 3600)), None);
    assert_eq!(pace_cap(4, &r, &limits(0, 0, true), NOW).unwrap().cap, 3);
    // ... but with 1 worker the cap (1) is not below the total.
    assert!(pace_cap(1, &r, &limits(0, 0, true), NOW).is_none());
    assert!(pace_cap(0, &r, &limits(0, 0, true), NOW).is_none());
}
