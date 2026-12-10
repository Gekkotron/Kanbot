//! The load hold in the dispatcher (T-517, docs/BEHAVIOR.md, A.1.6): while the machine is
//! overloaded no Approved card is claimed, a forced start still goes, running workers stay,
//! and the status line says why the cards wait.

use super::tests::{answer_creates, creates, enabled, se_list};
use super::*;
use crate::autopilot::testutil::Fixture;
use crate::domain::worker::WorkerState;
use crate::store::workers;

/// Project `demo` with room for three workers, `max_load` 20 and every create answered.
fn board() -> Fixture {
    let f = Fixture::new();
    enabled(&f);
    f.settings(&[
        ("max_workers_total", 3),
        ("max_workers_per_project", 3),
        ("max_load", 20),
    ]);
    let repo = f.project("demo", "normal");
    f.fake.on(
        "/fake/bin/se workspace list",
        se_list(&[(&repo, "se-demo")]),
    );
    answer_creates(&f);
    f
}

#[test]
fn no_card_starts_while_the_load_is_above_the_limit() {
    let f = board();
    let a = f.card_in("demo", "a", "approved", "normal");
    let b = f.card_in("demo", "b", "approved", "normal");
    f.load.set(Some(75.0));
    let r = run_dispatch(&f.ctx);
    assert_eq!(r.result, "held: load 75.0 > 20 (2 card(s) waiting)");
    assert_eq!(r.error, None, "a hold is not an error");
    assert!(creates(&f).is_empty());
    assert_eq!(f.status(&a), "approved");
    assert_eq!(f.status(&b), "approved");
}

#[test]
fn cards_start_once_the_load_drops_under_the_hysteresis() {
    let f = board();
    let a = f.card_in("demo", "a", "approved", "normal");
    f.load.set(Some(75.0));
    run_dispatch(&f.ctx);
    f.load.set(Some(18.0));
    let r = run_dispatch(&f.ctx);
    assert_eq!(
        r.result,
        "held: load 18.0, resumes below 16.0 (1 card(s) waiting)"
    );
    f.load.set(Some(10.0));
    assert_eq!(run_dispatch(&f.ctx).result, format!("started {a}"));
    assert_eq!(f.status(&a), "analyst");
}

#[test]
fn running_workers_are_never_stopped() {
    let f = board();
    let busy = f.card_in("demo", "busy", "in_progress", "normal");
    f.worker(&busy, "demo", WorkerState::Running, Some("/wt/busy"));
    f.card_in("demo", "a", "approved", "normal");
    f.load.set(Some(75.0));
    run_dispatch(&f.ctx);
    let running: Vec<_> = f.ctx.store.read(workers::running).unwrap();
    assert_eq!(running.len(), 1);
    assert_eq!(running[0].task_id, busy);
    assert_eq!(f.status(&busy), "in_progress");
}

#[test]
fn a_forced_start_still_goes() {
    let f = board();
    let waiting = f.card_in("demo", "waiting", "approved", "critical");
    let forced = f.card_in("demo", "forced", "approved", "low");
    f.ctx.forced.add(&forced);
    f.load.set(Some(75.0));
    let r = run_dispatch(&f.ctx);
    assert_eq!(
        r.result,
        format!("started {forced}; held: load 75.0 > 20 (1 card(s) waiting)")
    );
    assert_eq!(f.status(&waiting), "approved");
}

#[test]
fn an_empty_queue_says_nothing_about_the_load() {
    let f = board();
    f.load.set(Some(75.0));
    assert_eq!(run_dispatch(&f.ctx).result, "nothing to start");
}

#[test]
fn a_limit_of_zero_is_off() {
    let f = board();
    f.settings(&[("max_load", 0)]);
    let a = f.card_in("demo", "a", "approved", "normal");
    f.load.set(Some(500.0));
    assert_eq!(run_dispatch(&f.ctx).result, format!("started {a}"));
}
