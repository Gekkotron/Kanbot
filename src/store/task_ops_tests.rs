//! Card writes on a temp database (docs/BEHAVIOR.md, B.1.5).

use std::path::Path;

use serde_json::json;

use super::task_ops::{self, NewTask, TaskPatch};
use super::tasks::{self, ListQuery};
use super::testutil::temp_store;
use super::{Store, StoreError};

const NO_FILES: &str = "/nonexistent-attachments";

fn att() -> &'static Path {
    Path::new(NO_FILES)
}

fn card(store: &Store, title: &str, status: &str) -> String {
    store
        .write(|tx| {
            let mut n = NewTask::new(title, "default");
            n.status = status.into();
            task_ops::create(tx, &n, "tester")
        })
        .unwrap()
}

fn get(store: &Store, id: &str) -> tasks::Task {
    store
        .read(|c| tasks::get_required(c, att(), id, None))
        .unwrap()
}

#[test]
fn create_allocates_ids_places_last_and_logs() {
    let (_d, s) = temp_store();
    let a = card(&s, "  first ", "approved");
    let b = card(&s, "second", "approved");
    assert_eq!((a.as_str(), b.as_str()), ("T-001", "T-002"));
    let (ta, tb) = (get(&s, &a), get(&s, &b));
    assert_eq!(ta.title, "first");
    assert_eq!((ta.column_order, tb.column_order), (0, 1));
    assert_eq!(ta.created_at, ta.moved_at);
    assert_eq!(ta.history.len(), 1);
    assert_eq!(ta.history[0].action, "create");
    assert_eq!(ta.history[0].to_status.as_deref(), Some("approved"));
    assert_eq!(ta.history[0].actor, "tester");
}

#[test]
fn create_validates_with_the_contract_texts() {
    let (_d, s) = temp_store();
    let err = |f: &dyn Fn(&mut NewTask)| {
        let mut n = NewTask::new("x", "default");
        f(&mut n);
        s.write(|tx| task_ops::create(tx, &n, "u"))
            .unwrap_err()
            .to_string()
    };
    assert!(err(&|n| n.status = "later".into()).starts_with("unknown status: 'later'"));
    assert!(err(&|n| n.priority = "urgent".into()).starts_with("unknown priority"));
    assert!(err(&|n| n.size = "XXL".into()).starts_with("unknown size"));
    assert_eq!(err(&|n| n.title = "  ".into()), "title must not be empty");
    assert_eq!(
        err(&|n| n.project_id = "nope".into()),
        "unknown project: nope (known: default)"
    );
    assert!(
        err(&|n| n.links = vec![json!({"type": "doc", "value": "x"})]).contains("links[0].type")
    );
}

#[test]
fn create_normalizes_aliases_links_and_blank_assignee() {
    let (_d, s) = temp_store();
    let id = s
        .write(|tx| {
            let mut n = NewTask::new("t", "default");
            n.status = "In Progress".into();
            n.priority = "medium".into();
            n.size = "xl".into();
            n.assignee = Some(String::new());
            n.links = vec![
                json!({"type": "url", "value": " http://a "}),
                json!({"link_type": "file", "value": "f"}),
            ];
            task_ops::create(tx, &n, "u")
        })
        .unwrap();
    let t = get(&s, &id);
    assert_eq!(
        (t.status.as_str(), t.priority.as_str(), t.size.as_str()),
        ("in_progress", "normal", "XL")
    );
    assert_eq!(t.assignee, None);
    let links: Vec<(&str, &str)> = t
        .links
        .iter()
        .map(|l| (l.type_.as_str(), l.value.as_str()))
        .collect();
    assert_eq!(links, vec![("file", "f"), ("url", "http://a")]);
}

#[test]
fn move_appends_logs_and_sets_moved_at() {
    let (_d, s) = temp_store();
    let a = card(&s, "a", "backlog");
    let b = card(&s, "b", "backlog");
    s.write(|tx| task_ops::move_to(tx, &a, "Testing", "u", Some("done it"), None, None))
        .unwrap();
    s.write(|tx| task_ops::move_to(tx, &b, "testing", "u", None, None, None))
        .unwrap();
    let (ta, tb) = (get(&s, &a), get(&s, &b));
    assert_eq!((ta.column_order, tb.column_order), (0, 1));
    let last = ta.history.last().unwrap();
    assert_eq!(
        (
            last.action.as_str(),
            last.from_status.as_deref(),
            last.to_status.as_deref(),
            last.comment.as_deref()
        ),
        ("move", Some("backlog"), Some("testing"), Some("done it"))
    );
}

#[test]
fn move_with_an_index_renumbers_the_column() {
    let (_d, s) = temp_store();
    let ids: Vec<String> = (0..3)
        .map(|i| card(&s, &format!("c{i}"), "approved"))
        .collect();
    let x = card(&s, "x", "backlog");
    s.write(|tx| task_ops::move_to(tx, &x, "approved", "u", None, Some(1), None))
        .unwrap();
    s.write(|tx| task_ops::move_to(tx, &ids[2], "approved", "u", None, Some(0), None))
        .unwrap();
    let order: Vec<(String, i64)> = s
        .read(|c| {
            tasks::list(
                c,
                att(),
                &ListQuery {
                    status: Some("approved"),
                    ..Default::default()
                },
            )
        })
        .unwrap()
        .into_iter()
        .map(|t| (t.id, t.column_order))
        .collect();
    assert_eq!(
        order,
        vec![
            (ids[2].clone(), 0),
            (ids[0].clone(), 1),
            (x.clone(), 2),
            (ids[1].clone(), 3)
        ]
    );
}

#[test]
fn move_into_the_same_status_is_not_a_status_change() {
    let (_d, s) = temp_store();
    let a = card(&s, "a", "approved");
    let before = get(&s, &a);
    s.write(|tx| task_ops::move_to(tx, &a, "approved", "u", Some("note"), None, None))
        .unwrap();
    s.write(|tx| task_ops::move_to(tx, &a, "approved", "u", None, Some(0), None))
        .unwrap();
    let after = get(&s, &a);
    assert_eq!(after.moved_at, before.moved_at);
    assert_eq!(after.history.len(), 2);
    let last = after.history.last().unwrap();
    assert_eq!(
        (
            last.action.as_str(),
            last.from_status.as_deref(),
            last.comment.as_deref()
        ),
        ("comment", None, Some("note"))
    );
}

#[test]
fn expected_from_mismatch_is_a_conflict_and_changes_nothing() {
    let (_d, s) = temp_store();
    let a = card(&s, "a", "approved");
    let err = s
        .write(|tx| task_ops::move_to(tx, &a, "analyst", "u", None, None, Some("backlog")))
        .unwrap_err();
    assert!(matches!(err, StoreError::Conflict(_)));
    assert_eq!(
        err.to_string(),
        "task T-001 is in 'approved', not 'backlog' — someone else moved it; re-read the card before acting"
    );
    assert_eq!(get(&s, &a).status, "approved");
    s.write(|tx| task_ops::move_to(tx, &a, "analyst", "u", None, None, Some("Approved")))
        .unwrap();
    assert_eq!(get(&s, &a).status, "analyst");
}

#[test]
fn unknown_card_and_bad_status() {
    let (_d, s) = temp_store();
    let err = s
        .write(|tx| task_ops::move_to(tx, "T-9", "done", "u", None, None, None))
        .unwrap_err();
    assert!(matches!(&err, StoreError::NotFound(m) if m == "task T-9 not found"));
    let a = card(&s, "a", "backlog");
    let err = s
        .write(|tx| task_ops::move_to(tx, &a, "later", "u", None, None, None))
        .unwrap_err();
    assert!(matches!(err, StoreError::Invalid(_)));
}

#[test]
fn a_person_unblocking_resets_the_review_budget() {
    let (_d, s) = temp_store();
    let a = card(&s, "a", "blocked");
    let runs = |s: &Store| -> i64 {
        s.read(|c| Ok(c.query_row("SELECT COUNT(*) FROM command_runs", [], |r| r.get(0))?))
            .unwrap()
    };
    let seed = |s: &Store| {
        s.write(|tx| {
            tx.execute("INSERT OR REPLACE INTO command_runs (rule_key, task_id, runs) VALUES ('builtin:review', 'T-001', 2)", [])?;
            Ok(())
        })
        .unwrap();
    };
    seed(&s);
    s.write(|tx| task_ops::move_to(tx, &a, "approved", "agent:review", None, None, None))
        .unwrap();
    assert_eq!(runs(&s), 1);
    s.write(|tx| task_ops::move_to(tx, &a, "blocked", "u", None, None, None))
        .unwrap();
    s.write(|tx| task_ops::move_to(tx, &a, "approved", "alice", None, None, None))
        .unwrap();
    assert_eq!(runs(&s), 0);
}

#[test]
fn assign_comment_and_link() {
    let (_d, s) = temp_store();
    let a = card(&s, "a", "backlog");
    s.write(|tx| task_ops::assign(tx, &a, Some(" bob "), "u"))
        .unwrap();
    s.write(|tx| task_ops::assign(tx, &a, Some("bob"), "u"))
        .unwrap();
    s.write(|tx| task_ops::assign(tx, &a, Some(""), "u"))
        .unwrap();
    let comments: Vec<_> = get(&s, &a)
        .history
        .iter()
        .filter(|h| h.action == "assign")
        .filter_map(|h| h.comment.clone())
        .collect();
    assert_eq!(comments, vec!["assignee → bob", "assignee → —"]);
    s.write(|tx| task_ops::comment(tx, &a, "  hi ", "u"))
        .unwrap();
    assert_eq!(
        get(&s, &a).history.last().unwrap().comment.as_deref(),
        Some("  hi ")
    );
    let err = s
        .write(|tx| task_ops::comment(tx, &a, "  ", "u"))
        .unwrap_err();
    assert_eq!(err.to_string(), "comment text must not be empty");
    assert!(
        s.write(|tx| task_ops::add_link(tx, &a, "pr", " http://x/1 "))
            .unwrap()
    );
    assert!(
        !s.write(|tx| task_ops::add_link(tx, &a, "pr", "http://x/1"))
            .unwrap()
    );
    assert!(
        s.write(|tx| task_ops::add_link(tx, &a, "nope", "x"))
            .is_err()
    );
    assert!(
        s.write(|tx| task_ops::add_link(tx, "T-9", "pr", "x"))
            .is_err()
    );
    assert_eq!(get(&s, &a).history.len(), 4, "links write no history");
}

#[test]
fn update_fields_writes_only_changes() {
    let (_d, s) = temp_store();
    let a = card(&s, "a", "backlog");
    let patch = TaskPatch {
        priority: Some("high".into()),
        size: Some("M".into()),
        title: Some(" a ".into()),
        description: Some("d".into()),
        ..Default::default()
    };
    s.write(|tx| task_ops::update_fields(tx, &a, &patch, "u"))
        .unwrap();
    let t = get(&s, &a);
    assert_eq!(
        t.history.last().unwrap().comment.as_deref(),
        Some("priority: normal → high; description")
    );
    let n = t.history.len();
    s.write(|tx| task_ops::update_fields(tx, &a, &patch, "u"))
        .unwrap();
    assert_eq!(get(&s, &a).history.len(), n, "no change, no row");
    let clear = TaskPatch {
        external_blocker: Some("waiting".into()),
        ..Default::default()
    };
    s.write(|tx| task_ops::update_fields(tx, &a, &clear, "u"))
        .unwrap();
    assert_eq!(get(&s, &a).external_blocker.as_deref(), Some("waiting"));
    let clear = TaskPatch {
        external_blocker: Some("  ".into()),
        ..Default::default()
    };
    s.write(|tx| task_ops::update_fields(tx, &a, &clear, "u"))
        .unwrap();
    assert_eq!(get(&s, &a).external_blocker, None);
    let bad = TaskPatch {
        title: Some(" ".into()),
        ..Default::default()
    };
    assert_eq!(
        s.write(|tx| task_ops::update_fields(tx, &a, &bad, "u"))
            .unwrap_err()
            .to_string(),
        "title must not be empty"
    );
}

#[test]
fn archive_keeps_the_status_and_hides_the_card() {
    let (_d, s) = temp_store();
    let a = card(&s, "a", "done");
    s.write(|tx| task_ops::archive(tx, &a, true, "u", Some("old")))
        .unwrap();
    s.write(|tx| task_ops::archive(tx, &a, true, "u", None))
        .unwrap();
    let t = get(&s, &a);
    assert_eq!(t.status, "done");
    assert!(t.archived_at.is_some());
    assert_eq!(t.history.len(), 2);
    let visible = |inc| {
        s.read(|c| {
            tasks::list(
                c,
                att(),
                &ListQuery {
                    include_archived: inc,
                    ..Default::default()
                },
            )
        })
        .unwrap()
        .len()
    };
    assert_eq!((visible(false), visible(true)), (0, 1));
    assert_eq!(s.read(|c| tasks::archived_count(c, "default")).unwrap(), 1);
    s.write(|tx| task_ops::archive(tx, &a, false, "u", None))
        .unwrap();
    assert_eq!(get(&s, &a).history.last().unwrap().action, "unarchive");
}

#[test]
fn get_limits_history_but_counts_all() {
    let (_d, s) = temp_store();
    let a = card(&s, "a", "backlog");
    for i in 0..5 {
        s.write(|tx| task_ops::comment(tx, &a, &format!("c{i}"), "u"))
            .unwrap();
    }
    let t = s
        .read(|c| tasks::get_required(c, att(), &a, Some(2)))
        .unwrap();
    assert_eq!(t.history_total, 6);
    let texts: Vec<_> = t.history.iter().filter_map(|h| h.comment.clone()).collect();
    assert_eq!(texts, vec!["c3", "c4"]);
    assert!(
        s.read(|c| tasks::get_required(c, att(), &a, Some(0)))
            .unwrap()
            .history
            .is_empty()
    );
}
