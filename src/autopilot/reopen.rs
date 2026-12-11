//! Bringing a released worker back when a person returns its card to work (docs/BEHAVIOR.md,
//! A.1.6, "Re-open"). The sync releases a worker once its card reaches Testing with a PR,
//! UAT, Done or Blocked; moving the card back to Analyst or In progress makes it `running`
//! again, so the same pass relays the person's comments to it and a lost agent is resumed
//! in the same worktree and branch (the PR stays the same).

use super::{Ctx, basename, es};
use crate::domain::actor::{SYNC_ACTOR, SYNC_RELEASER};
use crate::domain::time::parse_iso;
use crate::domain::worker::WorkerState;
use crate::store::workers::Worker;
use crate::store::{task_ops, tasks, worker_ops};

/// The card comment of a re-open.
pub fn reopened_comment(status: &str, worktree: &str) -> String {
    format!("↺ the card is back in {status}: its worker in {worktree} gets your comments again")
}

/// Whether a released row can be re-opened at all: the sync released it (`done` or
/// `blocked`), its worktree was never cleaned up and it has a worktree.
pub fn released_for_reopen(w: &Worker) -> bool {
    matches!(w.state, WorkerState::Done | WorkerState::Blocked)
        && w.released_by.as_deref() == Some(SYNC_RELEASER)
        && w.worktree_cleanup.is_none()
        && w.worktree.as_deref().is_some_and(|p| !p.is_empty())
}

/// Whether a card's newest worker row comes back: the sync released it (`done` or
/// `blocked`), its worktree was never cleaned up, and the card is in `analyst` or
/// `in_progress`, moved there (`moved_at`) no earlier than the release.
pub fn should_reopen(w: &Worker, card_status: &str, moved_at: &str) -> bool {
    let after_release = match (w.ended.as_deref().and_then(parse_iso), parse_iso(moved_at)) {
        (Some(ended), Some(moved)) => moved >= ended,
        _ => false,
    };
    matches!(card_status, "analyst" | "in_progress") && released_for_reopen(w) && after_release
}

/// Re-open every worker whose card came back to work, each in one transaction with its
/// card comment. Returns the card ids.
pub fn reopen_returned(ctx: &Ctx) -> Result<Vec<String>, String> {
    let released: Vec<Worker> = ctx
        .store
        .read(worker_ops::tracked)
        .map_err(es)?
        .into_iter()
        .filter(|w| w.state != WorkerState::Running)
        .collect();
    let mut reopened = Vec::new();
    for w in released {
        let done = ctx.store.write(|tx| {
            let Some(card) = tasks::get(tx, &ctx.att_dir, &w.task_id, Some(0))? else {
                return Ok(false);
            };
            if card.archived_at.is_some() || !should_reopen(&w, &card.status, &card.moved_at) {
                return Ok(false);
            }
            if !worker_ops::reopen(tx, w.id, SYNC_RELEASER)? {
                return Ok(false);
            }
            let wt = basename(w.worktree.as_deref().unwrap_or_default());
            task_ops::comment(
                tx,
                &w.task_id,
                &reopened_comment(&card.status, &wt),
                SYNC_ACTOR,
            )?;
            Ok(true)
        });
        match done {
            Ok(true) => {
                tracing::info!("sync: {}: card back at work, worker re-opened", w.task_id);
                reopened.push(w.task_id.clone());
            }
            Ok(false) => {}
            Err(e) => tracing::warn!("sync: {}: cannot re-open the worker: {e}", w.task_id),
        }
    }
    Ok(reopened)
}

#[cfg(test)]
#[path = "reopen_tests.rs"]
mod tests;
