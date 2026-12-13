//! `POST /api/tasks/{id}/review-followup` (Kanbot, T-561).

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::testutil::Harness;

const URL: &str = "https://github.com/o/r/pull/72";
const REVIEW: [(&str, &str); 1] = [("X-Kanban-Actor", "agent:review")];

fn body() -> Value {
    json!({"pr_url": URL, "findings": [
        {"severity": "nit", "file": "src/a.rs", "line": 12, "summary": "leaks the token"},
        {"severity": "nit", "file": "src/b.rs", "summary": "retry lost"},
    ]})
}

#[tokio::test]
async fn the_first_call_files_a_card_and_the_next_one_finds_it() {
    let h = Harness::new();
    let parent = h.card("parent", "done");
    let uri = format!("/api/tasks/{parent}/review-followup");
    let (code, first) = h.req_with("POST", &uri, &REVIEW, Some(body())).await;
    assert_eq!(code, StatusCode::CREATED, "{first}");
    assert_eq!(first["created"], true);
    let id = first["id"].as_str().unwrap().to_string();
    let (_, card) = h.get(&format!("/api/tasks/{id}")).await;
    assert_eq!(
        card["title"],
        format!("Review follow-up: 2 open findings of PR #72 ({parent})")
    );
    assert_eq!(card["status"], "backlog");
    assert_eq!(card["project_id"], "default");
    assert_eq!(card["links"], json!([{"type": "url", "value": URL}]));
    assert_eq!(card["history"][0]["actor"], "agent:review");
    let (code, again) = h.req_with("POST", &uri, &REVIEW, Some(body())).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(again, json!({"id": id, "created": false}));
}

#[tokio::test]
async fn the_review_setting_files_it_in_approved() {
    let h = Harness::new();
    let parent = h.card("parent", "done");
    let (code, _) = h
        .req(
            "PATCH",
            "/api/settings/review",
            Some(json!({"followup_status": "approved"})),
        )
        .await;
    assert_eq!(code, StatusCode::OK);
    let uri = format!("/api/tasks/{parent}/review-followup");
    let (_, made) = h.req_with("POST", &uri, &REVIEW, Some(body())).await;
    let (_, card) = h
        .get(&format!("/api/tasks/{}", made["id"].as_str().unwrap()))
        .await;
    assert_eq!(card["status"], "approved");
}

#[tokio::test]
async fn bad_requests_are_refused() {
    let h = Harness::new();
    let parent = h.card("parent", "done");
    let uri = format!("/api/tasks/{parent}/review-followup");
    let (code, res) = h
        .req_with(
            "POST",
            &uri,
            &REVIEW,
            Some(json!({"pr_url": URL, "findings": []})),
        )
        .await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert_eq!(res["detail"], "findings must not be empty");
    let (code, res) = h
        .req_with(
            "POST",
            &uri,
            &REVIEW,
            Some(json!({"pr_url": "https://x/1", "findings": body()["findings"]})),
        )
        .await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert_eq!(
        res["detail"],
        "pr_url must be https://github.com/<owner>/<repo>/pull/<n>"
    );
    let (code, _) = h
        .req_with(
            "POST",
            "/api/tasks/T-999/review-followup",
            &REVIEW,
            Some(body()),
        )
        .await;
    assert_eq!(code, StatusCode::NOT_FOUND);
    let (code, _) = h
        .req_with("POST", &uri, &REVIEW, Some(json!({"pr_url": URL})))
        .await;
    assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn the_openapi_400_text_matches_the_checks() {
    let h = Harness::new();
    let (_, doc) = h.get("/openapi.json").await;
    let text =
        &doc["paths"]["/api/tasks/{id}/review-followup"]["post"]["responses"]["400"]["description"];
    assert_eq!(
        text,
        "A bad pr_url, no findings, or no finding with a summary \
(a blank file is a PR-wide finding; a blank summary is left out)"
    );
}
