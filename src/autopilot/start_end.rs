//! How a start ends (docs/BEHAVIOR.md, A.1.8, step 4): record the worker that started, or
//! undo the claim and put the card back, or block it. Writes use the actor `autopilot`.

use std::path::Path;

use chrono::{DateTime, Utc};
use rusqlite::Connection;

use super::backoff::MAX_FAILURES;
use super::launch::Launched;
use super::start::Start;
use super::{Ctx, basename};
use crate::domain::actor::AUTOPILOT_ACTOR;
use crate::domain::provider::Provider;
use crate::domain::time::now_iso;
use crate::domain::transient::{Failure, classify, error_line};
use crate::domain::worker::WorkerState;
use crate::ext::git;
use crate::store::recovery::{self, PATH_START};
use crate::store::{Result, StoreError, task_ops, worker_ops};

/// The episode of every [`PATH_START`] row: a start's failures are one run.
pub(super) const START_EPISODE: &str = "start";

/// How the comment of a start block begins: a start that failed and was tried again.
pub(super) const START_FAILED: &str = "autopilot: could not start a worker: ";

/// The same, once the third failure in a row blocked the card.
pub(super) fn start_blocked_prefix() -> String {
    format!("autopilot: could not start a worker {MAX_FAILURES} times in a row: ")
}

/// Between the worktree and the error in the comment of a half-started worker.
pub(super) const HALF_STARTED: &str = " was created but the worker did not start: ";

/// Undo a claim: the row goes, and the card goes `analyst -> <from>` (Approved, or where a
/// comment start took it from; unless someone moved it meanwhile), with the reason as a
/// comment when there is one. `also` writes in the same transaction, after the move, and only
/// when the move happened (a card a person moved meanwhile gets nothing more).
pub(super) fn abandon(
    ctx: &Ctx,
    card_id: &str,
    from: &str,
    row_id: i64,
    comment: Option<&str>,
    also: Option<&Also<'_>>,
) {
    let done = ctx.store.write(|tx| {
        let moved = match task_ops::move_to(
            tx,
            card_id,
            from,
            AUTOPILOT_ACTOR,
            comment,
            None,
            Some("analyst"),
        ) {
            Ok(()) => true,
            Err(StoreError::Conflict(_)) => false,
            Err(e) => return Err(e),
        };
        worker_ops::delete(tx, row_id)?;
        match also {
            Some(f) if moved => f(tx),
            _ => Ok(()),
        }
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
    provider: Provider,
    model: Option<&str>,
    l: Launched,
) {
    let branch = l.branch.or_else(|| {
        git::current_branch(&*ctx.cmd, &ctx.cfg.tool_path(), Path::new(&l.worktree))
            .map_err(|e| tracing::warn!("dispatch: {card_id}: branch unknown: {e}"))
            .ok()
    });
    let provider_part = match provider {
        Provider::Claude => String::new(),
        p => format!(", {}", p.cli_name()),
    };
    let model_part = model.map(|m| format!(", model {m}")).unwrap_or_default();
    let comment = format!(
        "autopilot: worker started in worktree {} (label \"{label}\"{provider_part}{model_part})",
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
        worker_ops::set_agent(tx, row_id, provider, model)?;
        recovery::end(tx, card_id, PATH_START)?;
        task_ops::comment(tx, card_id, &comment, AUTOPILOT_ACTOR)
    });
    if let Err(e) = stored {
        tracing::error!("dispatch: {card_id}: worker started but not recorded: {e}");
    }
}

/// More writes for the transaction of [`block`].
pub(super) type Also<'a> = dyn Fn(&Connection) -> Result<()> + 'a;

/// A recoverable failure of a start (docs/BEHAVIOR.md, A.1.8, step 4): when the dispatcher
/// made this try after the row's `next_at`, it counts as a try; then the failure moves
/// `next_at` along the back-off and posts the waiting or still-failing comment. A row whose
/// `next_at` is empty already counted its try.
fn note_wait(
    ctx: &Ctx,
    tx: &Connection,
    card_id: &str,
    failure: Failure,
    error: &str,
    now: DateTime<Utc>,
) -> Result<()> {
    if recovery::get(tx, card_id, PATH_START)?.is_some_and(|r| r.next_at.is_some()) {
        recovery::tried(tx, card_id, PATH_START, false)?;
    }
    // The start runs on the worker setting's CLI: its usage limit is the one that lifts.
    let provider =
        crate::store::settings::worker_settings(tx).map_or(Provider::Claude, |w| w.provider);
    let reset = ctx
        .usage
        .limit_resets_at(provider)
        .and_then(|t| DateTime::from_timestamp(t, 0));
    recovery::failed(
        tx,
        card_id,
        PATH_START,
        START_EPISODE,
        false,
        failure,
        &error_line(error),
        now,
        reset,
        AUTOPILOT_ACTOR,
    )?;
    Ok(())
}

/// No worktree. A recoverable error (a network blip, `se` unreachable) of a start from
/// Approved puts the card back there to wait on the persistent back-off, with no strike and
/// no failure comment. Any other error, and every failure of a comment start (from another
/// column, where the persistent wait does not hold: the comment wake reads only the
/// in-memory back-off, and the sync ends the wait of a card outside `approved | analyst |
/// blocked`), puts the card into the in-memory back-off, and the [`MAX_FAILURES`]th in a row
/// blocks it instead.
pub(super) fn start_failed(
    ctx: &Ctx,
    card_id: &str,
    from: &str,
    row_id: i64,
    error: String,
    now: DateTime<Utc>,
) -> Start {
    let failure = classify(&error);
    if failure.class.is_recoverable() && from == "approved" {
        let wait = |tx: &Connection| note_wait(ctx, tx, card_id, failure, &error, now);
        abandon(ctx, card_id, from, row_id, None, Some(&wait));
        return Start::Failed(error);
    }
    if let Err(e) = ctx.store.write(|tx| recovery::end(tx, card_id, PATH_START)) {
        tracing::error!("dispatch: {card_id}: cannot end the wait: {e}");
    }
    if ctx.backoff.record_failure(card_id) < MAX_FAILURES {
        let comment = format!("{START_FAILED}{error}");
        abandon(ctx, card_id, from, row_id, Some(&comment), None);
        return Start::Failed(error);
    }
    ctx.backoff.clear(card_id);
    let comment = format!("{}{error}", start_blocked_prefix());
    block(ctx, card_id, row_id, &comment, None, None);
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
    now: DateTime<Utc>,
) -> Start {
    let comment = format!("autopilot: worktree {worktree}{HALF_STARTED}{error}");
    // A recoverable error also starts (or continues) the persistent wait, written with the
    // block, so a person who unblocks the card finds the episode.
    let failure = classify(error);
    let wait = |tx: &Connection| note_wait(ctx, tx, card_id, failure, error, now);
    let wait: Option<&Also<'_>> = failure.class.is_recoverable().then_some(&wait);
    block(
        ctx,
        card_id,
        row_id,
        &comment,
        Some((worktree, label)),
        wait,
    );
    Start::HalfStarted(format!("worktree {worktree}: {error}"))
}

/// Move the card to `blocked` and release its row `blocked` (nothing retries it). A card a
/// person moved meanwhile stays where it is, and gets the reason as a plain comment; `also`
/// runs only when the move happened.
pub(super) fn block(
    ctx: &Ctx,
    card_id: &str,
    row_id: i64,
    comment: &str,
    worktree: Option<(&str, &str)>,
    also: Option<&Also<'_>>,
) {
    let done = ctx.store.write(|tx| {
        if let Some((worktree, label)) = worktree {
            worker_ops::set_launch(tx, row_id, worktree, None, None, label)?;
        }
        let moved = match task_ops::move_to(
            tx,
            card_id,
            "blocked",
            AUTOPILOT_ACTOR,
            Some(comment),
            None,
            Some("analyst"),
        ) {
            Ok(()) => true,
            Err(StoreError::Conflict(_)) => {
                task_ops::comment(tx, card_id, comment, AUTOPILOT_ACTOR)?;
                false
            }
            Err(e) => return Err(e),
        };
        worker_ops::release(
            tx,
            row_id,
            WorkerState::Blocked,
            AUTOPILOT_ACTOR,
            &now_iso(),
        )?;
        match also {
            Some(f) if moved => f(tx),
            _ => Ok(()),
        }
    });
    if let Err(e) = done {
        tracing::error!("dispatch: {card_id}: cannot block the card: {e}");
    }
}
