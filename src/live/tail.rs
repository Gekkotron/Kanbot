//! The history tail: the single source of `task` live messages, so changes written by other
//! processes (the MCP servers) reach browsers (docs/BEHAVIOR.md, B.2.5).
//!
//! It starts at the newest history id at boot (no replay of downtime) and wakes every
//! interval or on a kick. It reads new rows only when `PRAGMA data_version` changed, or on
//! a kick. That pragma counts commits made by *other* connections, so the tail keeps one
//! connection of its own and never uses the store's pool.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rusqlite::Connection;
use serde_json::{Value, json};
use tokio::sync::Notify;
use tokio::task::JoinHandle;

use super::ws::Hub;
use crate::domain::actor::is_machine_actor;
use crate::hooks::Hooks;
use crate::store::history::{self, HistoryRow};
use crate::store::{BUSY_TIMEOUT, Result, Store};

/// Rows read per query and per wake-up.
const BATCH: i64 = 200;
const MAX_ROWS_PER_POLL: usize = 2000;

/// One `task` message per distinct card in the batch, carrying its last action. `project_of`
/// looks a card's project up (`None` for a card that no longer exists: no message).
pub fn live_messages(
    rows: &[HistoryRow],
    mut project_of: impl FnMut(&str) -> Option<String>,
) -> Vec<Value> {
    let mut last: Vec<(&str, &str)> = Vec::new();
    for row in rows {
        match last.iter_mut().find(|(id, _)| *id == row.task_id) {
            Some(entry) => entry.1 = &row.action,
            None => last.push((&row.task_id, &row.action)),
        }
    }
    last.into_iter()
        .filter_map(|(id, action)| {
            let project_id = project_of(id)?;
            Some(json!({"type": "task", "id": id, "project_id": project_id, "action": action}))
        })
        .collect()
}

/// Cards that entered Testing (moved there, or created there) by a non-quiet actor, in
/// history order: each may be ready for an automatic review.
pub fn review_candidates<'a>(rows: &'a [HistoryRow], quiet: &[String]) -> Vec<&'a str> {
    rows.iter()
        .filter(|r| !quiet.contains(&r.actor))
        .filter(|r| r.action == "move" || r.action == "create")
        .filter(|r| r.to_status.as_deref() == Some("testing"))
        .map(|r| r.task_id.as_str())
        .collect()
}

/// Whether a person (or an outside client) put a card into Approved in this batch. A move
/// by a machine actor does not count: the autopilot's own move back to Approved after a
/// failed start would wake the dispatcher again at once and make it retry in a tight loop.
/// The 60 s sync pass picks up the cards machine actors approve.
pub fn approved_in(rows: &[HistoryRow]) -> bool {
    rows.iter().any(|r| {
        (r.action == "move" || r.action == "create")
            && r.to_status.as_deref() == Some("approved")
            && !is_machine_actor(Some(&r.actor))
    })
}

/// Whether a person (the actor `user`, as the question relay counts it) commented on a card
/// whose worker waits on a question or sits idle: the sync relays such comments, so it
/// should run now. `state_of` gives a card's agent state (`None`: no worker status).
pub fn answered_waiting(
    rows: &[HistoryRow],
    mut state_of: impl FnMut(&str) -> Option<String>,
) -> bool {
    rows.iter()
        .filter(|r| r.action == "comment" && r.actor == "user")
        .any(|r| matches!(state_of(&r.task_id).as_deref(), Some("question" | "idle")))
}

/// The tail's state.
pub struct Tail {
    conn: Connection,
    cursor: i64,
    last_version: Option<i64>,
    hub: Hub,
    hooks: Arc<dyn Hooks>,
    quiet_actors: Vec<String>,
}

impl Tail {
    /// Open the tail's own connection and start at the newest history row.
    pub fn new(
        store: &Store,
        hub: Hub,
        hooks: Arc<dyn Hooks>,
        quiet_actors: Vec<String>,
    ) -> Result<Tail> {
        let conn = Connection::open(store.path())?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        let cursor = history::max_id(&conn)?;
        Ok(Tail {
            conn,
            cursor,
            last_version: None,
            hub,
            hooks,
            quiet_actors,
        })
    }

    /// The newest history id seen.
    pub fn cursor(&self) -> i64 {
        self.cursor
    }

    fn data_version(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("PRAGMA data_version", [], |r| r.get(0))?)
    }

    fn project_of(&self, task_id: &str) -> Option<String> {
        self.conn
            .query_row("SELECT project_id FROM tasks WHERE id=?1", [task_id], |r| {
                r.get(0)
            })
            .ok()
    }

    fn agent_state(&self, task_id: &str) -> Option<String> {
        self.conn
            .query_row(
                "SELECT state FROM task_agent_status WHERE task_id=?1",
                [task_id],
                |r| r.get(0),
            )
            .ok()
    }

    /// Read and dispatch new rows; returns how many. Without `force` nothing is read when
    /// no other connection committed since the last poll.
    pub fn poll(&mut self, force: bool) -> Result<usize> {
        let version = self.data_version()?;
        if !force && self.last_version == Some(version) {
            return Ok(0);
        }
        self.last_version = Some(version);
        let mut batch: Vec<HistoryRow> = Vec::new();
        while batch.len() < MAX_ROWS_PER_POLL {
            let rows = history::since(&self.conn, self.cursor, BATCH)?;
            let Some(last) = rows.last() else { break };
            self.cursor = last.id;
            batch.extend(rows);
        }
        if batch.is_empty() {
            return Ok(0);
        }
        for id in review_candidates(&batch, &self.quiet_actors) {
            self.hooks.maybe_auto_review(id);
        }
        if approved_in(&batch) {
            self.hooks.wake_dispatcher();
        }
        if answered_waiting(&batch, |id| self.agent_state(id)) {
            self.hooks.wake_sync();
        }
        if self.hub.client_count() > 0 {
            let mut cache: HashMap<String, Option<String>> = HashMap::new();
            let msgs = live_messages(&batch, |id| {
                cache
                    .entry(id.to_string())
                    .or_insert_with(|| self.project_of(id))
                    .clone()
            });
            for msg in msgs {
                self.hub.publish(msg);
            }
        }
        Ok(batch.len())
    }

    /// Run the tail until the returned handle is aborted: a poll every `interval`, or at
    /// once when `kick` is notified (a forced poll).
    pub fn spawn(self, kick: Arc<Notify>, interval: Duration) -> JoinHandle<()> {
        let tail = Arc::new(Mutex::new(self));
        tokio::spawn(async move {
            loop {
                let kicked = tokio::select! {
                    _ = kick.notified() => true,
                    _ = tokio::time::sleep(interval) => false,
                };
                let tail = Arc::clone(&tail);
                let result = tokio::task::spawn_blocking(move || {
                    let mut tail = tail.lock().unwrap_or_else(|e| e.into_inner());
                    tail.poll(kicked)
                })
                .await;
                match result {
                    Ok(Ok(_)) => {}
                    Ok(Err(e)) => tracing::warn!("history tail: {e}"),
                    Err(e) => tracing::warn!("history tail task failed: {e}"),
                }
            }
        })
    }
}

#[cfg(test)]
#[path = "tail_tests.rs"]
mod tests;
