//! One usage gate per CLI in the dispatcher (T-611, docs/BEHAVIOR.md, A.1.6): the workers
//! wait on the gate of the worker agent only.

use super::tests::creates;
use super::usage_tests::{answer, board};
use super::*;
use crate::autopilot::testutil::Fixture;

fn set_worker(f: &Fixture, provider: &str) {
    f.ctx
        .store
        .write(|tx| {
            crate::store::settings::set_text_settings(tx, &[("worker_provider", Some(provider))])
        })
        .unwrap();
}

/// Let `gate` read what its fake source answers now.
fn read_into(gate: &crate::usage::UsageGate, f: &Fixture) {
    let s = f.ctx.store.read(crate::store::settings::current).unwrap();
    gate.refresh(&s, 0);
}

#[test]
fn dispatcher_waits_on_the_worker_gate() {
    let f = board();
    set_worker(&f, "codex");
    f.card_in("demo", "a", "approved", "normal");
    f.codex_usage.set(answer(95.0, 3600, 10.0));
    read_into(&f.ctx.usage.codex, &f);
    let r = run_dispatch(&f.ctx);
    assert_eq!(
        r.result,
        "held: Codex 5-hour usage 95% >= 90% (1 card(s) waiting)"
    );
    assert!(creates(&f).is_empty());
}

#[test]
fn claude_hold_does_not_stop_codex_workers() {
    let f = board();
    set_worker(&f, "codex");
    f.card_in("demo", "a", "approved", "normal");
    f.usage.set(answer(95.0, 3600, 10.0));
    read_into(&f.ctx.usage.claude, &f);
    assert!(f.ctx.usage.claude.hold(&Settings::defaults(None)).is_some());
    let r = run_dispatch(&f.ctx);
    assert!(r.result.starts_with("started"), "{}", r.result);
    assert_eq!(creates(&f).len(), 1);
}
