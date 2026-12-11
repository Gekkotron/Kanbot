//! `kanbot vacuum` and its opt-in retention, `--prune-archived-days N`
//! (docs/BEHAVIOR.md, B.1.11).
//!
//! The retention deletes, for cards archived more than N days ago, the history rows the
//! board no longer shows or counts, their finished worker rows and their worker sync memo.
//! The cards stay, with their moves and `✅ merged #` comments, so the timeline and the
//! statistics' card and PR counts do not change.

use std::path::Path;

use chrono::{DateTime, TimeDelta, Utc};
use rusqlite::{Connection, Transaction};
use serde::Serialize;

use super::{MaintenanceError, Result, file_size, open, round1};
use crate::domain::time::format_iso;

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct VacuumReport {
    pub before_mb: f64,
    pub after_mb: f64,
    /// Only with `--prune-archived-days`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pruned: Option<Pruned>,
}

/// Checkpoint the WAL, `VACUUM`, checkpoint again; sizes of the main file before and
/// after. Stop the server first.
pub fn vacuum(db: &Path) -> Result<VacuumReport> {
    vacuum_with(db, None, Utc::now())
}

/// [`vacuum`], first pruning the cards archived more than `prune_archived_days` days
/// before `now` when it is given (see [`archived_before`]).
pub fn vacuum_with(
    db: &Path,
    prune_archived_days: Option<u32>,
    now: DateTime<Utc>,
) -> Result<VacuumReport> {
    let cutoff = prune_archived_days
        .map(|days| cutoff(now, days).map(format_iso))
        .transpose()?;
    let store = open(db)?;
    let before = file_size(db);
    let pruned = match cutoff {
        Some(cutoff) => Some(store.write(|tx| archived_before(tx, &cutoff))?),
        None => None,
    };
    store.read(|c| {
        checkpoint(c)?;
        c.execute_batch("VACUUM")?;
        checkpoint(c)
    })?;
    Ok(VacuumReport {
        before_mb: round1(before as f64 / 1_048_576.0),
        after_mb: round1(file_size(db) as f64 / 1_048_576.0),
        pruned,
    })
}

/// `days` days before `now`; an error, before the database is touched, when that is past
/// the earliest time chrono represents (about 96 million days back).
fn cutoff(now: DateTime<Utc>, days: u32) -> Result<DateTime<Utc>> {
    TimeDelta::try_days(i64::from(days))
        .and_then(|d| now.checked_sub_signed(d))
        .ok_or(MaintenanceError::PruneDaysOutOfRange(days))
}

fn checkpoint(c: &Connection) -> crate::store::Result<()> {
    c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
    Ok(())
}

/// Rows deleted by a prune.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Pruned {
    /// Cards archived before the cutoff.
    pub cards: usize,
    pub history: usize,
    pub workers: usize,
    pub worker_sync: usize,
}

/// The cards archived before `?1`.
const OLD: &str = "SELECT id FROM tasks WHERE archived_at IS NOT NULL AND archived_at < ?1";

/// Prune the cards archived before `cutoff` (an ISO time, compared as text like every
/// stored time). Kept: moves, `✅ merged #` comments, running workers, worker rows whose
/// worktree may still be on disk (cleanup not `deleted` or `gone`), and the sync memo of a
/// card with a running worker.
pub fn archived_before(tx: &Transaction, cutoff: &str) -> crate::store::Result<Pruned> {
    let cards = tx.query_row(&format!("SELECT COUNT(*) FROM ({OLD})"), [cutoff], |r| {
        r.get::<_, i64>(0)
    })?;
    let history = tx.execute(
        &format!(
            "DELETE FROM task_history WHERE task_id IN ({OLD}) AND action != 'move' \
             AND COALESCE(comment, '') NOT LIKE '✅ merged #%'"
        ),
        [cutoff],
    )?;
    let workers = tx.execute(
        &format!(
            "DELETE FROM workers WHERE task_id IN ({OLD}) AND state != 'running' \
             AND (worktree IS NULL OR worktree = '' OR worktree_cleanup IN ('deleted', 'gone'))"
        ),
        [cutoff],
    )?;
    let worker_sync = tx.execute(
        &format!(
            "DELETE FROM worker_sync WHERE task_id IN ({OLD}) \
             AND task_id NOT IN (SELECT task_id FROM workers WHERE state = 'running')"
        ),
        [cutoff],
    )?;
    Ok(Pruned {
        cards: usize::try_from(cards).unwrap_or(0),
        history,
        workers,
        worker_sync,
    })
}
