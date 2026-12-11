//! Cards a worker blocked on a transient error go back to the column they came from once
//! their back-off has passed (docs/BEHAVIOR.md, A.1.8, "Recovery of worker blocks"). The
//! sync's re-open then makes the worker `running` again and resumes it (A.1.4).

use chrono::{DateTime, TimeDelta, Utc};
use rusqlite::Connection;

use super::Ctx;
use super::recover::{blocked_ids, is_due, latest_block};
use crate::domain::actor::AUTOPILOT_ACTOR;
use crate::domain::retry::{EPISODE_GAP_SECS, try_comment};
use crate::domain::time::parse_iso;
use crate::domain::transient::{classify_strict, error_line};
use crate::store::history::{self, HistoryRow};
use crate::store::recovery::{self, Episode, PATH_WORKER_BLOCK};
use crate::store::settings as store_settings;
use crate::store::{Result, StoreError, task_ops};

/// The cards a worker left Blocked on a recoverable error, moved back to the column they came
/// from once their try is due. Never fails.
pub fn recover_worker_blocks(ctx: &Ctx, now: DateTime<Utc>) -> Vec<String> {
    let settings = match ctx.store.read(store_settings::current) {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!("recover worker blocks: settings unavailable: {e}");
            return Vec::new();
        }
    };
    if settings.automation_paused {
        return Vec::new();
    }
    let usage_held = ctx.usage.hold(&settings).is_some();
    if let Err(e) = ctx.store.write(|tx| end_stale(tx)) {
        tracing::warn!("recover worker blocks: cannot end the stale waits: {e}");
    }
    let mut moved = Vec::new();
    let ids = match ctx.store.read(blocked_ids) {
        Ok(ids) => ids,
        Err(e) => {
            tracing::warn!("recover worker blocks: cannot list the blocked cards: {e}");
            return moved;
        }
    };
    for id in ids {
        match recover_one(ctx, &id, now, usage_held) {
            Ok(true) => moved.push(id),
            Ok(false) => {}
            Err(e) => tracing::warn!("recover worker blocks: {id}: {e}"),
        }
    }
    moved
}

/// Whether the card's latest block is a worker's on a recoverable error (the card is going to
/// come back, so its worktree must stay).
pub fn is_recoverable_block(ctx: &Ctx, id: &str) -> bool {
    let block = ctx.store.read(|c| latest_block(c, id));
    matches!(block, Ok(Some(b)) if worker_block(&b).is_some()
        && classify_strict(&without_prefix(b.comment.as_deref().unwrap_or_default()))
            .class
            .is_recoverable())
}

/// The status line with the cards taken back from a worker block first.
pub fn with_worker_blocks(moved: &[String], rest: String) -> String {
    if moved.is_empty() {
        return rest;
    }
    let part = format!("tried again {} (worker block)", moved.join(", "));
    if rest == "nothing to start" {
        part
    } else {
        format!("{part}; {rest}")
    }
}

/// End the episodes of cards that left `blocked | analyst | in_progress` or that a person
/// moved since the episode began.
fn end_stale(tx: &Connection) -> Result<()> {
    for e in recovery::list(tx, PATH_WORKER_BLOCK)? {
        let status: Option<String> = tx
            .query_row(
                "SELECT status FROM tasks WHERE id=?1 AND archived_at IS NULL",
                [&e.task_id],
                |r| r.get(0),
            )
            .ok();
        let open = matches!(
            status.as_deref(),
            Some("blocked" | "analyst" | "in_progress")
        );
        if !open || recovery::person_moved_since(tx, &e.task_id, &e.started_at)? {
            recovery::end(tx, &e.task_id, PATH_WORKER_BLOCK)?;
        }
    }
    Ok(())
}

/// The comment with a leading `Blocked:` removed from each line, so the error line the card
/// shows is the error itself.
fn without_prefix(comment: &str) -> String {
    let strip = |l: &str| {
        let l = l.trim();
        l.strip_prefix("Blocked:")
            .or_else(|| l.strip_prefix("blocked:"))
            .unwrap_or(l)
            .trim()
            .to_string()
    };
    comment.lines().map(strip).collect::<Vec<_>>().join("\n")
}

/// The column a worker's block came from: its actor is `claude:T-…` and it left Analyst or
/// In progress.
fn worker_block(h: &HistoryRow) -> Option<&str> {
    let from = h.from_status.as_deref()?;
    (h.actor.starts_with("claude:") && matches!(from, "analyst" | "in_progress")).then_some(from)
}

/// When the last try of the episode `row` was made: the newest `↻ trying again` comment of
/// the autopilot, or the start of the episode when it made none.
fn last_try(c: &Connection, id: &str, row: &Episode) -> Result<Option<DateTime<Utc>>> {
    let newest = history::for_task(c, id, None)?
        .into_iter()
        .rev()
        .find(|h| {
            h.actor == AUTOPILOT_ACTOR
                && h.comment
                    .as_deref()
                    .is_some_and(|t| t.starts_with("↻ trying again"))
        })
        .map(|h| h.ts);
    Ok(parse_iso(newest.as_deref().unwrap_or(&row.started_at)))
}

/// One blocked card: move it back when it is a worker block on a recoverable error whose try
/// is due; whether it moved.
fn recover_one(ctx: &Ctx, id: &str, now: DateTime<Utc>, usage_held: bool) -> Result<bool, String> {
    let es = |e: StoreError| e.to_string();
    let Some(block) = ctx.store.read(|c| latest_block(c, id)).map_err(es)? else {
        return Ok(false);
    };
    let text = without_prefix(block.comment.as_deref().unwrap_or_default());
    let text = text.as_str();
    let failure = classify_strict(text);
    let Some(from) = worker_block(&block).filter(|_| failure.class.is_recoverable()) else {
        // Not (or no longer) a worker block on a recoverable error: nothing to wait for.
        return ctx
            .store
            .write(|tx| recovery::end(tx, id, PATH_WORKER_BLOCK).map(|_| false))
            .map_err(es);
    };
    let line = error_line(text);
    let episode = block.id.to_string();
    let existing = ctx
        .store
        .read(|c| recovery::get(c, id, PATH_WORKER_BLOCK))
        .map_err(es)?;
    let row = match existing.filter(|r| r.episode == episode) {
        Some(row) => row,
        None => {
            let failed_at = parse_iso(&block.ts).unwrap_or(now);
            let reset = ctx
                .usage
                .five_hour_resets_at()
                .and_then(|t| DateTime::from_timestamp(t, 0));
            ctx.store
                .write(|tx| {
                    // A new block shortly after the last try continues that episode.
                    let continues = match recovery::get(tx, id, PATH_WORKER_BLOCK)? {
                        Some(r) => last_try(tx, id, &r)?
                            .is_some_and(|t| failed_at - t < TimeDelta::seconds(EPISODE_GAP_SECS)),
                        None => false,
                    };
                    recovery::failed(
                        tx,
                        id,
                        PATH_WORKER_BLOCK,
                        &episode,
                        continues,
                        failure,
                        &line,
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
                from,
                AUTOPILOT_ACTOR,
                Some(&comment),
                None,
                Some("blocked"),
            ) {
                Ok(()) => {
                    recovery::tried(tx, id, PATH_WORKER_BLOCK, true)?;
                    Ok(true)
                }
                // Someone moved the card meanwhile: the wait is over.
                Err(StoreError::Conflict(_)) => {
                    recovery::end(tx, id, PATH_WORKER_BLOCK).map(|_| false)
                }
                Err(e) => Err(e),
            }
        })
        .map_err(es)
}

#[cfg(test)]
#[path = "recover_worker_tests.rs"]
mod tests;
