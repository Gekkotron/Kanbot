//! The usage gate in the dispatcher (T-523, docs/BEHAVIOR.md, A.1.6): above a usage limit no
//! Approved card is claimed (a forced start still goes, running workers stay); when the
//! forecast says fewer agents fit before the reset the total cap of the run is lower, and the
//! running reviews count in it (T-531).

use super::tests::{answer_creates, creates, enabled, se_list};
use super::*;
use crate::autopilot::testutil::Fixture;
use crate::domain::time::format_iso;
use crate::domain::worker::WorkerState;
use crate::store::workers;

/// A usage answer: the 5-hour window at `p5` % resetting in `in5` s, the week at `pw` %.
pub(super) fn answer(p5: f64, in5: i64, pw: f64) -> Result<String, String> {
    let t = |d: i64| format_iso(chrono::Utc::now() + chrono::Duration::seconds(d));
    Ok(format!(
        r#"{{"five_hour":{{"utilization":{p5},"resets_at":"{}"}},
            "seven_day":{{"utilization":{pw},"resets_at":"{}"}}}}"#,
        t(in5),
        t(86_400)
    ))
}

/// Read the usage now, as the background tick would, with the agents running now.
pub(super) fn read(f: &Fixture, r: Result<String, String>) {
    f.usage.set(r);
    let (s, agents) = f
        .ctx
        .store
        .read(|c| {
            Ok((
                store_settings::current(c)?,
                crate::usage::running_agents(c)?,
            ))
        })
        .unwrap();
    f.ctx.usage.claude.refresh(&s, agents);
}

/// Project `demo` with room for four workers, every create answered.
pub(super) fn board() -> Fixture {
    let f = Fixture::new();
    enabled(&f);
    f.settings(&[("max_workers_total", 4), ("max_workers_per_project", 4)]);
    let repo = f.project("demo", "normal");
    f.fake.on(
        "/fake/bin/se workspace list",
        se_list(&[(&repo, "se-demo")]),
    );
    answer_creates(&f);
    f
}

#[test]
fn no_card_starts_while_the_five_hour_usage_is_over_the_limit() {
    let f = board();
    let a = f.card_in("demo", "a", "approved", "normal");
    let b = f.card_in("demo", "b", "approved", "normal");
    read(&f, answer(95.0, 3600, 10.0));
    let r = run_dispatch(&f.ctx);
    assert_eq!(
        r.result,
        "held: 5-hour usage 95% >= 90% (2 card(s) waiting)"
    );
    assert_eq!(r.error, None, "a hold is not an error");
    assert!(creates(&f).is_empty());
    assert_eq!(
        (f.status(&a), f.status(&b)),
        ("approved".into(), "approved".into())
    );
}

#[test]
fn the_weekly_limit_holds_too_and_a_new_reading_releases_it() {
    let f = board();
    let a = f.card_in("demo", "a", "approved", "normal");
    read(&f, answer(10.0, 3600, 99.0));
    assert_eq!(
        run_dispatch(&f.ctx).result,
        "held: weekly usage 99% >= 98% (1 card(s) waiting)"
    );
    f.ctx
        .store
        .write(|tx| crate::store::settings::update_settings(tx, &[("usage_hold_week", 0)]))
        .unwrap();
    assert_eq!(run_dispatch(&f.ctx).result, format!("started {a}"));
}

#[test]
fn the_load_hold_wins_when_both_hold() {
    let f = board();
    f.settings(&[("max_load", 20)]);
    f.card_in("demo", "a", "approved", "normal");
    f.load.set(Some(75.0));
    read(&f, answer(95.0, 3600, 10.0));
    assert_eq!(
        run_dispatch(&f.ctx).result,
        "held: load 75.0 > 20 (1 card(s) waiting)"
    );
}

#[test]
fn running_workers_stay_and_a_forced_start_still_goes() {
    let f = board();
    let busy = f.card_in("demo", "busy", "in_progress", "normal");
    f.worker(&busy, "demo", WorkerState::Running, Some("/wt/busy"));
    let waiting = f.card_in("demo", "waiting", "approved", "critical");
    let forced = f.card_in("demo", "forced", "approved", "low");
    f.ctx.forced.add(&forced);
    read(&f, answer(95.0, 3600, 10.0));
    let r = run_dispatch(&f.ctx);
    assert_eq!(
        r.result,
        format!("started {forced}; held: 5-hour usage 95% >= 90% (1 card(s) waiting)")
    );
    assert_eq!(f.status(&waiting), "approved");
    let running = f.ctx.store.read(workers::running).unwrap();
    assert!(running.iter().any(|w| w.task_id == busy));
}

#[test]
fn an_unreadable_usage_holds_nothing() {
    let f = board();
    let a = f.card_in("demo", "a", "approved", "normal");
    read(&f, Err("no Claude login found: log in with claude".into()));
    assert_eq!(run_dispatch(&f.ctx).result, format!("started {a}"));
}

#[test]
fn the_forecast_lowers_the_total_cap() {
    let f = board();
    // One worker burnt 20 % in the first 2 h: 10 %/h per agent, 70 % left for 3 h -> 2 agents.
    let busy = f.card_in("demo", "busy", "in_progress", "normal");
    f.worker(&busy, "demo", WorkerState::Running, Some("/wt/busy"));
    let ids: Vec<String> = (0..4)
        .map(|i| f.card_in("demo", &format!("c{i}"), "approved", "normal"))
        .collect();
    read(&f, answer(20.0, 3 * 3600, 10.0));
    let r = run_dispatch(&f.ctx);
    assert_eq!(creates(&f).len(), 1);
    assert!(
        r.result.ends_with(
            "usage: 5-hour usage on course for 50% at the reset (hold 90%, burn 10.0%/h): at most 2 of 4 agents"
        ),
        "{}",
        r.result
    );
    assert!(r.result.starts_with("started "), "{}", r.result);
    let started = ids.iter().filter(|id| f.status(id) != "approved").count();
    assert_eq!(started, 1);
}

#[test]
fn running_reviews_take_their_share_of_the_cap() {
    let f = board();
    let busy = f.card_in("demo", "busy", "in_progress", "normal");
    f.worker(&busy, "demo", WorkerState::Running, Some("/wt/busy"));
    f.card_in("demo", "a", "approved", "normal");
    read(&f, answer(20.0, 3 * 3600, 10.0));
    // A review runs: 1 worker + 1 review fill the cap of 2.
    f.ctx
        .store
        .write(|tx| {
            crate::store::command_ops::insert_running(
                tx,
                crate::review::REVIEW_KEY,
                &busy,
                "review",
                "{}",
            )
        })
        .unwrap();
    assert_eq!(run_dispatch(&f.ctx).result, "nothing to start");
    assert!(creates(&f).is_empty());
}

#[test]
fn the_pace_rule_can_be_turned_off() {
    let f = board();
    f.settings(&[("usage_pace", 0)]);
    for i in 0..4 {
        f.card_in("demo", &format!("c{i}"), "approved", "normal");
    }
    let busy = f.card_in("demo", "busy", "in_progress", "normal");
    f.worker(&busy, "demo", WorkerState::Running, Some("/wt/busy"));
    read(&f, answer(20.0, 3 * 3600, 10.0));
    let r = run_dispatch(&f.ctx);
    assert_eq!(creates(&f).len(), 3, "up to the total of 4");
    assert!(!r.result.contains("usage:"), "{}", r.result);
}

#[test]
fn an_empty_queue_says_nothing_about_the_usage() {
    let f = board();
    let busy = f.card_in("demo", "busy", "in_progress", "normal");
    f.worker(&busy, "demo", WorkerState::Running, Some("/wt/busy"));
    read(&f, answer(20.0, 3 * 3600, 10.0));
    assert_eq!(run_dispatch(&f.ctx).result, "nothing to start");
}

/// Queue a review of `card`, as the review sweep or the button would.
pub(super) fn queue_review(f: &Fixture, card: &str) {
    f.ctx
        .store
        .write(|tx| {
            crate::store::command_ops::insert_queued(
                tx,
                crate::review::REVIEW_KEY,
                card,
                "review",
                "{}",
            )
        })
        .unwrap();
}

#[test]
fn queued_reviews_go_before_new_workers_under_the_cap() {
    let f = board();
    // One worker burnt 20 % in 2 h: a cap of 2 agents (see above).
    let busy = f.card_in("demo", "busy", "in_progress", "normal");
    f.worker(&busy, "demo", WorkerState::Running, Some("/wt/busy"));
    let a = f.card_in("demo", "a", "approved", "normal");
    let reviewed = f.card_in("demo", "rev", "testing", "normal");
    queue_review(&f, &reviewed);
    read(&f, answer(20.0, 3 * 3600, 10.0));
    let r = run_dispatch(&f.ctx);
    assert!(creates(&f).is_empty(), "the free slot is the review's");
    assert_eq!(f.status(&a), "approved");
    assert_eq!(
        r.result,
        "waiting for 1 queued review(s) first; usage: 5-hour usage on course for 50% at \
         the reset (hold 90%, burn 10.0%/h): at most 2 of 4 agents"
    );
}

#[test]
fn a_worker_starts_once_the_queued_reviews_fit() {
    let f = board();
    // Cap 2, no worker running: one queued review leaves one slot for a worker.
    let busy = f.card_in("demo", "busy", "in_progress", "normal");
    f.worker(&busy, "demo", WorkerState::Running, Some("/wt/busy"));
    read(&f, answer(20.0, 3 * 3600, 10.0));
    f.ctx
        .store
        .write(|tx| {
            tx.execute("DELETE FROM workers", [])?;
            Ok(())
        })
        .unwrap();
    let a = f.card_in("demo", "a", "approved", "normal");
    let reviewed = f.card_in("demo", "rev", "testing", "normal");
    queue_review(&f, &reviewed);
    let r = run_dispatch(&f.ctx);
    assert_eq!(creates(&f).len(), 1, "{}", r.result);
    assert!(
        r.result.starts_with(&format!("started {a}")),
        "{}",
        r.result
    );
}

#[test]
fn only_the_queued_reviews_that_can_start_hold_a_slot() {
    let f = board();
    f.settings(&[("max_reviewers", 1)]);
    // Cap 2, no worker running; three reviews queued but only one may run at a time.
    let busy = f.card_in("demo", "busy", "in_progress", "normal");
    f.worker(&busy, "demo", WorkerState::Running, Some("/wt/busy"));
    read(&f, answer(20.0, 3 * 3600, 10.0));
    f.ctx
        .store
        .write(|tx| {
            tx.execute("DELETE FROM workers", [])?;
            Ok(())
        })
        .unwrap();
    let a = f.card_in("demo", "a", "approved", "normal");
    let b = f.card_in("demo", "b", "approved", "normal");
    for i in 0..3 {
        let reviewed = f.card_in("demo", &format!("rev{i}"), "testing", "normal");
        queue_review(&f, &reviewed);
    }
    let r = run_dispatch(&f.ctx);
    assert_eq!(
        creates(&f).len(),
        1,
        "one slot is the review's: {}",
        r.result
    );
    assert_eq!(
        r.result,
        format!(
            "started {a}; waiting for 1 queued review(s) first; usage: 5-hour usage on \
             course for 50% at the reset (hold 90%, burn 10.0%/h): at most 2 of 4 agents"
        )
    );
    assert_eq!(f.status(&b), "approved");
}

#[test]
fn a_running_review_at_max_reviewers_reserves_nothing_for_the_queued_ones() {
    let f = board();
    f.settings(&[("max_reviewers", 1)]);
    // Cap 2, no worker running; one review runs (max_reviewers 1), two more wait behind it.
    let busy = f.card_in("demo", "busy", "in_progress", "normal");
    f.worker(&busy, "demo", WorkerState::Running, Some("/wt/busy"));
    read(&f, answer(20.0, 3 * 3600, 10.0));
    f.ctx
        .store
        .write(|tx| {
            tx.execute("DELETE FROM workers", [])?;
            crate::store::command_ops::insert_running(
                tx,
                crate::review::REVIEW_KEY,
                &busy,
                "review",
                "{}",
            )
        })
        .unwrap();
    for i in 0..2 {
        let reviewed = f.card_in("demo", &format!("rev{i}"), "testing", "normal");
        queue_review(&f, &reviewed);
    }
    let a = f.card_in("demo", "a", "approved", "normal");
    let r = run_dispatch(&f.ctx);
    assert_eq!(creates(&f).len(), 1, "{}", r.result);
    assert!(
        r.result.starts_with(&format!("started {a}")),
        "{}",
        r.result
    );
}

#[test]
fn without_the_pace_rule_queued_reviews_do_not_hold_workers() {
    let f = board();
    f.settings(&[("usage_pace", 0)]);
    let busy = f.card_in("demo", "busy", "in_progress", "normal");
    f.worker(&busy, "demo", WorkerState::Running, Some("/wt/busy"));
    for i in 0..4 {
        f.card_in("demo", &format!("c{i}"), "approved", "normal");
    }
    let reviewed = f.card_in("demo", "rev", "testing", "normal");
    queue_review(&f, &reviewed);
    read(&f, answer(20.0, 3 * 3600, 10.0));
    let r = run_dispatch(&f.ctx);
    assert_eq!(creates(&f).len(), 3, "up to the total of 4: {}", r.result);
}
