use super::*;
use crate::ext::usage::FakeUsage;

/// Unix seconds of the test's "now" (2027-01-15T08:00:00Z).
const NOW: i64 = 1_800_000_000;

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// An answer with the 5-hour window at `p5` % resetting in `in5` s and the week at `pw` %.
fn body(p5: f64, in5: i64, pw: f64) -> String {
    let t = |d: i64| format_iso(DateTime::from_timestamp(NOW + d, 0).unwrap());
    format!(
        r#"{{"five_hour":{{"utilization":{p5},"utilization_precise":{p5},"resets_at":"{}"}},
            "seven_day":{{"utilization":{pw},"resets_at":"{}"}}}}"#,
        t(in5),
        t(86_400)
    )
}

fn gate(r: Result<String, String>) -> (Arc<FakeUsage>, UsageGate, Hub) {
    let fake = Arc::new(FakeUsage::new(r));
    let hub = Hub::new();
    let g = UsageGate::new(Arc::clone(&fake) as Arc<dyn UsageSource>, hub.clone());
    (fake, g, hub)
}

fn limits(h5: i64, hw: i64, pace: bool) -> Settings {
    let mut s = Settings::defaults(None);
    s.usage_hold_5h = h5;
    s.usage_hold_week = hw;
    s.usage_pace = pace;
    s
}

#[test]
fn nothing_is_read_while_no_rule_is_on_and_nobody_looks() {
    let (fake, g, _h) = gate(Ok(body(10.0, 3600, 10.0)));
    g.refresh_at(&limits(0, 0, false), 0, Instant::now(), NOW);
    assert_eq!(fake.calls(), 0);
}

#[test]
fn a_rule_that_is_on_makes_it_read() {
    let (fake, g, _h) = gate(Ok(body(10.0, 3600, 10.0)));
    g.refresh_at(&limits(90, 0, false), 0, Instant::now(), NOW);
    assert_eq!(fake.calls(), 1);
}

#[test]
fn the_board_looking_makes_it_read_for_ten_minutes() {
    let (fake, g, _h) = gate(Ok(body(10.0, 3600, 10.0)));
    let s = limits(0, 0, false);
    let t0 = Instant::now();
    g.asked_at(t0);
    g.refresh_at(&s, 0, t0, NOW);
    assert_eq!(fake.calls(), 1);
    g.refresh_at(&s, 0, t0 + secs(300), NOW + 300);
    assert_eq!(fake.calls(), 2, "still within 10 minutes of the look");
    g.refresh_at(&s, 0, t0 + secs(601), NOW + 601);
    assert_eq!(fake.calls(), 2, "the look is older than 10 minutes");
}

#[test]
fn reads_are_five_minutes_apart_failures_included() {
    let (fake, g, _h) = gate(Err("boom".into()));
    let s = limits(90, 98, true);
    let t0 = Instant::now();
    g.refresh_at(&s, 0, t0, NOW);
    g.refresh_at(&s, 0, t0 + secs(299), NOW + 299);
    assert_eq!(fake.calls(), 1, "a failed read counts");
    g.refresh_at(&s, 0, t0 + secs(300), NOW + 300);
    assert_eq!(fake.calls(), 2);
}

#[test]
fn one_read_at_a_time() {
    let (fake, g, _h) = gate(Ok(body(10.0, 3600, 10.0)));
    g.busy.store(true, Ordering::SeqCst);
    g.refresh_at(&limits(90, 98, true), 0, Instant::now(), NOW);
    assert_eq!(fake.calls(), 0);
    g.busy.store(false, Ordering::SeqCst);
    g.refresh_at(&limits(90, 98, true), 0, Instant::now(), NOW);
    assert_eq!(fake.calls(), 1);
    assert!(!g.busy.load(Ordering::SeqCst), "released after the read");
}

#[test]
fn a_reading_holds_from_the_cache() {
    let (fake, g, _h) = gate(Ok(body(92.0, 3600, 10.0)));
    let s = limits(90, 98, true);
    let t0 = Instant::now();
    assert_eq!(
        g.hold_at(&s, t0, NOW),
        None,
        "unknown before the first read"
    );
    g.refresh_at(&s, 0, t0, NOW);
    assert_eq!(
        g.hold_at(&s, t0, NOW).as_deref(),
        Some("held: 5-hour usage 92% >= 90%")
    );
    assert_eq!(g.hold_at(&limits(0, 0, true), t0, NOW), None, "limits off");
    // After the reset the window counts as 0 %.
    assert_eq!(g.hold_at(&s, t0, NOW + 3601), None);
    assert_eq!(fake.calls(), 1, "hold never reads");
}

#[test]
fn the_agent_cap_comes_from_the_forecast() {
    // 20 % used 2 h into the window by one agent: 10 %/h, 70 % left for 3 h -> 2 agents.
    let (_f, g, _h) = gate(Ok(body(20.0, 3 * 3600, 10.0)));
    let mut s = limits(90, 98, true);
    s.max_workers_total = 4;
    let t0 = Instant::now();
    g.refresh_at(&s, 1, t0, NOW);
    let cap = g.cap_at(&s, 4, t0, NOW).expect("capped");
    assert_eq!((cap.cap, cap.of), (2, 4));
    assert_eq!(g.cap_at(&s, 2, t0, NOW), None, "not below a smaller total");
    assert_eq!(g.cap_at(&limits(90, 98, false), 4, t0, NOW), None);
}

#[test]
fn no_agents_running_gives_no_cap() {
    let (_f, g, _h) = gate(Ok(body(60.0, 3 * 3600, 10.0)));
    let s = limits(90, 98, true);
    let t0 = Instant::now();
    g.refresh_at(&s, 0, t0, NOW);
    assert_eq!(g.cap_at(&s, 4, t0, NOW), None, "no per-agent rate yet");
}

#[test]
fn a_new_reading_with_the_same_cap_publishes_nothing() {
    // One agent, 20 % then 21 % five minutes later: the wording moves, the cap does not.
    let (fake, g, hub) = gate(Ok(body(20.0, 3 * 3600, 10.0)));
    let mut live = hub.subscribe();
    let mut s = limits(90, 98, true);
    s.max_workers_total = 4;
    let t0 = Instant::now();
    g.refresh_at(&s, 1, t0, NOW);
    assert_eq!(
        live.try_recv().unwrap(),
        json!({"type": "autopilot"}),
        "a cap"
    );
    let before = g.cap_at(&s, 4, t0, NOW).unwrap();
    fake.set(Ok(body(21.0, 3 * 3600 - 300, 10.0)));
    g.refresh_at(&s, 1, t0 + secs(300), NOW + 300);
    let after = g.cap_at(&s, 4, t0 + secs(300), NOW + 300).unwrap();
    assert_eq!(after.cap, before.cap);
    assert_ne!(after.text, before.text);
    assert!(live.try_recv().is_err(), "same cap number, no change");
}

#[test]
fn a_reading_older_than_thirty_minutes_is_unknown() {
    let (_f, g, _h) = gate(Ok(body(99.0, 3600, 99.0)));
    let s = limits(90, 98, true);
    let t0 = Instant::now();
    g.refresh_at(&s, 0, t0, NOW);
    assert!(g.hold_at(&s, t0 + secs(1800), NOW + 1800).is_some());
    assert_eq!(g.hold_at(&s, t0 + secs(1801), NOW + 1801), None);
    assert_eq!(g.cap_at(&s, 4, t0 + secs(1801), NOW + 1801), None);
    let v = g.public_at(&s, t0 + secs(1801), NOW + 1801);
    assert_eq!(
        (v["five_hour"].clone(), v["week"].clone()),
        (Value::Null, Value::Null)
    );
    assert_eq!(v["hold"], Value::Null);
    assert_eq!(v["checked_at"], json!("2027-01-15T08:00:00+00:00"));
}

#[test]
fn the_five_hour_reset_comes_from_the_last_fresh_reading() {
    let (_f, g, _h) = gate(Ok(body(99.0, 7200, 10.0)));
    let s = limits(90, 98, true);
    let t0 = Instant::now();
    assert_eq!(g.five_hour_resets_at_at(t0), None, "unknown before a read");
    g.refresh_at(&s, 0, t0, NOW);
    assert_eq!(g.five_hour_resets_at_at(t0), Some(NOW + 7200));
    assert_eq!(g.five_hour_resets_at_at(t0 + secs(1800)), Some(NOW + 7200));
    assert_eq!(g.five_hour_resets_at_at(t0 + secs(1801)), None, "stale");
}

#[test]
fn an_error_is_kept_and_shown_and_holds_nothing() {
    let (fake, g, _h) = gate(Err("the Claude login has expired".into()));
    let s = limits(90, 98, true);
    let t0 = Instant::now();
    g.refresh_at(&s, 0, t0, NOW);
    assert_eq!(g.hold_at(&s, t0, NOW), None);
    let v = g.public_at(&s, t0, NOW);
    assert_eq!(v["error"], json!("the Claude login has expired"));
    assert_eq!(v["checked_at"], Value::Null);
    // A junk answer is an error too, and a later good one clears it and keeps the old one
    // while the next read fails.
    fake.set(Ok(body(50.0, 3600, 5.0)));
    g.refresh_at(&s, 0, t0 + secs(300), NOW + 300);
    assert_eq!(
        g.public_at(&s, t0 + secs(300), NOW + 300)["error"],
        Value::Null
    );
    fake.set(Ok("not json".into()));
    g.refresh_at(&s, 0, t0 + secs(600), NOW + 600);
    let v = g.public_at(&s, t0 + secs(600), NOW + 600);
    assert_eq!(v["error"], json!("unexpected usage answer"));
    assert_eq!(
        v["five_hour"]["pct"],
        json!(50.0),
        "the last good reading stays"
    );
}

#[test]
fn a_change_publishes_autopilot_and_only_a_change() {
    let (fake, g, hub) = gate(Ok(body(50.0, 3600, 10.0)));
    let mut live = hub.subscribe();
    let s = limits(90, 98, true);
    let t0 = Instant::now();
    g.refresh_at(&s, 0, t0, NOW);
    assert!(live.try_recv().is_err(), "no hold, no change");
    fake.set(Ok(body(95.0, 3600, 10.0)));
    g.refresh_at(&s, 0, t0 + secs(300), NOW + 300);
    assert_eq!(live.try_recv().unwrap(), json!({"type": "autopilot"}));
    g.refresh_at(&s, 0, t0 + secs(600), NOW + 600);
    assert!(live.try_recv().is_err(), "still the same hold");
    fake.set(Ok(body(20.0, 3600, 10.0)));
    g.refresh_at(&s, 0, t0 + secs(900), NOW + 900);
    assert_eq!(
        live.try_recv().unwrap(),
        json!({"type": "autopilot"}),
        "released"
    );
}

#[test]
fn public_has_the_documented_shape() {
    let (_f, g, _h) = gate(Ok(body(20.0, 3 * 3600, 18.25)));
    let mut s = limits(90, 98, true);
    s.max_workers_total = 4;
    let t0 = Instant::now();
    assert_eq!(
        g.public_at(&s, t0, NOW),
        json!({
            "five_hour": null, "week": null, "day": null, "hold": null, "cap": null, "forecast": null,
            "error": null, "checked_at": null,
            "limits": {"hold_5h": 90, "hold_week": 98, "pace": true, "auto": false},
        }),
        "before any read"
    );
    g.refresh_at(&s, 1, t0, NOW);
    assert_eq!(
        g.public_at(&s, t0, NOW),
        json!({
            "five_hour": {"pct": 20.0, "resets_at": "2027-01-15T11:00:00+00:00"},
            "week": {"pct": 18.3, "resets_at": "2027-01-16T08:00:00+00:00"},
            "day": null,
            "hold": null,
            "cap": {"cap": 2, "of": 4, "projected": 50.0,
                    "text": "5-hour usage on course for 50% at the reset (hold 90%, burn 10.0%/h): at most 2 of 4 agents"},
            "forecast": {
                "five_hour": {"pct": 20.0, "burn": 10.0, "at_reset": 50.0,
                              "resets_at": "2027-01-15T11:00:00+00:00", "hold": 90, "hold_at": null},
                "week": {"pct": 18.3, "burn": 0.13, "at_reset": 21.3,
                         "resets_at": "2027-01-16T08:00:00+00:00", "hold": 98, "hold_at": null},
                "day": null,
                "cap": 2, "of": 4, "bound": "5-hour", "target": 2, "estimated": true, "auto": false,
                "readings": [{"at": "2027-01-15T08:00:00+00:00", "pct": 20.0}],
            },
            "error": null,
            "checked_at": "2027-01-15T08:00:00+00:00",
            "limits": {"hold_5h": 90, "hold_week": 98, "pace": true, "auto": false},
        })
    );
}

#[test]
fn an_off_gate_never_holds() {
    let g = UsageGate::off();
    let s = limits(1, 1, true);
    g.asked();
    g.refresh(&s, 0);
    assert_eq!(g.hold(&s), None);
    assert_eq!(g.cap(&s, 4), None);
    assert_eq!(g.public(&s)["error"], json!("usage is not read here"));
}

/// Auto agents on, up to `max`, with the default manual total of 4.
fn auto(max: i64) -> Settings {
    let mut s = limits(90, 98, false);
    s.auto_agents = true;
    s.auto_agents_max = max;
    s
}

#[test]
fn auto_cap_goes_above_max_workers_total() {
    // Seven agents burn 12 %/h with 3 h left: room for far more than the ceiling of 8.
    let (fake, g, _h) = gate(Ok(body(0.0, 3 * 3600, 10.0)));
    let s = auto(8);
    let t0 = Instant::now();
    let mut caps = Vec::new();
    for k in 0..6 {
        let dt = 300 * k;
        fake.set(Ok(body(k as f64, 3 * 3600, 10.0)));
        g.refresh_at(&s, 7, t0 + secs(dt), NOW + dt as i64);
        let c = g.cap_at(&s, s.agent_ceiling(), t0 + secs(dt), NOW + dt as i64);
        let c = c.expect("auto agents always report a cap");
        assert_eq!(c.of, 8);
        caps.push(c.cap);
    }
    assert_eq!(
        caps,
        [4, 5, 6, 7, 8, 8],
        "from the start, one step per read"
    );
    assert!(!g.full(&s, 7), "a review may start below the auto cap");
}

#[test]
fn auto_public_shows_auto() {
    let (_f, g, _h) = gate(Ok(body(10.0, 3 * 3600, 10.0)));
    let s = auto(8);
    let t0 = Instant::now();
    g.refresh_at(&s, 0, t0, NOW);
    let v = g.public_at(&s, t0, NOW);
    assert_eq!(v["forecast"]["auto"], true);
    assert_eq!(v["limits"]["auto"], true);
    assert_eq!(v["limits"]["pace"], true, "auto agents imply the pace rule");
    assert_eq!(v["cap"]["cap"], 4, "no estimate yet: the start value");
    assert_eq!(v["cap"]["of"], 8);
    let off = limits(90, 98, true);
    let v = g.public_at(&off, t0, NOW);
    assert_eq!(v["forecast"]["auto"], false);
    assert_eq!(v["limits"]["auto"], false);
}

#[test]
fn the_log_lines_name_a_cli_that_is_not_claude() {
    let claude = UsageGate::off();
    assert_eq!(claude.tag(), "usage");
    let codex = UsageGate::new(Arc::new(NoUsage), Hub::new()).for_cli("Codex");
    assert_eq!(codex.tag(), "usage (Codex)");
}

#[test]
fn a_read_failure_and_the_recovery_get_one_log_line_each() {
    assert_eq!(read_error_change("usage", None, None), None);
    assert_eq!(
        read_error_change("usage", None, Some("usage request failed: HTTP 429")),
        Some("usage: read failed: usage request failed: HTTP 429".into())
    );
    assert_eq!(
        read_error_change("usage", Some("x"), Some("x")),
        None,
        "the same failure again says nothing"
    );
    assert_eq!(
        read_error_change("usage", Some("x"), Some("y")),
        Some("usage: read failed: y".into())
    );
    assert_eq!(
        read_error_change("usage", Some("x"), None),
        Some("usage: read again after a failure".into())
    );
    assert_eq!(
        read_error_change("usage (Codex)", None, Some("y")),
        Some("usage (Codex): read failed: y".into())
    );
}
