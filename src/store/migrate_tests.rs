//! Migration tests on databases built here, shaped like agent-kanban's files.

use std::path::Path;

use rusqlite::Connection;
use rusqlite::types::Value;

use super::*;
use crate::store::{OpenMode, Store};

/// The base tables of schema.sql plus every column the v2..v13 migrations add: what an
/// agent-kanban v13 database looks like.
fn v13_schema(conn: &Connection, legacy_high_priority: bool) {
    conn.execute_batch(SCHEMA).unwrap();
    conn.execute_batch(
        "CREATE INDEX idx_tasks_project_status ON tasks(project_id, status, column_order);
         ALTER TABLE projects ADD COLUMN auto_merge INTEGER NOT NULL DEFAULT 0;
         ALTER TABLE projects ADD COLUMN max_workers INTEGER;
         ALTER TABLE projects ADD COLUMN description TEXT NOT NULL DEFAULT '';
         ALTER TABLE projects ADD COLUMN goal TEXT NOT NULL DEFAULT '';
         ALTER TABLE projects ADD COLUMN priority TEXT NOT NULL DEFAULT 'normal';
         UPDATE meta SET value='13' WHERE key='schema_version';
         UPDATE meta SET value='4' WHERE key='next_id';",
    )
    .unwrap();
    if legacy_high_priority {
        conn.execute_batch(
            "ALTER TABLE projects ADD COLUMN high_priority INTEGER NOT NULL DEFAULT 0",
        )
        .unwrap();
    }
}

/// One or more rows in every table of a v13 database.
fn v13_rows(conn: &Connection) {
    conn.execute_batch(
        "INSERT INTO projects (id, name, color, icon, sort_order, archived, path, created_at,
            auto_merge, max_workers, description, goal, priority) VALUES
          ('app', 'App', '#112233', 'A', 0, 0, '/repo/app', '2026-01-01T00:00:00+00:00',
            1, 3, 'the app', 'ship it', 'high'),
          ('old', 'Old', '#F10D30', 'O', 1, 1, NULL, '2026-01-02T00:00:00+00:00',
            0, NULL, '', '', 'low');
         INSERT INTO tasks (id, title, status, priority, size, assignee, description, acceptance,
            external_blocker, created_at, moved_at, column_order, project_id, archived_at) VALUES
          ('T-001', 'First', 'done', 'high', 'S', 'claude', 'd', 'a', NULL,
            '2026-01-01T00:00:00+00:00', '2026-01-03T00:00:00+00:00', 0, 'app', NULL),
          ('T-002', 'Second', 'testing', 'normal', 'M', NULL, '', '', 'DevOps',
            '2026-01-01T00:00:00+00:00', '2026-01-04T00:00:00+00:00', 1, 'app', NULL),
          ('T-003', 'Тест', 'cancelled', 'low', 'XL', NULL, '', '', NULL,
            '2026-01-01T00:00:00+00:00', '2026-01-05T00:00:00+00:00', 0, 'old',
            '2026-01-06T00:00:00+00:00');
         INSERT INTO task_links VALUES ('T-002', 'pr', 'https://github.com/o/r/pull/1'),
                                       ('T-002', 'memory', 'notes');
         INSERT INTO task_attachments VALUES ('00ff00ff00ff00ff', 'T-001', 'shot.png',
            'image/png', 1234, '2026-01-01T00:00:00+00:00', 'user');
         INSERT INTO task_history (task_id, ts, actor, action, from_status, to_status, comment)
           VALUES ('T-001', '2026-01-01T00:00:00+00:00', 'user', 'create', NULL, 'backlog', NULL),
                  ('T-001', '2026-01-03T00:00:00+00:00', 'claude', 'move', 'testing', 'done', 'ok'),
                  ('T-002', '2026-01-04T00:00:00+00:00', 'agent:x', 'comment', NULL, NULL, 'hi');
         INSERT INTO task_blockers VALUES ('T-002', 'T-001');
         INSERT INTO project_sources VALUES ('app', 'plan_md', '{\"file\":\"PLAN.md\"}', NULL,
            '2026-01-01T00:00:00+00:00');
         INSERT INTO rule_firings VALUES ('builtin:review-auto', 'T-002',
            '2026-01-04T00:00:00+00:00', '2026-01-04T00:01:00+00:00');
         INSERT INTO command_runs VALUES ('builtin:review', 'T-002', 2,
            '2026-01-04T00:02:00+00:00', 75);
         INSERT INTO command_jobs VALUES ('builtin:review', 'T-002', 'queued', 'review', '{}',
            NULL, NULL, '2026-01-04T00:03:00+00:00', NULL);
         INSERT INTO task_agent_status VALUES ('T-002', 'working', NULL, 'wt', NULL, NULL,
            'pending', 'agent:kanban-sync', '2026-01-04T00:00:00+00:00');
         INSERT INTO settings VALUES ('max_workers_total', '6'), ('autopilot_enabled', '1');",
    )
    .unwrap();
}

const V13_TABLES: [&str; 14] = [
    "projects",
    "tasks",
    "task_links",
    "task_attachments",
    "task_history",
    "task_blockers",
    "project_sources",
    "rule_firings",
    "command_runs",
    "command_jobs",
    "task_agent_status",
    "settings",
    "meta",
    "sqlite_sequence",
];

/// Every row of `table`, in rowid order (or key order when there is no rowid).
fn dump(conn: &Connection, table: &str) -> Vec<Vec<Value>> {
    let mut st = conn
        .prepare(&format!("SELECT * FROM {table} ORDER BY 1, 2"))
        .unwrap();
    let n = st.column_count();
    st.query_map([], |r| (0..n).map(|i| r.get::<_, Value>(i)).collect())
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

fn fixture(path: &Path, legacy_high_priority: bool) {
    let conn = Connection::open(path).unwrap();
    v13_schema(&conn, legacy_high_priority);
    v13_rows(&conn);
}

fn open(path: &Path) -> Store {
    Store::open_with(path, OpenMode::Existing, &DefaultProject::default()).unwrap()
}

fn version(store: &Store) -> i64 {
    store.read(schema_version).unwrap()
}

fn cols(store: &Store, table: &str) -> HashSet<String> {
    store.read(|c| columns(c, table)).unwrap()
}

#[test]
fn v13_database_migrates_to_v14_and_keeps_every_row() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tasks.db");
    fixture(&path, false);
    let before: Vec<_> = {
        let conn = Connection::open(&path).unwrap();
        V13_TABLES.iter().map(|t| dump(&conn, t)).collect()
    };

    let store = open(&path);
    assert_eq!(version(&store), 14);
    let after: Vec<_> = store
        .read(|c| Ok(V13_TABLES.iter().map(|t| dump(c, t)).collect()))
        .unwrap();
    for (i, table) in V13_TABLES.iter().enumerate() {
        let (b, a) = (&before[i], &after[i]);
        match *table {
            // v14 bumps the version and seeds the pause flag; nothing else changes.
            "meta" => {
                assert_eq!(a.len(), b.len());
                assert!(a.contains(&vec![
                    Value::Text("schema_version".into()),
                    Value::Text("14".into())
                ]));
                assert!(a.contains(&vec![
                    Value::Text("next_id".into()),
                    Value::Text("4".into())
                ]));
            }
            "settings" => {
                assert!(b.iter().all(|row| a.contains(row)), "settings row lost");
                assert_eq!(a.len(), b.len() + 1);
            }
            _ => assert_eq!(a, b, "table {table} changed"),
        }
    }
    // The v14 tables exist and are empty; no default project was added.
    for table in ["workers", "worker_sync"] {
        let n: i64 = store
            .read(|c| Ok(c.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))?))
            .unwrap();
        assert_eq!(n, 0, "{table}");
    }
    assert!(
        !after[0]
            .iter()
            .any(|row| row[0] == Value::Text("default".into()))
    );
}

#[test]
fn reopening_is_a_no_op() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tasks.db");
    fixture(&path, false);
    let first: Vec<_> = open(&path)
        .read(|c| Ok(V13_TABLES.iter().map(|t| dump(c, t)).collect::<Vec<_>>()))
        .unwrap();
    let second: Vec<_> = open(&path)
        .read(|c| Ok(V13_TABLES.iter().map(|t| dump(c, t)).collect::<Vec<_>>()))
        .unwrap();
    assert_eq!(first, second);
}

#[test]
fn leftover_high_priority_column_is_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tasks.db");
    fixture(&path, true);
    let store = open(&path);
    assert!(!cols(&store, "projects").contains("high_priority"));
    let n: i64 = store
        .read(|c| Ok(c.query_row("SELECT COUNT(*) FROM projects", [], |r| r.get(0))?))
        .unwrap();
    assert_eq!(n, 2);
}

#[test]
fn v11_high_priority_switch_maps_to_priority_high() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tasks.db");
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        conn.execute_batch(
            "ALTER TABLE projects ADD COLUMN high_priority INTEGER NOT NULL DEFAULT 0;
             UPDATE meta SET value='11' WHERE key='schema_version';
             INSERT INTO projects (id, name, created_at, high_priority) VALUES
               ('hot', 'Hot', 'x', 1), ('cold', 'Cold', 'x', 0);",
        )
        .unwrap();
    }
    let store = open(&path);
    let rows: Vec<(String, String)> = store
        .read(|c| {
            let mut st = c.prepare("SELECT id, priority FROM projects ORDER BY id")?;
            let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
        .unwrap();
    assert_eq!(
        rows,
        vec![
            ("cold".into(), "normal".into()),
            ("hot".into(), "high".into())
        ]
    );
    assert!(!cols(&store, "projects").contains("high_priority"));
    assert_eq!(version(&store), 14);
}

#[test]
fn pre_v2_database_gets_project_ids_and_a_default_project() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tasks.db");
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE tasks (id TEXT PRIMARY KEY, title TEXT NOT NULL,
               status TEXT NOT NULL DEFAULT 'backlog', priority TEXT NOT NULL DEFAULT 'normal',
               size TEXT NOT NULL DEFAULT 'M', assignee TEXT, description TEXT NOT NULL DEFAULT '',
               acceptance TEXT NOT NULL DEFAULT '', external_blocker TEXT, created_at TEXT NOT NULL,
               moved_at TEXT NOT NULL, column_order INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO meta VALUES ('schema_version', '1'), ('next_id', '2');
             INSERT INTO tasks (id, title, created_at, moved_at) VALUES ('T-001', 'Old', 'x', 'x');",
        )
        .unwrap();
    }
    let defaults = DefaultProject::from_lookup(|k| match k {
        "KANBAN_DEFAULT_PROJECT_ID" => Some("main".into()),
        "KANBAN_DEFAULT_PROJECT_NAME" => Some("main board".into()),
        _ => None,
    });
    let store = Store::open_with(&path, OpenMode::Existing, &defaults).unwrap();
    let (project, archived): (String, Option<String>) = store
        .read(|c| {
            Ok(
                c.query_row("SELECT project_id, archived_at FROM tasks", [], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })?,
            )
        })
        .unwrap();
    assert_eq!((project.as_str(), archived), ("main", None));
    let (id, name, icon): (String, String, String) = store
        .read(|c| {
            Ok(c.query_row("SELECT id, name, icon FROM projects", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?)
        })
        .unwrap();
    assert_eq!(
        (id.as_str(), name.as_str(), icon.as_str()),
        ("main", "main board", "M")
    );
    assert_eq!(version(&store), 14);
    for col in [
        "path",
        "auto_merge",
        "max_workers",
        "description",
        "goal",
        "priority",
    ] {
        assert!(cols(&store, "projects").contains(col), "{col}");
    }
}

#[test]
fn fresh_database_is_v14_with_a_default_project_and_pause_flag() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_with(
        &dir.path().join("new.db"),
        OpenMode::Create,
        &DefaultProject::default(),
    )
    .unwrap();
    assert_eq!(version(&store), 14);
    let (id, icon, color): (String, String, String) = store
        .read(|c| {
            Ok(
                c.query_row("SELECT id, icon, color FROM projects", [], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })?,
            )
        })
        .unwrap();
    assert_eq!(
        (id.as_str(), icon.as_str(), color.as_str()),
        ("default", "D", "#F10D30")
    );
    let paused: String = store
        .read(|c| {
            Ok(c.query_row(
                "SELECT value FROM settings WHERE key='automation_paused'",
                [],
                |r| r.get(0),
            )?)
        })
        .unwrap();
    assert_eq!(paused, "0");
    assert!(!cols(&store, "projects").contains("high_priority"));
}

#[test]
fn a_newer_version_is_never_lowered() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tasks.db");
    fixture(&path, false);
    Connection::open(&path)
        .unwrap()
        .execute("UPDATE meta SET value='15' WHERE key='schema_version'", [])
        .unwrap();
    assert_eq!(version(&open(&path)), 15);
}

#[test]
fn deleting_a_card_cascades_to_its_worker_rows() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tasks.db");
    fixture(&path, false);
    let store = open(&path);
    store
        .write(|tx| {
            tx.execute(
                "INSERT INTO workers (task_id, project_id, started) VALUES ('T-002', 'app', 'x')",
                [],
            )?;
            tx.execute("INSERT INTO worker_sync (task_id) VALUES ('T-002')", [])?;
            tx.execute("DELETE FROM tasks WHERE id='T-002'", [])?;
            Ok(())
        })
        .unwrap();
    let n: i64 = store
        .read(|c| {
            Ok(c.query_row(
                "SELECT (SELECT COUNT(*) FROM workers) + (SELECT COUNT(*) FROM worker_sync)",
                [],
                |r| r.get(0),
            )?)
        })
        .unwrap();
    assert_eq!(n, 0);
}

#[test]
fn a_v14_database_from_an_older_kanbot_gains_the_later_worker_sync_columns() {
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
