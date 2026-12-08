//! Releasing the workers whose card is finished (docs/BEHAVIOR.md, A.1.6, "Auto-release").

use super::{Ctx, es};
use crate::domain::actor::SYNC_RELEASER;
use crate::domain::time::now_iso;
use crate::domain::worker::WorkerState;
use crate::store::tasks::{self, Task};
use crate::store::{worker_ops, workers};

/// The release state of a card's worker, `None` while it may still be working: `testing`
/// counts as done only with a PR link; `blocked` stays blocked; `uat`, `done` and
/// `cancelled` are done.
pub fn finished_state(card: &Task) -> Option<WorkerState> {
    match card.status.as_str() {
        "testing" => card
            .links
            .iter()
            .any(|l| l.type_ == "pr" && !l.value.is_empty())
            .then_some(WorkerState::Done),
        "blocked" => Some(WorkerState::Blocked),
        "uat" | "done" | "cancelled" => Some(WorkerState::Done),
        _ => None,
    }
}

/// Release every running worker whose card is finished, `released_by` `kanban-sync`. A
/// card that cannot be read keeps its worker. Each row is read and released in one
/// transaction. Returns `(card id, state)` for the rows released.
pub fn release_finished(ctx: &Ctx) -> Result<Vec<(String, WorkerState)>, String> {
    let running = ctx.store.read(workers::running).map_err(es)?;
    let mut released = Vec::new();
    for w in running {
        let done = ctx.store.write(|tx| {
            let Some(card) = tasks::get(tx, &ctx.att_dir, &w.task_id, Some(0))? else {
                return Ok(None);
            };
            let Some(state) = finished_state(&card) else {
                return Ok(None);
            };
            let ok = worker_ops::release(tx, w.id, state, SYNC_RELEASER, &now_iso())?;
            Ok(ok.then_some(state))
        });
        match done {
            Ok(Some(state)) => released.push((w.task_id.clone(), state)),
            Ok(None) => {}
            Err(e) => tracing::warn!(
                "sync: {}: cannot read the card, worker kept: {e}",
                w.task_id
            ),
        }
    }
    Ok(released)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::autopilot::testutil::Fixture;
    use crate::store::task_ops;

    #[test]
    fn release_rules_by_card_status() {
        let f = Fixture::new();
        let cases = [
            ("blocked", WorkerState::Blocked),
            ("uat", WorkerState::Done),
            ("done", WorkerState::Done),
            ("cancelled", WorkerState::Done),
        ];
        for (status, want) in cases {
            let id = f.card(status, status);
            let w = f.worker(&id, "default", WorkerState::Running, Some("/wt"));
            let out = release_finished(&f.ctx).unwrap();
            assert_eq!(out, [(id.clone(), want)], "{status}");
            let row = f.worker_row(w);
            assert_eq!(row.state, want);
            assert_eq!(row.released_by.as_deref(), Some("kanban-sync"));
            assert!(row.ended.is_some());
        }
    }

    #[test]
    fn testing_needs_a_pr_link_and_working_cards_keep_their_worker() {
        let f = Fixture::new();
        let testing = f.card("t", "testing");
        let working = f.card("w", "in_progress");
        let w1 = f.worker(&testing, "default", WorkerState::Running, None);
        let w2 = f.worker(&working, "default", WorkerState::Running, None);
        assert!(release_finished(&f.ctx).unwrap().is_empty());
        f.ctx
            .store
            .write(|tx| task_ops::add_link(tx, &testing, "pr", "https://github.com/o/r/pull/1"))
            .unwrap();
        let out = release_finished(&f.ctx).unwrap();
        assert_eq!(out, [(testing, WorkerState::Done)]);
        assert_eq!(f.worker_row(w1).state, WorkerState::Done);
        assert_eq!(f.worker_row(w2).state, WorkerState::Running);
    }

    #[test]
    fn approved_and_backlog_are_left_to_the_dispatcher() {
        let f = Fixture::new();
        for s in ["approved", "backlog", "analyst"] {
            let id = f.card(s, s);
            f.worker(&id, "default", WorkerState::Running, None);
        }
        assert!(release_finished(&f.ctx).unwrap().is_empty());
    }
}
