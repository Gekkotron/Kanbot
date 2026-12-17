//! The idle nudge through the sync (T-716, docs/BEHAVIOR.md, A.1.4): one text and one card
//! comment per stay in Analyst or In Progress.

use super::*;
use crate::autopilot::sync_fixture::*;
use crate::store::worker_sync;

fn nudges(s: &Setup) -> Vec<String> {
    s.f.comments(&s.card)
        .into_iter()
        .filter(|(_, t)| t.starts_with("⏰"))
        .map(|(_, t)| t)
        .collect()
}

/// The worker has been idle since 20 minutes ago.
fn idle_for_20_min(s: &Setup) {
    let at = format_iso(chrono::Utc::now() - chrono::Duration::minutes(20));
    s.f.ctx
        .store
        .write(|tx| worker_sync::update(tx, &s.card, |m| m.q_at = Some(at)))
        .unwrap();
}

use crate::domain::time::format_iso;

#[test]
fn an_idle_worker_is_nudged_once_per_stay() {
    let s = setup();
    let _w = live_worker(&s, "idle", "All done.");
    run_sync(&s.f.ctx);
    assert!(sends(&s).is_empty(), "idle for a moment only");
    idle_for_20_min(&s);
    run_sync(&s.f.ctx);
    let sent = sends(&s);
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains("still in In progress") && sent[0].contains("kanban_move"));
    assert_eq!(nudges(&s).len(), 1);
    // later passes, even long after: still the same stay
    idle_for_20_min(&s);
    run_sync(&s.f.ctx);
    run_sync(&s.f.ctx);
    assert_eq!(sends(&s).len(), 1);
    assert_eq!(nudges(&s).len(), 1);
}

#[test]
fn a_card_that_left_the_column_is_not_nudged() {
    let s = setup();
    let _w = live_worker(&s, "idle", "All done.");
    run_sync(&s.f.ctx);
    s.f.ctx
        .store
        .write(|tx| {
            tx.execute("UPDATE tasks SET status='testing' WHERE id=?1", [&s.card])?;
            Ok(())
        })
        .unwrap();
    idle_for_20_min(&s);
    run_sync(&s.f.ctx);
    assert!(sends(&s).is_empty());
    assert!(nudges(&s).is_empty());
}
