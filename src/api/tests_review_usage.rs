//! `POST /api/tasks/{id}/review-usage`, the card's `review_usage` and the stats page's
//! `review_tokens` (Kanbot).

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::testutil::{Harness, keys};

fn call(kind: &str, input: i64, cost: Value) -> Value {
    json!({
        "kind": kind, "round": 1, "model": "claude-sonnet-4-5",
        "input_tokens": input, "output_tokens": 100,
        "cache_read_tokens": 1000, "cache_creation_tokens": 50,
        "cost_usd": cost, "num_turns": 4,
    })
}

#[tokio::test]
async fn a_call_is_stored_and_the_card_shows_its_sums() {
    let h = Harness::new();
    let id = h.card("c", "testing");
    let (_, card) = h.get(&format!("/api/tasks/{id}")).await;
    assert!(
        card.get("review_usage").is_none(),
        "no key before the first call"
    );
    let uri = format!("/api/tasks/{id}/review-usage");
    let (code, body) = h.post(&uri, call("review", 10, json!(0.5))).await;
    assert_eq!((code, body), (StatusCode::CREATED, json!({"ok": true})));
    h.post(&uri, call("fix", 5, json!(0.25))).await;
    let (_, card) = h.get(&format!("/api/tasks/{id}")).await;
    assert_eq!(
        card["review_usage"],
        json!({
            "calls": 2, "input_tokens": 15, "output_tokens": 200,
            "cache_read_tokens": 2000, "cache_creation_tokens": 100, "cost_usd": 0.75,
        })
    );
}

#[tokio::test]
async fn bad_calls_are_refused() {
    let h = Harness::new();
    let id = h.card("c", "testing");
    let uri = format!("/api/tasks/{id}/review-usage");
    let (code, body) = h.post(&uri, call("chat", 1, json!(null))).await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["detail"],
        "kind must be one of review, fix, merge, got \"chat\""
    );
    let (code, _) = h.post(&uri, call("review", -1, json!(null))).await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    let (code, _) = h.post(&uri, json!({"kind": "review"})).await;
    assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY);
    let (code, _) = h
        .post(
            "/api/tasks/T-999/review-usage",
            call("review", 1, json!(null)),
        )
        .await;
    assert_eq!(code, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn stats_list_the_cards_that_spent_the_most_in_the_last_day() {
    let h = Harness::new();
    let cheap = h.card("cheap", "testing");
    let dear = h.card("dear", "testing");
    h.post(
        &format!("/api/tasks/{cheap}/review-usage"),
        call("review", 1, json!(0.1)),
    )
    .await;
    h.post(
        &format!("/api/tasks/{dear}/review-usage"),
        call("merge", 1, json!(2.0)),
    )
    .await;
    let (code, body) = h.get("/api/stats").await;
    assert_eq!(code, StatusCode::OK);
    let rt = &body["review_tokens"];
    assert_eq!(keys(rt), ["since", "cards"]);
    assert!(rt["since"].as_str().unwrap().ends_with("+00:00"));
    let cards = rt["cards"].as_array().unwrap();
    let ids: Vec<&str> = cards.iter().map(|c| c["id"].as_str().unwrap()).collect();
    assert_eq!(ids, [dear.as_str(), cheap.as_str()]);
    assert_eq!(
        keys(&cards[0]),
        [
            "id",
            "title",
            "project_id",
            "calls",
            "input_tokens",
            "output_tokens",
            "cache_read_tokens",
            "cache_creation_tokens",
            "cost_usd"
        ]
    );
    assert_eq!(cards[0]["title"], "dear");
    let (_, other) = h.get("/api/stats?project=default").await;
    assert_eq!(other["review_tokens"]["cards"].as_array().unwrap().len(), 2);
}
