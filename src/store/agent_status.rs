//! The `task_agent_status` table: the live state of the worker on a card. Ephemeral: never
//! written to history (docs/BEHAVIOR.md, A.3.1).

use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;

use super::tasks::require_exists;
use super::{Result, StoreError};
use crate::domain::agent::{AGENT_CI, AGENT_DETAIL_MAX, AGENT_STATES};
use crate::domain::pyrepr::repr_str;
use crate::domain::time::now_iso;

/// The agent status JSON, in the field order clients see.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentStatus {
    pub task_id: String,
    pub state: String,
    pub detail: Option<String>,
    pub worktree: Option<String>,
    pub pr_url: Option<String>,
    pub pr_number: Option<i64>,
    pub ci: Option<String>,
    pub source: String,
    pub updated_at: String,
}

/// What a worker reports.
#[derive(Debug, Clone, Default)]
pub struct NewAgentStatus {
    pub state: String,
    pub detail: Option<String>,
    pub worktree: Option<String>,
    pub pr_url: Option<String>,
    pub pr_number: Option<i64>,
    pub ci: String,
}

const COLUMNS: &str = "task_id, state, detail, worktree, pr_url, pr_number, ci, source, updated_at";

fn from_row(r: &Row) -> rusqlite::Result<AgentStatus> {
    Ok(AgentStatus {
        task_id: r.get(0)?,
        state: r.get(1)?,
        detail: r.get(2)?,
        worktree: r.get(3)?,
        pr_url: r.get(4)?,
        pr_number: r.get(5)?,
        ci: r.get(6)?,
        source: r.get(7)?,
        updated_at: r.get(8)?,
    })
}

fn tuple_repr(items: &[&str]) -> String {
    let inner: Vec<String> = items.iter().map(|s| repr_str(s)).collect();
    format!("({})", inner.join(", "))
}

/// Record the worker's state. `source` is the actor that reported it.
pub fn set(
    conn: &Connection,
    task_id: &str,
    new: &NewAgentStatus,
    source: &str,
) -> Result<AgentStatus> {
    if !AGENT_STATES.contains(&new.state.as_str()) {
        return Err(StoreError::Invalid(format!(
            "invalid state {}; expected one of {}",
            repr_str(&new.state),
            tuple_repr(&AGENT_STATES)
        )));
    }
    if !AGENT_CI.contains(&new.ci.as_str()) {
        return Err(StoreError::Invalid(format!(
            "invalid ci {}; expected one of {}",
            repr_str(&new.ci),
            tuple_repr(&AGENT_CI)
        )));
    }
    if new
        .detail
        .as_ref()
        .is_some_and(|d| d.chars().count() > AGENT_DETAIL_MAX)
    {
        return Err(StoreError::Invalid(format!(
            "detail exceeds {AGENT_DETAIL_MAX} characters"
        )));
    }
    require_exists(conn, task_id)?;
    conn.execute(
        "INSERT OR REPLACE INTO task_agent_status \
         (task_id, state, detail, worktree, pr_url, pr_number, ci, source, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            task_id,
            new.state,
            new.detail,
            new.worktree,
            new.pr_url,
            new.pr_number,
            new.ci,
            source,
            now_iso()
        ],
    )?;
    Ok(get(conn, task_id)?.expect("row just written"))
}

/// A card's agent status.
pub fn get(conn: &Connection, task_id: &str) -> Result<Option<AgentStatus>> {
    Ok(conn
        .query_row(
            &format!("SELECT {COLUMNS} FROM task_agent_status WHERE task_id=?1"),
            [task_id],
            from_row,
        )
        .optional()?)
}

/// The agent statuses of several cards, keyed by card id.
pub fn for_tasks(conn: &Connection, ids: &[String]) -> Result<HashMap<String, AgentStatus>> {
    let mut out = HashMap::new();
    for chunk in ids.chunks(500) {
        let marks = vec!["?"; chunk.len()].join(",");
        let mut st = conn.prepare(&format!(
            "SELECT {COLUMNS} FROM task_agent_status WHERE task_id IN ({marks})"
        ))?;
        let rows = st.query_map(rusqlite::params_from_iter(chunk), from_row)?;
        for row in rows {
            let a = row?;
            out.insert(a.task_id.clone(), a);
        }
    }
    Ok(out)
}

/// Remove a card's agent status; `false` when it had none.
pub fn clear(conn: &Connection, task_id: &str) -> Result<bool> {
    Ok(conn.execute("DELETE FROM task_agent_status WHERE task_id=?1", [task_id])? > 0)
}
