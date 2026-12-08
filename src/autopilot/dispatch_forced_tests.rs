//! Forced starts (T-389, docs/BEHAVIOR.md, A.1.8): a card a person asked to start goes
//! first and ignores the caps, the hold rule and the back-off window.

use super::tests::{creates, enabled, se_list};
use super::*;
use crate::autopilot::testutil::Fixture;
use crate::domain::worker::WorkerState;
use crate::ext::cmd::CmdOutput;
use crate::store::{task_ops, workers};

/// A board with project `demo` (cap: one worker in all) and a create that always works.
fn board() -> Fixture {
    let (f, repo) = bare();
    listed(&f, &repo);
    starts_work(&f);
    f
}

/// The board without any answer from `se` yet; the repo path.
fn bare() -> (Fixture, String) {
    let f = Fixture::new();
    enabled(&f);
    let repo = f.project("demo", "normal");
    f.settings(&[("max_workers_total", 1), ("max_workers_per_project", 1)]);
    (f, repo)
}

fn listed(f: &Fixture, repo: &str) {
    f.fake
        .on("/fake/bin/se workspace list", se_list(&[(repo, "se-demo")]));
}

fn starts_work(f: &Fixture) {
    let wt = f.dir.path().join("wt-forced");
    f.fake.on(
        "/fake/bin/se worktree create",
        CmdOutput::ok(serde_json::json!({"path": wt}).to_string()),
    );
    f.fake.on("/fake/bin/se layout run", CmdOutput::ok("{}"));
    f.fake.on("git -C", CmdOutput::ok("b"));
}

fn running(f: &Fixture) -> Vec<String> {
    f.ctx
        .store
        .read(workers::running)
        .unwrap()
        .into_iter()
        .map(|w| w.task_id)
        .collect()
}

#[test]
fn a_forced_card_starts_when_every_slot_is_taken() {
    let f = board();
    let busy = f.card_in("demo", "busy", "in_progress", "normal");
    f.worker(&busy, "demo", WorkerState::Running, Some("/wt/busy"));
    let waiting = f.card_in("demo", "waiting", "approved", "critical");
    let forced = f.card_in("demo", "forced", "approved", "low");
    f.ctx.forced.add(&forced);

    let r = run_dispatch(&f.ctx);

    assert_eq!(r.result, format!("started {forced}"));
    assert_eq!(f.status(&forced), "analyst");
    assert_eq!(
        f.status(&waiting),
        "approved",
        "the caps still hold the rest"
    );
    assert_eq!(running(&f), [busy, forced.clone()]);
    assert!(!f.ctx.forced.contains(&forced), "the request is used up");
}

#[test]
fn forced_cards_go_before_the_pick_order() {
    let f = board();
    let crit = f.card_in("demo", "critical", "approved", "critical");
    let low = f.card_in("demo", "low", "approved", "low");
    f.ctx.forced.add(&low);

    run_dispatch(&f.ctx);

    assert_eq!(f.status(&low), "analyst");
    assert_eq!(
        f.status(&crit),
        "approved",
        "the forced worker fills the only slot"
    );
    assert_eq!(creates(&f).len(), 1);
}

#[test]
fn a_forced_card_skips_the_back_off_window() {
    let f = board();
    let id = f.card_in("demo", "retry", "approved", "normal");
    f.ctx.backoff.record_failure(&id);
    assert_eq!(run_dispatch(&f.ctx).result, "nothing to start");
    f.ctx.forced.add(&id);
    assert_eq!(run_dispatch(&f.ctx).result, format!("started {id}"));
}

#[test]
fn a_request_for_a_card_that_left_approved_is_dropped() {
    let f = board();
    let id = f.card_in("demo", "moved", "approved", "normal");
    f.ctx.forced.add(&id);
    f.ctx
        .store
        .write(|tx| task_ops::move_to(tx, &id, "backlog", "alice", None, None, None))
        .unwrap();

    run_dispatch(&f.ctx);

    assert!(!f.ctx.forced.contains(&id));
    assert!(creates(&f).is_empty());
}

#[test]
fn a_refusal_keeps_the_request_for_the_next_run() {
    let (f, repo) = bare();
    listed(&f, &repo);
    f.fake.on(
        "/fake/bin/se worktree create",
        CmdOutput::fail(3, "not allowed (forbidden)"),
    );
    let id = f.card_in("demo", "forced", "approved", "normal");
    f.ctx.forced.add(&id);

    let r = run_dispatch(&f.ctx);

    assert!(r.error.is_some());
    assert_eq!(f.status(&id), "approved");
    assert!(f.ctx.forced.contains(&id), "tried first again next run");
}

#[test]
fn a_forced_card_of_a_project_with_a_problem_waits() {
    let (f, _repo) = bare();
    f.fake.on(
        "/fake/bin/se workspace list",
        se_list(&[("/elsewhere", "x")]),
    );
    starts_work(&f);
    let id = f.card_in("demo", "forced", "approved", "normal");
    f.ctx.forced.add(&id);

    assert_eq!(run_dispatch(&f.ctx).result, "nothing to start");

    assert_eq!(f.status(&id), "approved");
    assert!(
        f.ctx.forced.contains(&id),
        "starts once the problem is fixed"
    );
}
