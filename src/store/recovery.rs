//! The `recovery` table: each card's "waiting after a transient failure" episode, per
//! recovery path (docs/BEHAVIOR.md, B.1.2). It is stored so a restart neither resets the
//! back-off nor fires every waiting card at once.

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, Row, params};

use super::Result;
use super::history;
use super::task_ops;
use crate::domain::actor::{SYNC_ACTOR, is_machine_actor};
use crate::domain::retry::{
    UsageReset, next_try_at, note_due, still_failing_comment, waiting_comment,
};
use crate::domain::stopped::RESUMED_PREFIX;
use crate::domain::time::{format_iso, parse_iso};
use crate::domain::transient::Failure;

/// A card that failed to start.
pub const PATH_START: &str = "start";
/// A card whose worker blocked on a transient error.
pub const PATH_WORKER_BLOCK: &str = "worker_block";
/// A card whose worker stopped on a transient error.
pub const PATH_WORKER_STOP: &str = "worker_stop";
/// A card whose idle worker was nudged; `episode` is the `moved_at` of the stay it was nudged in.
pub const PATH_IDLE_NUDGE: &str = "idle_nudge";

/// One waiting episode of a card on a recovery path.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Episode {
    pub task_id: String,
    pub path: String,
    /// Identifies the run of failures this row belongs to.
    pub episode: String,
    /// Class key (`network`, `api_outage`, `usage_limit`).
    pub class: String,
    pub tries: u32,
    pub error: String,
    pub started_at: String,
    /// When the next try is due; None while a try is running.
    pub next_at: Option<String>,
    /// When a comment was last left (the "still failing" note is rate-limited from it).
    pub noted_at: String,
    pub pending: bool,
}

const COLUMNS: &str =
    "task_id, path, episode, class, tries, error, started_at, next_at, noted_at, pending";

fn from_row(r: &Row) -> rusqlite::Result<Episode> {
    Ok(Episode {
        task_id: r.get(0)?,
        path: r.get(1)?,
        episode: r.get(2)?,
        class: r.get(3)?,
        tries: r.get(4)?,
        error: r.get(5)?,
        started_at: r.get(6)?,
        next_at: r.get(7)?,
        noted_at: r.get(8)?,
        pending: r.get::<_, i64>(9)? != 0,
    })
}

/// A card's episode on `path`, if it has one.
pub fn get(c: &Connection, task_id: &str, path: &str) -> Result<Option<Episode>> {
    Ok(c.query_row(
        &format!("SELECT {COLUMNS} FROM recovery WHERE task_id=?1 AND path=?2"),
        [task_id, path],
        from_row,
    )
    .optional()?)
}

/// Every episode on `path`, oldest card id first.
pub fn list(c: &Connection, path: &str) -> Result<Vec<Episode>> {
    let mut st = c.prepare(&format!(
        "SELECT {COLUMNS} FROM recovery WHERE path=?1 ORDER BY task_id"
    ))?;
    let rows = st.query_map([path], from_row)?.collect::<Result<_, _>>()?;
    Ok(rows)
}

/// Insert or replace an episode.
pub fn put(tx: &Connection, e: &Episode) -> Result<()> {
    tx.execute(
        &format!(
            "INSERT OR REPLACE INTO recovery ({COLUMNS}) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)"
        ),
        params![
            e.task_id,
            e.path,
            e.episode,
            e.class,
            e.tries,
            e.error,
            e.started_at,
            e.next_at,
            e.noted_at,
            i64::from(e.pending),
        ],
    )?;
    Ok(())
}

/// Drop an episode; returns whether there was one.
pub fn end(tx: &Connection, task_id: &str, path: &str) -> Result<bool> {
    let n = tx.execute(
        "DELETE FROM recovery WHERE task_id=?1 AND path=?2",
        [task_id, path],
    )?;
    Ok(n > 0)
}

/// A recoverable failure seen at `now` in episode `episode`. A missing row, or a row of
/// another episode when `continue_from` is false, starts a new one (tries 0, waiting
/// comment). Otherwise (same episode, or `continue_from`) the row takes `episode`, keeps
/// `tries`, `next_at` moves to `next_try_at(class, tries + 1, now, usage_reset)`, and the
/// still-failing comment is posted when `note_due(noted_at, now)`. Comments are posted
/// here with `actor`. Returns the row.
#[allow(clippy::too_many_arguments)]
pub fn failed(
    tx: &Connection,
    task_id: &str,
    path: &str,
    episode: &str,
    continue_from: bool,
    f: Failure,
    error_line: &str,
    now: DateTime<Utc>,
    usage_reset: Option<UsageReset>,
    actor: &str,
) -> Result<Episode> {
    let existing = get(tx, task_id, path)?.filter(|e| continue_from || e.episode == episode);
    let now_s = format_iso(now);
    let mut row = match &existing {
        Some(e) => e.clone(),
        None => Episode {
            task_id: task_id.into(),
            path: path.into(),
            started_at: now_s.clone(),
            noted_at: now_s.clone(),
            ..Episode::default()
        },
    };
    row.episode = episode.into();
    row.class = f.class.key().into();
    row.error = error_line.into();
    row.pending = false;
    let next = next_try_at(f.class, row.tries + 1, now, usage_reset);
    row.next_at = Some(format_iso(next));
    match &existing {
        None => {
            let text = waiting_comment(f.class, error_line, next);
            task_ops::comment(tx, task_id, &text, actor)?;
        }
        Some(e) => {
            let noted = parse_iso(&e.noted_at).unwrap_or(now);
            if note_due(noted, now) {
                let since = parse_iso(&e.started_at).unwrap_or(now);
                let text = still_failing_comment(f.class, error_line, row.tries, since, next);
                task_ops::comment(tx, task_id, &text, actor)?;
                row.noted_at = now_s;
            }
        }
    }
    put(tx, &row)?;
    Ok(row)
}

/// A try was made: tries + 1, next_at = None, pending = `pending`.
pub fn tried(tx: &Connection, task_id: &str, path: &str, pending: bool) -> Result<()> {
    tx.execute(
        "UPDATE recovery SET tries = tries + 1, next_at = NULL, pending = ?3 \
         WHERE task_id=?1 AND path=?2",
        params![task_id, path, i64::from(pending)],
    )?;
    Ok(())
}

/// The resume was delivered: pending = false.
pub fn clear_pending(tx: &Connection, task_id: &str, path: &str) -> Result<()> {
    tx.execute(
        "UPDATE recovery SET pending = 0 WHERE task_id=?1 AND path=?2",
        [task_id, path],
    )?;
    Ok(())
}

/// Whether a person (not `is_machine_actor`) moved the card after `since`.
pub fn person_moved_since(c: &Connection, task_id: &str, since: &str) -> Result<bool> {
    Ok(history::for_task(c, task_id, None)?
        .iter()
        .any(|h| h.action == "move" && h.ts.as_str() > since && !is_machine_actor(Some(&h.actor))))
}

/// When a stopped worker was last resumed since `since`: the time of the newest
/// `↻ resumed after` comment of the sync.
pub fn last_resume(c: &Connection, task_id: &str, since: &str) -> Result<Option<String>> {
    let began = parse_iso(since);
    Ok(history::for_task(c, task_id, None)?
        .into_iter()
        .filter(|h| {
            h.actor == SYNC_ACTOR
                && h.action == "comment"
                && h.comment
                    .as_deref()
                    .is_some_and(|t| t.starts_with(RESUMED_PREFIX))
        })
        .filter_map(|h| parse_iso(&h.ts).map(|t| (t, h.ts)))
        .filter(|(t, _)| began.is_none_or(|b| *t >= b))
        .max_by_key(|(t, _)| *t)
        .map(|(_, ts)| ts))
}

#[cfg(test)]
#[path = "recovery_tests.rs"]
mod tests;
