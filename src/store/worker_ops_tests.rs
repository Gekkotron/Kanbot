use super::*;
use crate::store::testutil::{add_task, temp_store};
use crate::store::workers::{self, NewWorker};

fn claim(store: &crate::store::Store, task: &str, worktree: Option<&str>) -> i64 {
    let mut w = NewWorker::claim(task, "default", "2026-12-01T00:00:00+00:00");
    w.worktree = worktree.map(String::from);
    store.write(|tx| workers::insert(tx, &w)).unwrap()
}

#[test]
fn tracked_is_the_newest_row_per_card_and_needs_a_worktree() {
    let (_d, s) = temp_store();
    for t in ["T-001", "T-002", "T-003"] {
        add_task(&s, t);
    }
    claim(&s, "T-001", Some("/wt/old"));
    let newest = claim(&s, "T-001", Some("/wt/new"));
    claim(&s, "T-002", None);
    claim(&s, "T-003", Some("/wt/c"));
    claim(&s, "T-003", None); // restarted: the newest row has no worktree yet
    let rows = s.read(tracked).unwrap();
    let ids: Vec<_> = rows.iter().map(|w| (w.task_id.as_str(), w.id)).collect();
    assert_eq!(ids, [("T-001", newest)]);
}

#[test]
fn launch_target_release_and_delete() {
    let (_d, s) = temp_store();
    add_task(&s, "T-001");
    let id = claim(&s, "T-001", None);
    s.write(|tx| set_launch(tx, id, "/wt/a", Some("t:1"), Some("feat/a"), "T-001 Title"))
        .unwrap();
    let w = s.read(|c| get(c, id)).unwrap().unwrap();
    assert_eq!(
        (
            w.worktree.as_deref(),
            w.target.as_deref(),
            w.branch.as_deref(),
            w.label.as_str()
        ),
        (Some("/wt/a"), Some("t:1"), Some("feat/a"), "T-001 Title")
    );
    assert_eq!(w.model, None);
    s.write(|tx| set_agent(tx, id, Provider::Claude, Some("haiku")))
        .unwrap();
    let w = s.read(|c| get(c, id)).unwrap().unwrap();
    assert_eq!(w.model.as_deref(), Some("haiku"));
    assert!(
        s.write(|tx| set_target(tx, id, "/wt/a", Some("t:1"), "t:2"))
            .unwrap()
    );
    assert!(
        !s.write(|tx| set_target(tx, id, "/wt/a", Some("t:1"), "t:3"))
            .unwrap(),
        "old target changed meanwhile"
    );
    assert!(
        s.write(|tx| release(tx, id, WorkerState::Done, "kanban-sync", "t"))
            .unwrap()
    );
    assert!(
        !s.write(|tx| release(tx, id, WorkerState::Blocked, "x", "t"))
            .unwrap(),
        "only a running row is released"
    );
    let w = s.read(|c| get(c, id)).unwrap().unwrap();
    assert_eq!(
        (w.state, w.released_by.as_deref()),
        (WorkerState::Done, Some("kanban-sync"))
    );
    assert!(s.write(|tx| delete(tx, id)).unwrap());
    assert!(s.read(|c| get(c, id)).unwrap().is_none());
}

#[test]
fn a_resume_replaces_the_target_and_restarts_the_gone_clock() {
    let (_d, s) = temp_store();
    add_task(&s, "T-001");
    let id = claim(&s, "T-001", Some("/wt/a"));
    s.write(|tx| set_gone_since(tx, id, Some("2026-12-01T00:00:00+00:00")))
        .unwrap();
    let now = "2026-12-02T00:00:00+00:00";
    assert!(
        s.write(|tx| set_resumed(tx, id, Some("terminal:2"), now))
            .unwrap()
    );
    let w = s.read(|c| get(c, id)).unwrap().unwrap();
    assert_eq!(w.target.as_deref(), Some("terminal:2"));
    assert_eq!(w.gone_since.as_deref(), Some(now));
    assert!(s.write(|tx| set_resumed(tx, id, None, now)).unwrap());
    assert_eq!(s.read(|c| get(c, id)).unwrap().unwrap().target, None);
    s.write(|tx| release(tx, id, WorkerState::Done, "x", now))
        .unwrap();
    assert!(
        !s.write(|tx| set_resumed(tx, id, None, now)).unwrap(),
        "released"
    );
}

#[test]
fn gone_since_keeps_the_first_time_until_cleared() {
    let (_d, s) = temp_store();
    add_task(&s, "T-001");
    let id = claim(&s, "T-001", Some("/wt"));
    let read = |s: &crate::store::Store| s.read(|c| get(c, id)).unwrap().unwrap().gone_since;
    s.write(|tx| set_gone_since(tx, id, Some("t1"))).unwrap();
    s.write(|tx| set_gone_since(tx, id, Some("t2"))).unwrap();
    assert_eq!(read(&s).as_deref(), Some("t1"));
    s.write(|tx| set_gone_since(tx, id, None)).unwrap();
    assert_eq!(read(&s), None);
}

#[test]
fn pending_cleanup_rules() {
    let (_d, s) = temp_store();
    for t in ["T-001", "T-002", "T-003", "T-004", "T-005", "T-006"] {
        add_task(&s, t);
    }
    let rows = [
        ("T-001", WorkerState::Running, None, None),
        ("T-002", WorkerState::Done, None, None),
        (
            "T-003",
            WorkerState::Done,
            Some("deleted"),
            Some("2026-12-08T00:00:00+00:00"),
        ),
        (
            "T-004",
            WorkerState::Blocked,
            Some("closed"),
            Some("2026-12-08T09:30:00+00:00"),
        ),
        (
            "T-005",
            WorkerState::Blocked,
            Some("failed"),
            Some("2026-12-08T08:00:00+00:00"),
        ),
        ("T-006", WorkerState::Done, Some("closed"), None),
    ];
    for (t, state, cleanup, checked) in rows {
        let mut w = NewWorker::claim(t, "default", "a");
        w.worktree = Some(format!("/wt/{t}"));
        w.state = state;
        w.worktree_cleanup = cleanup.map(String::from);
        w.cleanup_checked = checked.map(String::from);
        s.write(|tx| workers::insert(tx, &w)).unwrap();
    }
    let now = "2026-12-08T10:00:00+00:00";
    let ids: Vec<_> = s
        .read(|c| pending_cleanup(c, now))
        .unwrap()
        .into_iter()
        .map(|w| w.task_id)
        .collect();
    assert_eq!(ids, ["T-002", "T-005", "T-006"]);
}

#[test]
fn record_cleanup_only_when_the_row_is_unchanged() {
    let (_d, s) = temp_store();
    add_task(&s, "T-001");
    let mut w = NewWorker::claim("T-001", "default", "a");
    w.worktree = Some("/wt".into());
    w.state = WorkerState::Done;
    let id = s.write(|tx| workers::insert(tx, &w)).unwrap();
    assert!(s.read(|c| still_pending(c, id, "/wt", None)).unwrap());
    assert!(
        !s.write(|tx| record_cleanup(tx, id, "/wt", Some("closed"), "deleted", "t"))
            .unwrap()
    );
    assert!(
        s.write(|tx| record_cleanup(tx, id, "/wt", None, "closed", "t1"))
            .unwrap()
    );
    assert!(!s.read(|c| still_pending(c, id, "/wt", None)).unwrap());
    assert!(
        s.write(|tx| record_cleanup(tx, id, "/wt", Some("closed"), "deleted", "t2"))
            .unwrap()
    );
    let w = s.read(|c| get(c, id)).unwrap().unwrap();
    assert_eq!(
        (w.worktree_cleanup.as_deref(), w.cleanup_checked.as_deref()),
        (Some("deleted"), Some("t2"))
    );
}

#[test]
fn running_work_counts_running_workers_and_jobs() {
    use crate::store::command_ops;
    let (_d, s) = temp_store();
    for t in ["T-001", "T-002", "T-003"] {
        add_task(&s, t);
    }
    assert_eq!(s.read(workers::running_work).unwrap(), (0, 0));
    s.write(|tx| command_ops::insert_queued(tx, "review", "T-001", "review", "{}"))
        .unwrap();
    assert_eq!(s.read(workers::running_work).unwrap(), (0, 0));
    s.write(|tx| command_ops::insert_running(tx, "review", "T-002", "review", "{}"))
        .unwrap();
    claim(&s, "T-003", None);
    assert_eq!(s.read(workers::running_work).unwrap(), (1, 1));
}

#[test]
fn reawaken_brings_back_the_newest_released_row_and_restore_undoes_it() {
    let (_d, s) = temp_store();
    add_task(&s, "T-001");
    let old = claim(&s, "T-001", Some("/wt/old"));
    let id = claim(&s, "T-001", Some("/wt/a"));
    for w in [old, id] {
        s.write(|tx| {
            release(
                tx,
                w,
                WorkerState::Blocked,
                "autopilot",
                "2026-12-02T00:00:00+00:00",
            )
        })
        .unwrap();
    }
    s.write(|tx| record_cleanup(tx, id, "/wt/a", None, "closed", "2026-12-03T00:00:00+00:00"))
        .unwrap();
    let before = s.read(|c| get(c, id)).unwrap().unwrap();
    assert!(
        !s.write(|tx| reawaken(tx, old)).unwrap(),
        "not the newest row"
    );
    assert!(s.write(|tx| reawaken(tx, id)).unwrap());
    let w = s.read(|c| get(c, id)).unwrap().unwrap();
    assert_eq!(w.state, WorkerState::Running);
    assert_eq!(
        (w.ended, w.released_by, w.worktree_cleanup),
        (None, None, None)
    );
    assert!(!s.write(|tx| reawaken(tx, id)).unwrap(), "already running");
    assert!(s.write(|tx| restore_release(tx, &before)).unwrap());
    assert_eq!(s.read(|c| get(c, id)).unwrap().unwrap(), before);
}
