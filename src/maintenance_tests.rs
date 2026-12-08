//! doctor and vacuum on throwaway databases.

use std::fs;

use serde_json::json;

use super::*;
use crate::store::DefaultProject;

fn new_db() -> (tempfile::TempDir, PathBuf, Store) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tasks.db");
    let store = Store::open_with(&path, OpenMode::Create, &DefaultProject::default()).unwrap();
    (dir, path, store)
}

fn exec(store: &Store, sql: &str) {
    store
        .write(|tx| {
            tx.execute_batch(sql)?;
            Ok(())
        })
        .unwrap();
}

const CARD: &str = "INSERT INTO tasks (id, title, created_at, moved_at, project_id, status) VALUES";

#[test]
fn healthy_database() {
    let (_dir, path, store) = new_db();
    exec(
        &store,
        &format!("{CARD} ('T-001', 'a', 'x', 'x', 'default', 'backlog');"),
    );
    exec(
        &store,
        "INSERT INTO task_history (task_id, ts, actor, action) VALUES
           ('T-001', '2026-01-01T00:00:00+00:00', 'user', 'create');",
    );
    let r = doctor(&path, None).unwrap();
    assert_eq!(r.db, path.display().to_string());
    assert_eq!(r.schema_version, "14");
    assert_eq!(
        Value::Object(r.rows.clone()),
        json!({"projects": 1, "tasks": 1, "task_history": 1, "task_links": 0, "task_blockers": 0})
    );
    assert_eq!(
        Value::Object(r.largest_histories.clone()),
        json!({"T-001": 1})
    );
    assert!(r.problems.is_empty(), "{:?}", r.problems);
    assert!(r.notes.is_empty());
    assert!(r.size_mb >= 0.0);
    let keys: Vec<String> = match serde_json::to_value(&r).unwrap() {
        Value::Object(m) => m.keys().cloned().collect(),
        _ => unreachable!(),
    };
    assert_eq!(
        keys,
        [
            "db",
            "size_mb",
            "schema_version",
            "rows",
            "largest_histories",
            "problems",
            "notes"
        ]
    );
}

#[test]
fn missing_database() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("none.db");
    let err = doctor(&path, None).unwrap_err();
    assert_eq!(
        err.to_string(),
        format!("database not found: {}", path.display())
    );
    assert!(vacuum(&path).is_err());
    assert!(!path.exists());
}

#[test]
fn history_spam_counts_close_identical_automation_rows() {
    let (_dir, path, store) = new_db();
    exec(
        &store,
        &format!("{CARD} ('T-001', 'a', 'x', 'x', 'default', 'backlog');"),
    );
    exec(
        &store,
        "INSERT INTO task_history (task_id, ts, actor, action, comment) VALUES
           ('T-001', '2026-01-01T00:00:00+00:00', 'automation', 'update', 'priority'),
           ('T-001', '2026-01-01T00:01:00+00:00', 'automation', 'update', 'priority'),
           ('T-001', '2026-01-01T00:02:00+00:00', 'automation', 'update', 'priority'),
           ('T-001', '2026-01-01T00:02:30+00:00', 'user', 'comment', 'stop'),
           ('T-001', '2026-01-01T00:03:00+00:00', 'automation', 'update', 'priority'),
           ('T-001', '2026-01-01T01:00:00+00:00', 'automation', 'update', 'priority');",
    );
    let ids: Vec<i64> = store
        .read(repeated_rows)
        .unwrap()
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    assert_eq!(ids, [2, 3]);
    let r = doctor(&path, None).unwrap();
    assert_eq!(r.problems.len(), 1);
    assert_eq!(r.problems[0].id, "history-spam");
    assert_eq!(
        r.problems[0].what,
        "2 repeated automation history rows (T-001 ×2)"
    );
}

#[test]
fn done_cards_relabelled_cancelled_and_orphans() {
    let (_dir, path, store) = new_db();
    exec(
        &store,
        &format!(
            "{CARD} ('T-001', 'a', 'x', 'x', 'default', 'cancelled'),
                    ('T-002', 'b', 'x', 'x', 'ghost', 'backlog');
             INSERT INTO task_history (task_id, ts, actor, action, from_status, to_status) VALUES
               ('T-001', 'x', 'automation', 'move', 'done', 'cancelled');"
        ),
    );
    let r = doctor(&path, None).unwrap();
    let ids: Vec<&str> = r.problems.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, ["done-as-cancelled", "orphan-tasks"]);
    assert_eq!(
        r.problems[0].what,
        "1 done tasks were relabelled 'cancelled' by an auto-archive rule ({'default': 1})"
    );
    assert_eq!(
        r.problems[1].what,
        "1 tasks belong to a project that does not exist"
    );
}

#[test]
fn project_path_notes_and_mcp_db_mismatch() {
    let (dir, path, store) = new_db();
    let root = dir.path();
    for p in ["no-mcp", "old", "new", "same"] {
        fs::create_dir(root.join(p)).unwrap();
    }
    fs::write(
        root.join("old/.mcp.json"),
        json!({"mcpServers": {"agent-kanban": {"command": "python",
            "args": ["-m", "kanban_mcp"], "env": {"KANBAN_DB": "/elsewhere/tasks.db"}}}})
        .to_string(),
    )
    .unwrap();
    fs::write(
        root.join("new/.mcp.json"),
        json!({"mcpServers": {"kanban": {"command": "/bin/kanbot", "args": ["mcp"],
            "env": {"KANBAN_DB": "~/other.db"}}, "unrelated": {"command": "x"}}})
        .to_string(),
    )
    .unwrap();
    fs::write(
        root.join("same/.mcp.json"),
        json!({"mcpServers": {"kanban": {"command": "kanbot", "args": ["mcp"],
            "env": {"KANBAN_DB": path.display().to_string()}}}})
        .to_string(),
    )
    .unwrap();
    let projects = [
        ("gone", root.join("gone")),
        ("nomcp", root.join("no-mcp")),
        ("old", root.join("old")),
        ("new", root.join("new")),
        ("same", root.join("same")),
    ];
    store
        .write(|tx| {
            for (i, (id, p)) in projects.iter().enumerate() {
                tx.execute(
                    "INSERT INTO projects (id, name, path, sort_order, created_at) \
                     VALUES (?1, ?1, ?2, ?3, 'x')",
                    rusqlite::params![id, p.display().to_string(), i as i64 + 1],
                )?;
            }
            tx.execute(
                "INSERT INTO projects (id, name, path, archived, created_at) \
                 VALUES ('arch', 'arch', '/nowhere', 1, 'x')",
                [],
            )?;
            Ok(())
        })
        .unwrap();

    let r = doctor(&path, Some(Path::new("/h"))).unwrap();
    assert_eq!(r.notes.len(), 2, "{:?}", r.notes);
    assert!(r.notes[0].starts_with("project 'gone': path does not exist: "));
    assert!(r.notes[1].starts_with("project 'nomcp': no .mcp.json in "));
    assert!(r.notes[1].ends_with("--project nomcp)"), "{}", r.notes[1]);
    let mismatches: Vec<&Problem> = r.problems.iter().collect();
    assert_eq!(mismatches.len(), 2, "{mismatches:?}");
    assert!(mismatches.iter().all(|p| p.id == "mcp-db-mismatch"));
    assert!(mismatches[0].what.ends_with(
        ": server 'agent-kanban' uses KANBAN_DB=/elsewhere/tasks.db, not this database"
    ));
    assert!(mismatches[0].fix.starts_with("kanbot connect "));
    assert!(mismatches[0].fix.contains(" --project old --db "));
    assert!(
        mismatches[1]
            .what
            .contains("server 'kanban' uses KANBAN_DB=~/other.db")
    );
}

#[test]
fn vacuum_reports_sizes() {
    let (_dir, path, store) = new_db();
    exec(
        &store,
        &format!("{CARD} ('T-001', 'a', 'x', 'x', 'default', 'backlog');"),
    );
    drop(store);
    let r = vacuum(&path).unwrap();
    assert!(r.before_mb >= 0.0 && r.after_mb >= 0.0);
    let v = serde_json::to_value(r).unwrap();
    assert!(v.get("before_mb").is_some() && v.get("after_mb").is_some());
    // The data survives.
    let s = Store::open(&path, OpenMode::Existing).unwrap();
    let n: i64 = s
        .read(|c| Ok(c.query_row("SELECT COUNT(*) FROM tasks", [], |r| r.get(0))?))
        .unwrap();
    assert_eq!(n, 1);
}

#[test]
fn helpers() {
    assert_eq!(shell_quote("/a/b-c_d.e"), "/a/b-c_d.e");
    assert_eq!(shell_quote("/a b"), "'/a b'");
    assert_eq!(shell_quote("it's"), "'it'\"'\"'s'");
    assert_eq!(shell_quote(""), "''");
    assert_eq!(thousands(7), "7");
    assert_eq!(thousands(1234), "1,234");
    assert_eq!(thousands(1_234_567), "1,234,567");
    assert_eq!(
        most_common(["b", "a", "a", "c", "b", "a"].into_iter(), 2),
        [("a", 3), ("b", 2)]
    );
}
