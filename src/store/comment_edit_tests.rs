use chrono::{DateTime, Duration, Utc};

use super::*;
use crate::domain::question::{SENT, SENT_ON_RESUME};
use crate::domain::time::parse_iso;
use crate::store::history;
use crate::store::testutil::{add_task, temp_store};
use crate::store::worker_sync::{self, SyncMemo};
use crate::store::{Store, StoreError};

const POSTED: &str = "2026-12-09T10:00:00+00:00";

fn at(secs: i64) -> DateTime<Utc> {
    parse_iso(POSTED).unwrap() + Duration::seconds(secs)
}

fn row(store: &Store, task: &str, actor: &str, action: &str, text: &str) -> i64 {
    store
        .write(|tx| {
            history::insert(tx, task, POSTED, actor, action, (None, None), Some(text))?;
            Ok(tx.last_insert_rowid())
        })
        .unwrap()
}

fn setup() -> (tempfile::TempDir, Store, i64) {
    let (dir, store) = temp_store();
    add_task(&store, "T-001");
    let id = row(&store, "T-001", "user", "comment", "frist");
    (dir, store, id)
}

fn edit(store: &Store, id: i64, text: &str, actor: &str, now: DateTime<Utc>) -> Result<HistoryRow> {
    store.write(|tx| edit_comment(tx, "T-001", id, text, actor, now))
}

fn stored(store: &Store, id: i64) -> String {
    store
        .read(|c| history::for_task(c, "T-001", None))
        .unwrap()
        .into_iter()
        .find(|r| r.id == id)
        .and_then(|r| r.comment)
        .unwrap()
}

#[test]
fn edits_the_text_in_place_within_the_minute() {
    let (_d, store, id) = setup();
    let edited = edit(&store, id, "first", "user", at(59)).unwrap();
    assert_eq!(edited.comment.as_deref(), Some("first"));
    assert_eq!((edited.id, edited.ts.as_str()), (id, POSTED));
    assert_eq!(stored(&store, id), "first");
    assert_eq!(store.read(|c| history::count(c, "T-001")).unwrap(), 1);
}

#[test]
fn the_minute_is_inclusive_and_then_closes() {
    let (_d, store, id) = setup();
    assert!(edit(&store, id, "a", "user", at(EDIT_WINDOW_SECS)).is_ok());
    let err = edit(&store, id, "b", "user", at(EDIT_WINDOW_SECS + 1)).unwrap_err();
    assert!(
        matches!(err, StoreError::Conflict(ref m) if m == TOO_LATE),
        "{err}"
    );
    assert_eq!(stored(&store, id), "a");
}

#[test]
fn only_its_author_may_edit_it() {
    let (_d, store, id) = setup();
    let err = edit(&store, id, "x", "alice", at(1)).unwrap_err();
    assert!(
        matches!(err, StoreError::Forbidden(ref m) if m == NOT_YOURS),
        "{err}"
    );
}

#[test]
fn a_comment_the_sync_relayed_is_locked() {
    let (_d, store, id) = setup();
    let memo = SyncMemo {
        task_id: "T-001".into(),
        relayed: vec![id],
        ..Default::default()
    };
    store.write(|tx| worker_sync::put(tx, &memo)).unwrap();
    let err = edit(&store, id, "x", "user", at(1)).unwrap_err();
    assert!(
        matches!(err, StoreError::Conflict(ref m) if m == ALREADY_SENT),
        "{err}"
    );
}

#[test]
fn a_later_sent_comment_locks_it_even_after_the_memo_was_reset() {
    for (actor, text) in [("agent:kanban-sync", SENT), ("autopilot", SENT_ON_RESUME)] {
        let (_d, store, id) = setup();
        row(&store, "T-001", actor, "comment", text);
        let err = edit(&store, id, "x", "user", at(1)).unwrap_err();
        assert!(
            matches!(err, StoreError::Conflict(ref m) if m == ALREADY_SENT),
            "{err}"
        );
    }
}

#[test]
fn a_comment_wake_or_a_start_for_it_locks_it() {
    use crate::domain::comment_route::{STARTED, woken_busy, woken_launched, woken_sent};
    let wakes = [
        ("comment", woken_sent("kb-t-1")),
        ("move", woken_launched("kb-t-1")),
        ("comment", STARTED.to_string()),
    ];
    for (action, text) in wakes {
        let (_d, store, id) = setup();
        row(&store, "T-001", "autopilot", action, &text);
        let err = edit(&store, id, "x", "user", at(1)).unwrap_err();
        assert!(
            matches!(err, StoreError::Conflict(ref m) if m == ALREADY_SENT),
            "{text}: {err}"
        );
    }
    let (_d, store, id) = setup();
    row(&store, "T-001", "autopilot", "move", &woken_busy("kb-t-1"));
    assert!(
        edit(&store, id, "x", "user", at(1)).is_ok(),
        "a busy worker gets it later"
    );
}

#[test]
fn a_person_quoting_the_sent_text_does_not_lock_it() {
    let (_d, store, id) = setup();
    row(&store, "T-001", "bob", "comment", SENT);
    assert!(edit(&store, id, "x", "user", at(1)).is_ok());
}

#[test]
fn a_sent_comment_before_it_or_on_another_card_does_not_lock_it() {
    let (_d, store) = temp_store();
    add_task(&store, "T-001");
    add_task(&store, "T-002");
    row(&store, "T-001", "agent:kanban-sync", "comment", SENT);
    let id = row(&store, "T-001", "user", "comment", "frist");
    row(&store, "T-002", "agent:kanban-sync", "comment", SENT);
    assert!(edit(&store, id, "x", "user", at(1)).is_ok());
}

#[test]
fn only_comments_of_that_card_are_found() {
    let (_d, store, id) = setup();
    add_task(&store, "T-002");
    let moved = row(&store, "T-001", "user", "move", "why");
    let err = edit(&store, moved, "x", "user", at(1)).unwrap_err();
    assert_eq!(
        err.to_string(),
        format!("comment {moved} not found on task T-001")
    );
    let err = store
        .write(|tx| edit_comment(tx, "T-002", id, "x", "user", at(1)))
        .unwrap_err();
    assert!(matches!(err, StoreError::NotFound(_)), "{err}");
    let err = store
        .write(|tx| edit_comment(tx, "T-404", id, "x", "user", at(1)))
        .unwrap_err();
    assert_eq!(err.to_string(), "task T-404 not found");
}

#[test]
fn empty_text_is_refused_like_a_new_comment() {
    let (_d, store, id) = setup();
    let err = edit(&store, id, "  \n", "user", at(1)).unwrap_err();
    assert_eq!(err.to_string(), "comment text must not be empty");
}

#[test]
fn an_empty_actor_is_the_default_user() {
    let (_d, store, id) = setup();
    assert!(edit(&store, id, "x", "", at(1)).is_ok());
}
