//! Editing a comment just after posting it (docs/BEHAVIOR.md, B.1.5 `edit_comment`): a
//! person fixes a typo before the sync hands the comment to a worker.

use chrono::{DateTime, Utc};
use rusqlite::{Connection, params};

use super::history::{self, HistoryRow};
use super::tasks::require_exists;
use super::{Result, StoreError, worker_sync};
use crate::domain::actor::{history_actor, is_machine_actor};
use crate::domain::comment_route::STARTED;
use crate::domain::question::{SENT, SENT_ON_RESUME};
use crate::domain::time::parse_iso;

/// How long after posting a comment may still be edited, in seconds.
pub const EDIT_WINDOW_SECS: i64 = 60;
pub const TOO_LATE: &str = "the comment can only be edited within 60 s of posting";
pub const NOT_YOURS: &str = "only the comment's author can edit it";
pub const ALREADY_SENT: &str = "the comment was already sent to the worker";

/// Replace the text of comment `id` on card `task_id`, keeping its id and time. Refused
/// unless `actor` wrote it, it is at most [`EDIT_WINDOW_SECS`] old at `now`, and it has not
/// been sent to a worker: not in the sync memo's `relayed`, and no later machine comment on
/// the card says it was sent (the memo is reset when a new question starts). Writes no
/// history row. Returns the edited row.
pub fn edit_comment(
    conn: &Connection,
    task_id: &str,
    id: i64,
    text: &str,
    actor: &str,
    now: DateTime<Utc>,
) -> Result<HistoryRow> {
    if text.trim().is_empty() {
        return Err(StoreError::Invalid("comment text must not be empty".into()));
    }
    require_exists(conn, task_id)?;
    let mut row = history::get(conn, id)?
        .filter(|r| r.task_id == task_id && r.action == "comment")
        .ok_or_else(|| StoreError::NotFound(format!("comment {id} not found on task {task_id}")))?;
    if row.actor != history_actor(Some(actor)) {
        return Err(StoreError::Forbidden(NOT_YOURS.into()));
    }
    let age = parse_iso(&row.ts).map(|ts| (now - ts).num_seconds());
    if age.is_none_or(|secs| secs > EDIT_WINDOW_SECS) {
        return Err(StoreError::Conflict(TOO_LATE.into()));
    }
    if was_sent(conn, task_id, id)? {
        return Err(StoreError::Conflict(ALREADY_SENT.into()));
    }
    conn.execute(
        "UPDATE task_history SET comment=?1 WHERE id=?2",
        params![text, id],
    )?;
    row.comment = Some(text.to_string());
    Ok(row)
}

fn was_sent(conn: &Connection, task_id: &str, id: i64) -> Result<bool> {
    if worker_sync::get(conn, task_id)?.is_some_and(|m| m.relayed.contains(&id)) {
        return Ok(true);
    }
    // A comment wake (A.1.8) says it on a comment row, or on the move back to In progress.
    let mut st = conn.prepare(
        "SELECT actor FROM task_history WHERE task_id=?1 AND id>?2 AND (\
         (action='comment' AND comment IN (?3, ?4, ?5)) \
         OR (action IN ('comment', 'move') AND comment LIKE '↺ worker woken in %' \
         AND comment NOT LIKE '%once it is idle'))",
    )?;
    let actors = st
        .query_map(params![task_id, id, SENT, SENT_ON_RESUME, STARTED], |r| {
            r.get::<_, String>(0)
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(actors.iter().any(|a| is_machine_actor(Some(a))))
}

#[cfg(test)]
#[path = "comment_edit_tests.rs"]
mod tests;
