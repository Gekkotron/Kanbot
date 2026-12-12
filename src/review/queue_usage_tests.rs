//! The usage hold in the review queue (T-523, docs/BEHAVIOR.md, A.2.2): while the Claude
//! usage is over a limit a review is queued instead of started, and nothing queued starts;
//! once the usage is back under it, the next tick starts it. A running review stays. While
//! the forecast caps the agents, workers and reviews together stay under the cap (T-531).

use super::*;
use crate::domain::settings::Settings;
use crate::domain::time::format_iso;
use crate::review::fixture::Fx;
use crate::store::settings::current;

/// Make the gate read a usage answer: the 5-hour window at `p5` %, the week at 10 %.
fn read(fx: &Fx, p5: f64) {
    read_at(fx, p5, 3600);
}

/// The same with the 5-hour window resetting in `resets_in` s.
fn read_at(fx: &Fx, p5: f64, resets_in: i64) {
    let t = |d: i64| format_iso(chrono::Utc::now() + chrono::Duration::seconds(d));
    fx.usage_src.set(Ok(format!(
        r#"{{"five_hour":{{"utilization":{p5},"resets_at":"{}"}},
            "seven_day":{{"utilization":10,"resets_at":"{}"}}}}"#,
        t(resets_in),
        t(86_400)
    )));
    let (s, agents) = fx
        .store
        .read(|c| Ok((current(c)?, crate::usage::running_agents(c)?)))
        .unwrap();
    fx.usage.refresh(&s, agents);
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
    fx.usage.refresh(&s, 0);
    assert_eq!(fx.submit("T-1"), Submitted::Started);
}

#[test]
fn reviews_wait_while_workers_and_reviews_fill_the_cap() {
    let fx = Fx::new();
    fx.set(&[("max_reviewers", 3), ("max_workers_total", 4)]);
    for id in ["T-1", "T-2"] {
        fx.card(id);
    }
    // One worker burnt 20 % in the first 2 h: 10 %/h per agent, 70 % left for 3 h -> 2 agents.
    fx.store
        .write(|tx| {
            crate::store::workers::insert(
                tx,
                &crate::store::workers::NewWorker::claim("T-1", "demo", "2027-01-01T00:00:00Z"),
            )
        })
        .unwrap();
    read_at(&fx, 20.0, 3 * 3600);
    assert_eq!(
        fx.submit("T-1"),
        Submitted::Started,
        "1 worker + 1 review = 2"
    );
    assert_eq!(fx.submit("T-2"), Submitted::Queued, "the cap is full");
    fx.svc.tick();
    assert_eq!(fx.spawned(), ["/opt/kanbot review T-1 button"]);
    // The pace rule off: the review starts on the next tick.
    fx.set(&[("usage_pace", 0)]);
    fx.svc.tick();
    assert_eq!(fx.spawned().len(), 2);
}

fn gemini_over_its_hold(fx: &Fx) {
    let t = |d: i64| format_iso(chrono::Utc::now() + chrono::Duration::seconds(d));
    fx.gemini_src.set(Ok(format!(
        r#"{{"five_hour":{{"utilization":95,"resets_at":"{}"}}}}"#,
        t(3600)
    )));
    let s = fx.store.read(current).unwrap();
    fx.svc.usage.gemini.refresh(&s, 0);
}

fn set_provider(fx: &Fx, key: &str, value: &str) {
    fx.store
        .write(|tx| crate::store::settings::set_text_settings(tx, &[(key, Some(value))]))
        .unwrap();
}

#[test]
fn review_waits_on_its_reviewer_gate() {
    let fx = Fx::new();
    fx.card("T-1");
    set_provider(&fx, "review_provider", "gemini");
    gemini_over_its_hold(&fx);
    assert_eq!(fx.submit("T-1"), Submitted::Queued);
    assert!(fx.spawned().is_empty());
    // The claude gate is free, but the reviewer is gemini: the queue stays held.
    fx.svc.tick();
    assert!(fx.spawned().is_empty());
}

#[test]
fn review_waits_on_its_fixer_gate_too() {
    let fx = Fx::new();
    fx.card("T-1");
    set_provider(&fx, "fix_provider", "gemini");
    gemini_over_its_hold(&fx);
    assert_eq!(fx.submit("T-1"), Submitted::Queued);
}

#[test]
fn a_held_claude_gate_does_not_stop_a_gemini_review() {
    let fx = Fx::new();
    fx.card("T-1");
    set_provider(&fx, "review_provider", "gemini");
    set_provider(&fx, "fix_provider", "gemini");
    read(&fx, 95.0);
    assert!(fx.usage.hold(&Settings::defaults(None)).is_some());
    assert_eq!(fx.submit("T-1"), Submitted::Started);
}

#[test]
fn the_runs_own_reviewer_wins_over_the_setting() {
    let fx = Fx::new();
    fx.card("T-1");
    set_provider(&fx, "review_provider", "gemini");
    gemini_over_its_hold(&fx);
    // This run is claude's (and so is the fixer): the held gemini gate is not its gate.
    let out = fx
        .svc
        .submit_with_reviewer(
            "T-1",
            "default",
            "t",
            Mode::Button,
            false,
            Some(crate::domain::provider::Provider::Claude),
        )
        .unwrap();
    assert_eq!(out, Submitted::Started);
}
