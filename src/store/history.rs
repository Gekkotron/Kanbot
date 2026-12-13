//! The `task_history` table (docs/BEHAVIOR.md, B.1.6): one row per change to a card.

use std::collections::HashMap;

use rusqlite::{Connection, Row, params};
use serde::Serialize;

use super::Result;
use super::tasks::require_exists;
use crate::domain::actor::history_actor;

/// One history row, in the field order clients see.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HistoryRow {
    pub id: i64,
    pub task_id: String,
    pub ts: String,
    pub actor: String,
    pub action: String,
    pub from_status: Option<String>,
    pub to_status: Option<String>,
    pub comment: Option<String>,
}

const COLUMNS: &str = "id, task_id, ts, actor, action, from_status, to_status, comment";

fn from_row(r: &Row) -> rusqlite::Result<HistoryRow> {
    Ok(HistoryRow {
        id: r.get(0)?,
        task_id: r.get(1)?,
        ts: r.get(2)?,
        actor: r.get(3)?,
        action: r.get(4)?,
        from_status: r.get(5)?,
        to_status: r.get(6)?,
        comment: r.get(7)?,
    })
}

/// Append a row. An empty actor is recorded as `user`.
pub fn insert(
    conn: &Connection,
    task_id: &str,
    ts: &str,
    actor: &str,
    action: &str,
    status: (Option<&str>, Option<&str>),
    comment: Option<&str>,
) -> Result<()> {
    conn.execute(
        "INSERT INTO task_history (task_id, ts, actor, action, from_status, to_status, comment) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            task_id,
            ts,
            history_actor(Some(actor)),
            action,
            status.0,
            status.1,
            comment
        ],
    )?;
    Ok(())
}

/// One row by id, if there is one.
pub fn get(conn: &Connection, id: i64) -> Result<Option<HistoryRow>> {
    let mut st = conn.prepare(&format!("SELECT {COLUMNS} FROM task_history WHERE id=?1"))?;
    let mut rows = st.query_map([id], from_row)?;
    Ok(rows.next().transpose()?)
}

/// Number of history rows of a card.
pub fn count(conn: &Connection, task_id: &str) -> Result<i64> {
    Ok(conn.query_row(
        "SELECT COUNT(*) FROM task_history WHERE task_id=?1",
        [task_id],
        |r| r.get(0),
    )?)
}

/// A card's history, oldest first: all of it, or only the newest `limit` rows.
pub fn for_task(conn: &Connection, task_id: &str, limit: Option<usize>) -> Result<Vec<HistoryRow>> {
    let mut rows: Vec<HistoryRow> = match limit {
        None => {
            let mut st = conn.prepare(&format!(
                "SELECT {COLUMNS} FROM task_history WHERE task_id=?1 ORDER BY id ASC"
            ))?;
            st.query_map([task_id], from_row)?
                .collect::<rusqlite::Result<_>>()?
        }
        Some(n) => {
            let mut st = conn.prepare(&format!(
                "SELECT {COLUMNS} FROM task_history WHERE task_id=?1 ORDER BY id DESC LIMIT ?2"
            ))?;
            st.query_map(params![task_id, n as i64], from_row)?
                .collect::<rusqlite::Result<_>>()?
        }
    };
    if limit.is_some() {
        rows.reverse();
    }
    Ok(rows)
}

/// One page of a card's history, oldest to newest within the page. Pages go back in time:
/// pass the smallest id of a page as `before_id` for the previous one. `limit` is clamped
/// to 1..=1000. Returns the rows and the card's total.
pub fn page(
    conn: &Connection,
    task_id: &str,
    limit: i64,
    before_id: Option<i64>,
) -> Result<(Vec<HistoryRow>, i64)> {
    require_exists(conn, task_id)?;
    let total = count(conn, task_id)?;
    let mut st = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM task_history WHERE task_id=?1 AND (?2 IS NULL OR id < ?2) \
         ORDER BY id DESC LIMIT ?3"
    ))?;
    let mut rows: Vec<HistoryRow> = st
        .query_map(params![task_id, before_id, limit.clamp(1, 1000)], from_row)?
        .collect::<rusqlite::Result<_>>()?;
    rows.reverse();
    Ok((rows, total))
}

/// Rows with `id > after_id`, in insertion order (the live-update tail).
pub fn since(conn: &Connection, after_id: i64, limit: i64) -> Result<Vec<HistoryRow>> {
    let mut st = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM task_history WHERE id > ?1 ORDER BY id ASC LIMIT ?2"
    ))?;
    let rows = st
        .query_map(params![after_id, limit], from_row)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

/// The comments of the actor `user` (exactly) with `id > after_id`, oldest first: what a
/// person said on the board since the comment intake last looked (A.1.4).
pub fn human_comments_after(conn: &Connection, after_id: i64) -> Result<Vec<HistoryRow>> {
    let mut st = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM task_history WHERE id > ?1 AND action='comment' \
         AND actor='user' ORDER BY id ASC"
    ))?;
    let rows = st
        .query_map([after_id], from_row)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

/// A card's comments of the actor `user` among `ids`, oldest first.
pub fn human_comments_in(conn: &Connection, task_id: &str, ids: &[i64]) -> Result<Vec<HistoryRow>> {
    let rows = human_comments(conn, task_id)?;
    Ok(rows.into_iter().filter(|r| ids.contains(&r.id)).collect())
}

/// All of a card's comments of the actor `user`, oldest first.
pub fn human_comments(conn: &Connection, task_id: &str) -> Result<Vec<HistoryRow>> {
    let mut st = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM task_history WHERE task_id=?1 AND action='comment' \
         AND actor='user' ORDER BY id ASC"
    ))?;
    let rows = st
        .query_map([task_id], from_row)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

/// The newest history id, 0 when there is none.
pub fn max_id(conn: &Connection) -> Result<i64> {
    Ok(
        conn.query_row("SELECT COALESCE(MAX(id), 0) FROM task_history", [], |r| {
            r.get(0)
        })?,
    )
}

/// The latest move into `blocked` of each card of `project_id` that is in Blocked now, by
/// card id: why it is blocked. A card created in Blocked has none.
pub fn latest_blocks(conn: &Connection, project_id: &str) -> Result<HashMap<String, HistoryRow>> {
    let mut st = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM task_history WHERE id IN (\
         SELECT MAX(h.id) FROM task_history h JOIN tasks t ON t.id = h.task_id \
         WHERE t.project_id=?1 AND t.status='blocked' AND h.action='move' \
         AND h.to_status='blocked' GROUP BY h.task_id)"
    ))?;
    let rows = st
        .query_map([project_id], from_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows.into_iter().map(|r| (r.task_id.clone(), r)).collect())
}

#[cfg(test)]
#[path = "history_tests.rs"]
mod tests;
