//! Auto agents in the dispatcher (T-623, docs/BEHAVIOR.md, A.1.6): the forecast sets the
//! total cap up to `auto_agents_max`, the board's per-project default no longer limits it,
//! and without a fresh reading at most the start value runs.

use super::tests::{answer_creates, creates, enabled, se_list};
use super::usage_tests::{answer, read};
use super::*;
use crate::autopilot::testutil::Fixture;
use crate::domain::worker::WorkerState;
use crate::store::projects::{self, ProjectPatch};

/// Project `demo` with the default per-project cap of 2, auto agents on up to 8.
fn board(total: i64) -> Fixture {
    let f = Fixture::new();
    enabled(&f);
    f.settings(&[
        ("max_workers_total", total),
        ("max_workers_per_project", 2),
        ("auto_agents", 1),
        ("auto_agents_max", 8),
    ]);
    let repo = f.project("demo", "normal");
    f.fake.on(
        "/fake/bin/se workspace list",
        se_list(&[(&repo, "se-demo")]),
    );
    answer_creates(&f);
    f
}

fn approved(f: &Fixture, n: usize) {
    for i in 0..n {
        f.card_in("demo", &format!("c{i}"), "approved", "normal");
    }
}

#[test]
fn auto_without_reading_starts_at_most_start() {
    let f = board(4);
    approved(&f, 10);
    let r = run_dispatch(&f.ctx);
    assert_eq!(creates(&f).len(), 4, "{}", r.result);
    assert!(!r.result.contains("usage:"), "{}", r.result);
}

#[test]
fn auto_after_a_read_error_starts_at_most_start() {
    let f = board(3);
    approved(&f, 10);
    read(&f, Err("no Claude login found: log in with claude".into()));
    assert_eq!(creates(&f).len(), 0);
    run_dispatch(&f.ctx);
    assert_eq!(creates(&f).len(), 3);
}

#[test]
fn auto_lifts_per_project_default() {
    // Start 6. One worker burnt 8 % in 2 h: 4 %/h per agent, 82 % left for 3 h -> 6.8.
    let f = board(6);
    let busy = f.card_in("demo", "busy", "in_progress", "normal");
    f.worker(&busy, "demo", WorkerState::Running, Some("/wt/busy"));
    approved(&f, 10);
    read(&f, answer(8.0, 3 * 3600, 10.0));
    let r = run_dispatch(&f.ctx);
    assert_eq!(creates(&f).len(), 5, "six with the busy one: {}", r.result);
    assert!(
        r.result.ends_with(
            "usage: 5-hour usage on course for 20% at the reset (hold 90%, burn 4.0%/h): at most 6 of 8 agents"
        ),
        "{}",
        r.result
    );
}

#[test]
fn auto_keeps_project_override() {
    let f = board(4);
    f.ctx
        .store
        .write(|tx| {
            projects::update(
                tx,
                "demo",
                &ProjectPatch {
                    max_workers: Some(Some(1)),
                    ..Default::default()
                },
            )
        })
        .unwrap();
    approved(&f, 10);
    run_dispatch(&f.ctx);
    assert_eq!(creates(&f).len(), 1);
}
