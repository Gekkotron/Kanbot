//! Columns added to v14 tables after v14 shipped: a v14 file from an older kanbot gains
//! them on open, keeps its rows, and stays at version 14.

use super::*;

#[test]
fn a_v14_database_from_an_older_kanbot_gains_the_later_columns() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tasks.db");
    {
        let store = Store::open_with(&path, OpenMode::Create, &DefaultProject::default()).unwrap();
        assert!(cols(&store, "worker_sync").contains("resumed"));
    }
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "ALTER TABLE worker_sync DROP COLUMN resumed;
             ALTER TABLE worker_sync DROP COLUMN pr_denied;
             ALTER TABLE workers DROP COLUMN model;
             ALTER TABLE workers DROP COLUMN provider;
             ALTER TABLE projects DROP COLUMN auto_refill;
             ALTER TABLE projects DROP COLUMN refill_min;
             ALTER TABLE projects DROP COLUMN gh_user;
             ALTER TABLE command_runs DROP COLUMN last_reviewer;
             INSERT INTO tasks (id, title, created_at, moved_at)
               VALUES ('T-001', 't', '2026-01-01T00:00:00+00:00', '2026-01-01T00:00:00+00:00');
             INSERT INTO worker_sync (task_id, q_key) VALUES ('T-001', 'k');",
        )
        .unwrap();
    }
    let store = open(&path);
    assert!(cols(&store, "worker_sync").contains("resumed"));
    assert!(cols(&store, "worker_sync").contains("pr_denied"));
    assert!(cols(&store, "workers").contains("model"));
    assert!(cols(&store, "workers").contains("provider"));
    assert!(cols(&store, "command_runs").contains("last_reviewer"));
    let p = store.read(|c| crate::store::projects::get_required(c, "default"));
    assert_eq!(
        p.map(|p| (p.auto_refill, p.refill_min, p.gh_user)).unwrap(),
        (false, 5, None)
    );
    let (q_key, version): (String, i64) = store
        .read(|c| {
            Ok((
                c.query_row("SELECT q_key FROM worker_sync", [], |r| r.get(0))?,
                schema_version(c)?,
            ))
        })
        .unwrap();
    assert_eq!(
        (q_key.as_str(), version),
        ("k", 14),
        "rows kept, version unchanged"
    );
}

#[test]
fn a_v14_database_from_an_older_kanbot_gains_the_stats_indexes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tasks.db");
    drop(Store::open_with(&path, OpenMode::Create, &DefaultProject::default()).unwrap());
    Connection::open(&path)
        .unwrap()
        .execute_batch("DROP INDEX idx_history_action; DROP INDEX idx_history_merged;")
        .unwrap();
    let store = open(&path);
    let names: Vec<String> = store
        .read(|c| {
            let mut st = c.prepare(
                "SELECT name FROM sqlite_master WHERE type = 'index' \
                 AND tbl_name = 'task_history' ORDER BY name",
            )?;
            let rows = st.query_map([], |r| r.get(0))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
        .unwrap();
    assert_eq!(
        names,
        [
            "idx_history_action",
            "idx_history_merged",
            "idx_history_task"
        ]
    );
    assert_eq!(store.read(schema_version).unwrap(), 14);
}

#[test]
fn a_v14_database_gains_the_recovery_table() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tasks.db");
    {
        let store = Store::open_with(&path, OpenMode::Create, &DefaultProject::default()).unwrap();
        assert!(cols(&store, "recovery").contains("episode"));
    }
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch("DROP TABLE recovery").unwrap();
    }
    let store = open(&path);
    assert!(cols(&store, "recovery").contains("next_at"));
    let version = store.read(schema_version).unwrap();
    assert_eq!(version, 14);
}
