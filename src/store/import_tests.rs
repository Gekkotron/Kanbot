//! Import tests: JSON worker files shaped like an agent-kanban install's.

use std::fs;

use super::*;
use crate::store::testutil::{add_task, temp_store};

const APP_SLOTS: &str = r#"{
  "T-001": {"label": "T-001 First card", "worktree": "/wt/first", "started": "2026-12-07T10:00:00Z",
            "state": "done", "owner": "kanban-main", "target": "terminal:abc", "branch": "feat/a",
            "pr": "https://github.com/o/r/pull/1", "ended": "2026-12-07T11:00:00Z",
            "released_by": "kanban-sync", "worktree_cleanup": "deleted",
            "cleanup_checked": "2026-12-07T11:05:00Z"},
  "T-002": {"label": "T-002 Second", "worktree": "/wt/second", "started": "2026-12-07T12:00:00Z",
            "state": "running"},
  "T-003": {"label": "never started", "worktree": "", "state": "running"},
  "T-404": {"label": "deleted card", "worktree": "/wt/gone", "state": "running"},
  "T-005": "not an entry"
}"#;

const MEMO: &str = r#"{
  "T-002": {"pushed": "da39a3ee", "pushed_at": "2026-12-07T12:01:00+00:00", "q_key": "k1",
            "q_at": "2026-12-07T12:02:00Z", "relayed": [10, 11], "delivered": true,
            "last_state": "working", "pr_url": null, "pr_number": 7, "ci": "pending"},
  "T-404": {"pushed": null}
}"#;

fn setup() -> (tempfile::TempDir, Store, PathBuf) {
    let (dir, store) = temp_store();
    for id in ["T-001", "T-002", "T-003"] {
        add_task(&store, id);
    }
    let data = dir.path().join("data");
    fs::create_dir(&data).unwrap();
    (dir, store, data)
}

#[test]
fn imports_slot_entries_with_a_worktree_and_the_memo() {
    let (_dir, store, data) = setup();
    fs::write(data.join("app-main-agent-state.json"), APP_SLOTS).unwrap();
    fs::write(data.join("sync-state.json"), MEMO).unwrap();

    let report = import_json_state(&store, &data).unwrap();
    assert!(report.ran);
    assert_eq!(report.workers, 2);
    assert_eq!(report.memos, 1);
    assert_eq!(report.skipped.len(), 2, "{:?}", report.skipped);
    assert!(
        report
            .skipped
            .iter()
            .any(|s| s.contains("T-404: no such card"))
    );

    let rows = store.read(workers::list).unwrap();
    let first = &rows[0];
    assert_eq!(first.task_id, "T-001");
    assert_eq!(first.project_id, "default");
    assert_eq!(first.label, "T-001 First card");
    assert_eq!(first.state, WorkerState::Done);
    assert_eq!(first.started, "2026-12-07T10:00:00+00:00");
    assert_eq!(first.ended.as_deref(), Some("2026-12-07T11:00:00+00:00"));
    assert_eq!(
        first.cleanup_checked.as_deref(),
        Some("2026-12-07T11:05:00+00:00")
    );
    assert_eq!(first.target.as_deref(), Some("terminal:abc"));
    assert_eq!(first.branch.as_deref(), Some("feat/a"));
    assert_eq!(first.pr.as_deref(), Some("https://github.com/o/r/pull/1"));
    assert_eq!(first.released_by.as_deref(), Some("kanban-sync"));
    assert_eq!(first.worktree_cleanup.as_deref(), Some("deleted"));
    assert_eq!(first.gone_since, None);
    assert_eq!(rows[1].task_id, "T-002");
    assert_eq!(rows[1].state, WorkerState::Running);

    let memo = store
        .read(|c| worker_sync::get(c, "T-002"))
        .unwrap()
        .unwrap();
    assert_eq!(memo.pushed.as_deref(), Some("da39a3ee"));
    assert_eq!(memo.pushed_at.as_deref(), Some("2026-12-07T12:01:00+00:00"));
    assert_eq!(memo.q_at.as_deref(), Some("2026-12-07T12:02:00+00:00"));
    assert_eq!(memo.q_key.as_deref(), Some("k1"));
    assert_eq!(memo.relayed, vec![10, 11]);
    assert!(memo.delivered);
    assert_eq!(memo.pr_url, None);
    assert_eq!(memo.pr_number, Some(7));
    assert_eq!(memo.ci.as_deref(), Some("pending"));
}

#[test]
fn import_is_idempotent_and_leaves_the_files_untouched() {
    let (_dir, store, data) = setup();
    fs::write(data.join("app-main-agent-state.json"), APP_SLOTS).unwrap();
    fs::write(data.join("sync-state.json"), MEMO).unwrap();

    import_json_state(&store, &data).unwrap();
    let again = import_json_state(&store, &data).unwrap();
    assert!(!again.ran);
    assert_eq!(store.read(workers::count).unwrap(), 2);
    assert_eq!(
        fs::read_to_string(data.join("app-main-agent-state.json")).unwrap(),
        APP_SLOTS
    );
    assert_eq!(
        fs::read_to_string(data.join("sync-state.json")).unwrap(),
        MEMO
    );
}

#[test]
fn several_files_and_a_broken_one() {
    let (_dir, store, data) = setup();
    fs::write(
        data.join("a-main-agent-state.json"),
        r#"{"T-001": {"worktree": "/wt/a", "started": "2026-12-07T10:00:00Z"}}"#,
    )
    .unwrap();
    fs::write(data.join("b-main-agent-state.json"), "{not json").unwrap();
    fs::write(
        data.join("c-main-agent-state.json"),
        r#"{"T-003": {"worktree": "/wt/c", "state": "cancelled"}}"#,
    )
    .unwrap();
    fs::write(
        data.join("notes.json"),
        r#"{"T-002": {"worktree": "/wt/x"}}"#,
    )
    .unwrap();

    let report = import_json_state(&store, &data).unwrap();
    assert_eq!(report.workers, 2);
    assert_eq!(report.memos, 0);
    assert!(report.skipped[0].contains("b-main-agent-state.json: not valid JSON"));
    let rows = store.read(workers::list).unwrap();
    let cards: Vec<&str> = rows.iter().map(|w| w.task_id.as_str()).collect();
    assert_eq!(cards, ["T-001", "T-003"]);
    // A missing label falls back to the card id; a missing state is a running worker.
    assert_eq!(rows[0].label, "T-001");
    assert_eq!(rows[0].state, WorkerState::Running);
    assert_eq!(rows[1].state, WorkerState::Cancelled);
}

#[test]
fn nothing_to_do_without_worker_files() {
    let (_dir, store, data) = setup();
    fs::write(data.join("sync-state.json"), MEMO).unwrap();
    assert_eq!(
        import_json_state(&store, &data).unwrap(),
        ImportReport::default()
    );
    assert!(
        store
            .read(|c| worker_sync::get(c, "T-002"))
            .unwrap()
            .is_none()
    );
    let missing = data.join("nope");
    assert!(!import_json_state(&store, &missing).unwrap().ran);
}

#[test]
fn a_store_that_already_has_workers_imports_nothing() {
    let (_dir, store, data) = setup();
    store
        .write(|tx| workers::insert(tx, &NewWorker::claim("T-003", "default", "x")))
        .unwrap();
    fs::write(data.join("app-main-agent-state.json"), APP_SLOTS).unwrap();
    let report = import_json_state(&store, &data).unwrap();
    assert!(!report.ran);
    assert_eq!(store.read(workers::count).unwrap(), 1);
}

#[test]
fn unknown_state_is_skipped_with_the_reason() {
    let (_dir, store, data) = setup();
    fs::write(
        data.join("app-main-agent-state.json"),
        r#"{"T-001": {"worktree": "/wt/a", "state": "paused"}}"#,
    )
    .unwrap();
    let report = import_json_state(&store, &data).unwrap();
    assert_eq!(report.workers, 0);
    assert!(report.skipped[0].ends_with(
        "T-001: unknown worker state: 'paused'; valid: running, done, blocked, cancelled"
    ));
}
