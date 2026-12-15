//! A start block on a usage limit waits on the usage of the CLI its retry will start on: the
//! worker setting's (T-611, docs/BEHAVIOR.md, A.1.8).

use chrono::{TimeDelta, Utc};

use super::*;
use crate::autopilot::testutil::Fixture;
use crate::ext::usage::FakeUsage;
use crate::usage::UsageGate;

/// A card the autopilot blocked on a usage limit, its recovery row made, workers on `cli`.
fn blocked(cli: &str) -> (Fixture, String) {
    let f = Fixture::new();
    f.settings(&[("autopilot_enabled", 1)]);
    f.project("demo", "normal");
    let card = f.card_in("demo", "card", "approved", "normal");
    f.ctx
        .store
        .write(|tx| {
            store_settings::set_text_settings(tx, &[("worker_provider", Some(cli))])?;
            task_ops::move_to(
                tx,
                &card,
                "blocked",
                AUTOPILOT_ACTOR,
                Some("autopilot: could not start a worker: You've hit your usage limit"),
                None,
                None,
            )
        })
        .unwrap();
    assert!(recover_start_blocks(&f.ctx, Utc::now()).is_empty());
    (f, card)
}

/// `gate` reads its 5-hour usage at 95 %, over the hold.
fn over_limit(f: &Fixture, source: &FakeUsage, gate: &UsageGate) {
    let t = |d: i64| crate::domain::time::format_iso(Utc::now() + TimeDelta::seconds(d));
    source.set(Ok(format!(
        r#"{{"five_hour":{{"utilization":95.0,"resets_at":"{}"}},
            "seven_day":{{"utilization":1.0,"resets_at":"{}"}}}}"#,
        t(3600),
        t(86_400)
    )));
    gate.refresh(&f.ctx.store.read(store_settings::current).unwrap(), 0);
}

#[test]
fn the_claude_usage_does_not_hold_a_start_on_codex() {
    let (f, card) = blocked("codex");
    over_limit(&f, &f.usage, &f.ctx.usage.claude);
    let due = Utc::now() + TimeDelta::hours(6);
    assert_eq!(recover_start_blocks(&f.ctx, due), vec![card.clone()]);
    assert_eq!(f.status(&card), "approved");
}

#[test]
fn the_worker_cli_usage_holds_its_start() {
    let (f, card) = blocked("codex");
    over_limit(&f, &f.codex_usage, &f.ctx.usage.codex);
    let due = Utc::now() + TimeDelta::hours(6);
    assert!(recover_start_blocks(&f.ctx, due).is_empty());
    assert_eq!(f.status(&card), "blocked");
}
