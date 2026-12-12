//! The sync's recovery of a worker stopped on a usage limit or an API error (T-595,
//! docs/BEHAVIOR.md, A.1.4): the waiting state is stored, so a restart keeps it.

use super::*;
use crate::autopilot::resume::{GoneStep, step_for};
use crate::autopilot::sync_fixture::*;
use crate::autopilot::testutil::Fixture;
use crate::domain::time::{format_iso, parse_iso};
use crate::store::{recovery, settings};
use chrono::{Duration, Utc};

const CONN: &str = "API Error: Connection error.";

fn stop_row(s: &Setup) -> Option<recovery::Episode> {
    s.f.ctx
        .store
        .read(|c| recovery::get(c, &s.card, recovery::PATH_WORKER_STOP))
        .unwrap()
}

/// The usage as the gate reads it: the 5-hour window at `p5` % resetting in `in5` s.
fn usage(f: &Fixture, p5: f64, in5: i64) {
    let t = |d: i64| format_iso(Utc::now() + Duration::seconds(d));
    f.usage.set(Ok(format!(
        r#"{{"five_hour":{{"utilization":{p5},"resets_at":"{}"}},
            "seven_day":{{"utilization":10,"resets_at":"{}"}}}}"#,
        t(in5),
        t(86_400)
    )));
    let (st, agents) = f
        .ctx
        .store
        .read(|c| Ok((settings::current(c)?, crate::usage::running_agents(c)?)))
        .unwrap();
    f.ctx.usage.claude.refresh(&st, agents);
}

/// The back-off or the reset has passed: the stored try is due a minute ago.
fn due(s: &Setup) {
    let mut row = stop_row(s).expect("a waiting row");
    row.next_at = Some(format_iso(Utc::now() - Duration::seconds(60)));
    s.f.ctx.store.write(|tx| recovery::put(tx, &row)).unwrap();
}

fn limit_text(reset_in: i64) -> String {
    format!(
        "Claude AI usage limit reached|{}",
        Utc::now().timestamp() + reset_in
    )
}

fn set(w: &LiveWorker, state: &str, text: &str) {
    *w.lock().unwrap() = (state.into(), text.into());
}

#[test]
fn a_worker_stopped_on_a_usage_limit_resumes_after_the_reset() {
    let s = setup();
    usage(&s.f, 95.0, 3600);
    let text = limit_text(3600);
    let _worker = live_worker(&s, "idle", &text);
    run_sync(&s.f.ctx);
    assert!(sends(&s).is_empty(), "it waits for the reset");
    let row = stop_row(&s).unwrap();
    assert_eq!((row.class.as_str(), row.tries), ("usage_limit", 0));
    let next = parse_iso(row.next_at.as_deref().unwrap()).unwrap();
    assert!(
        next >= Utc::now() + Duration::seconds(3600 + 120 - 30),
        "{next}"
    );
    assert!(
        s.f.comments(&s.card)
            .iter()
            .any(|(a, t)| a == "autopilot" && t.starts_with("↻ waiting: usage limit"))
    );
    // the reset passed, but the usage is still over the limit; then the hold is off
    due(&s);
    run_sync(&s.f.ctx);
    assert!(sends(&s).is_empty(), "held");
    s.f.settings(&[("usage_hold_5h", 0)]);
    run_sync(&s.f.ctx);
    let sent = sends(&s);
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains(crate::domain::stopped::RESUME_PROMPT));
    let row = stop_row(&s).unwrap();
    assert_eq!((row.tries, row.next_at), (1, None));
    assert_eq!(
        s.f.comments(&s.card).last().unwrap().1,
        format!("↻ resumed after: {text}")
    );
}

#[test]
fn the_same_kind_twice_is_resumed_twice() {
    let s = setup();
    let worker = live_worker(&s, "idle", CONN);
    run_sync(&s.f.ctx);
    assert_eq!(sends(&s).len(), 1);
    set(&worker, "working", "on it");
    run_sync(&s.f.ctx);
    set(&worker, "idle", CONN);
    run_sync(&s.f.ctx);
    assert_eq!(sends(&s).len(), 1, "the second one waits the back-off");
    due(&s);
    run_sync(&s.f.ctx);
    assert_eq!(sends(&s).len(), 2);
    assert_eq!(stop_row(&s).unwrap().tries, 2);
}

/// Date the card's history (the `↻ resumed after` comment among it) `secs` ago.
fn history_at(s: &Setup, secs: i64) {
    let ts = format_iso(Utc::now() - Duration::seconds(secs));
    s.f.ctx
        .store
        .write(|tx| {
            tx.execute(
                "UPDATE task_history SET ts=?2 WHERE task_id=?1",
                rusqlite::params![s.card, ts],
            )?;
            Ok(())
        })
        .unwrap();
}

#[test]
fn a_stop_hours_after_the_last_resume_starts_a_new_episode() {
    let s = setup();
    let worker = live_worker(&s, "idle", CONN);
    run_sync(&s.f.ctx);
    assert_eq!(sends(&s).len(), 1);
    // the episode started 3 hours ago, but its last resume was an hour ago: it continues
    let old = format_iso(Utc::now() - Duration::seconds(3 * 3600));
    let mut row = stop_row(&s).unwrap();
    (row.started_at, row.noted_at) = (old.clone(), old.clone());
    s.f.ctx.store.write(|tx| recovery::put(tx, &row)).unwrap();
    history_at(&s, 3600);
    set(&worker, "working", "on it");
    run_sync(&s.f.ctx);
    set(&worker, "idle", CONN);
    run_sync(&s.f.ctx);
    assert_eq!(sends(&s).len(), 1, "the back-off holds");
    assert_eq!(stop_row(&s).unwrap().started_at, old);
    // the last resume is 3 hours old: the worker ran one long turn since, a new episode
    history_at(&s, 3 * 3600);
    set(&worker, "working", "on it");
    run_sync(&s.f.ctx);
    set(&worker, "idle", CONN);
    run_sync(&s.f.ctx);
    assert_eq!(sends(&s).len(), 2, "tried at once");
    let row = stop_row(&s).unwrap();
    assert_eq!(row.tries, 1);
    assert!(row.started_at > old);
    let comments = s.f.comments(&s.card);
    let waiting = comments
        .iter()
        .filter(|(a, t)| a == "autopilot" && t.starts_with("↻ waiting: network error"));
    assert_eq!(waiting.count(), 2, "a new waiting note");
}

#[test]
fn a_permanent_error_clears_the_wait() {
    let s = setup();
    let worker = live_worker(&s, "idle", &limit_text(3600));
    run_sync(&s.f.ctx);
    assert!(stop_row(&s).is_some());
    set(&worker, "idle", "API Error: 401 authentication_error");
    run_sync(&s.f.ctx);
    assert!(stop_row(&s).is_none() && sends(&s).is_empty());
}

#[test]
fn stop_wait_survives_a_restart() {
    let mut s = setup();
    let _worker = live_worker(&s, "idle", &limit_text(3600));
    run_sync(&s.f.ctx);
    let before = stop_row(&s).unwrap();
    s.f.restart();
    run_sync(&s.f.ctx);
    assert!(sends(&s).is_empty(), "still waiting after the restart");
    assert_eq!(stop_row(&s).unwrap().next_at, before.next_at);
    due(&s);
    run_sync(&s.f.ctx);
    assert_eq!(sends(&s).len(), 1);
}

#[test]
fn a_usage_stop_does_not_count_as_a_gone_resume() {
    let s = setup();
    let worker = live_worker(&s, "idle", &limit_text(3600));
    // more resumes than a gone worker is allowed
    for _ in 0..6 {
        set(&worker, "working", "on it");
        run_sync(&s.f.ctx);
        set(&worker, "idle", &limit_text(3600));
        run_sync(&s.f.ctx);
        due(&s);
        run_sync(&s.f.ctx);
    }
    assert_eq!(sends(&s).len(), 6);
    let wt = s.f.dir.path().join("wt-on-disk");
    std::fs::create_dir_all(&wt).unwrap();
    let gone = format_iso(Utc::now() - Duration::seconds(16 * 60));
    s.f.ctx
        .store
        .write(|tx| {
            tx.execute(
                "UPDATE workers SET worktree=?2, gone_since=?3 WHERE id=?1",
                rusqlite::params![s.worker, wt.to_string_lossy(), gone],
            )?;
            Ok(())
        })
        .unwrap();
    let w = s.f.worker_row(s.worker);
    assert_eq!(
        step_for(&s.f.ctx, &w).unwrap(),
        Some(GoneStep::Resume(1)),
        "the usage resumes are not gone resumes"
    );
}
