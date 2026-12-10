//! The load hold in the review queue (T-517, docs/BEHAVIOR.md, A.2.2): while the machine is
//! overloaded a review is queued instead of started, and nothing queued starts; once the
//! load drops, the next tick starts it. A running review is never stopped.

use super::*;
use crate::review::fixture::Fx;

#[test]
fn a_review_is_queued_while_the_load_is_too_high() {
    let fx = Fx::new();
    fx.set(&[("max_load", 20)]);
    fx.card("T-1");
    fx.load.set(Some(75.0));
    assert_eq!(fx.submit("T-1"), Submitted::Queued);
    assert!(fx.spawned().is_empty());
    assert_eq!(fx.runs("T-1"), 0, "a held review uses no run");
}

#[test]
fn the_queue_waits_for_the_load_to_drop_under_the_hysteresis() {
    let fx = Fx::new();
    fx.set(&[("max_load", 20)]);
    fx.card("T-1");
    fx.load.set(Some(75.0));
    fx.submit("T-1");
    fx.load.set(Some(18.0));
    fx.svc.tick();
    assert!(fx.spawned().is_empty(), "18 is under 20 but not under 16");
    fx.load.set(Some(12.0));
    fx.svc.tick();
    assert_eq!(fx.spawned(), ["/opt/kanbot review T-1 button"]);
    assert_eq!(fx.runs("T-1"), 1);
}

#[test]
fn a_running_review_is_never_stopped() {
    let fx = Fx::new();
    fx.set(&[("max_load", 20), ("max_reviewers", 2)]);
    for id in ["T-1", "T-2"] {
        fx.card(id);
    }
    assert_eq!(fx.submit("T-1"), Submitted::Started);
    fx.load.set(Some(75.0));
    assert_eq!(fx.submit("T-2"), Submitted::Queued);
    fx.svc.tick();
    let jobs = fx.jobs();
    assert_eq!(jobs[0].0, "T-1");
    assert!(jobs[0].1, "T-1 still runs");
    assert!(!jobs[1].1, "T-2 waits");
    assert!(fx.fake.calls().iter().all(|c| !c.starts_with("kill")));
}

#[test]
fn a_limit_of_zero_never_holds() {
    let fx = Fx::new();
    fx.set(&[("max_load", 0)]);
    fx.card("T-1");
    fx.load.set(Some(500.0));
    assert_eq!(fx.submit("T-1"), Submitted::Started);
}

#[test]
fn the_default_limit_is_twice_the_cpus() {
    let fx = Fx::new();
    fx.card("T-1");
    fx.card("T-2");
    fx.set(&[("max_reviewers", 2)]);
    fx.load.set(Some(16.0));
    assert_eq!(fx.submit("T-1"), Submitted::Started, "16 = 2 x 8 CPUs");
    fx.load.set(Some(16.5));
    assert_eq!(fx.submit("T-2"), Submitted::Queued);
}
