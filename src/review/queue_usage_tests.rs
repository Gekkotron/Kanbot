//! The usage hold in the review queue (T-523, docs/BEHAVIOR.md, A.2.2): while the Claude
//! usage is over a limit a review is queued instead of started, and nothing queued starts;
//! once the usage is back under it, the next tick starts it. A running review stays.

use super::*;
use crate::domain::time::format_iso;
use crate::review::fixture::Fx;
use crate::store::settings::current;

/// Make the gate read a usage answer: the 5-hour window at `p5` %, the week at 10 %.
fn read(fx: &Fx, p5: f64) {
    let t = |d: i64| format_iso(chrono::Utc::now() + chrono::Duration::seconds(d));
    fx.usage_src.set(Ok(format!(
        r#"{{"five_hour":{{"utilization":{p5},"resets_at":"{}"}},
            "seven_day":{{"utilization":10,"resets_at":"{}"}}}}"#,
        t(3600),
        t(86_400)
    )));
    let s = fx.store.read(current).unwrap();
    fx.usage.refresh(&s);
}

#[test]
fn a_review_is_queued_while_the_usage_is_over_the_limit() {
    let fx = Fx::new();
    fx.card("T-1");
    read(&fx, 95.0);
    assert_eq!(fx.submit("T-1"), Submitted::Queued);
    assert!(fx.spawned().is_empty());
    assert_eq!(fx.runs("T-1"), 0, "a held review uses no run");
}

#[test]
fn the_queue_drains_once_the_usage_limit_is_turned_off() {
    let fx = Fx::new();
    fx.card("T-1");
    read(&fx, 95.0);
    fx.submit("T-1");
    fx.svc.tick();
    assert!(fx.spawned().is_empty(), "still held");
    fx.set(&[("usage_hold_5h", 0)]);
    fx.svc.tick();
    assert_eq!(fx.spawned(), ["/opt/kanbot review T-1 button"]);
    assert_eq!(fx.runs("T-1"), 1);
}

#[test]
fn a_running_review_is_never_stopped() {
    let fx = Fx::new();
    fx.set(&[("max_reviewers", 2)]);
    for id in ["T-1", "T-2"] {
        fx.card(id);
    }
    assert_eq!(fx.submit("T-1"), Submitted::Started);
    read(&fx, 95.0);
    assert_eq!(fx.submit("T-2"), Submitted::Queued);
    fx.svc.tick();
    let jobs = fx.jobs();
    assert!(jobs[0].1, "T-1 still runs");
    assert!(!jobs[1].1, "T-2 waits");
    assert!(fx.fake.calls().iter().all(|c| !c.starts_with("kill")));
}

#[test]
fn an_unreadable_usage_holds_nothing() {
    let fx = Fx::new();
    fx.card("T-1");
    let s = fx.store.read(current).unwrap();
    fx.usage.refresh(&s);
    assert_eq!(fx.submit("T-1"), Submitted::Started);
}
