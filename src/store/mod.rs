//! The SQLite store: one file shared by the board and every `kanbot mcp` process
//! (docs/BEHAVIOR.md, B.0 and B.1).
//!
//! The API every later module builds on, frozen from phase 2:
//! - [`Store::open`] runs the migrations and hands out pooled connections set up for
//!   sharing: WAL, `foreign_keys=ON`, busy timeout 15 s.
//! - [`Store::read`] runs a closure on a connection in autocommit mode.
//! - [`Store::write`] runs a closure in one `BEGIN IMMEDIATE` transaction: it commits when
//!   the closure returns `Ok` and rolls back when it returns `Err`.
//! - Table modules expose free functions over `&Connection` (a `&Transaction` derefs to
//!   one), so several of them compose inside a single `write`.
//! - [`StoreError`] is the one error type; the HTTP layer maps its variants to status
//!   codes and `{"detail": ...}` bodies.

pub mod agent_status;
pub mod attachments;
pub mod blockers;
pub mod claim;
pub mod command_ops;
pub mod comment_edit;
pub mod followup;
pub mod history;
pub mod import;
pub mod jobs;
pub mod meta;
mod migrate;
pub mod phone;
pub mod projects;
pub mod recovery;
pub mod review_usage;
pub mod settings;
pub mod slots;
pub mod snapshot;
pub mod sources;
pub mod stats_rows;
pub mod task_ops;
pub mod tasks;
pub mod worker_ops;
pub mod worker_sync;
pub mod workers;

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use r2d2_sqlite::SqliteConnectionManager;
use rusqlite::{Connection, Transaction, TransactionBehavior};
use scheduled_thread_pool::ScheduledThreadPool;

use crate::domain::Invalid;

pub use migrate::{DefaultProject, SCHEMA_VERSION};

/// How long a connection waits for another process's write lock.
pub const BUSY_TIMEOUT: Duration = Duration::from_secs(15);
/// Most connections one process keeps open.
const POOL_MAX: u32 = 8;
/// Threads opening connections, shared by every pool in the process.
const POOL_THREADS: usize = 3;

/// The background threads r2d2 opens connections on. Left to itself r2d2 starts three
/// new threads for every pool; a process that opens many stores (the test suite opens one
/// per test) then runs out of threads (`EAGAIN`) on small hosts.
fn pool_threads() -> Arc<ScheduledThreadPool> {
    static THREADS: OnceLock<Arc<ScheduledThreadPool>> = OnceLock::new();
    THREADS
        .get_or_init(|| {
            Arc::new(
                ScheduledThreadPool::builder()
                    .num_threads(POOL_THREADS)
                    .thread_name_pattern("store-pool-{}")
                    .build(),
            )
        })
        .clone()
}

pub type Result<T, E = StoreError> = std::result::Result<T, E>;

/// Every way a store call can fail.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// The thing asked for does not exist (HTTP 404). The text names it.
    #[error("{0}")]
    NotFound(String),
    /// The caller sent a value the domain refuses (HTTP 400/422).
    #[error("{0}")]
    Invalid(String),
    /// The caller may not change this (HTTP 403).
    #[error("{0}")]
    Forbidden(String),
    /// The card is not in the status the caller expected (HTTP 409).
    #[error("{0}")]
    Conflict(String),
    /// An upload is over the size limit (HTTP 413).
    #[error("{0}")]
    TooLarge(String),
    /// [`OpenMode::Existing`] and no file at the path.
    #[error(
        "kanban database not found: {} — check KANBAN_DB (the web server creates the \
         database on its first start)",
        .0.display()
    )]
    Missing(PathBuf),
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("database pool error: {0}")]
    Pool(#[from] r2d2::Error),
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("bad JSON: {0}")]
    Json(#[from] serde_json::Error),
}

impl From<Invalid> for StoreError {
    fn from(e: Invalid) -> Self {
        StoreError::Invalid(e.0)
    }
}

/// Whether opening may create a new database.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenMode {
    /// Create the file (and its parent dir) when missing: the board server.
    Create,
    /// Refuse a missing file: the MCP server, where a wrong `KANBAN_DB` must be an error
    /// rather than an empty board of its own.
    Existing,
}

/// A pool of connections to one database file.
#[derive(Clone)]
pub struct Store {
    pool: r2d2::Pool<SqliteConnectionManager>,
    path: PathBuf,
}

impl Store {
    /// Open (and migrate) the database at `path`, with the default project read from the
    /// environment.
    pub fn open(path: &Path, mode: OpenMode) -> Result<Store> {
        Self::open_with(path, mode, &DefaultProject::from_env())
    }

    /// Open (and migrate) the database at `path`.
    pub fn open_with(path: &Path, mode: OpenMode, defaults: &DefaultProject) -> Result<Store> {
        if !path.exists() {
            if mode == OpenMode::Existing {
                return Err(StoreError::Missing(path.to_path_buf()));
            }
            if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
                std::fs::create_dir_all(dir)?;
            }
        }
        let manager = SqliteConnectionManager::file(path).with_init(init_connection);
        let pool = r2d2::Pool::builder()
            .max_size(POOL_MAX)
            .min_idle(Some(1))
            .thread_pool(pool_threads())
            .build(manager)?;
        let store = Store {
            pool,
            path: path.to_path_buf(),
        };
        let mut conn = store.pool.get()?;
        migrate::migrate(&mut conn, defaults)?;
        Ok(store)
    }

    /// The database file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Run `f` on a connection in autocommit mode.
    pub fn read<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let conn = self.pool.get()?;
        f(&conn)
    }

    /// Run `f` in one `BEGIN IMMEDIATE` transaction: commit on `Ok`, roll back on `Err`.
    pub fn write<T>(&self, f: impl FnOnce(&Transaction) -> Result<T>) -> Result<T> {
        let mut conn = self.pool.get()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let out = f(&tx)?;
        tx.commit()?;
        Ok(out)
    }
}

/// Settings every pooled connection gets.
fn init_connection(conn: &mut Connection) -> rusqlite::Result<()> {
    conn.busy_timeout(BUSY_TIMEOUT)?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    let _mode: String = conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))?;
    Ok(())
}

#[cfg(test)]
pub(crate) mod testutil;

#[cfg(test)]
mod tests {
    use super::testutil::temp_store;
    use super::*;

    #[test]
    fn connections_use_wal_foreign_keys_and_busy_timeout() {
        let (_dir, store) = temp_store();
        store
            .read(|c| {
                let mode: String = c.query_row("PRAGMA journal_mode", [], |r| r.get(0))?;
                let fk: i64 = c.query_row("PRAGMA foreign_keys", [], |r| r.get(0))?;
                let busy: i64 = c.query_row("PRAGMA busy_timeout", [], |r| r.get(0))?;
                assert_eq!(mode, "wal");
                assert_eq!(fk, 1);
                assert_eq!(busy, 15_000);
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn write_commits_on_ok_and_rolls_back_on_err() {
        let (_dir, store) = temp_store();
        let put = |k: &'static str| {
            move |tx: &Transaction| -> Result<()> {
                tx.execute("INSERT INTO meta(key, value) VALUES (?1, 'x')", [k])?;
                Ok(())
            }
        };
        store.write(put("kept")).unwrap();
        let err = store
            .write(|tx| {
                put("dropped")(tx)?;
                Err::<(), _>(StoreError::Invalid("no".into()))
            })
            .unwrap_err();
        assert!(matches!(err, StoreError::Invalid(_)));
        let keys: Vec<String> = store
            .read(|c| {
                let mut st = c.prepare("SELECT key FROM meta WHERE value='x' ORDER BY key")?;
                let rows = st.query_map([], |r| r.get(0))?;
                Ok(rows.collect::<rusqlite::Result<_>>()?)
            })
            .unwrap();
        assert_eq!(keys, vec!["kept".to_string()]);
    }

    #[test]
    fn every_store_shares_one_pool_thread_pool() {
        assert!(Arc::ptr_eq(&pool_threads(), &pool_threads()));
        let (_a_dir, a) = temp_store();
        let (_b_dir, b) = temp_store();
        a.read(|_| Ok(())).unwrap();
        b.read(|_| Ok(())).unwrap();
    }

    #[test]
    fn existing_mode_refuses_a_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nope.db");
        let err = Store::open(&path, OpenMode::Existing).err().unwrap();
        assert!(matches!(err, StoreError::Missing(_)));
        assert!(err.to_string().starts_with("kanban database not found: "));
        assert!(!path.exists());
    }

    #[test]
    fn create_mode_makes_the_parent_dir() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a/b/tasks.db");
        Store::open(&path, OpenMode::Create).unwrap();
        assert!(path.exists());
    }

    #[test]
    fn writes_from_two_stores_on_one_file_serialize() {
        let (_dir, a) = temp_store();
        let b = Store::open_with(a.path(), OpenMode::Existing, &DefaultProject::default()).unwrap();
        let bump = |s: &Store| {
            s.write(|tx| {
                tx.execute(
                    "INSERT INTO settings(key, value) VALUES ('n', '1') \
                     ON CONFLICT(key) DO UPDATE SET value = CAST(value AS INTEGER) + 1",
                    [],
                )?;
                Ok(())
            })
        };
        let threads: Vec<_> = [a.clone(), b]
            .into_iter()
            .map(|s| std::thread::spawn(move || (0..25).for_each(|_| bump(&s).unwrap())))
            .collect();
        threads.into_iter().for_each(|t| t.join().unwrap());
        let n: String = a
            .read(
                |c| Ok(c.query_row("SELECT value FROM settings WHERE key='n'", [], |r| r.get(0))?),
            )
            .unwrap();
        assert_eq!(n, "50");
    }
}

#[cfg(test)]
mod claim_tests;
#[cfg(test)]
mod misc_tests;
#[cfg(test)]
mod projects_gh_tests;
#[cfg(test)]
mod task_ops_tests;
#[cfg(test)]
mod task_size_tests;
