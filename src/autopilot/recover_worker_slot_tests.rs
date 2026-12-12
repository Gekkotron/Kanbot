//! Worker-block recovery waits for a free worker slot, and its last try is its own
//! (docs/BEHAVIOR.md, A.1.8, "Recovery of worker blocks").

use super::tests::{ERR, block, count, row, sweep, sweep_in};
use chrono::{TimeDelta, Utc};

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

/// A second card with its own recoverable worker block and a worker the sync released
/// (re-openable), in the same project as the setup's card.
fn second_blocked(s: &Setup) -> String {
    let id = s.f.card_in("demo", "second card", "in_progress", "normal");
    let w =
        s.f.worker(&id, "demo", WorkerState::Running, Some("/work/wt-2"));
    let me = format!("claude:{id}");
    s.f.ctx
        .store
        .write(|tx| {
            task_ops::move_to(
                tx,
                &id,
                "blocked",
                &me,
                Some(&format!("Blocked: {ERR}")),
                None,
                None,
            )?;
            release(tx, w)
        })
        .unwrap();
    id
}

/// What the sync's release writes: the state, the releaser and the end time.
fn release(tx: &rusqlite::Connection, worker: i64) -> crate::store::Result<()> {
    tx.execute(
        "UPDATE workers SET state='blocked', released_by='kanban-sync', ended=?2 WHERE id=?1",
        rusqlite::params![worker, crate::domain::time::now_iso()],
    )?;
    Ok(())
}

#[test]
fn two_due_worker_blocks_share_one_free_slot() {
    let s = setup();
    block(&s, &format!("Blocked: {ERR}"));
    s.f.ctx.store.write(|tx| release(tx, s.worker)).unwrap();
    let other = second_blocked(&s);
    let one = Caps {
        total: 4,
        per_project: 1,
    };
    assert!(sweep_in(&s, 0, &one, false).is_empty(), "not due yet");
    let moved = sweep_in(&s, 6, &one, false);
    assert_eq!(moved.len(), 1, "one slot, one card: {moved:?}");
    let left = if moved[0] == s.card { &other } else { &s.card };
    assert_eq!(s.f.status(left), "blocked");
    // With two slots, both go.
    let two = Caps {
        total: 4,
        per_project: 2,
    };
    assert_eq!(sweep_in(&s, 7, &two, false), vec![left.clone()]);
}

#[test]
fn a_blocked_prefix_of_any_case_is_dropped() {
    for p in ["Blocked:", "blocked:", "BLOCKED:", "  BlOcKeD:  "] {
        assert_eq!(
            without_prefix(&format!("{p} {ERR}\nBLOCKED: x")),
            format!("{ERR}\nx")
        );
    }
    assert_eq!(without_prefix("é blocked: x"), "é blocked: x");
    assert_eq!(without_prefix("Blocke"), "Blocke");
}

#[test]
fn a_worker_block_waits_on_the_holds_of_its_own_cli() {
    let s = setup();
    block(&s, &format!("Blocked: {ERR}"));
    sweep(&s, 0);
    let sweep_holding = |held: Provider| {
        let hold = move |p: Provider| (p == held).then(|| format!("held: {}", p.as_str()));
        let room = Room {
            caps: &Caps::default(),
            high: &[],
            projects: &[],
            hold: &hold,
        };
        recover_worker_blocks(&s.f.ctx, Utc::now() + TimeDelta::minutes(6), &room)
    };
    // The card's worker runs on Claude: a hold on Claude keeps it, one on Codex does not.
    assert!(sweep_holding(Provider::Claude).is_empty());
    assert_eq!(s.f.status(&s.card), "blocked");
    assert_eq!(sweep_holding(Provider::Codex), vec![s.card.clone()]);
}
