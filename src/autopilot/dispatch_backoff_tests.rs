//! The failed-start loop of T-388 and its back-off (docs/BEHAVIOR.md, A.1.8, step 4).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::tests::{creates, enabled, se_list};
use super::*;
use crate::autopilot::backoff::Backoff;
use crate::autopilot::testutil::Fixture;
use crate::ext::cmd::CmdOutput;
use crate::hooks::Hooks;
use crate::live::{Hub, Tail};
use crate::store::{task_ops, workers};

const FORBIDDEN: &str = "se worktree create must run from a verified super.engineering-launched \
                         agent session (forbidden)";

#[derive(Default)]
struct Wakes(Mutex<u32>);

impl Hooks for Wakes {
    fn wake_dispatcher(&self) {
        *self.0.lock().unwrap() += 1;
    }
}

fn board(n: usize) -> (Fixture, Vec<String>) {
    let f = Fixture::new();
    enabled(&f);
    let repo = f.project("demo", "normal");
    f.settings(&[("max_workers_total", 50), ("max_workers_per_project", 50)]);
    let cards = (0..n)
        .map(|i| f.card_in("demo", &format!("card {i}"), "approved", "normal"))
        .collect();
    f.fake.on(
        "/fake/bin/se workspace list",
        se_list(&[(&repo, "se-demo")]),
    );
    (f, cards)
}

#[test]
fn a_failing_se_costs_one_attempt_per_card_per_pass_and_wakes_nobody() {
    let (f, cards) = board(5);
    f.fake.on(
        "/fake/bin/se worktree create",
        CmdOutput::fail(1, "no capacity"),
    );
    let wakes = Arc::new(Wakes::default());
    let mut tail = Tail::new(&f.ctx.store, Hub::new(), wakes.clone(), vec![]).unwrap();

    let r = run_dispatch(&f.ctx);
    assert!(r.error.is_some());
    assert_eq!(creates(&f).len(), 5, "one attempt per card");
    // the autopilot's own moves back to Approved are in the history, and wake nobody
    tail.poll(true).unwrap();
    assert_eq!(*wakes.0.lock().unwrap(), 0, "no re-wake: that was the loop");
    // the pass that the old wake-up would have started right away
    run_dispatch(&f.ctx);
    assert_eq!(creates(&f).len(), 5, "the back-off leaves the cards alone");
    for id in &cards {
        assert_eq!(f.status(id), "approved");
    }
    // a person approving a card still wakes the dispatcher
    f.ctx
        .store
        .write(|tx| {
            task_ops::move_to(tx, &cards[0], "backlog", "alice", None, None, None)?;
            task_ops::move_to(tx, &cards[0], "approved", "alice", None, None, None)
        })
        .unwrap();
    tail.poll(true).unwrap();
    assert_eq!(*wakes.0.lock().unwrap(), 1);
}

fn history_rows(f: &Fixture, id: &str) -> i64 {
    f.ctx
        .store
        .read(|c| {
            Ok(c.query_row(
                "SELECT COUNT(*) FROM task_history WHERE task_id=?1",
                [id],
                |r| r.get(0),
            )?)
        })
        .unwrap()
}

#[test]
fn passes_inside_the_window_neither_retry_nor_comment() {
    let (f, cards) = board(1);
    f.fake.on(
        "/fake/bin/se worktree create",
        CmdOutput::fail(1, "no capacity"),
    );
    let id = &cards[0];
    run_dispatch(&f.ctx);
    let failures = |f: &Fixture| {
        f.comments(id)
            .iter()
            .filter(|(_, c)| c.starts_with("autopilot: could not start a worker"))
            .count()
    };
    assert_eq!(failures(&f), 1);
    let rows = history_rows(&f, id);
    // the sync runs the dispatcher at least every 60 s: ten passes stay inside the window
    for _ in 0..10 {
        run_dispatch(&f.ctx);
    }
    assert_eq!(creates(&f).len(), 1, "no retry before the window ends");
    assert_eq!(failures(&f), 1, "no comment per pass");
    assert_eq!(history_rows(&f, id), rows, "no history row at all");
    assert_eq!(f.status(id), "approved");
}

#[test]
fn the_third_failure_in_a_row_blocks_the_card() {
    let (mut f, cards) = board(1);
    f.ctx.backoff = Arc::new(Backoff::new(Duration::ZERO));
    f.fake.on(
        "/fake/bin/se worktree create",
        CmdOutput::fail(1, "no capacity"),
    );
    let id = &cards[0];
    for pass in 1..=2 {
        run_dispatch(&f.ctx);
        assert_eq!(f.status(id), "approved", "pass {pass}");
    }
    let r = run_dispatch(&f.ctx);
    assert_eq!(f.status(id), "blocked");
    assert_eq!(
        f.comments(id).pop().unwrap().1,
        "autopilot: could not start a worker 3 times in a row: \
         se worktree create failed (1): no capacity"
    );
    assert!(r.error.is_some());
    assert!(f.ctx.store.read(workers::running).unwrap().is_empty());
    assert_eq!(creates(&f).len(), 3);
    run_dispatch(&f.ctx);
    assert_eq!(creates(&f).len(), 3, "a blocked card is never retried");
}

#[test]
fn a_success_resets_the_failure_count() {
    let (mut f, cards) = board(1);
    f.ctx.backoff = Arc::new(Backoff::new(Duration::ZERO));
    f.fake
        .once("/fake/bin/se worktree create", CmdOutput::fail(1, "boom"));
    f.fake
        .once("/fake/bin/se worktree create", CmdOutput::fail(1, "boom"));
    run_dispatch(&f.ctx);
    run_dispatch(&f.ctx);
    let wt = f.dir.path().join("wt-ok");
    f.fake.on(
        "/fake/bin/se worktree create",
        CmdOutput::ok(serde_json::json!({"path": wt}).to_string()),
    );
    f.fake.on("/fake/bin/se layout run", CmdOutput::ok("{}"));
    f.fake.on("git -C", CmdOutput::ok("b"));
    assert_eq!(run_dispatch(&f.ctx).result, format!("started {}", cards[0]));
    assert!(!f.ctx.backoff.skip(&cards[0]));
    assert_eq!(f.status(&cards[0]), "analyst");
}

#[test]
fn a_refusal_stops_the_pass_and_is_the_pass_error() {
    let (f, cards) = board(3);
    f.fake.on(
        "/fake/bin/se worktree create",
        CmdOutput::fail(3, FORBIDDEN),
    );
    let r = run_dispatch(&f.ctx);
    assert_eq!(creates(&f).len(), 1, "the pass stops at the first refusal");
    let err = r.error.expect("last_error is set");
    assert!(err.contains("forbidden"), "{err}");
    for id in &cards {
        assert_eq!(f.status(id), "approved");
        assert!(
            f.comments(id)
                .iter()
                .all(|(_, c)| !c.contains("could not start")),
            "no failure comment on any card"
        );
    }
    assert!(f.ctx.store.read(workers::running).unwrap().is_empty());
}

#[test]
fn a_provider_refusal_names_the_cli_and_is_not_retried_inside_the_window() {
    let (f, cards) = board(1);
    f.ctx
        .store
        .write(|tx| {
            crate::store::settings::set_text_settings(tx, &[("worker_provider", Some("gemini"))])
        })
        .unwrap();
    f.fake.on(
        "/fake/bin/se layout run",
        CmdOutput::fail(
            3,
            "provider 'gemini' is not enabled for this workspace (validation_failed)",
        ),
    );
    super::tests::answer_creates(&f);
    let r = run_dispatch(&f.ctx);
    let error = r.error.unwrap();
    assert!(
        error.contains(
            "Gemini CLI is not enabled in super.engineering: install it and turn it on \
             there, or pick another worker agent in Settings"
        ),
        "{error}"
    );
    assert_eq!(
        f.status(&cards[0]),
        "approved",
        "the card is back, not blocked"
    );
    run_dispatch(&f.ctx);
    assert_eq!(creates(&f).len(), 1, "the next pass leaves the card alone");
}
