use std::sync::{Arc, Mutex};

use super::*;
use crate::hooks::NoHooks;
use crate::store::agent_status::{self, NewAgentStatus};
use crate::store::task_ops::{self, NewTask};
use crate::store::testutil::temp_store;

fn row(id: i64, task: &str, actor: &str, action: &str, to: Option<&str>) -> HistoryRow {
    HistoryRow {
        id,
        task_id: task.into(),
        ts: String::new(),
        actor: actor.into(),
        action: action.into(),
        from_status: None,
        to_status: to.map(String::from),
        comment: None,
    }
}

#[test]
fn one_message_per_card_with_its_last_action() {
    let rows = [
        row(1, "T-001", "u", "create", Some("backlog")),
        row(2, "T-002", "u", "comment", None),
        row(3, "T-001", "u", "move", Some("approved")),
        row(4, "T-009", "u", "comment", None),
    ];
    let msgs = live_messages(&rows, |id| (id != "T-009").then(|| "demo".to_string()));
    assert_eq!(
        msgs,
        vec![
            json!({"type": "task", "id": "T-001", "project_id": "demo", "action": "move"}),
            json!({"type": "task", "id": "T-002", "project_id": "demo", "action": "comment"}),
        ]
    );
}

#[test]
fn review_candidates_skip_quiet_actors_and_other_actions() {
    let quiet = vec!["plan-import".to_string()];
    let rows = [
        row(1, "T-001", "alice", "move", Some("testing")),
        row(2, "T-002", "plan-import", "create", Some("testing")),
        row(3, "T-003", "alice", "create", Some("testing")),
        row(4, "T-004", "alice", "move", Some("uat")),
        row(5, "T-005", "alice", "comment", Some("testing")),
        row(6, "T-006", "alice", "attach", None),
    ];
    assert_eq!(review_candidates(&rows, &quiet), vec!["T-001", "T-003"]);
    assert!(approved_in(&[row(1, "T-1", "u", "move", Some("approved"))]));
    assert!(!approved_in(&rows));
}

#[test]
fn machine_actors_moving_a_card_into_approved_do_not_wake_the_dispatcher() {
    for actor in ["autopilot", "agent:review", "claude:T-1", "plan-import"] {
        let rows = [row(1, "T-1", actor, "move", Some("approved"))];
        assert!(!approved_in(&rows), "{actor}");
    }
    let mixed = [
        row(1, "T-1", "autopilot", "move", Some("approved")),
        row(2, "T-2", "alice", "move", Some("approved")),
    ];
    assert!(
        approved_in(&mixed),
        "a person's move in the same batch still wakes it"
    );
}

#[derive(Default)]
struct Recorder(Mutex<Vec<String>>);

impl Hooks for Recorder {
    fn maybe_auto_review(&self, id: &str) -> bool {
        self.0.lock().unwrap().push(format!("review {id}"));
        true
    }
    fn wake_dispatcher(&self) {
        self.0.lock().unwrap().push("wake".into());
    }
    fn wake_sync(&self) {
        self.0.lock().unwrap().push("sync".into());
    }
}

#[test]
fn only_a_persons_comment_on_a_waiting_worker_wakes_the_sync() {
    let mut c = row(1, "T-1", "user", "comment", None);
    let waiting = |id: &str| (id == "T-1").then(|| "question".to_string());
    assert!(answered_waiting(std::slice::from_ref(&c), waiting));
    let idle = |_: &str| Some("idle".to_string());
    assert!(answered_waiting(std::slice::from_ref(&c), idle));
    for state in ["working", "approval", "gone"] {
        let st = |_: &str| Some(state.to_string());
        assert!(!answered_waiting(std::slice::from_ref(&c), st), "{state}");
    }
    assert!(
        !answered_waiting(std::slice::from_ref(&c), |_| None),
        "no worker"
    );
    for actor in ["agent:kanban-sync", "claude:T-1", "alice"] {
        c.actor = actor.into();
        assert!(
            !answered_waiting(std::slice::from_ref(&c), waiting),
            "{actor}"
        );
    }
    let moved = row(2, "T-1", "user", "move", Some("blocked"));
    assert!(!answered_waiting(&[moved], waiting));
}

#[test]
fn poll_wakes_the_sync_when_a_person_answers_a_waiting_worker() {
    let (_d, store) = temp_store();
    let rec = Arc::new(Recorder::default());
    let mut tail = Tail::new(&store, Hub::new(), rec.clone(), vec![]).unwrap();
    let id = new_card(&store, "in_progress", "alice");
    store
        .write(|tx| {
            let st = NewAgentStatus {
                state: "question".into(),
                ci: "none".into(),
                ..Default::default()
            };
            agent_status::set(tx, &id, &st, "agent:kanban-sync")?;
            task_ops::comment(tx, &id, "sqlite", "user")
        })
        .unwrap();
    tail.poll(true).unwrap();
    assert_eq!(*rec.0.lock().unwrap(), vec!["sync".to_string()]);
}

fn new_card(store: &Store, status: &str, actor: &str) -> String {
    store
        .write(|tx| {
            let mut n = NewTask::new("t", "default");
            n.status = status.into();
            task_ops::create(tx, &n, actor)
        })
        .unwrap()
}

#[test]
fn poll_publishes_new_rows_only_and_does_not_replay_downtime() {
    let (_d, store) = temp_store();
    new_card(&store, "backlog", "u");
    let hub = Hub::new();
    let mut rx = hub.subscribe();
    let mut tail = Tail::new(&store, hub, Arc::new(NoHooks), vec![]).unwrap();
    assert_eq!(tail.poll(false).unwrap(), 0, "the old row is not replayed");

    let id = new_card(&store, "backlog", "u");
    store
        .write(|tx| task_ops::comment(tx, &id, "hello", "u"))
        .unwrap();
    assert_eq!(tail.poll(false).unwrap(), 2);
    assert_eq!(
        rx.try_recv().unwrap(),
        json!({"type": "task", "id": id, "project_id": "default", "action": "comment"})
    );
    assert!(rx.try_recv().is_err(), "one message per card per batch");
    assert_eq!(tail.poll(false).unwrap(), 0);
}

#[test]
fn poll_skips_the_read_until_the_database_changes_unless_forced() {
    let (_d, store) = temp_store();
    let hub = Hub::new();
    let mut tail = Tail::new(&store, hub, Arc::new(NoHooks), vec![]).unwrap();
    tail.poll(false).unwrap();
    let before = tail.last_version;
    assert_eq!(tail.poll(false).unwrap(), 0);
    assert_eq!(tail.last_version, before);
    new_card(&store, "backlog", "u");
    assert_ne!(tail.data_version().unwrap(), before.unwrap());
    assert_eq!(tail.poll(true).unwrap(), 1);
}

#[test]
fn poll_calls_the_hooks_for_testing_and_approved_cards() {
    let (_d, store) = temp_store();
    let rec = Arc::new(Recorder::default());
    let mut tail = Tail::new(&store, Hub::new(), rec.clone(), vec!["plan-import".into()]).unwrap();
    let a = new_card(&store, "testing", "alice");
    new_card(&store, "testing", "plan-import");
    new_card(&store, "approved", "alice");
    store
        .write(|tx| task_ops::move_to(tx, &a, "uat", "alice", None, None, None))
        .unwrap();
    tail.poll(true).unwrap();
    assert_eq!(
        *rec.0.lock().unwrap(),
        vec![format!("review {a}"), "wake".to_string()]
    );
}

#[test]
fn a_read_error_on_a_later_page_keeps_the_rows_read_and_the_next_poll() {
    let (_d, store) = temp_store();
    let hub = Hub::new();
    let mut rx = hub.subscribe();
    let rec = Arc::new(Recorder::default());
    let mut tail = Tail::new(&store, hub, rec.clone(), vec![]).unwrap();
    tail.poll(false).unwrap();
    let ids: Vec<String> = (0..3)
        .map(|_| new_card(&store, "testing", "alice"))
        .collect();

    // Pages of two rows; the second page fails like a busy database.
    let mut calls = 0;
    let err = tail
        .poll_with(false, MAX_ROWS_PER_POLL, |conn, after, _| {
            calls += 1;
            if calls == 2 {
                return Err(rusqlite::Error::SqliteFailure(
                    rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
                    None,
                )
                .into());
            }
            history::since(conn, after, 2)
        })
        .unwrap_err();
    assert!(err.to_string().contains("locked"), "{err}");
    assert_eq!(
        *rec.0.lock().unwrap(),
        vec![format!("review {}", ids[0]), format!("review {}", ids[1])],
        "the rows read before the error are dispatched"
    );
    for id in &ids[..2] {
        assert_eq!(rx.try_recv().unwrap()["id"], json!(id));
    }
    assert!(rx.try_recv().is_err());
    assert!(
        tail.last_version.is_none(),
        "a failed read records no version"
    );

    assert_eq!(
        tail.poll(false).unwrap(),
        1,
        "the next unforced poll reads on from the last dispatched row"
    );
    assert_eq!(
        rec.0.lock().unwrap().last().unwrap(),
        &format!("review {}", ids[2])
    );
    assert_eq!(rx.try_recv().unwrap()["id"], json!(ids[2]));
}

#[test]
fn a_poll_cut_at_the_row_cap_reads_the_rest_on_the_next_poll() {
    let (_d, store) = temp_store();
    let mut tail = Tail::new(&store, Hub::new(), Arc::new(NoHooks), vec![]).unwrap();
    tail.poll(false).unwrap();
    for _ in 0..3 {
        new_card(&store, "backlog", "u");
    }
    let read = |conn: &Connection, after, _| history::since(conn, after, 2);
    assert_eq!(tail.poll_with(false, 2, read).unwrap(), 2);
    assert!(tail.last_version.is_none(), "rows are left: no version");
    assert_eq!(tail.poll_with(false, 2, read).unwrap(), 1);
    assert!(tail.last_version.is_some());
    assert_eq!(tail.poll(false).unwrap(), 0);
}
