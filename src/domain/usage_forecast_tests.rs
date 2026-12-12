use super::*;

/// The 5-hour window opens at T0 and resets 5 h later; the week resets a day later.
pub(super) const T0: i64 = 1_800_000_000;
pub(super) const MIN: i64 = 60;
pub(super) const HOUR: i64 = 3600;

pub(super) fn lim(h5: i64, hw: i64) -> Limits {
    Limits {
        hold_5h: h5,
        hold_week: hw,
        pace: true,
        start: None,
    }
}

pub(super) fn sample(at: i64, p5: f64, pw: f64, agents: i64) -> Sample {
    Sample {
        at,
        reading: Reading {
            five_hour: Some(Window {
                pct: p5,
                resets_at: T0 + WINDOW_SECS,
            }),
            week: Some(Window {
                pct: pw,
                resets_at: T0 + 24 * HOUR,
            }),
            day: None,
        },
        agents,
    }
}

/// Feed reads every 5 min from `from` to `to` (seconds after T0), `p5(t)` percent, a quiet
/// week, `agents(t)` running; the cap after each read.
pub(super) fn run(
    f: &mut Forecaster,
    l: &Limits,
    total: i64,
    from: i64,
    to: i64,
    p5: impl Fn(i64) -> f64,
    agents: impl Fn(i64) -> i64,
) -> Vec<i64> {
    let mut caps = Vec::new();
    let mut t = from;
    while t <= to {
        f.record(sample(T0 + t, p5(t), 10.0, agents(t)), l, total);
        caps.push(f.forecast(l, total, T0 + t).unwrap().cap.unwrap());
        t += 5 * MIN;
    }
    caps
}

pub(super) fn hours(t: i64) -> f64 {
    t as f64 / HOUR as f64
}

#[test]
fn slope_needs_two_points_four_minutes_apart() {
    assert_eq!(slope(&[]), None);
    assert_eq!(slope(&[(0, 1.0)]), None);
    assert_eq!(slope(&[(0, 1.0), (180, 2.0)]), None);
    let s = slope(&[(0, 10.0), (1800, 15.0), (3600, 20.0)]).unwrap();
    assert!((s - 10.0).abs() < 1e-9, "{s}");
    assert_eq!(
        slope(&[(0, 20.0), (600, 10.0)]),
        Some(0.0),
        "never negative"
    );
}

#[test]
fn a_steady_rate_lands_on_the_hold() {
    // Four agents burn 4.5 %/h each: 18 %/h, 90 % at the reset.
    let mut f = Forecaster::default();
    let l = lim(90, 98);
    let caps = run(&mut f, &l, 6, 0, 2 * HOUR, |t| 18.0 * hours(t), |_| 4);
    // The first read only knows the weekly average (room for 6); one step per read down to 4.
    assert_eq!(caps[..3], [6, 5, 4]);
    assert!(caps[2..].iter().all(|c| *c == 4), "{caps:?}");
    let fc = f.forecast(&l, 6, T0 + 2 * HOUR).unwrap();
    let o = fc.five_hour.unwrap();
    assert!((o.burn - 18.0).abs() < 0.01, "{}", o.burn);
    assert!((o.at_reset - 90.0).abs() < 0.01, "{}", o.at_reset);
    assert_eq!(o.target, 90);
    assert!((o.allowed.unwrap() - 4.0).abs() < 0.01);
    assert_eq!(fc.bound, Some(Kind::FiveHour));
    assert_eq!(fc.readings.len(), 25);
    assert_eq!(fc.readings[0], (T0, 0.0));
}

#[test]
fn a_recent_burst_lowers_the_cap_before_the_hold_is_hit() {
    // One steady hour at 18 %/h, then the same four agents burn three times as fast.
    let mut f = Forecaster::default();
    let l = lim(90, 98);
    let p = |t: i64| {
        if t <= HOUR {
            18.0 * hours(t)
        } else {
            18.0 + 54.0 * hours(t - HOUR)
        }
    };
    let caps = run(&mut f, &l, 4, 0, HOUR + 15 * MIN, p, |_| 4);
    assert_eq!(caps[12], 4, "steady: {caps:?}");
    assert!(*caps.last().unwrap() < 4, "{caps:?}");
    let o = f
        .forecast(&l, 4, T0 + HOUR + 15 * MIN)
        .unwrap()
        .five_hour
        .unwrap();
    assert!(o.pct < 90.0);
    assert!(o.at_reset > 90.0, "{}", o.at_reset);
    let at = o.hold_at.expect("the hold is hit before the reset");
    assert!(at < T0 + WINDOW_SECS);
}

#[test]
fn an_idle_stretch_after_a_burst_raises_the_cap_again() {
    // A 30 min burst at 54 %/h, then nothing runs and the usage stays put.
    let mut f = Forecaster::default();
    let l = lim(90, 98);
    let p = |t: i64| 18.0 * hours(t.min(HOUR)) + 54.0 * hours((t - HOUR).clamp(0, 30 * MIN));
    let agents = |t: i64| if t <= 90 * MIN { 4 } else { 0 };
    let caps = run(&mut f, &l, 4, 0, 4 * HOUR + 30 * MIN, p, agents);
    let low = caps.iter().copied().min().unwrap();
    let at_low = caps.iter().position(|c| *c == low).unwrap();
    assert!(low < 4, "{caps:?}");
    assert_eq!(*caps.last().unwrap(), 4, "{caps:?}");
    assert!(caps[at_low..].windows(2).all(|w| w[1] >= w[0]), "{caps:?}");
}

#[test]
fn the_weekly_budget_wins_when_tighter() {
    // The 5-hour window is far from its hold; the week is at 95 % of a 98 % hold with a day
    // left and four agents burning 0.4 %/h of the week.
    let mut f = Forecaster::default();
    let l = lim(90, 98);
    let mut t = 0;
    while t <= HOUR {
        f.record(
            sample(T0 + t, 4.0 * hours(t), 95.0 + 0.4 * hours(t), 4),
            &l,
            4,
        );
        t += 5 * MIN;
    }
    let fc = f.forecast(&l, 4, T0 + HOUR).unwrap();
    assert_eq!(fc.bound, Some(Kind::Week));
    let w = fc.week.unwrap();
    assert!((w.burn - 0.4).abs() < 1e-6, "{}", w.burn);
    assert!(w.allowed.unwrap() < 2.0);
    assert!(fc.five_hour.unwrap().allowed.unwrap() > 4.0);
    assert_eq!(fc.cap, Some(1));
    // Without a weekly hold the week aims at 100 %: room for more.
    let mut f = Forecaster::default();
    let l = lim(90, 0);
    let mut t = 0;
    while t <= HOUR {
        f.record(
            sample(T0 + t, 4.0 * hours(t), 95.0 + 0.4 * hours(t), 4),
            &l,
            4,
        );
        t += 5 * MIN;
    }
    assert_eq!(f.forecast(&l, 4, T0 + HOUR).unwrap().cap, Some(2));
}

#[test]
fn the_cap_stays_within_one_and_the_total() {
    let l = lim(90, 98);
    // A huge burn: one agent at least.
    let mut f = Forecaster::default();
    let caps = run(&mut f, &l, 4, 0, HOUR, |t| 80.0 * hours(t), |_| 4);
    assert!(caps.iter().all(|c| (1..=4).contains(c)), "{caps:?}");
    assert_eq!(*caps.last().unwrap(), 1);
    // A tiny one: never above the total.
    let mut f = Forecaster::default();
    let caps = run(&mut f, &l, 3, 0, HOUR, |t| 0.5 * hours(t), |_| 1);
    assert!(caps.iter().all(|c| *c == 3), "{caps:?}");
    // The total shrinks between reads: the cap follows.
    assert_eq!(f.forecast(&l, 2, T0 + HOUR).unwrap().cap, Some(2));
}

#[test]
fn step_moves_one_agent_per_read_with_a_dead_band() {
    assert_eq!(step(None, 2.7, 4), 2);
    assert_eq!(step(None, 0.2, 4), 1);
    assert_eq!(step(None, f64::INFINITY, 4), 4);
    assert_eq!(step(None, 3.9999999, 4), 4, "rounding slack");
    assert_eq!(step(Some(3), 2.8, 4), 3, "inside the dead band");
    assert_eq!(step(Some(3), 3.9, 4), 3);
    assert_eq!(step(Some(3), 4.0, 4), 4);
    assert_eq!(step(Some(3), 2.7, 4), 2);
    assert_eq!(step(Some(4), 0.1, 4), 3, "one step down per read");
    assert_eq!(step(Some(1), 9.0, 4), 2, "one step up per read");
    assert_eq!(step(Some(6), 9.0, 4), 4, "a smaller total clamps");
    assert_eq!(step(Some(1), 0.0, 4), 1);
}

#[test]
fn no_flapping_between_consecutive_reads() {
    // Noisy readings around a steady 3-agent pace (agents allowed swings around 3).
    let mut f = Forecaster::default();
    let l = lim(90, 98);
    let noise = |t: i64| if (t / (5 * MIN)) % 2 == 0 { 0.4 } else { -0.4 };
    let caps = run(
        &mut f,
        &l,
        4,
        0,
        3 * HOUR,
        |t| 18.0 * hours(t) + noise(t),
        |_| 4,
    );
    let changes = caps.windows(2).filter(|w| w[0] != w[1]).count();
    assert!(changes <= 1, "{caps:?}");
}

#[test]
fn a_new_window_restarts_the_cap() {
    let mut f = Forecaster::default();
    let l = lim(90, 98);
    run(&mut f, &l, 4, 0, HOUR, |t| 80.0 * hours(t), |_| 4);
    assert_eq!(f.forecast(&l, 4, T0 + HOUR).unwrap().cap, Some(1));
    // The next window opens: nothing used yet, an hour of the old rate per agent left over.
    let next = T0 + WINDOW_SECS;
    let r = Reading {
        five_hour: Some(Window {
            pct: 1.0,
            resets_at: next + WINDOW_SECS,
        }),
        week: None,
        day: None,
    };
    f.record(
        Sample {
            at: next + 10 * MIN,
            reading: r,
            agents: 4,
        },
        &l,
        4,
    );
    let fc = f.forecast(&l, 4, next + 10 * MIN).unwrap();
    assert_eq!(fc.cap, Some(4), "straight to the target");
    assert_eq!(fc.readings, vec![(next + 10 * MIN, 1.0)]);
}

#[test]
fn after_a_restart_the_average_since_the_window_opened_stands_in() {
    let mut f = Forecaster::default();
    let l = lim(90, 98);
    // One read 2 h in: 20 % used, 2 agents -> 10 %/h, 5 %/h per agent, 70 % left in 3 h.
    f.record(sample(T0 + 2 * HOUR, 20.0, 10.0, 2), &l, 6);
    let fc = f.forecast(&l, 6, T0 + 2 * HOUR).unwrap();
    let o = fc.five_hour.unwrap();
    assert!((o.burn - 10.0).abs() < 1e-9);
    assert!((o.at_reset - 50.0).abs() < 1e-9);
    assert!((o.allowed.unwrap() - 70.0 / 15.0).abs() < 1e-9);
    assert_eq!(fc.cap, Some(4));
    // Too early in the window for an average: no forecast of the 5-hour window.
    let mut f = Forecaster::default();
    f.record(sample(T0 + 10 * MIN, 5.0, 10.0, 2), &l, 6);
    let fc = f.forecast(&l, 6, T0 + 10 * MIN).unwrap();
    assert_eq!(fc.five_hour, None);
    assert_eq!(fc.cap, Some(6), "no estimate: no lower cap");
}

#[test]
fn the_pace_switch_turns_the_cap_off() {
    let mut f = Forecaster::default();
    let off = Limits {
        pace: false,
        ..lim(90, 98)
    };
    f.record(sample(T0 + 2 * HOUR, 80.0, 10.0, 4), &off, 4);
    let fc = f.forecast(&off, 4, T0 + 2 * HOUR).unwrap();
    assert_eq!(fc.cap, None);
    assert!(fc.five_hour.is_some(), "the forecast still shows");
}

#[test]
fn a_hold_that_is_off_aims_at_one_hundred() {
    assert_eq!(Kind::FiveHour.target(&lim(0, 98)), 100);
    assert_eq!(Kind::Week.target(&lim(90, -1)), 100);
    assert_eq!(Kind::Week.target(&lim(90, 98)), 98);
}

#[test]
fn idle_reads_keep_the_per_agent_rate() {
    let mut f = Forecaster::default();
    let l = lim(90, 98);
    run(&mut f, &l, 4, 0, HOUR, |t| 18.0 * hours(t), |_| 4);
    let before = f.per_agent[0].unwrap();
    run(&mut f, &l, 4, HOUR + 5 * MIN, 2 * HOUR, |_| 18.0, |_| 0);
    let after = f.per_agent[0].unwrap();
    assert!(after > 0.0 && after <= before, "{before} -> {after}");
}

#[test]
fn the_cap_is_an_estimate_only_once_an_agent_ran() {
    let l = lim(90, 98);
    let mut f = Forecaster::default();
    run(
        &mut f,
        &l,
        4,
        60 * MIN,
        90 * MIN,
        |t| hours(t) * 10.0,
        |_| 0,
    );
    let fc = f.forecast(&l, 4, T0 + 90 * MIN).unwrap();
    assert!(
        !fc.estimated,
        "no agent ran: the cap is the total by default"
    );
    assert_eq!(fc.cap, Some(4));
    run(
        &mut f,
        &l,
        4,
        95 * MIN,
        120 * MIN,
        |t| hours(t) * 10.0,
        |_| 1,
    );
    assert!(f.forecast(&l, 4, T0 + 120 * MIN).unwrap().estimated);
}

#[test]
fn the_estimate_survives_a_five_hour_reset() {
    let l = lim(90, 98);
    let mut f = Forecaster::default();
    run(&mut f, &l, 4, 0, HOUR, |t| 18.0 * hours(t), |_| 4);
    assert!(f.per_agent[0].is_some());
    // 30 s into the next 5-hour window, no week window: neither window has an outlook yet.
    let at = T0 + WINDOW_SECS + 30;
    let s = Sample {
        at,
        reading: Reading {
            five_hour: Some(Window {
                pct: 0.0,
                resets_at: T0 + 2 * WINDOW_SECS,
            }),
            week: None,
            day: None,
        },
        agents: 4,
    };
    f.record(s, &l, 4);
    let fc = f.forecast(&l, 4, at).unwrap();
    assert_eq!((fc.five_hour.as_ref(), fc.week.as_ref()), (None, None));
    assert!(fc.estimated, "a per-agent rate exists: agents have run");
    assert_eq!(
        fc.cap,
        Some(4),
        "right after a reset, with no estimate from either window, the cap is the `of` default, still estimated"
    );
}

#[test]
fn after_a_five_hour_reset_the_week_estimate_sets_the_cap_at_once() {
    let l = lim(90, 98);
    let mut f = Forecaster::default();
    // Four agents through the whole 5-hour window: the week climbs 2 %/h, 0.5 %/h per agent.
    let week = |t: i64| 40.0 + 2.0 * hours(t);
    let mut t = 0;
    while t < WINDOW_SECS {
        f.record(sample(T0 + t, 4.0 * hours(t), week(t), 4), &l, 6);
        t += 5 * MIN;
    }
    // 30 s into the next 5-hour window: no 5-hour outlook yet, but the week has one.
    let t = WINDOW_SECS + 30;
    let mut s = sample(T0 + t, 0.0, week(t), 4);
    s.reading.five_hour = Some(Window {
        pct: 0.0,
        resets_at: T0 + 2 * WINDOW_SECS,
    });
    f.record(s, &l, 6);
    let fc = f.forecast(&l, 6, T0 + t).unwrap();
    assert!(fc.five_hour.is_none());
    let allowed = fc.week.as_ref().and_then(|o| o.allowed).unwrap();
    assert!(allowed < 6.0, "{allowed}");
    assert_eq!(fc.bound, Some(Kind::Week));
    assert_eq!(
        fc.cap,
        Some(allowed.floor() as i64),
        "the week estimate, not the `of` default"
    );
}
