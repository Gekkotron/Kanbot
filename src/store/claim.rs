//! Claiming a card: the agent-side "pull" from Approved to Analyst (docs/BEHAVIOR.md, B.1.5).

use rusqlite::{Connection, OptionalExtension, params};

use super::task_ops::next_column_order;
use super::tasks::not_found;
use super::{Result, StoreError, history};
use crate::domain::time::now_iso;

/// Atomically take an Approved card: it moves to Analyst and gets `assignee`. Refused when
/// the card is assigned to someone else, or is not in Approved. Run inside `Store::write`.
pub fn pull(conn: &Connection, id: &str, assignee: &str) -> Result<()> {
    let (current, status, project_id): (Option<String>, String, String) = conn
        .query_row(
            "SELECT assignee, status, project_id FROM tasks WHERE id=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?
        .ok_or_else(|| not_found(id))?;
    if let Some(other) = current.filter(|c| c != assignee) {
        return Err(StoreError::Invalid(format!(
            "task {id} already assigned to {other}"
        )));
    }
    if status != "approved" {
        return Err(StoreError::Invalid(format!(
            "task {id} is in '{status}', not 'approved'"
        )));
    }
    let ts = now_iso();
    let order = next_column_order(conn, &project_id, "analyst", None)?;
    conn.execute(
        "UPDATE tasks SET status='analyst', assignee=?1, moved_at=?2, column_order=?3 WHERE id=?4",
        params![assignee, ts, order, id],
    )?;
    history::insert(
        conn,
        id,
        &ts,
        assignee,
        "move",
        (Some("approved"), Some("analyst")),
        Some("pulled"),
    )
}
