//! Cards a worker blocked on a transient error go back to the column they came from once
//! their back-off has passed (docs/BEHAVIOR.md, A.1.8, "Recovery of worker blocks"). The
//! sync's re-open then makes the worker `running` again and resumes it (A.1.4).

use chrono::{DateTime, TimeDelta, Utc};
use rusqlite::{Connection, OptionalExtension};

use super::Ctx;
use super::caps::Caps;
use super::discover::ProjectInfo;
use super::recover::{blocked_ids, is_due, latest_block};
use super::reopen::{released_for_reopen, returning};
use super::start::{Gate, check_slot};
use crate::domain::actor::AUTOPILOT_ACTOR;
use crate::domain::provider::Provider;
use crate::domain::retry::{EPISODE_GAP_SECS, try_comment};
use crate::domain::settings::Settings;
use crate::domain::time::parse_iso;
use crate::domain::transient::{Failure, classify_strict, error_line};
use crate::domain::worker::WorkerState;
use crate::store::history::{self, HistoryRow};
use crate::store::recovery::{self, Episode, PATH_WORKER_BLOCK};
use crate::store::settings as store_settings;
use crate::store::worker_ops;
use crate::store::workers;
use crate::store::{Result, StoreError, task_ops};

/// What the dispatcher knows about free worker slots, so a card goes back to a worker only
/// when a start would be allowed: its caps (the usage forecast included), the slots held for
/// high-priority projects, the projects (their own cap) and what holds the workers of a CLI
/// (the load, its usage, its refusal).
pub struct Room<'a> {
    pub caps: &'a Caps,
    pub high: &'a [String],
    pub projects: &'a [ProjectInfo],
    pub hold: &'a dyn Fn(Provider) -> Option<String>,
}

/// Whether the card's worker may run now: nothing holds the CLI it runs on and the caps (the
/// dispatcher's own check) leave a slot in its project. The rows the next sync re-opens (the
/// cards moved back earlier, in this sweep or an earlier run) count as running.
fn has_room(ctx: &Ctx, id: &str, room: &Room) -> Result<bool> {
    ctx.store.read(|c| {
        let Some(w) = workers::current(c, id)? else {
            return Ok(false);
        };
        if (room.hold)(w.provider()).is_some() {
            return Ok(false);
        }
        let max = room
            .projects
            .iter()
            .find(|p| p.id == w.project_id)
            .and_then(|p| p.max_workers);
        let gate = Gate {
            caps: room.caps,
            high: room.high,
        };
        let mut reserved = returning(c)?;
        reserved.retain(|r| r.task_id != id);
        // The card's own worker, if still running, already has its slot.
        let mut running = workers::running(c)?;
        running.retain(|r| r.task_id != id);
        Ok(check_slot(&running, &reserved, gate, &w.project_id, max).is_ok())
    })
}

/// The cards a worker left Blocked on a recoverable error, moved back to the column they came
/// from once their try is due and a worker slot is free. Never fails.
pub fn recover_worker_blocks(ctx: &Ctx, now: DateTime<Utc>, room: &Room) -> Vec<String> {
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
        match recover_one(ctx, &id, now, &settings, room) {
            Ok(true) => moved.push(id),
            Ok(false) => {}
            Err(e) => tracing::warn!("recover worker blocks: {id}: {e}"),
        }
    }
    moved
}

/// The one test for "this card comes back": its latest block is a recoverable block by its own
/// worker (`<its CLI>:<id>`, e.g. `claude:<id>`) from Analyst or In progress, the card is not archived, and its newest
/// worker row is running or can be re-opened (A.1.6). Returns the block, the column it came
/// from and its failure. The sweep and the worktree cleanup both use it, so a worktree is kept
/// exactly when the card will return to a worker.
pub(super) fn recoverable(
    c: &Connection,
    id: &str,
) -> Result<Option<(HistoryRow, String, Failure)>> {
    let Some(block) = latest_block(c, id)? else {
        return Ok(None);
    };
    let failure = classify_strict(&without_prefix(
        block.comment.as_deref().unwrap_or_default(),
    ));
    let from = block.from_status.clone().unwrap_or_default();
    let worker = worker_ops::tracked(c)?
        .into_iter()
        .find(|w| w.task_id == id);
    let Some(worker) = worker else {
        return Ok(None);
    };
    if block.actor != format!("{}:{id}", worker.provider().as_str())
        || !matches!(from.as_str(), "analyst" | "in_progress")
        || !failure.class.is_recoverable()
    {
        return Ok(None);
    }
    let live: bool = c.query_row(
        "SELECT COUNT(*) FROM tasks WHERE id=?1 AND archived_at IS NULL",
        [id],
        |r| Ok(r.get::<_, i64>(0)? > 0),
    )?;
    let worker_ok = worker.state == WorkerState::Running || released_for_reopen(&worker);
    Ok((live && worker_ok).then_some((block, from, failure)))
}

/// Whether the card's block is one [`recoverable`] brings back. A read error is returned, not
/// taken for "no": the caller decides what an unknown answer means.
pub fn is_recoverable_block(ctx: &Ctx, id: &str) -> Result<bool> {
    ctx.store
        .read(|c| recoverable(c, id))
        .map(|found| found.is_some())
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
        // Only a missing row (gone or archived) ends the wait; a read error propagates and
        // keeps the episode, its tries and back-off.
        let status: Option<String> = tx
            .query_row(
                "SELECT status FROM tasks WHERE id=?1 AND archived_at IS NULL",
                [&e.task_id],
                |r| r.get(0),
            )
            .optional()?;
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

/// The comment with a leading `Blocked:` (any case) removed from each line, so the error line
/// the card shows is the error itself.
fn without_prefix(comment: &str) -> String {
    let strip = |l: &str| {
        let l = l.trim();
        match l.get(..8) {
            Some(head) if head.eq_ignore_ascii_case("blocked:") => &l[8..],
            _ => l,
        }
        .trim()
        .to_string()
    };
    comment.lines().map(strip).collect::<Vec<_>>().join("\n")
}

/// When the last try of the episode `row` was made: the newest `↻ trying again` move of the
/// autopilot out of Blocked into Analyst or In progress (a worker block's try; a start block's
/// try moves to Approved) made since the episode began, or the start of the episode when it
/// made none.
fn last_try(c: &Connection, id: &str, row: &Episode) -> Result<Option<DateTime<Utc>>> {
    let began = parse_iso(&row.started_at);
    let newest = history::for_task(c, id, None)?
        .into_iter()
        .rev()
        .find(|h| {
            h.actor == AUTOPILOT_ACTOR
                && h.action == "move"
                && h.from_status.as_deref() == Some("blocked")
                && matches!(h.to_status.as_deref(), Some("analyst" | "in_progress"))
                && h.comment
                    .as_deref()
                    .is_some_and(|t| t.starts_with("↻ trying again"))
                && parse_iso(&h.ts).zip(began).is_none_or(|(ts, b)| ts >= b)
        })
        .map(|h| h.ts);
    Ok(parse_iso(newest.as_deref().unwrap_or(&row.started_at)))
}

/// One blocked card: move it back when it is a worker block on a recoverable error whose try
/// is due; whether it moved.
fn recover_one(
    ctx: &Ctx,
    id: &str,
    now: DateTime<Utc>,
    settings: &Settings,
    room: &Room,
) -> Result<bool, String> {
    let es = |e: StoreError| e.to_string();
    let found = ctx.store.read(|c| recoverable(c, id)).map_err(es)?;
    let Some((block, from, failure)) = found else {
        // Not (or no longer) a block this card's worker can come back from: no row, no comment.
        return ctx
            .store
            .write(|tx| recovery::end(tx, id, PATH_WORKER_BLOCK).map(|_| false))
            .map_err(es);
    };
    // The worker comes back on its own CLI: that CLI's usage is the one it waits on.
    let provider = ctx
        .store
        .read(|c| workers::current(c, id))
        .map_err(es)?
        .map_or(Provider::Claude, |w| w.provider());
    let gate = ctx.usage.get(provider);
    let text = without_prefix(block.comment.as_deref().unwrap_or_default());
    let text = text.as_str();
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
                .limit_resets_at(provider)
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
    if !is_due(&row, now, gate.hold(settings).is_some()) {
        return Ok(false);
    }
    // No free slot: the row is left as it is (no try counted) and a later pass asks again.
    if !has_room(ctx, id, room).map_err(es)? {
        return Ok(false);
    }
    let comment = try_comment(row.tries + 1, &row.error);
    ctx.store
        .write(|tx| {
            match task_ops::move_to(
                tx,
                id,
                &from,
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
#[path = "recover_worker_slot_tests.rs"]
mod slot_tests;
#[cfg(test)]
#[path = "recover_worker_tests.rs"]
mod tests;
