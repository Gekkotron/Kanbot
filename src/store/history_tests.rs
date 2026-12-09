use super::*;
use crate::store::projects::{self, NewProject};
use crate::store::task_ops;
use crate::store::testutil::{add_task, temp_store};

fn block(s: &crate::store::Store, id: &str, actor: &str, comment: Option<&str>) {
    s.write(|tx| task_ops::move_to(tx, id, "blocked", actor, comment, None, None))
        .unwrap();
}

#[test]
fn latest_blocks_gives_the_last_move_into_blocked_of_each_blocked_card() {
    let (_d, s) = temp_store();
    for id in ["T-001", "T-002", "T-003", "T-004"] {
        add_task(&s, id);
    }
    block(&s, "T-001", "agent:review", Some("review: first"));
    s.write(|tx| task_ops::move_to(tx, "T-001", "testing", "user", None, None, None))
        .unwrap();
    block(&s, "T-001", "automation", Some("review: second"));
    s.write(|tx| task_ops::comment(tx, "T-001", "a later comment", "user"))
        .unwrap();
    // Blocked once, then unblocked: not in the map.
    block(&s, "T-002", "user", Some("gone"));
    s.write(|tx| task_ops::move_to(tx, "T-002", "done", "user", None, None, None))
        .unwrap();
    // Blocked without a comment.
    block(&s, "T-003", "user", None);
    let got = s.read(|c| latest_blocks(c, "default")).unwrap();
    let mut keys: Vec<_> = got.keys().cloned().collect();
    keys.sort();
    assert_eq!(keys, ["T-001", "T-003"]);
    assert_eq!(got["T-001"].comment.as_deref(), Some("review: second"));
    assert_eq!(got["T-001"].actor, "automation");
    assert_eq!(got["T-003"].comment, None);
}

#[test]
fn latest_blocks_stays_in_its_project() {
    let (_d, s) = temp_store();
    s.write(|tx| projects::create(tx, &NewProject::new("other", "Other")).map(|_| ()))
        .unwrap();
    let other = s
        .write(|tx| {
            let mut n = task_ops::NewTask::new("x", "other");
            n.status = "testing".into();
            task_ops::create(tx, &n, "user")
        })
        .unwrap();
    block(&s, &other, "user", Some("elsewhere"));
    assert!(s.read(|c| latest_blocks(c, "default")).unwrap().is_empty());
    assert_eq!(s.read(|c| latest_blocks(c, "other")).unwrap().len(), 1);
}
