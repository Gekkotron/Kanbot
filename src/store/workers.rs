//! The `workers` table: one row per worker start; a card's current worker is its newest
//! row (docs/BEHAVIOR.md, A.1.5).

use rusqlite::{Connection, OptionalExtension, Row, params};

use super::Result;
use crate::domain::provider::Provider;
use crate::domain::worker::WorkerState;

/// One stored worker start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worker {
    pub id: i64,
    pub task_id: String,
    pub project_id: String,
    pub label: String,
    pub worktree: Option<String>,
    pub branch: Option<String>,
    pub target: Option<String>,
    pub pr: Option<String>,
    pub state: WorkerState,
    pub started: String,
    pub ended: Option<String>,
    pub released_by: Option<String>,
    pub worktree_cleanup: Option<String>,
    pub cleanup_checked: Option<String>,
    pub gone_since: Option<String>,
    /// The model the worker was launched with; `None` for the provider's default.
    pub model: Option<String>,
    /// The CLI the worker was launched with (`claude`, `codex`, `gemini`); `None` is Claude.
    pub provider: Option<String>,
}

impl Worker {
    /// The CLI of this worker; a missing or unknown value means Claude.
    pub fn provider(&self) -> Provider {
        self.provider
            .as_deref()
            .and_then(Provider::parse)
            .unwrap_or_default()
    }
}

/// The fields of a row to insert.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewWorker {
    pub task_id: String,
    pub project_id: String,
    pub label: String,
    pub worktree: Option<String>,
    pub branch: Option<String>,
    pub target: Option<String>,
    pub pr: Option<String>,
    pub state: WorkerState,
    pub started: String,
    pub ended: Option<String>,
    pub released_by: Option<String>,
    pub worktree_cleanup: Option<String>,
    pub cleanup_checked: Option<String>,
}

impl NewWorker {
    /// A fresh claim: `running`, labelled with the card id, started `started`.
    pub fn claim(task_id: &str, project_id: &str, started: &str) -> Self {
        NewWorker {
            task_id: task_id.into(),
            project_id: project_id.into(),
            label: task_id.into(),
            worktree: None,
            branch: None,
            target: None,
            pr: None,
            state: WorkerState::Running,
            started: started.into(),
            ended: None,
            released_by: None,
            worktree_cleanup: None,
            cleanup_checked: None,
        }
    }
}

pub(super) const COLUMNS: &str = "id, task_id, project_id, label, worktree, branch, target, pr, state, \
                       started, ended, released_by, worktree_cleanup, cleanup_checked, gone_since, model, provider";

/// Insert a row; returns its id.
pub fn insert(conn: &Connection, w: &NewWorker) -> Result<i64> {
    conn.execute(
        "INSERT INTO workers (task_id, project_id, label, worktree, branch, target, pr, state, \
         started, ended, released_by, worktree_cleanup, cleanup_checked) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        params![
            w.task_id,
            w.project_id,
            w.label,
            w.worktree,
            w.branch,
            w.target,
            w.pr,
            w.state.as_str(),
            w.started,
            w.ended,
            w.released_by,
            w.worktree_cleanup,
            w.cleanup_checked,
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

/// Every row, oldest first.
pub fn list(conn: &Connection) -> Result<Vec<Worker>> {
    query(
        conn,
        &format!("SELECT {COLUMNS} FROM workers ORDER BY id"),
        [],
    )
}

/// Rows in state `running`, oldest first.
pub fn running(conn: &Connection) -> Result<Vec<Worker>> {
    query(
        conn,
        &format!("SELECT {COLUMNS} FROM workers WHERE state='running' ORDER BY id"),
        [],
    )
}

/// A card's current worker: its newest row.
pub fn current(conn: &Connection, task_id: &str) -> Result<Option<Worker>> {
    Ok(conn
        .query_row(
            &format!("SELECT {COLUMNS} FROM workers WHERE task_id=?1 ORDER BY id DESC LIMIT 1"),
            [task_id],
            from_row,
        )
        .optional()?)
}

/// Running workers plus running command jobs of `rule_key` (the reviews): the agents the
/// usage forecast counts (docs/BEHAVIOR.md, A.1.6).
pub fn running_agents(conn: &Connection, rule_key: &str) -> Result<i64> {
    Ok(conn.query_row(
        "SELECT (SELECT COUNT(*) FROM workers WHERE state = 'running') \
              + (SELECT COUNT(*) FROM command_jobs WHERE rule_key = ?1 AND state = 'running')",
        [rule_key],
        |r| r.get(0),
    )?)
}

/// The agents the usage forecast of `p`'s gate counts: running workers on `p` plus the
/// running command jobs of `rule_key` that run on `p`. A job runs its reviewer and its
/// fixer (`fixer`, the review setting), so it counts when either is `p`, once. A job's
/// reviewer is its ctx `reviewer` (the run's own choice) when set, else `reviewer` (the
/// review setting).
pub fn running_agents_on(
    conn: &Connection,
    rule_key: &str,
    p: Provider,
    reviewer: Provider,
    fixer: Provider,
) -> Result<i64> {
    Ok(conn.query_row(
        "SELECT (SELECT COUNT(*) FROM workers WHERE state = 'running' \
                   AND COALESCE(provider, 'claude') = ?2) \
              + (SELECT COUNT(*) FROM command_jobs WHERE rule_key = ?1 AND state = 'running' \
                   AND (?4 = ?2 OR COALESCE(CASE WHEN json_valid(ctx) \
                        THEN json_extract(ctx, '$.reviewer') END, ?3) = ?2))",
        rusqlite::params![rule_key, p.as_str(), reviewer.as_str(), fixer.as_str()],
        |r| r.get(0),
    )?)
}

/// The providers of the running workers, oldest first, one entry per worker.
pub fn running_providers(conn: &Connection) -> Result<Vec<Provider>> {
    Ok(running(conn)?.iter().map(Worker::provider).collect())
}

/// Workers and command jobs (reviews, and the merge inside them) in state `running`:
/// the automatic update waits until both are 0 (`crate::selfupdate::auto`).
pub fn running_work(conn: &Connection) -> Result<(i64, i64)> {
    Ok(conn.query_row(
        "SELECT (SELECT COUNT(*) FROM workers WHERE state = 'running'), \
                (SELECT COUNT(*) FROM command_jobs WHERE state = 'running')",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?)
}

/// Number of rows.
pub fn count(conn: &Connection) -> Result<i64> {
    Ok(conn.query_row("SELECT COUNT(*) FROM workers", [], |r| r.get(0))?)
}

pub(super) fn query<P: rusqlite::Params>(
    conn: &Connection,
    sql: &str,
    p: P,
) -> Result<Vec<Worker>> {
    let mut st = conn.prepare(sql)?;
    let rows = st.query_map(p, from_row)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn from_row(r: &Row) -> rusqlite::Result<Worker> {
    let state: String = r.get(8)?;
    let state = WorkerState::parse(&state).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(8, rusqlite::types::Type::Text, Box::new(e))
    })?;
    Ok(Worker {
        id: r.get(0)?,
        task_id: r.get(1)?,
        project_id: r.get(2)?,
        label: r.get(3)?,
        worktree: r.get(4)?,
        branch: r.get(5)?,
        target: r.get(6)?,
        pr: r.get(7)?,
        state,
        started: r.get(9)?,
        ended: r.get(10)?,
        released_by: r.get(11)?,
        worktree_cleanup: r.get(12)?,
        cleanup_checked: r.get(13)?,
        gone_since: r.get(14)?,
        model: r.get(15)?,
        provider: r.get(16)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testutil::{add_task, temp_store};

    #[test]
    fn insert_and_read_back() {
        let (_dir, store) = temp_store();
        add_task(&store, "T-001");
        let mut w = NewWorker::claim("T-001", "default", "2026-12-01T00:00:00+00:00");
        w.worktree = Some("/wt/a".into());
        let id = store.write(|tx| insert(tx, &w)).unwrap();
        let rows = store.read(list).unwrap();
        assert_eq!(rows.len(), 1);
        let got = &rows[0];
        assert_eq!(got.id, id);
        assert_eq!(got.label, "T-001");
        assert_eq!(got.worktree.as_deref(), Some("/wt/a"));
        assert_eq!(got.state, WorkerState::Running);
        assert_eq!(got.gone_since, None);
        assert_eq!(got.model, None);
    }

    #[test]
    fn a_new_row_reads_as_claude() {
        let (_dir, store) = temp_store();
        add_task(&store, "T-001");
        store
            .write(|tx| insert(tx, &NewWorker::claim("T-001", "default", "a")))
            .unwrap();
        let w = store.read(|c| current(c, "T-001")).unwrap().unwrap();
        assert_eq!(w.provider, None);
        assert_eq!(w.provider(), Provider::Claude);
    }

    #[test]
    fn an_unknown_provider_value_reads_as_claude() {
        let (_dir, store) = temp_store();
        add_task(&store, "T-001");
        let id = store
            .write(|tx| insert(tx, &NewWorker::claim("T-001", "default", "a")))
            .unwrap();
        store
            .write(|tx| {
                tx.execute("UPDATE workers SET provider='foo' WHERE id=?1", [id])?;
                Ok(())
            })
            .unwrap();
        let w = store.read(|c| current(c, "T-001")).unwrap().unwrap();
        assert_eq!(w.provider.as_deref(), Some("foo"));
        assert_eq!(w.provider(), Provider::Claude);
    }

    #[test]
    fn set_agent_records_provider_and_model() {
        let (_dir, store) = temp_store();
        add_task(&store, "T-001");
        let id = store
            .write(|tx| insert(tx, &NewWorker::claim("T-001", "default", "a")))
            .unwrap();
        store
            .write(|tx| {
                crate::store::worker_ops::set_agent(
                    tx,
                    id,
                    Provider::Gemini,
                    Some("gemini-2.5-pro"),
                )
            })
            .unwrap();
        let w = store.read(|c| current(c, "T-001")).unwrap().unwrap();
        assert_eq!(w.provider.as_deref(), Some("gemini"));
        assert_eq!(w.provider(), Provider::Gemini);
        assert_eq!(w.model.as_deref(), Some("gemini-2.5-pro"));
    }

    #[test]
    fn current_worker_is_the_newest_row() {
        let (_dir, store) = temp_store();
        add_task(&store, "T-001");
        let mut first = NewWorker::claim("T-001", "default", "a");
        first.state = WorkerState::Blocked;
        store.write(|tx| insert(tx, &first)).unwrap();
        let second = store
            .write(|tx| insert(tx, &NewWorker::claim("T-001", "default", "b")))
            .unwrap();
        let cur = store.read(|c| current(c, "T-001")).unwrap().unwrap();
        assert_eq!(cur.id, second);
        assert_eq!(cur.started, "b");
        assert_eq!(store.read(count).unwrap(), 2);
        assert_eq!(store.read(running).unwrap().len(), 1);
        assert!(store.read(|c| current(c, "T-404")).unwrap().is_none());
    }

    #[test]
    fn a_worker_needs_an_existing_card() {
        let (_dir, store) = temp_store();
        let err = store
            .write(|tx| insert(tx, &NewWorker::claim("T-404", "default", "a")))
            .unwrap_err();
        assert!(err.to_string().contains("FOREIGN KEY"), "{err}");
    }
}
