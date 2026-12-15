//! Auto agents: the cap starts from a given value and may rise to the ceiling.

use super::tests::{HOUR, MIN, T0, hours, lim, run, sample};
use super::*;
use crate::domain::usage::pace_cap;

/// Auto agents on: pace forced on, the cap starts at `start`.
fn auto(start: i64) -> Limits {
    Limits {
        start: Some(start),
        ..lim(90, 98)
    }
}

#[test]
fn auto_without_estimate_uses_start() {
    let l = auto(4);
    let mut f = Forecaster::default();
    f.record(sample(T0 + 10 * MIN, 2.0, 10.0, 0), &l, 8);
    let fc = f.forecast(&l, 8, T0 + 10 * MIN).unwrap();
    assert_eq!((fc.cap, fc.of, fc.auto), (Some(4), 8, true));
    assert!(!fc.estimated);
}

#[test]
fn auto_steps_above_max_workers_total() {
    // Seven agents burn 17.5 %/h: room for a little over 7 until the reset.
    let l = auto(4);
    let mut f = Forecaster::default();
    let caps = run(&mut f, &l, 8, 0, HOUR, |t| 17.5 * hours(t), |_| 7);
    // The first read already has a weekly estimate: the start, then one step per read.
    assert_eq!(caps[..4], [4, 5, 6, 7], "{caps:?}");
    assert!(caps[3..].iter().all(|c| *c == 7), "{caps:?}");
}

#[test]
fn auto_never_goes_above_the_ceiling() {
    // One agent burns almost nothing: room for far more than the ceiling.
    let l = auto(2);
    let mut f = Forecaster::default();
    let caps = run(&mut f, &l, 3, 0, HOUR, |t| 0.5 * hours(t), |_| 1);
    assert_eq!(caps[..2], [2, 3], "{caps:?}");
    assert!(caps.iter().all(|c| *c <= 3), "{caps:?}");
}

#[test]
fn auto_first_estimate_goes_down_at_once() {
    // An hour in, four agents have used 72 %: room for one until the reset, not the start.
    let l = auto(4);
    let mut f = Forecaster::default();
    f.record(sample(T0 + HOUR, 72.0, 10.0, 4), &l, 8);
    assert_eq!(f.forecast(&l, 8, T0 + HOUR).unwrap().cap, Some(1));
}

#[test]
fn auto_off_clamps_a_stored_cap() {
    let l = auto(4);
    let mut f = Forecaster::default();
    run(&mut f, &l, 8, 0, HOUR, |t| 17.5 * hours(t), |_| 7);
    assert_eq!(f.forecast(&l, 8, T0 + HOUR).unwrap().cap, Some(7));
    let off = lim(90, 98);
    let fc = f.forecast(&off, 4, T0 + HOUR).unwrap();
    assert_eq!((fc.cap, fc.of, fc.auto), (Some(4), 4, false));
}

/// One read with explicit windows: `(percent, resets_at)` each, or none.
fn read(at: i64, five: Option<(f64, i64)>, week: Option<(f64, i64)>, agents: i64) -> Sample {
    let w = |x: Option<(f64, i64)>| x.map(|(pct, resets_at)| Window { pct, resets_at });
    Sample {
        at,
        reading: Reading {
            five_hour: w(five),
            week: w(week),
            day: None,
        },
        agents,
    }
}

#[test]
fn auto_cap_survives_a_new_five_hour_window() {
    // One agent burns almost nothing: the cap climbs to the ceiling.
    let l = auto(4);
    let mut f = Forecaster::default();
    let caps = run(&mut f, &l, 8, 0, HOUR, |t| 0.5 * hours(t), |_| 1);
    assert_eq!(*caps.last().unwrap(), 8, "{caps:?}");
    // The 5-hour window resets: its budget is whole again, so the cap stays at the ceiling
    // instead of falling back to the start value.
    let t = T0 + WINDOW_SECS + 5 * MIN;
    f.record(
        read(
            t,
            Some((0.0, T0 + 2 * WINDOW_SECS)),
            Some((10.0, T0 + 24 * HOUR)),
            1,
        ),
        &l,
        8,
    );
    assert_eq!(f.forecast(&l, 8, t).unwrap().cap, Some(8));
}

#[test]
fn auto_cap_is_kept_until_the_new_window_has_an_estimate() {
    // A week that resets with the 5-hour window: the first read of both new windows has no
    // burn yet, and the cap is the one before the reset, not the start value.
    let l = auto(4);
    let mut f = Forecaster::default();
    let (r5, rw) = (T0 + WINDOW_SECS, T0 + WINDOW_SECS);
    let mut t = T0 + HOUR;
    while t <= T0 + 2 * HOUR {
        f.record(read(t, Some((0.0, r5)), Some((5.0, rw)), 1), &l, 8);
        t += 5 * MIN;
    }
    assert_eq!(f.forecast(&l, 8, t).unwrap().cap, Some(8));
    let t = r5 + 5 * MIN;
    let (n5, nw) = (r5 + WINDOW_SECS, rw + WEEK_SECS);
    f.record(read(t, Some((0.0, n5)), Some((0.0, nw)), 1), &l, 8);
    let fc = f.forecast(&l, 8, t).unwrap();
    assert_eq!((fc.five_hour.is_none(), fc.week.is_none()), (true, true));
    assert_eq!(fc.cap, Some(8));
}

#[test]
fn auto_first_estimate_of_a_new_window_still_lowers_at_once() {
    let l = auto(4);
    let mut f = Forecaster::default();
    run(&mut f, &l, 8, 0, HOUR, |t| 0.5 * hours(t), |_| 1);
    // The new 5-hour window opens with the week almost at its hold: room for one agent.
    let t = T0 + WINDOW_SECS + 5 * MIN;
    f.record(
        read(
            t,
            Some((0.0, T0 + 2 * WINDOW_SECS)),
            Some((97.9, T0 + 24 * HOUR)),
            1,
        ),
        &l,
        8,
    );
    assert_eq!(f.forecast(&l, 8, t).unwrap().cap, Some(1));
}

#[test]
fn auto_new_window_after_a_tight_cap_starts_from_the_start_value() {
    // Four agents at 72 % an hour in: one fits. The next window opens with room for all.
    let l = auto(4);
    let mut f = Forecaster::default();
    f.record(sample(T0 + HOUR, 72.0, 10.0, 4), &l, 8);
    assert_eq!(f.forecast(&l, 8, T0 + HOUR).unwrap().cap, Some(1));
    let t = T0 + WINDOW_SECS + 5 * MIN;
    f.record(
        read(
            t,
            Some((0.0, T0 + 2 * WINDOW_SECS)),
            Some((10.0, T0 + 24 * HOUR)),
            4,
        ),
        &l,
        8,
    );
    assert_eq!(f.forecast(&l, 8, t).unwrap().cap, Some(4));
}

#[test]
fn auto_cap_still_applies_once_the_last_reading_is_past_its_resets() {
    // The week resets before the next read and the 5-hour window is idle (none in the
    // answer): no outlook is left, but the cap still holds, so the dispatcher does not fall
    // back to the start value.
    let l = auto(4);
    let mut f = Forecaster::default();
    let rw = T0 + 2 * HOUR;
    let mut t = T0;
    while t <= T0 + HOUR {
        f.record(read(t, None, Some((1.0, rw)), 1), &l, 8);
        t += 5 * MIN;
    }
    let fc = f.forecast(&l, 8, rw + 10).unwrap();
    assert_eq!((fc.five_hour.is_none(), fc.week.is_none()), (true, true));
    let c = pace_cap(&fc).expect("the cap still applies");
    assert_eq!((c.cap, c.of), (8, 8));
    assert_eq!(c.text, "usage reset, no burn yet: at most 8 of 8 agents");
}

#[test]
fn auto_weekly_reset_after_a_tight_cap_starts_from_the_start_value() {
    // The week nears its hold (two agents burn 6 %/h, an hour before the reset): the cap steps
    // down to one, bound by the week. The 5-hour window is idle (none in the answer).
    let l = auto(4);
    let mut f = Forecaster::default();
    let rw = T0 + 2 * HOUR;
    let mut t = T0;
    while t <= T0 + HOUR {
        f.record(read(t, None, Some((90.0 + 6.0 * hours(t), rw)), 2), &l, 8);
        t += 5 * MIN;
    }
    let fc = f.forecast(&l, 8, T0 + HOUR).unwrap();
    assert_eq!((fc.cap, fc.bound), (Some(1), Some(Kind::Week)));
    // The week resets: its budget is whole again, so the cap is raised to the start value,
    // not kept at the tight one until the new week has a burn.
    let t = rw + 5 * MIN;
    f.record(read(t, None, Some((0.0, rw + WEEK_SECS)), 1), &l, 8);
    let fc = f.forecast(&l, 8, t).unwrap();
    assert_eq!((fc.five_hour.is_none(), fc.week.is_none()), (true, true));
    let c = pace_cap(&fc).expect("the cap still applies");
    assert_eq!((c.cap, c.of), (4, 8));
    assert_eq!(c.text, "usage reset, no burn yet: at most 4 of 8 agents");
}

#[test]
fn target_is_the_agents_the_estimate_allows() {
    let l = auto(4);
    let mut f = Forecaster::default();
    f.record(sample(T0 + 10 * MIN, 2.0, 10.0, 0), &l, 8);
    assert_eq!(
        f.forecast(&l, 8, T0 + 10 * MIN).unwrap().target,
        None,
        "no estimate yet"
    );
    // Seven agents burn 17.5 %/h: a little over 7 fit, and the cap climbs there from the start.
    let mut f = Forecaster::default();
    let caps = run(&mut f, &l, 8, 0, 10 * MIN, |t| 17.5 * hours(t), |_| 7);
    let fc = f.forecast(&l, 8, T0 + 10 * MIN).unwrap();
    assert_eq!((caps[2], fc.target), (6, Some(7)), "{caps:?}");
    // Room for far more than the ceiling: the target is the ceiling.
    let mut f = Forecaster::default();
    run(&mut f, &l, 3, 0, 0, |t| 0.5 * hours(t), |_| 1);
    assert_eq!(f.forecast(&l, 3, T0).unwrap().target, Some(3));
}
