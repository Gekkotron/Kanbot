//! Releasing workers the board no longer wants or has lost (docs/BEHAVIOR.md, A.1.8
//! steps 2 and 5). Runs at the start of every dispatcher pass, before anything is claimed.
//! A gone worker is first resumed ([`resume`]); it is blocked here only once that is over.

use chrono::Utc;

use super::config::GONE_AFTER_SECS;
use super::resume::{self, GoneStep};
use super::{Ctx, es};
use crate::domain::actor::AUTOPILOT_ACTOR;
use crate::domain::time::{now_iso, parse_iso};
use crate::domain::worker::WorkerState;
use crate::store::workers::Worker;
use crate::store::{tasks, worker_ops, workers};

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

/// Why a claim never got a worktree in [`GONE_AFTER_SECS`] (a crash between the claim and
/// the start), if that is the case.
fn never_started(w: &Worker) -> Option<String> {
    let old =
        parse_iso(&w.started).is_some_and(|t| (Utc::now() - t).num_seconds() >= GONE_AFTER_SECS);
    (w.worktree.is_none() && old).then(|| {
        format!(
            "autopilot: the worker never started (no worktree after {} min)",
            GONE_AFTER_SECS / 60
        )
    })
}

/// Why a running worker counts as dead, if it does: its claim never got a worktree, or its
/// agent is gone and may not be resumed any more ([`resume::gone_step`]).
fn dead_reason(ctx: &Ctx, w: &Worker) -> Result<Option<String>, String> {
    if let Some(why) = never_started(w) {
        return Ok(Some(why));
    }
    let wt = w.worktree.as_deref().unwrap_or_default();
    Ok(match resume::step_for(ctx, w)? {
        Some(GoneStep::Block) => Some(format!(
            "autopilot: the worker is gone (no agent in {wt} for {} min)",
            GONE_AFTER_SECS / 60
        )),
        _ => None,
    })
}

/// Block the card of every dead worker whose card is still in `analyst` or `in_progress`,
/// and release its row as `blocked`. Returns the card ids.
pub fn block_dead(ctx: &Ctx) -> Result<Vec<String>, String> {
    let mut blocked = Vec::new();
    for w in ctx.store.read(workers::running).map_err(es)? {
        let done = dead_reason(ctx, &w).and_then(|why| match why {
            Some(comment) => resume::block(ctx, &w, &comment),
            None => Ok(false),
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
