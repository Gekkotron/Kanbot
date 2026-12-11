//! Auto agents: the cap starts from a given value and may rise to the ceiling.

use super::tests::{HOUR, MIN, T0, hours, lim, run, sample};
use super::*;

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
