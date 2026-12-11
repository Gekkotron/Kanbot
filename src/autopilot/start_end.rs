//! How a start ends (docs/BEHAVIOR.md, A.1.8, step 4): record the worker that started, or
//! undo the claim and put the card back, or block it. Writes use the actor `autopilot`.

use std::path::Path;

use super::backoff::MAX_FAILURES;
use super::launch::Launched;
use super::start::Start;
use super::{Ctx, basename};
use crate::domain::actor::AUTOPILOT_ACTOR;
use crate::domain::time::now_iso;
use crate::domain::worker::WorkerState;
use crate::ext::git;
use crate::store::{StoreError, task_ops, worker_ops};

/// Undo a claim: the row goes, and the card goes `analyst -> approved` (unless someone moved
/// it meanwhile), with the reason as a comment when there is one.
pub(super) fn abandon(ctx: &Ctx, card_id: &str, row_id: i64, comment: Option<&str>) {
    let done = ctx.store.write(|tx| {
        match task_ops::move_to(
            tx,
            card_id,
            "approved",
            AUTOPILOT_ACTOR,
            comment,
            None,
            Some("analyst"),
        ) {
            Ok(()) | Err(StoreError::Conflict(_)) => {}
            Err(e) => return Err(e),
        }
        worker_ops::delete(tx, row_id)?;
        Ok(())
    });
    if let Err(e) = done {
        tracing::error!("dispatch: {card_id}: cannot undo the claim: {e}");
    }
}

/// Store the worktree, the target, the branch and the model, and comment.
pub(super) fn record_started(
    ctx: &Ctx,
    card_id: &str,
    row_id: i64,
    label: &str,
    model: Option<&str>,
    l: Launched,
) {
    let branch = l.branch.or_else(|| {
        git::current_branch(&*ctx.cmd, &ctx.cfg.tool_path(), Path::new(&l.worktree))
            .map_err(|e| tracing::warn!("dispatch: {card_id}: branch unknown: {e}"))
            .ok()
    });
    let model_part = model.map(|m| format!(", model {m}")).unwrap_or_default();
    let comment = format!(
        "autopilot: worker started in worktree {} (label \"{label}\"{model_part})",
        basename(&l.worktree)
    );
    let stored = ctx.store.write(|tx| {
        worker_ops::set_launch(
            tx,
            row_id,
            &l.worktree,
            l.target.as_deref(),
            branch.as_deref(),
            label,
        )?;
        worker_ops::set_model(tx, row_id, model)?;
        task_ops::comment(tx, card_id, &comment, AUTOPILOT_ACTOR)
    });
    if let Err(e) = stored {
        tracing::error!("dispatch: {card_id}: worker started but not recorded: {e}");
    }
}

/// No worktree: back to Approved with the reason, and into the back-off. The
/// [`MAX_FAILURES`]th failure in a row blocks the card instead.
pub(super) fn start_failed(ctx: &Ctx, card_id: &str, row_id: i64, error: String) -> Start {
    if ctx.backoff.record_failure(card_id) < MAX_FAILURES {
        let comment = format!("autopilot: could not start a worker: {error}");
        abandon(ctx, card_id, row_id, Some(&comment));
        return Start::Failed(error);
    }
    ctx.backoff.clear(card_id);
    let comment =
        format!("autopilot: could not start a worker {MAX_FAILURES} times in a row: {error}");
    block(ctx, card_id, row_id, &comment, None);
    Start::Blocked(error)
}

/// The worktree exists but the agent did not start, even after the transient retries of
/// [`launch`]. Starting the card again would create a second worktree, so the card is
/// blocked for a human; the row keeps the worktree.
pub(super) fn block_half_started(
    ctx: &Ctx,
    card_id: &str,
    row_id: i64,
    label: &str,
    worktree: &str,
    error: &str,
) -> Start {
    let comment =
        format!("autopilot: worktree {worktree} was created but the worker did not start: {error}");
    block(ctx, card_id, row_id, &comment, Some((worktree, label)));
    Start::HalfStarted(format!("worktree {worktree}: {error}"))
}

/// Move the card to `blocked` and release its row `blocked` (nothing retries it). A card a
/// person moved meanwhile stays where it is, and gets the reason as a plain comment.
pub(super) fn block(
    ctx: &Ctx,
    card_id: &str,
    row_id: i64,
    comment: &str,
    worktree: Option<(&str, &str)>,
) {
    let done = ctx.store.write(|tx| {
        if let Some((worktree, label)) = worktree {
            worker_ops::set_launch(tx, row_id, worktree, None, None, label)?;
        }
        match task_ops::move_to(
            tx,
            card_id,
            "blocked",
            AUTOPILOT_ACTOR,
            Some(comment),
            None,
            Some("analyst"),
        ) {
            Ok(()) => {}
            Err(StoreError::Conflict(_)) => {
                task_ops::comment(tx, card_id, comment, AUTOPILOT_ACTOR)?
            }
            Err(e) => return Err(e),
        }
        worker_ops::release(
            tx,
            row_id,
            WorkerState::Blocked,
            AUTOPILOT_ACTOR,
            &now_iso(),
        )?;
        Ok(())
    });
    if let Err(e) = done {
        tracing::error!("dispatch: {card_id}: cannot block the card: {e}");
    }
}
