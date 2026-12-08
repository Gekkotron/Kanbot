//! Pull and search on a temp database.

use std::path::Path;

use super::claim;
use super::task_ops::{self, NewTask};
use super::tasks::{self, ListQuery};
use super::testutil::temp_store;
use super::{Store, StoreError};

fn att() -> &'static Path {
    Path::new("/nonexistent-attachments")
}

fn card(store: &Store, title: &str, status: &str, description: &str) -> String {
    store
        .write(|tx| {
            let mut n = NewTask::new(title, "default");
            n.status = status.into();
            n.description = description.into();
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
fn pull_claims_an_approved_card() {
    let (_d, s) = temp_store();
    let first = card(&s, "a", "analyst", "");
    let id = card(&s, "b", "approved", "");
    s.write(|tx| claim::pull(tx, &id, "agent:x")).unwrap();
    let t = get(&s, &id);
    assert_eq!(t.status, "analyst");
    assert_eq!(t.assignee.as_deref(), Some("agent:x"));
    assert_eq!(t.column_order, get(&s, &first).column_order + 1);
    let last = t.history.last().unwrap();
    assert_eq!(
        (last.actor.as_str(), last.action.as_str()),
        ("agent:x", "move")
    );
    assert_eq!(last.from_status.as_deref(), Some("approved"));
    assert_eq!(last.to_status.as_deref(), Some("analyst"));
    assert_eq!(last.comment.as_deref(), Some("pulled"));
}

#[test]
fn pull_refuses_other_assignee_wrong_status_and_unknown_card() {
    let (_d, s) = temp_store();
    let id = card(&s, "b", "approved", "");
    s.write(|tx| task_ops::assign(tx, &id, Some("someone"), "u"))
        .unwrap();
    let err = s.write(|tx| claim::pull(tx, &id, "agent:x")).unwrap_err();
    assert_eq!(
        err.to_string(),
        format!("task {id} already assigned to someone")
    );
    s.write(|tx| claim::pull(tx, &id, "someone")).unwrap();
    let err = s.write(|tx| claim::pull(tx, &id, "someone")).unwrap_err();
    assert_eq!(
        err.to_string(),
        format!("task {id} is in 'analyst', not 'approved'")
    );
    let err = s.write(|tx| claim::pull(tx, "T-999", "x")).unwrap_err();
    assert!(matches!(err, StoreError::NotFound(_)));
}

#[test]
fn list_filters_by_assignee() {
    let (_d, s) = temp_store();
    let a = card(&s, "a", "backlog", "");
    card(&s, "b", "backlog", "");
    s.write(|tx| task_ops::assign(tx, &a, Some("claude"), "u"))
        .unwrap();
    let q = ListQuery {
        assignee: Some("claude"),
        ..Default::default()
    };
    let got = s.read(|c| tasks::list(c, att(), &q)).unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].id, a);
}

#[test]
fn search_matches_title_or_description_case_insensitively_and_skips_archived() {
    let (_d, s) = temp_store();
    let a = card(&s, "Fix LOGIN bug", "backlog", "");
    let b = card(&s, "other", "backlog", "the login page");
    let c = card(&s, "login old", "backlog", "");
    card(&s, "unrelated", "backlog", "");
    s.write(|tx| task_ops::archive(tx, &c, true, "u", None))
        .unwrap();
    let hits = s.read(|c| tasks::search(c, att(), "login", None)).unwrap();
    let ids: Vec<_> = hits.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, vec![a.as_str(), b.as_str()]);
    let none = s
        .read(|c| tasks::search(c, att(), "login", Some("nope")))
        .unwrap();
    assert!(none.is_empty());
}
