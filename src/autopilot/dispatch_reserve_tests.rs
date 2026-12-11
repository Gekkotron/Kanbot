//! A card moved back from a worker block holds its slot against the queue (docs/BEHAVIOR.md,
//! A.1.8, "Recovery of worker blocks").

use super::tests::{answer_creates, creates, enabled, se_list};
use super::*;
use crate::autopilot::testutil::Fixture;
use crate::domain::worker::WorkerState;
use crate::store::task_ops;

#[test]
fn a_card_moved_back_keeps_its_slot_from_an_approved_card() {
    let f = Fixture::new();
    enabled(&f);
    f.settings(&[("max_workers_total", 4), ("max_workers_per_project", 1)]);
    let repo = f.project("demo", "normal");
    let blocked = f.card_in("demo", "blocked one", "in_progress", "normal");
    // The blocked card's worker was released by the sync, so no row is `running`.
    let w = f.worker(&blocked, "demo", WorkerState::Running, Some("/work/wt-9"));
    let me = format!("claude:{blocked}");
    f.ctx
        .store
        .write(|tx| {
            task_ops::move_to(
                tx,
                &blocked,
                "blocked",
                &me,
                Some("Blocked: API Error: Connection error."),
                None,
                None,
            )?;
            tx.execute(
                "UPDATE workers SET state='blocked', released_by='kanban-sync', ended=?2 \
                 WHERE id=?1",
                rusqlite::params![w, crate::domain::time::now_iso()],
            )?;
            Ok(())
        })
        .unwrap();
    f.fake.on(
        "/fake/bin/se workspace list",
        se_list(&[(&repo, "se-demo")]),
    );
    answer_creates(&f);
    // The first run records the wait; then an Approved card shows up, and the second run, once
    // the wait is due, moves the blocked card back: it keeps the project's only slot.
    assert_eq!(
        run_dispatch_at(&f.ctx, Utc::now()).result,
        "nothing to start"
    );
    let waiting = f.card_in("demo", "waiting one", "approved", "critical");
    let r = run_dispatch_at(&f.ctx, Utc::now() + chrono::TimeDelta::minutes(6));
    assert_eq!(r.error, None);
    assert_eq!(f.status(&blocked), "in_progress", "{}", r.result);
    assert_eq!(f.status(&waiting), "approved", "the slot is taken");
    assert!(creates(&f).is_empty());
    assert!(r.result.contains("tried again"), "{}", r.result);
}

#[test]
fn a_card_moved_back_keeps_its_slot_in_the_next_run_before_the_sync() {
    let f = Fixture::new();
    enabled(&f);
    f.settings(&[("max_workers_total", 4), ("max_workers_per_project", 1)]);
    let repo = f.project("demo", "normal");
    let blocked = f.card_in("demo", "blocked one", "in_progress", "normal");
    let w = f.worker(&blocked, "demo", WorkerState::Running, Some("/work/wt-9"));
    let me = format!("claude:{blocked}");
    f.ctx
        .store
        .write(|tx| {
            task_ops::move_to(
                tx,
                &blocked,
                "blocked",
                &me,
                Some("Blocked: API Error: Connection error."),
                None,
                None,
            )?;
            tx.execute(
                "UPDATE workers SET state='blocked', released_by='kanban-sync', ended=?2 \
                 WHERE id=?1",
                rusqlite::params![w, crate::domain::time::now_iso()],
            )?;
            Ok(())
        })
        .unwrap();
    f.fake.on(
        "/fake/bin/se workspace list",
        se_list(&[(&repo, "se-demo")]),
    );
    answer_creates(&f);
    run_dispatch_at(&f.ctx, Utc::now());
    let r = run_dispatch_at(&f.ctx, Utc::now() + chrono::TimeDelta::minutes(6));
    assert_eq!(f.status(&blocked), "in_progress", "{}", r.result);
    // A person approves a card before the sync has re-opened the moved card's worker: the
    // next run still counts that worker, so the project's only slot stays taken.
    let waiting = f.card_in("demo", "waiting one", "approved", "critical");
    let r = run_dispatch_at(&f.ctx, Utc::now() + chrono::TimeDelta::minutes(7));
    assert_eq!(r.error, None);
    assert_eq!(
        f.status(&waiting),
        "approved",
        "the slot is taken: {}",
        r.result
    );
    assert!(creates(&f).is_empty());
}
