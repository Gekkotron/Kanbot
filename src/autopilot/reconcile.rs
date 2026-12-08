//! Releasing workers the board no longer wants or has lost (docs/BEHAVIOR.md, A.1.8
//! steps 2 and 5). Runs at the start of every dispatcher pass, before anything is claimed.

use chrono::Utc;

use super::config::GONE_AFTER_SECS;
use super::{Ctx, es};
use crate::domain::actor::AUTOPILOT_ACTOR;
use crate::domain::time::{now_iso, parse_iso};
use crate::domain::worker::WorkerState;
use crate::store::workers::Worker;
use crate::store::{StoreError, task_ops, tasks, worker_ops, workers};

/// Release every running worker whose card went back to `approved` or `backlog`, as
/// `cancelled`. Returns the card ids.
pub fn reconcile(ctx: &Ctx) -> Result<Vec<String>, String> {
    let mut released = Vec::new();
    for w in ctx.store.read(workers::running).map_err(es)? {
        let done = ctx.store.write(|tx| {
            let Some(card) = tasks::get(tx, &ctx.att_dir, &w.task_id, Some(0))? else {
                return Ok(false);
            };
            if !matches!(card.status.as_str(), "approved" | "backlog") {
                return Ok(false);
            }
            worker_ops::release(
                tx,
                w.id,
                WorkerState::Cancelled,
                AUTOPILOT_ACTOR,
                &now_iso(),
            )
        });
        match done {
            Ok(true) => released.push(w.task_id),
            Ok(false) => {}
            Err(e) => tracing::warn!("dispatch: {}: reconcile failed: {e}", w.task_id),
        }
    }
    Ok(released)
}

/// Why a running worker counts as dead, if it does: its agent has been missing for
/// [`GONE_AFTER_SECS`], or its claim never got a worktree in that time (a crash between the
/// claim and the start).
fn dead_reason(w: &Worker) -> Option<String> {
    let older =
        |t: &str| parse_iso(t).is_some_and(|t| (Utc::now() - t).num_seconds() >= GONE_AFTER_SECS);
    let minutes = GONE_AFTER_SECS / 60;
    match (&w.worktree, &w.gone_since) {
        (Some(wt), Some(gone)) if older(gone) => Some(format!(
            "autopilot: the worker is gone (no agent in {wt} for {minutes} min)"
        )),
        (None, _) if older(&w.started) => Some(format!(
            "autopilot: the worker never started (no worktree after {minutes} min)"
        )),
        _ => None,
    }
}

/// Block the card of every dead worker whose card is still in `analyst` or `in_progress`,
/// and release its row as `blocked`. Returns the card ids.
pub fn block_dead(ctx: &Ctx) -> Result<Vec<String>, String> {
    let mut blocked = Vec::new();
    for w in ctx.store.read(workers::running).map_err(es)? {
        let Some(comment) = dead_reason(&w) else {
            continue;
        };
        let done = ctx.store.write(|tx| {
            let Some(card) = tasks::get(tx, &ctx.att_dir, &w.task_id, Some(0))? else {
                return Ok(false);
            };
            if !matches!(card.status.as_str(), "analyst" | "in_progress") {
                return Ok(false);
            }
            match task_ops::move_to(
                tx,
                &w.task_id,
                "blocked",
                AUTOPILOT_ACTOR,
                Some(&comment),
                None,
                Some(&card.status),
            ) {
                Ok(()) => {}
                Err(StoreError::Conflict(_)) => return Ok(false),
                Err(e) => return Err(e),
            }
            worker_ops::release(tx, w.id, WorkerState::Blocked, AUTOPILOT_ACTOR, &now_iso())
        });
        match done {
            Ok(true) => blocked.push(w.task_id),
            Ok(false) => {}
            Err(e) => tracing::warn!("dispatch: {}: cannot block a dead worker: {e}", w.task_id),
        }
    }
    Ok(blocked)
}

#[cfg(test)]
#[path = "reconcile_tests.rs"]
mod tests;
