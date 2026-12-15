//! A worker stopped on a usage limit waits on the usage of its own CLI, the one of its row,
//! not on Claude's (T-649, docs/BEHAVIOR.md, A.1.4).

use chrono::{Duration, Utc};

use crate::autopilot::sync::run_sync;
use crate::autopilot::sync_fixture::*;
use crate::autopilot::testutil::Fixture;
use crate::domain::time::{format_iso, parse_iso};
use crate::ext::usage::FakeUsage;
use crate::store::{recovery, settings};
use crate::usage::UsageGate;

const LIMIT: &str = "You've hit your usage limit.";

/// `gate` reads its 5-hour usage at `pct` % resetting in `in5` s.
fn read(f: &Fixture, source: &FakeUsage, gate: &UsageGate, pct: f64, in5: i64) {
    let t = |d: i64| format_iso(Utc::now() + Duration::seconds(d));
    source.set(Ok(format!(
        r#"{{"five_hour":{{"utilization":{pct},"resets_at":"{}"}},
            "seven_day":{{"utilization":10,"resets_at":"{}"}}}}"#,
        t(in5),
        t(86_400)
    )));
    gate.refresh(&f.ctx.store.read(settings::current).unwrap(), 0);
}

fn next_at(s: &Setup) -> chrono::DateTime<Utc> {
    let row =
        s.f.ctx
            .store
            .read(|c| recovery::get(c, &s.card, recovery::PATH_WORKER_STOP))
            .unwrap()
            .expect("a waiting row");
    assert_eq!(row.class, "usage_limit");
    parse_iso(row.next_at.as_deref().unwrap()).unwrap()
}

fn due(s: &Setup) {
    let mut row =
        s.f.ctx
            .store
            .read(|c| recovery::get(c, &s.card, recovery::PATH_WORKER_STOP))
            .unwrap()
            .unwrap();
    row.next_at = Some(format_iso(Utc::now() - Duration::seconds(60)));
    s.f.ctx.store.write(|tx| recovery::put(tx, &row)).unwrap();
}

fn codex_stopped() -> Setup {
    let s = setup();
    set_provider(&s, "codex");
    agent_rules_of(&s, "codex", "idle", LIMIT);
    s
}

#[test]
fn a_codex_worker_waits_for_the_codex_five_hour_reset() {
    let s = codex_stopped();
    read(&s.f, &s.f.codex_usage, &s.f.ctx.usage.codex, 95.0, 3 * 3600);
    run_sync(&s.f.ctx);
    assert!(sends(&s).is_empty(), "it waits for the reset");
    assert!(next_at(&s) >= Utc::now() + Duration::seconds(3 * 3600 - 30));
}

#[test]
fn a_claude_reset_or_hold_does_not_delay_a_codex_worker() {
    let s = codex_stopped();
    read(&s.f, &s.f.usage, &s.f.ctx.usage.claude, 95.0, 3 * 3600);
    run_sync(&s.f.ctx);
    assert!(
        next_at(&s) < Utc::now() + Duration::seconds(3600),
        "the plain back-off, not Claude's reset"
    );
    due(&s);
    run_sync(&s.f.ctx);
    assert_eq!(
        sends(&s).len(),
        1,
        "Claude's hold does not hold a codex resume"
    );
}
