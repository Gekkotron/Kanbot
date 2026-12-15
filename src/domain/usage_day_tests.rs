use super::*;
use crate::domain::usage::{hold, pace_cap};

const T0: i64 = 1_800_000_000;

fn lim() -> Limits {
    Limits {
        hold_5h: 90,
        hold_week: 90,
        pace: true,
        start: None,
    }
}

fn day_sample(at: i64, pct: f64, agents: i64) -> Sample {
    Sample {
        at,
        reading: Reading {
            five_hour: None,
            week: None,
            day: Some(Window {
                pct,
                resets_at: T0 + DAY_SECS,
            }),
        },
        agents,
    }
}

#[test]
fn day_hold_uses_the_5h_limit() {
    let r = Reading {
        day: Some(Window {
            pct: 92.0,
            resets_at: T0 + 3600,
        }),
        ..Default::default()
    };
    assert_eq!(
        hold(&r, &lim(), T0).as_deref(),
        Some("held: daily usage 92% >= 90%")
    );
    let off = Limits {
        hold_5h: 0,
        ..lim()
    };
    assert_eq!(hold(&r, &off, T0), None);
}

#[test]
fn day_forecast_and_cap() {
    let l = lim();
    let mut f = Forecaster::default();
    let mut t = 0;
    while t <= 3600 {
        f.record(
            day_sample(T0 + t, 10.0 + 12.0 * t as f64 / 3600.0, 2),
            &l,
            4,
        );
        t += 300;
    }
    let fc = f.forecast(&l, 4, T0 + 3600).unwrap();
    let d = fc.day.as_ref().expect("day outlook");
    assert!(fc.five_hour.is_none() && fc.week.is_none());
    assert_eq!(d.target, 90);
    assert!((d.burn - 12.0).abs() < 0.5, "{}", d.burn);
    assert_eq!(fc.bound, Some(Kind::Day));
    assert!(fc.cap.unwrap() < 4, "{:?}", fc.cap);
    assert!(
        !fc.readings.is_empty(),
        "the chart falls back to the day window"
    );
    assert_eq!(fc.readings.len(), 13);
    let cap = pace_cap(&fc).expect("pace cap");
    assert!(
        cap.text.starts_with("daily usage on course"),
        "{}",
        cap.text
    );
}

#[test]
fn claude_reading_has_no_day() {
    let r = crate::domain::usage::parse(
        r#"{"five_hour": {"utilization": 7, "resets_at": "2026-12-10T19:30:00Z"}}"#,
    )
    .unwrap();
    assert_eq!(r.day, None);
}
