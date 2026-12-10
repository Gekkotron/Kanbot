//! A card created without a size, sized later (docs/BEHAVIOR.md, B.1.4: Kanbot extension).

use std::path::Path;

use super::task_ops::{self, NewTask, TaskPatch};
use super::tasks;
use super::testutil::temp_store;

fn get(store: &super::Store, id: &str) -> tasks::Task {
    store
        .read(|c| tasks::get_required(c, Path::new("/nonexistent-attachments"), id, None))
        .unwrap()
}

#[test]
fn a_card_can_be_created_unsized_and_sized_later() {
    let (_d, s) = temp_store();
    let id = s
        .write(|tx| {
            let mut n = NewTask::new("t", "default");
            n.size = " ".into();
            task_ops::create(tx, &n, "u")
        })
        .unwrap();
    assert_eq!(get(&s, &id).size, "");
    let size = |v: &str| TaskPatch {
        size: Some(v.into()),
        ..Default::default()
    };
    s.write(|tx| task_ops::update_fields(tx, &id, &size("l"), "u"))
        .unwrap();
    let t = get(&s, &id);
    assert_eq!(t.size, "L");
    assert_eq!(
        t.history.last().unwrap().comment.as_deref(),
        Some("size: — → L")
    );
    s.write(|tx| task_ops::update_fields(tx, &id, &size(""), "u"))
        .unwrap();
    let t = get(&s, &id);
    assert_eq!(t.size, "");
    assert_eq!(
        t.history.last().unwrap().comment.as_deref(),
        Some("size: L → —")
    );
}
