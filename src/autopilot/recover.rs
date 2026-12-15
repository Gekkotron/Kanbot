//! Cards the autopilot blocked because a worker would not start go back to Approved once
//! their back-off has passed (docs/BEHAVIOR.md, A.1.8, step 4). The dispatcher then starts
//! them like any Approved card; `launch` reuses the worktree a half-started try left.

use chrono::{DateTime, Utc};
use rusqlite::Connection;

use super::Ctx;
use super::dispatch_pace::worker_provider;
use super::start_end::{HALF_STARTED, START_EPISODE, START_FAILED, start_blocked_prefix};
use crate::domain::actor::AUTOPILOT_ACTOR;
use crate::domain::retry::try_comment;
use crate::domain::time::parse_iso;
use crate::domain::transient::{Class, classify, error_line};
use crate::store::history::HistoryRow;
use crate::store::recovery::{self, Episode, PATH_START};
use crate::store::settings as store_settings;
use crate::store::{Result, StoreError, history, task_ops};

/// The cards a start block left Blocked on a recoverable error, moved back to Approved
/// once their try is due. Never fails.
pub fn recover_start_blocks(ctx: &Ctx, now: DateTime<Utc>) -> Vec<String> {
    let settings = match ctx.store.read(store_settings::current) {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!("recover: settings unavailable: {e}");
            return Vec::new();
        }
    };
    if settings.automation_paused {
        return Vec::new();
    }
    // A recovered start runs on the worker setting's CLI: its usage is the one it waits on.
    let provider = worker_provider(ctx);
    let usage_held = ctx.usage.get(provider).hold(&settings).is_some();
    let reset = ctx
        .usage
        .limit_resets_at(provider)
        .and_then(|t| DateTime::from_timestamp(t, 0));
    if let Err(e) = ctx.store.write(|tx| end_stale_waits(tx)) {
        tracing::warn!("recover: cannot end the stale waits: {e}");
    }
    let ids = match ctx.store.read(blocked_ids) {
        Ok(ids) => ids,
        Err(e) => {
            tracing::warn!("recover: cannot list the blocked cards: {e}");
            return Vec::new();
        }
    };
    let mut moved = Vec::new();
    for id in ids {
        match recover_one(ctx, &id, now, usage_held, reset) {
            Ok(true) => moved.push(id),
            Ok(false) => {}
            Err(e) => tracing::warn!("recover: {id}: {e}"),
        }
    }
    moved
}

/// End the start waits of cards that left `approved | analyst | blocked` (the columns a start
/// passes through) or that a person moved since the wait began: such a card begins a new
/// episode when it fails again.
fn end_stale_waits(tx: &Connection) -> Result<()> {
    for e in recovery::list(tx, PATH_START)? {
        let status: Option<String> = tx
            .query_row(
                "SELECT status FROM tasks WHERE id=?1 AND archived_at IS NULL",
                [&e.task_id],
                |r| r.get(0),
            )
            .ok();
        let open = matches!(status.as_deref(), Some("approved" | "analyst" | "blocked"));
        if !open || recovery::person_moved_since(tx, &e.task_id, &e.started_at)? {
            recovery::end(tx, &e.task_id, PATH_START)?;
        }
    }
    Ok(())
}

/// The cards in Blocked that are not archived.
pub(super) fn blocked_ids(c: &Connection) -> Result<Vec<String>> {
    let mut st = c.prepare(
        "SELECT id FROM tasks WHERE status='blocked' AND archived_at IS NULL ORDER BY id",
    )?;
    Ok(st.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?)
}

/// The latest move of a card into Blocked.
pub(super) fn latest_block(c: &Connection, id: &str) -> Result<Option<HistoryRow>> {
    Ok(history::for_task(c, id, None)?
        .into_iter()
        .rev()
        .find(|h| h.action == "move" && h.to_status.as_deref() == Some("blocked")))
}

/// The latest block of a card when the autopilot made it because a worker would not start,
/// with the error in its comment.
fn start_block(c: &Connection, id: &str) -> Result<Option<(HistoryRow, String)>> {
    let Some(block) = latest_block(c, id)? else {
        return Ok(None);
    };
    if block.actor != AUTOPILOT_ACTOR {
        return Ok(None);
    }
    let error = block.comment.as_deref().and_then(start_block_error);
    Ok(error.map(str::to_string).map(|e| (block, e)))
}

/// Whether the card's latest block is an autopilot start block on a recoverable error and the
/// card is not archived: [`recover_start_blocks`] brings it back to Approved. The worktree
/// cleanup uses it too, so a half-started worktree is kept exactly when its retry will come.
pub(super) fn is_recoverable_start(c: &Connection, id: &str) -> Result<bool> {
    let Some((_, error)) = start_block(c, id)? else {
        return Ok(false);
    };
    let live: bool = c.query_row(
        "SELECT COUNT(*) FROM tasks WHERE id=?1 AND archived_at IS NULL",
        [id],
        |r| Ok(r.get::<_, i64>(0)? > 0),
    )?;
    Ok(live && classify(&error).class.is_recoverable())
}

/// Move one blocked card back when it is a start block on a recoverable error whose try is
/// due; whether it moved.
fn recover_one(
    ctx: &Ctx,
    id: &str,
    now: DateTime<Utc>,
    usage_held: bool,
    reset: Option<DateTime<Utc>>,
) -> Result<bool, String> {
    let es = |e: StoreError| e.to_string();
    let Some((block, error)) = ctx.store.read(|c| start_block(c, id)).map_err(es)? else {
        return Ok(false);
    };
    let error = error.as_str();
    let failure = classify(error);
    if !failure.class.is_recoverable() {
        ctx.store
            .write(|tx| recovery::end(tx, id, PATH_START).map(|_| ()))
            .map_err(es)?;
        return Ok(false);
    }
    let row = match ctx
        .store
        .read(|c| recovery::get(c, id, PATH_START))
        .map_err(es)?
    {
        Some(row) => row,
        // A block older than the recovery: its wait starts at the block.
        None => {
            let failed_at = parse_iso(&block.ts).unwrap_or(now);
            ctx.store
                .write(|tx| {
                    recovery::failed(
                        tx,
                        id,
                        PATH_START,
                        START_EPISODE,
                        false,
                        failure,
                        &error_line(error),
                        failed_at,
                        reset,
                        AUTOPILOT_ACTOR,
                    )
                })
                .map_err(es)?
        }
    };
    if !is_due(&row, now, usage_held) {
        return Ok(false);
    }
    let comment = try_comment(row.tries + 1, &row.error);
    ctx.store
        .write(|tx| {
            match task_ops::move_to(
                tx,
                id,
                "approved",
                AUTOPILOT_ACTOR,
                Some(&comment),
                None,
                Some("blocked"),
            ) {
                Ok(()) => {
                    recovery::tried(tx, id, PATH_START, false)?;
                    Ok(true)
                }
                // Someone moved the card meanwhile: the wait is over.
                Err(StoreError::Conflict(_)) => recovery::end(tx, id, PATH_START).map(|_| false),
                Err(e) => Err(e),
            }
        })
        .map_err(es)
}

/// Whether the try of `row` is due: its time has come (an empty one counts) and, for a
/// usage limit, the usage hold is lifted.
pub(super) fn is_due(row: &Episode, now: DateTime<Utc>, usage_held: bool) -> bool {
    let time_ok = row
        .next_at
        .as_deref()
        .and_then(parse_iso)
        .is_none_or(|at| at <= now);
    let usage = matches!(Class::from_key(&row.class), Class::UsageLimit { .. });
    time_ok && !(usage && usage_held)
}

/// The error of an autopilot start block, from its comment: the text after
/// `autopilot: could not start a worker: `, `autopilot: could not start a worker 3 times in a row: `
/// or `… was created but the worker did not start: `.
fn start_block_error(comment: &str) -> Option<&str> {
    if let Some(e) = comment.strip_prefix(START_FAILED) {
        return Some(e);
    }
    if let Some(e) = comment.strip_prefix(start_blocked_prefix().as_str()) {
        return Some(e);
    }
    let rest = comment.strip_prefix("autopilot: worktree ")?;
    rest.split_once(HALF_STARTED).map(|(_, e)| e)
}

#[cfg(test)]
#[path = "recover_cli_tests.rs"]
mod cli_tests;
#[cfg(test)]
#[path = "recover_tests.rs"]
mod tests;
