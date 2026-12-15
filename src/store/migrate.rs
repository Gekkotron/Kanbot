//! Schema creation and the v2..v14 migration chain (docs/BEHAVIOR.md, B.1.2).
//!
//! Every step is idempotent and checks `PRAGMA table_info` before an `ALTER`, so a v13
//! database from agent-kanban opens in place and only gains the v14 tables. The whole
//! chain runs in one `BEGIN IMMEDIATE` transaction: two processes opening the same file
//! at once cannot interleave half-done steps. The stored version is never lowered.

use std::collections::HashSet;

use rusqlite::{Connection, Transaction, TransactionBehavior, params};

use super::Result;
use super::meta::schema_version;
use crate::config::env_var;
use crate::domain::time::now_iso;

/// The schema version this code writes.
pub const SCHEMA_VERSION: i64 = 14;

const SCHEMA: &str = include_str!("schema.sql");

const V14: &str = "
CREATE TABLE IF NOT EXISTS workers (
    id                INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id           TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    project_id        TEXT NOT NULL,
    label             TEXT NOT NULL DEFAULT '',
    worktree          TEXT,
    branch            TEXT,
    target            TEXT,
    pr                TEXT,
    state             TEXT NOT NULL DEFAULT 'running',
    started           TEXT NOT NULL,
    ended             TEXT,
    released_by       TEXT,
    worktree_cleanup  TEXT,
    cleanup_checked   TEXT,
    gone_since        TEXT,
    model             TEXT
);
CREATE INDEX IF NOT EXISTS idx_workers_task ON workers(task_id);
CREATE INDEX IF NOT EXISTS idx_workers_state ON workers(state);
CREATE TABLE IF NOT EXISTS worker_sync (
    task_id     TEXT PRIMARY KEY REFERENCES tasks(id) ON DELETE CASCADE,
    pushed      TEXT,
    pushed_at   TEXT,
    q_key       TEXT,
    q_at        TEXT,
    relayed     TEXT NOT NULL DEFAULT '[]',
    delivered   INTEGER NOT NULL DEFAULT 0,
    last_state  TEXT,
    pr_url      TEXT,
    pr_number   INTEGER,
    ci          TEXT,
    resumed     TEXT,
    pr_denied   TEXT,
    waiting     TEXT NOT NULL DEFAULT '[]',
    waiting_note TEXT
);
INSERT OR IGNORE INTO settings(key, value) VALUES ('automation_paused', '0');
CREATE TABLE IF NOT EXISTS review_usage (
    id                     INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id                TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    ts                     TEXT NOT NULL,
    kind                   TEXT NOT NULL,
    round                  INTEGER NOT NULL,
    model                  TEXT,
    input_tokens           INTEGER NOT NULL DEFAULT 0,
    output_tokens          INTEGER NOT NULL DEFAULT 0,
    cache_read_tokens      INTEGER NOT NULL DEFAULT 0,
    cache_creation_tokens  INTEGER NOT NULL DEFAULT 0,
    cost_usd               REAL,
    num_turns              INTEGER
);
CREATE INDEX IF NOT EXISTS idx_review_usage_task ON review_usage(task_id);
CREATE INDEX IF NOT EXISTS idx_review_usage_ts ON review_usage(ts);
CREATE TABLE IF NOT EXISTS recovery (
    task_id     TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    path        TEXT NOT NULL,
    episode     TEXT NOT NULL,
    class       TEXT NOT NULL,
    tries       INTEGER NOT NULL DEFAULT 0,
    error       TEXT NOT NULL,
    started_at  TEXT NOT NULL,
    next_at     TEXT,
    noted_at    TEXT NOT NULL,
    pending     INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (task_id, path)
);
";

/// Indexes `GET /api/stats` reads through (docs/BEHAVIOR.md, B.1.2): the moves in id
/// order, and the `✅ merged #` rows. Created on every open; an older server ignores them.
const STATS_INDEXES: &str = "
CREATE INDEX IF NOT EXISTS idx_history_action ON task_history(action, id);
CREATE INDEX IF NOT EXISTS idx_history_merged ON task_history(id)
    WHERE comment LIKE '✅ merged #%';
";

/// The project a fresh database starts with (`KANBAN_DEFAULT_PROJECT_*`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefaultProject {
    pub id: String,
    pub name: String,
    pub color: String,
    pub icon: String,
}

impl Default for DefaultProject {
    fn default() -> Self {
        Self::from_lookup(|_| None)
    }
}

impl DefaultProject {
    pub fn from_env() -> Self {
        Self::from_lookup(env_var)
    }

    /// id `default`, name `Default`, color `#F10D30`, icon: first letter of the name,
    /// uppercased; each overridable by `KANBAN_DEFAULT_PROJECT_{ID,NAME,COLOR,ICON}`.
    pub fn from_lookup(env: impl Fn(&str) -> Option<String>) -> Self {
        let name = env("KANBAN_DEFAULT_PROJECT_NAME").unwrap_or_else(|| "Default".into());
        let icon = env("KANBAN_DEFAULT_PROJECT_ICON")
            .unwrap_or_else(|| name.chars().take(1).collect::<String>().to_uppercase());
        DefaultProject {
            id: env("KANBAN_DEFAULT_PROJECT_ID").unwrap_or_else(|| "default".into()),
            color: env("KANBAN_DEFAULT_PROJECT_COLOR").unwrap_or_else(|| "#F10D30".into()),
            name,
            icon,
        }
    }
}

/// Create the schema and run every migration, in one IMMEDIATE transaction.
pub(super) fn migrate(conn: &mut Connection, defaults: &DefaultProject) -> Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(SCHEMA)?;
    v2(&tx, defaults)?;
    add_column(&tx, "projects", "path", "TEXT")?; // v3
    bump(&tx, 3)?;
    bump(&tx, 4)?; // project_sources, from the schema
    add_column(&tx, "tasks", "archived_at", "TEXT")?; // v5
    bump(&tx, 5)?;
    bump(&tx, 6)?; // task_agent_status, from the schema
    add_column(&tx, "projects", "auto_merge", "INTEGER NOT NULL DEFAULT 0")?; // v7
    bump(&tx, 7)?;
    add_column(&tx, "projects", "max_workers", "INTEGER")?; // v8 (+ settings table)
    bump(&tx, 8)?;
    bump(&tx, 9)?; // task_attachments, from the schema
    bump(&tx, 10)?; // formerly projects.high_priority, no longer added
    add_column(&tx, "projects", "description", "TEXT NOT NULL DEFAULT ''")?; // v11
    add_column(&tx, "projects", "goal", "TEXT NOT NULL DEFAULT ''")?;
    bump(&tx, 11)?;
    v12(&tx)?;
    v13(&tx)?;
    tx.execute_batch(V14)?;
    // Added to a v14 table after v14 shipped: a v14 file from an older kanbot gains it.
    add_column(&tx, "worker_sync", "resumed", "TEXT")?;
    add_column(&tx, "worker_sync", "pr_denied", "TEXT")?;
    // Human comments waiting for a worker (A.1.4, A.1.8 comment wakes).
    add_column(&tx, "worker_sync", "waiting", "TEXT NOT NULL DEFAULT '[]'")?;
    add_column(&tx, "worker_sync", "waiting_note", "TEXT")?;
    add_column(&tx, "workers", "model", "TEXT")?;
    add_column(&tx, "workers", "provider", "TEXT")?;
    // The reviewer a person chose for a card's last review run, for its A.2.8 retry.
    add_column(&tx, "command_runs", "last_reviewer", "TEXT")?;
    // Kanbot's auto-refill (A.1.8): additive, off by default, so an older server still runs.
    add_column(&tx, "projects", "auto_refill", "INTEGER NOT NULL DEFAULT 0")?;
    add_column(&tx, "projects", "refill_min", "INTEGER NOT NULL DEFAULT 5")?;
    // Kanbot: which launcher starts the project's workers (`se` or `orca`); older rows are `se`.
    add_column(&tx, "projects", "launcher", "TEXT NOT NULL DEFAULT 'se'")?;
    // Kanbot: the project's GitHub account; NULL (older rows) uses KANBAN_GH_USER.
    add_column(&tx, "projects", "gh_user", "TEXT")?;
    // Kanbot: indexes for the statistics page, so it reads only the rows it counts.
    tx.execute_batch(STATS_INDEXES)?;
    bump(&tx, 14)?;
    tx.commit()?;
    Ok(())
}

/// v2: `tasks.project_id`, its index, and a default project when there is none.
fn v2(tx: &Transaction, d: &DefaultProject) -> Result<()> {
    let default_sql = d.id.replace('\'', "''");
    add_column(
        tx,
        "tasks",
        "project_id",
        &format!("TEXT NOT NULL DEFAULT '{default_sql}'"),
    )?;
    tx.execute(
        "CREATE INDEX IF NOT EXISTS idx_tasks_project_status \
         ON tasks(project_id, status, column_order)",
        [],
    )?;
    let projects: i64 = tx.query_row("SELECT COUNT(*) FROM projects", [], |r| r.get(0))?;
    if projects == 0 {
        tx.execute(
            "INSERT INTO projects (id, name, color, icon, sort_order, archived, created_at) \
             VALUES (?1, ?2, ?3, ?4, 0, 0, ?5)",
            params![d.id, d.name, d.color, d.icon, now_iso()],
        )?;
    }
    bump(tx, 2)
}

/// v12: `projects.priority`; a project with the old `high_priority` switch on becomes
/// `high`. Keyed on the stored version, so an interrupted run is redone.
fn v12(tx: &Transaction) -> Result<()> {
    if schema_version(tx)? >= 12 {
        return Ok(());
    }
    let cols = columns(tx, "projects")?;
    if !cols.contains("priority") {
        tx.execute(
            "ALTER TABLE projects ADD COLUMN priority TEXT NOT NULL DEFAULT 'normal'",
            [],
        )?;
    }
    if cols.contains("high_priority") {
        tx.execute(
            "UPDATE projects SET priority='high' WHERE high_priority != 0",
            [],
        )?;
    }
    bump(tx, 12)
}

/// v13: drop the unused `projects.high_priority` (left in place if SQLite refuses).
fn v13(tx: &Transaction) -> Result<()> {
    if columns(tx, "projects")?.contains("high_priority") {
        // Some SQLite builds cannot drop it; the column then stays, unused.
        let _ = tx.execute("ALTER TABLE projects DROP COLUMN high_priority", []);
    }
    bump(tx, 13)
}

fn columns(conn: &Connection, table: &str) -> Result<HashSet<String>> {
    let mut st = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let names = st.query_map([], |r| r.get::<_, String>(1))?;
    Ok(names.collect::<rusqlite::Result<_>>()?)
}

fn add_column(tx: &Transaction, table: &str, col: &str, decl: &str) -> Result<()> {
    if !columns(tx, table)?.contains(col) {
        tx.execute(&format!("ALTER TABLE {table} ADD COLUMN {col} {decl}"), [])?;
    }
    Ok(())
}

/// Raise the stored version to `n` if it is lower; never lower it.
fn bump(tx: &Transaction, n: i64) -> Result<()> {
    if schema_version(tx)? < n {
        tx.execute(
            "UPDATE meta SET value=?1 WHERE key='schema_version'",
            [n.to_string()],
        )?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "migrate_tests.rs"]
mod tests;
