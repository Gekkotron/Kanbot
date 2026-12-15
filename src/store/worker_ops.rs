//! Changes to `workers` rows made by the autopilot: launch details, release, the gone
//! marker and the cleanup result (docs/BEHAVIOR.md, A.1.5 to A.1.8). Every function runs
//! inside the caller's transaction and only touches a row that is still as the caller read
//! it, so a re-read inside `Store::write` is never needed.

use rusqlite::{Connection, params};

use super::Result;
use super::workers::{COLUMNS, Worker, query};
use crate::domain::provider::Provider;
use crate::domain::time::parse_iso;
use crate::domain::worker::WorkerState;

/// How long a `closed` or `failed` cleanup waits before it is checked again.
pub const RECHECK_SECS: i64 = 3600;

/// Each card's newest row, when it has a worktree: the workers the sync follows.
pub fn tracked(conn: &Connection) -> Result<Vec<Worker>> {
    query(
        conn,
        &format!(
            "SELECT {COLUMNS} FROM workers w WHERE worktree IS NOT NULL AND worktree != '' \
             AND id = (SELECT MAX(id) FROM workers w2 WHERE w2.task_id = w.task_id) ORDER BY id"
        ),
        [],
    )
}

/// One row by id.
pub fn get(conn: &Connection, id: i64) -> Result<Option<Worker>> {
    Ok(query(
        conn,
        &format!("SELECT {COLUMNS} FROM workers WHERE id=?1"),
        [id],
    )?
    .into_iter()
    .next())
}

/// Store what `se worktree create` made: path, agent target, branch and the full label.
pub fn set_launch(
    conn: &Connection,
    id: i64,
    worktree: &str,
    target: Option<&str>,
    branch: Option<&str>,
    label: &str,
) -> Result<()> {
    conn.execute(
        "UPDATE workers SET worktree=?2, target=?3, branch=?4, label=?5 WHERE id=?1",
        params![id, worktree, target, branch, label],
    )?;
    Ok(())
}

/// Record the CLI and the model a worker was launched with (`None`: the CLI's default).
pub fn set_agent(
    conn: &Connection,
    id: i64,
    provider: Provider,
    model: Option<&str>,
) -> Result<()> {
    conn.execute(
        "UPDATE workers SET provider=?2, model=?3 WHERE id=?1",
        params![id, provider.as_str(), model],
    )?;
    Ok(())
}

/// Replace a worker's target when the app restarted; only when the worktree and the old
/// target are still the ones read.
pub fn set_target(
    conn: &Connection,
    id: i64,
    worktree: &str,
    old: Option<&str>,
    new: &str,
) -> Result<bool> {
    let n = conn.execute(
        "UPDATE workers SET target=?4 WHERE id=?1 AND worktree=?2 AND target IS ?3",
        params![id, worktree, old, new],
    )?;
    Ok(n > 0)
}

/// Forget a claim that never started.
pub fn delete(conn: &Connection, id: i64) -> Result<bool> {
    Ok(conn.execute("DELETE FROM workers WHERE id=?1", [id])? > 0)
}

/// End a running worker. `false` when the row was not running any more.
pub fn release(
    conn: &Connection,
    id: i64,
    state: WorkerState,
    released_by: &str,
    ended: &str,
) -> Result<bool> {
    let n = conn.execute(
        "UPDATE workers SET state=?2, released_by=?3, ended=?4 WHERE id=?1 AND state='running'",
        params![id, state.as_str(), released_by, ended],
    )?;
    Ok(n > 0)
}

/// Make a released worker run again (its card came back to work): clears `ended`,
/// `released_by` and `gone_since`. Only a row still `done` or `blocked`, released by
/// `released_by` and with no cleanup result. `false` when the row is not like that any more.
pub fn reopen(conn: &Connection, id: i64, released_by: &str) -> Result<bool> {
    let n = conn.execute(
        "UPDATE workers SET state='running', ended=NULL, released_by=NULL, gone_since=NULL \
         WHERE id=?1 AND state IN ('done', 'blocked') AND released_by=?2 \
         AND worktree_cleanup IS NULL",
        params![id, released_by],
    )?;
    Ok(n > 0)
}

/// Make a released worker run again for a person's comment (A.1.8, comment wakes): any
/// released state, any `released_by`, and a cleanup result is forgotten (the worktree is
/// on disk again, so the next release cleans it up afresh). Only the card's newest row.
/// `false` when the row is running already or no longer the newest.
pub fn reawaken(conn: &Connection, id: i64) -> Result<bool> {
    let n = conn.execute(
        "UPDATE workers SET state='running', ended=NULL, released_by=NULL, gone_since=NULL, \
         worktree_cleanup=NULL, cleanup_checked=NULL \
         WHERE id=?1 AND state!='running' AND id=(SELECT MAX(w.id) FROM workers w \
         WHERE w.task_id=workers.task_id)",
        [id],
    )?;
    Ok(n > 0)
}

/// Undo [`reawaken`] when the wake failed: the row gets back the release it had (`before`).
/// `false` when the row is not running any more.
pub fn restore_release(conn: &Connection, before: &Worker) -> Result<bool> {
    let n = conn.execute(
        "UPDATE workers SET state=?2, ended=?3, released_by=?4, gone_since=?5, \
         worktree_cleanup=?6, cleanup_checked=?7 WHERE id=?1 AND state='running'",
        params![
            before.id,
            before.state.as_str(),
            before.ended,
            before.released_by,
            before.gone_since,
            before.worktree_cleanup,
            before.cleanup_checked,
        ],
    )?;
    Ok(n > 0)
}

/// A new agent was started for a running worker: store its target (`None`: the next sync
/// takes the worktree's claude agent) and restart the gone clock at `now`, so the next
/// resume waits its full delay. `false` when the row is not running any more.
pub fn set_resumed(conn: &Connection, id: i64, target: Option<&str>, now: &str) -> Result<bool> {
    let n = conn.execute(
        "UPDATE workers SET target=?2, gone_since=?3 WHERE id=?1 AND state='running'",
        params![id, target, now],
    )?;
    Ok(n > 0)
}

/// Set (or clear) `gone_since`. Sets only when it is still empty, so the first pass that
/// found no worker keeps its time.
pub fn set_gone_since(conn: &Connection, id: i64, gone: Option<&str>) -> Result<()> {
    match gone {
        Some(t) => conn.execute(
            "UPDATE workers SET gone_since=?2 WHERE id=?1 AND gone_since IS NULL",
            params![id, t],
        )?,
        None => conn.execute(
            "UPDATE workers SET gone_since=NULL WHERE id=?1 AND gone_since IS NOT NULL",
            [id],
        )?,
    };
    Ok(())
}

/// Released rows whose worktree still has to be cleaned up: never handled, or `closed` /
/// `failed` and not checked for [`RECHECK_SECS`].
pub fn pending_cleanup(conn: &Connection, now: &str) -> Result<Vec<Worker>> {
    let now = parse_iso(now);
    let due = |w: &Worker| match w.cleanup_checked.as_deref().and_then(parse_iso) {
        Some(last) => now.is_none_or(|n| (n - last).num_seconds() >= RECHECK_SECS),
        None => true,
    };
    Ok(query(
        conn,
        &format!(
            "SELECT {COLUMNS} FROM workers WHERE worktree IS NOT NULL AND worktree != '' \
             AND state != 'running' ORDER BY id"
        ),
        [],
    )?
    .into_iter()
    .filter(|w| match w.worktree_cleanup.as_deref() {
        None => true,
        Some("closed" | "failed") => due(w),
        Some(_) => false,
    })
    .collect())
}

/// Write a cleanup result and the check time, only if the row is unchanged since read:
/// same worktree, still released and the same earlier result.
pub fn record_cleanup(
    conn: &Connection,
    id: i64,
    worktree: &str,
    seen: Option<&str>,
    result: &str,
    now: &str,
) -> Result<bool> {
    let n = conn.execute(
        "UPDATE workers SET worktree_cleanup=?4, cleanup_checked=?5 \
         WHERE id=?1 AND worktree=?2 AND state != 'running' AND worktree_cleanup IS ?3",
        params![id, worktree, seen, result, now],
    )?;
    Ok(n > 0)
}

/// Whether a row is still as read: same worktree, released, same cleanup result.
pub fn still_pending(
    conn: &Connection,
    id: i64,
    worktree: &str,
    seen: Option<&str>,
) -> Result<bool> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM workers WHERE id=?1 AND worktree=?2 AND state != 'running' \
             AND worktree_cleanup IS ?3",
            params![id, worktree, seen],
            |_| Ok(()),
        )
        .is_ok())
}

#[cfg(test)]
#[path = "worker_ops_tests.rs"]
mod tests;
