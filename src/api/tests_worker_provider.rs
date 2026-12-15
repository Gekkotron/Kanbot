//! The CLI a card's worker runs on is in the `worker` object of the card (docs/BEHAVIOR.md,
//! A.3.1): `provider`, `claude` for a row without one.

use serde_json::json;

use super::testutil::Harness;
use crate::store::workers::{self, NewWorker};

fn running(h: &Harness, card: &str, provider: Option<&str>) {
    h.state
        .store
        .write(|tx| {
            let id = workers::insert(
                tx,
                &NewWorker::claim(card, "default", "2026-12-08T10:00:00+00:00"),
            )?;
            if let Some(p) = provider {
                tx.execute(
                    "UPDATE workers SET provider=?2 WHERE id=?1",
                    rusqlite::params![id, p],
                )?;
            }
            Ok(())
        })
        .unwrap();
}

#[tokio::test]
async fn the_card_and_the_board_name_the_worker_cli() {
    let h = Harness::new();
    let a = h.card("codex card", "in_progress");
    let b = h.card("claude card", "in_progress");
    running(&h, &a, Some("codex"));
    running(&h, &b, None);
    let (_, task) = h.get(&format!("/api/tasks/{a}")).await;
    assert_eq!(task["worker"]["provider"], json!("codex"));
    let (_, task) = h.get(&format!("/api/tasks/{b}")).await;
    assert_eq!(task["worker"]["provider"], json!("claude"));
    let (_, board) = h.get("/api/board").await;
    let cards = board["tasks"]["in_progress"].as_array().unwrap();
    let provider = |id: &str| {
        cards
            .iter()
            .find(|c| c["id"] == json!(id))
            .map(|c| c["worker"]["provider"].clone())
    };
    assert_eq!(provider(&a), Some(json!("codex")));
    assert_eq!(provider(&b), Some(json!("claude")));
}
