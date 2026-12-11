//! `kanbot vacuum --prune-archived-days N` on throwaway databases.

use chrono::{DateTime, Utc};
use serde_json::json;

use super::*;
use crate::domain::time::parse_iso;
use crate::store::DefaultProject;

fn now() -> DateTime<Utc> {
    parse_iso("2026-12-11T12:00:00+00:00").unwrap()
}

/// T-001 and T-002 archived 40 days before `now`, T-003 5 days before, T-004 on the board.
/// Each has a create, two moves, a comment, an update and a `✅ merged` comment; T-001 has
/// four workers (no worktree; worktree deleted; worktree gone; worktree closed, kept on
/// disk on purpose), T-002 a running one; every card has a worker_sync row.
fn board() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tasks.db");
    let store = Store::open_with(&path, OpenMode::Create, &DefaultProject::default()).unwrap();
    store
        .write(|tx| {
            let archived = [
                ("T-001", Some("2026-11-01T12:00:00+00:00")),
                ("T-002", Some("2026-11-01T12:00:00+00:00")),
                ("T-003", Some("2026-12-06T12:00:00+00:00")),
                ("T-004", None),
            ];
            for (id, at) in archived {
                tx.execute(
                    "INSERT INTO tasks (id, title, status, created_at, moved_at, project_id, \
                     archived_at) VALUES (?1, ?1, 'done', 'x', 'x', 'default', ?2)",
                    rusqlite::params![id, at],
                )?;
                tx.execute_batch(&format!(
                    "INSERT INTO task_history (task_id, ts, actor, action, from_status, to_status, comment) VALUES
                       ('{id}', '2026-10-01T00:00:00+00:00', 'user', 'create', NULL, NULL, NULL),
                       ('{id}', '2026-10-01T00:01:00+00:00', 'user', 'move', 'backlog', 'testing', NULL),
                       ('{id}', '2026-10-01T00:02:00+00:00', 'claude', 'comment', NULL, NULL, 'progress'),
                       ('{id}', '2026-10-01T00:03:00+00:00', 'user', 'update', NULL, NULL, 'size: M → L'),
                       ('{id}', '2026-10-01T00:04:00+00:00', 'agent:review', 'comment', NULL, NULL, '✅ merged #7 (squash)'),
                       ('{id}', '2026-10-01T00:05:00+00:00', 'agent:review', 'move', 'testing', 'done', NULL);
                     INSERT INTO worker_sync (task_id) VALUES ('{id}');"
                ))?;
            }
            tx.execute_batch(
                "INSERT INTO workers (task_id, project_id, state, started, worktree, worktree_cleanup) VALUES
                   ('T-001', 'default', 'done', 's', NULL, NULL),
                   ('T-001', 'default', 'done', 's', '/wt/a', 'deleted'),
                   ('T-001', 'default', 'done', 's', '/wt/b', 'gone'),
                   ('T-001', 'default', 'done', 's', '/wt/c', 'closed'),
                   ('T-002', 'default', 'running', 's', '/wt/d', NULL),
                   ('T-003', 'default', 'done', 's', NULL, NULL),
                   ('T-004', 'default', 'done', 's', NULL, NULL);",
            )?;
            Ok(())
        })
        .unwrap();
    (dir, path)
}

fn count(path: &Path, sql: &str) -> i64 {
    Store::open(path, OpenMode::Existing)
        .unwrap()
        .read(|c| Ok(c.query_row(sql, [], |r| r.get(0))?))
        .unwrap()
}

#[test]
fn without_the_option_nothing_is_pruned_and_the_output_is_unchanged() {
    let (_d, path) = board();
    let r = vacuum_with(&path, None, now()).unwrap();
    assert_eq!(r.pruned, None);
    let v = serde_json::to_value(r).unwrap();
    assert_eq!(v.as_object().unwrap().len(), 2, "{v}");
    assert_eq!(count(&path, "SELECT COUNT(*) FROM task_history"), 24);
    assert_eq!(count(&path, "SELECT COUNT(*) FROM workers"), 7);
}

#[test]
fn prunes_the_cards_archived_longer_ago_and_keeps_what_the_board_still_needs() {
    let (_d, path) = board();
    let r = vacuum_with(&path, Some(30), now()).unwrap();
    assert_eq!(
        serde_json::to_value(r.pruned).unwrap(),
        json!({"cards": 2, "history": 6, "workers": 3, "worker_sync": 1})
    );
    // T-001 and T-002 keep their moves and the merged comment; the others keep everything.
    let left = |id: &str| {
        count(
            &path,
            &format!("SELECT COUNT(*) FROM task_history WHERE task_id = '{id}'"),
        )
    };
    assert_eq!(
        [left("T-001"), left("T-002"), left("T-003"), left("T-004")],
        [3, 3, 6, 6]
    );
    assert_eq!(
        count(
            &path,
            "SELECT COUNT(*) FROM task_history WHERE task_id = 'T-001' \
             AND (action = 'move' OR comment LIKE '✅ merged #%')"
        ),
        3
    );
    // The closed worktree's row stays for the cleanup to re-check; a running worker stays,
    // and so does its card's sync memo.
    assert_eq!(count(&path, "SELECT COUNT(*) FROM workers"), 4);
    assert_eq!(
        count(
            &path,
            "SELECT COUNT(*) FROM workers WHERE worktree IN ('/wt/c', '/wt/d')"
        ),
        2
    );
    assert_eq!(
        count(
            &path,
            "SELECT COUNT(*) FROM worker_sync WHERE task_id IN ('T-002', 'T-003', 'T-004')"
        ),
        3
    );
    // The cards themselves stay.
    assert_eq!(count(&path, "SELECT COUNT(*) FROM tasks"), 4);
}

#[test]
fn zero_days_prunes_every_archived_card() {
    let (_d, path) = board();
    let r = vacuum_with(&path, Some(0), now()).unwrap();
    assert_eq!(r.pruned.unwrap().cards, 3);
}

#[test]
fn a_cutoff_before_the_earliest_date_is_an_error_and_changes_nothing() {
    let (_d, path) = board();
    let err = vacuum_with(&path, Some(u32::MAX), now()).unwrap_err();
    assert!(
        matches!(err, MaintenanceError::PruneDaysOutOfRange(u32::MAX)),
        "{err:?}"
    );
    assert!(err.to_string().contains("4294967295"), "{err}");
    assert_eq!(count(&path, "SELECT COUNT(*) FROM task_history"), 24);
    assert_eq!(count(&path, "SELECT COUNT(*) FROM workers"), 7);
}

#[test]
fn a_large_cutoff_still_in_range_prunes_nothing() {
    let (_d, path) = board();
    let r = vacuum_with(&path, Some(90_000_000), now()).unwrap();
    assert_eq!(r.pruned.unwrap().cards, 0);
}
