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
        start: None,
    }
}

fn reading(five: Option<Window>, week: Option<Window>) -> Reading {
    Reading {
        five_hour: five,
        week,
        day: None,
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

fn outlook(at_reset: f64, target: i64, burn: f64) -> Outlook {
    Outlook {
        pct: 50.0,
        burn,
        at_reset,
        resets_at: NOW + 3600,
        target,
        hold_at: None,
        allowed: Some(1.0),
    }
}

fn fc(cap: Option<i64>, of: i64, bound: Option<Kind>) -> Forecast {
    Forecast {
        day: None,
        five_hour: Some(outlook(112.4, 90, 21.0)),
        week: Some(outlook(101.0, 98, 1.24)),
        cap,
        of,
        bound,
        target: None,
        estimated: true,
        auto: false,
        readings: Vec::new(),
    }
}

#[test]
fn pace_cap_text_names_the_window_that_sets_it() {
    let c = pace_cap(&fc(Some(2), 4, Some(Kind::FiveHour))).unwrap();
    assert_eq!((c.cap, c.of, c.projected), (2, 4, 112.4));
    assert_eq!(
        c.text,
        "5-hour usage on course for 112% at the reset (hold 90%, burn 21.0%/h): at most 2 of 4 agents"
    );
    let c = pace_cap(&fc(Some(1), 4, Some(Kind::Week))).unwrap();
    assert_eq!(
        c.text,
        "weekly usage on course for 101% at the reset (hold 98%, burn 1.2%/h): at most 1 of 4 agents"
    );
    // A cap still stepping down after the bound went away names the 5-hour window.
    assert!(
        pace_cap(&fc(Some(3), 4, None))
            .unwrap()
            .text
            .starts_with("5-hour")
    );
}

#[test]
fn pace_cap_none_cases() {
    assert_eq!(pace_cap(&fc(None, 4, None)), None, "pace off");
    assert_eq!(pace_cap(&fc(Some(4), 4, None)), None, "not below the total");
    let mut empty = fc(Some(1), 4, None);
    empty.five_hour = None;
    empty.week = None;
    assert_eq!(pace_cap(&empty), None);
    let mut week_only = fc(Some(1), 4, None);
    week_only.five_hour = None;
    assert!(pace_cap(&week_only).unwrap().text.starts_with("weekly"));
}

#[test]
fn pace_cap_at_ceiling_when_auto() {
    let mut f = fc(Some(8), 8, None);
    f.auto = true;
    let c = pace_cap(&f).expect("auto agents report the cap at the ceiling too");
    assert_eq!((c.cap, c.of), (8, 8));
    assert!(c.text.ends_with("at most 8 of 8 agents"), "{}", c.text);
}

#[test]
fn pace_cap_at_ceiling_without_auto_is_none() {
    assert_eq!(pace_cap(&fc(Some(8), 8, None)), None);
}

#[test]
fn pace_cap_without_outlook_needs_auto_and_an_estimate() {
    let mut f = fc(Some(5), 8, None);
    f.five_hour = None;
    f.week = None;
    assert_eq!(pace_cap(&f), None, "manual pacing: no outlook, no cap");
    f.auto = true;
    let c = pace_cap(&f).unwrap();
    assert_eq!((c.cap, c.of), (5, 8));
    assert_eq!(c.text, "usage reset, no burn yet: at most 5 of 8 agents");
    f.estimated = false;
    assert_eq!(
        pace_cap(&f),
        None,
        "no per-agent rate: the start value as before"
    );
}
