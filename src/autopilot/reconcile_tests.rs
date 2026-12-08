use super::*;
use crate::autopilot::testutil::Fixture;

const OLD: &str = "2026-12-01T00:00:00+00:00";

#[test]
fn cards_back_in_approved_or_backlog_are_cancelled() {
    let f = Fixture::new();
    let back = f.card("back", "approved");
    let parked = f.card("parked", "backlog");
    let busy = f.card("busy", "in_progress");
    let ids: Vec<i64> = [&back, &parked, &busy]
        .iter()
        .map(|c| f.worker(c, "default", WorkerState::Running, None))
        .collect();
    let mut released = reconcile(&f.ctx).unwrap();
    released.sort();
    assert_eq!(released, [back.clone(), parked.clone()]);
    let row = f.worker_row(ids[0]);
    assert_eq!(row.state, WorkerState::Cancelled);
    assert_eq!(row.released_by.as_deref(), Some("autopilot"));
    assert!(row.ended.is_some());
    assert_eq!(f.worker_row(ids[2]).state, WorkerState::Running);
    assert!(reconcile(&f.ctx).unwrap().is_empty(), "idempotent");
}

fn gone_worker(f: &Fixture, status: &str, gone_since: Option<&str>) -> (String, i64) {
    let card = f.card("x", status);
    let id = f.worker(&card, "default", WorkerState::Running, Some("/work/wt-9"));
    if let Some(t) = gone_since {
        f.ctx
            .store
            .write(|tx| worker_ops::set_gone_since(tx, id, Some(t)))
            .unwrap();
    }
    (card, id)
}

#[test]
fn a_worker_gone_for_fifteen_minutes_blocks_its_card() {
    let f = Fixture::new();
    let (card, id) = gone_worker(&f, "in_progress", Some(OLD));
    assert_eq!(block_dead(&f.ctx).unwrap(), std::slice::from_ref(&card));
    assert_eq!(f.status(&card), "blocked");
    let last = f.comments(&card).pop().unwrap();
    assert_eq!(last.0, "autopilot");
    assert_eq!(
        last.1,
        "autopilot: the worker is gone (no agent in /work/wt-9 for 15 min)"
    );
    let row = f.worker_row(id);
    assert_eq!(
        (row.state, row.released_by.as_deref()),
        (WorkerState::Blocked, Some("autopilot"))
    );
}

#[test]
fn a_recently_gone_or_found_worker_is_left_alone() {
    let f = Fixture::new();
    let recent = crate::domain::time::format_iso(Utc::now() - chrono::Duration::seconds(60));
    let (c1, _) = gone_worker(&f, "in_progress", Some(&recent));
    let (c2, _) = gone_worker(&f, "in_progress", None);
    assert!(block_dead(&f.ctx).unwrap().is_empty());
    assert_eq!(f.status(&c1), "in_progress");
    assert_eq!(f.status(&c2), "in_progress");
}

#[test]
fn only_cards_still_in_analyst_or_in_progress_are_blocked() {
    let f = Fixture::new();
    let (testing, t_id) = gone_worker(&f, "testing", Some(OLD));
    let (analyst, _) = gone_worker(&f, "analyst", Some(OLD));
    assert_eq!(block_dead(&f.ctx).unwrap(), [analyst]);
    assert_eq!(f.status(&testing), "testing");
    assert_eq!(f.worker_row(t_id).state, WorkerState::Running);
}

#[test]
fn a_claim_that_never_got_a_worktree_is_blocked_after_the_same_time() {
    let f = Fixture::new();
    let card = f.card("stuck", "analyst");
    let id = f.worker(&card, "default", WorkerState::Running, None);
    assert_eq!(
        block_dead(&f.ctx).unwrap(),
        std::slice::from_ref(&card),
        "started long ago"
    );
    assert!(
        f.comments(&card)
            .pop()
            .unwrap()
            .1
            .starts_with("autopilot: the worker never started")
    );
    assert_eq!(f.worker_row(id).state, WorkerState::Blocked);
    // a claim made just now is a start in flight
    let fresh = f.card("fresh", "analyst");
    let mut w = crate::store::workers::NewWorker::claim(&fresh, "default", &now_iso());
    w.worktree = None;
    f.ctx.store.write(|tx| workers::insert(tx, &w)).unwrap();
    assert!(block_dead(&f.ctx).unwrap().is_empty());
}
