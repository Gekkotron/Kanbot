//! `auto_review` on the board's cards: whether the board will still review a Testing card by
//! itself, which is what hides the card's "press Review & merge" line.

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::testutil::Harness;
use crate::review::AUTO_KEY;
use crate::store::{command_ops, settings as store_settings, tasks};

const PR: &str = "https://github.com/bot/r/pull/7";

async fn pr_card(h: &Harness, status: &str) -> String {
    let id = h.card("a card", status);
    let (code, _) = h
        .post(
            &format!("/api/tasks/{id}/links"),
            json!({"type": "pr", "value": PR}),
        )
        .await;
    assert_eq!(code, StatusCode::CREATED);
    id
}

async fn auto_merge(h: &Harness, on: bool) {
    let body = Some(json!({"auto_merge": on}));
    let (code, _) = h.req("PATCH", "/api/projects/default", body).await;
    assert_eq!(code, StatusCode::OK);
}

/// The board's card `id`, from column `status`.
async fn board_card(h: &Harness, status: &str, id: &str) -> Value {
    let (_, body) = h.get("/api/board?project=default").await;
    let cards = body["tasks"][status].as_array().unwrap();
    cards.iter().find(|c| c["id"] == id).unwrap().clone()
}

#[tokio::test]
async fn a_testing_card_the_board_will_review_says_so() {
    let (h, _fake) = Harness::new().with_review(|_| {});
    let id = pr_card(&h, "testing").await;
    let plain = h.card("no pr", "testing");
    let early = pr_card(&h, "in_progress").await;
    let card = board_card(&h, "testing", &id).await;
    assert!(card.get("auto_review").is_none(), "Auto-merge is off");

    auto_merge(&h, true).await;
    assert_eq!(board_card(&h, "testing", &id).await["auto_review"], true);
    let plain = board_card(&h, "testing", &plain).await;
    assert!(plain.get("auto_review").is_none(), "no PR to review");
    let early = board_card(&h, "in_progress", &early).await;
    assert!(early.get("auto_review").is_none(), "not in Testing");
}

#[tokio::test]
async fn not_once_its_auto_review_ran_nor_while_automation_is_paused() {
    let (h, _fake) = Harness::new().with_review(|_| {});
    auto_merge(&h, true).await;
    let spent = pr_card(&h, "testing").await;
    let fresh = pr_card(&h, "testing").await;
    let att = h.state.cfg.attachments_dir.clone();
    h.state
        .store
        .write(|tx| {
            let moved_at = tasks::get(tx, &att, &spent, Some(0))?.unwrap().moved_at;
            command_ops::record_firing(tx, AUTO_KEY, &spent, &moved_at)
        })
        .unwrap();
    let card = board_card(&h, "testing", &spent).await;
    assert!(card.get("auto_review").is_none(), "it fires once per stay");
    assert_eq!(board_card(&h, "testing", &fresh).await["auto_review"], true);

    h.state
        .store
        .write(|tx| store_settings::update_settings(tx, &[("automation_paused", 1)]))
        .unwrap();
    let card = board_card(&h, "testing", &fresh).await;
    assert!(card.get("auto_review").is_none(), "automation is paused");
}

#[tokio::test]
async fn not_without_a_review_queue_or_a_github_account() {
    let bare = Harness::new();
    auto_merge(&bare, true).await;
    let id = pr_card(&bare, "testing").await;
    let card = board_card(&bare, "testing", &id).await;
    assert!(card.get("auto_review").is_none(), "no review queue");

    let (h, _fake) = Harness::new().with_review(|c| c.gh_user = None);
    auto_merge(&h, true).await;
    let id = pr_card(&h, "testing").await;
    let card = board_card(&h, "testing", &id).await;
    assert!(card.get("auto_review").is_none(), "reviews are refused");
}
