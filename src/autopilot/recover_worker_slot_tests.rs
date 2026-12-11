//! Worker-block recovery waits for a free worker slot, and its last try is its own
//! (docs/BEHAVIOR.md, A.1.8, "Recovery of worker blocks").

use super::tests::{ERR, block, count, row, sweep, sweep_in};
use super::*;
use crate::autopilot::caps::Caps;
use crate::autopilot::sync_fixture::*;

#[test]
fn a_due_worker_block_waits_for_a_free_slot() {
    let s = setup();
    block(&s, &format!("Blocked: {ERR}"));
    sweep(&s, 0);
    let before = row(&s).unwrap();
    // Another card's worker fills the project's only slot.
    let other = s.f.card_in("demo", "other", "in_progress", "normal");
    s.f.worker(&other, "demo", WorkerState::Running, Some("/work/wt-2"));
    let full = Caps {
        total: 4,
        per_project: 1,
    };
    assert!(sweep_in(&s, 6, &full, false).is_empty());
    assert_eq!(s.f.status(&s.card), "blocked");
    assert_eq!(row(&s).unwrap(), before, "no try counted, next_at kept");
    assert_eq!(count(&s, "↻ trying again"), 0);
    // The board cap and a hold stop it too.
    let board = Caps {
        total: 1,
        per_project: 4,
    };
    assert!(sweep_in(&s, 6, &board, false).is_empty());
    assert!(sweep_in(&s, 6, &Caps::default(), true).is_empty());
    assert_eq!(s.f.status(&s.card), "blocked");
    // A slot frees up: the next pass moves it.
    s.f.ctx
        .store
        .write(|tx| {
            tx.execute("UPDATE workers SET state='done' WHERE task_id=?1", [&other])?;
            Ok(())
        })
        .unwrap();
    assert_eq!(sweep_in(&s, 7, &full, false), vec![s.card.clone()]);
    assert_eq!(s.f.status(&s.card), "in_progress");
}

#[test]
fn a_start_try_does_not_continue_a_worker_block_episode() {
    let s = setup();
    block(&s, &format!("Blocked: {ERR}"));
    sweep(&s, 0);
    sweep(&s, 6);
    assert_eq!(row(&s).unwrap().tries, 1);
    // That episode is old; a start block of the same card was tried again just now (the same
    // comment, but a move to Approved).
    s.f.ctx
        .store
        .write(|tx| {
            tx.execute(
                "UPDATE task_history SET ts='2026-12-01T00:00:00+00:00' \
                 WHERE task_id=?1 AND comment LIKE '↻ trying again%'",
                [&s.card],
            )?;
            tx.execute(
                "UPDATE recovery SET started_at='2026-12-01T00:00:00+00:00'",
                [],
            )?;
            let me = crate::domain::actor::AUTOPILOT_ACTOR;
            task_ops::move_to(
                tx,
                &s.card,
                "blocked",
                me,
                Some("autopilot: start"),
                None,
                None,
            )?;
            task_ops::move_to(
                tx,
                &s.card,
                "approved",
                me,
                Some(&try_comment(1, ERR)),
                None,
                None,
            )
        })
        .unwrap();
    s.f.ctx
        .store
        .write(|tx| {
            let w = format!("claude:{}", s.card);
            task_ops::move_to(tx, &s.card, "analyst", &w, None, None, None)?;
            task_ops::move_to(
                tx,
                &s.card,
                "blocked",
                &w,
                Some("Blocked: API Error: Connection error."),
                None,
                None,
            )
        })
        .unwrap();
    sweep(&s, 0);
    assert_eq!(row(&s).unwrap().tries, 0, "a new episode");
    assert_eq!(count(&s, "↻ waiting"), 2);
}
