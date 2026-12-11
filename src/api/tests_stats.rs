//! `GET /api/stats`.

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::testutil::{Harness, keys};
use crate::store::task_ops;
use crate::store::workers::{NewWorker, insert};

fn value(body: &Value, period: &str, metric: &str) -> Value {
    body["totals"][period][metric]["value"].clone()
}

#[tokio::test]
async fn an_empty_board_has_zero_totals() {
    let h = Harness::new();
    let (code, body) = h.get("/api/stats").await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(
        keys(&body),
        [
            "generated_at",
            "tz",
            "project",
            "periods",
            "metrics",
            "totals",
            "projects",
            "daily",
            "running",
            "review_tokens"
        ]
    );
    assert_eq!(body["tz"], "UTC");
    assert_eq!(body["project"], Value::Null);
    assert_eq!(body["periods"], json!(["today", "7d", "30d", "all"]));
    assert_eq!(body["metrics"].as_array().unwrap().len(), 5);
    assert_eq!(keys(&body["totals"]), ["today", "7d", "30d", "all"]);
    assert_eq!(
        keys(&body["totals"]["all"]),
        [
            "cards_done",
            "workers_started",
            "agent_hours",
            "prs_opened",
            "prs_merged"
        ]
    );
    assert_eq!(
        keys(&body["totals"]["all"]["cards_done"]),
        ["value", "exact", "note"]
    );
    assert_eq!(value(&body, "all", "cards_done"), 0);
    assert_eq!(body["daily"].as_array().unwrap().len(), 30);
    assert_eq!(body["running"], 0);
    let projects = body["projects"].as_array().unwrap();
    assert_eq!(projects.len(), 1);
    assert_eq!(projects[0]["id"], "default");
}

#[tokio::test]
async fn counts_cards_moved_to_done_and_workers() {
    let h = Harness::new();
    let a = h.card("a", "backlog");
    let b = h.card("b", "backlog");
    h.state
        .store
        .write(|tx| {
            task_ops::move_to(tx, &a, "done", "user", None, None, None)?;
            task_ops::move_to(tx, &b, "testing", "claude", None, None, None)?;
            task_ops::add_link(tx, &b, "pr", "https://github.com/o/r/pull/1")?;
            let started = crate::domain::time::now_iso();
            insert(tx, &NewWorker::claim(&b, "default", &started))?;
            Ok(())
        })
        .unwrap();
    let (code, body) = h.get("/api/stats").await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(value(&body, "today", "cards_done"), 1);
    assert_eq!(value(&body, "all", "workers_started"), 1);
    assert_eq!(value(&body, "all", "prs_opened"), 1);
    assert_eq!(body["totals"]["all"]["prs_opened"]["exact"], false);
    assert_eq!(value(&body, "all", "prs_merged"), 0);
    // b's card is in Testing with a PR: its worker is over, so it does not run.
    assert_eq!(body["running"], 0);
    assert_eq!(body["daily"][29]["cards_done"], 1);
}

#[tokio::test]
async fn the_project_filter_and_its_404() {
    let h = Harness::new();
    h.card("a", "done");
    let (code, body) = h.get("/api/stats?project=default").await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(body["project"], "default");
    assert_eq!(body["projects"], json!([]));
    let (code, body) = h.get("/api/stats?project=ghost").await;
    assert_eq!(code, StatusCode::NOT_FOUND);
    assert_eq!(body, json!({"detail": "project ghost not found"}));
}

#[tokio::test]
async fn the_zone_is_echoed_and_a_bad_one_is_utc() {
    let h = Harness::new();
    let (_, body) = h.get("/api/stats?tz=Europe/Paris").await;
    assert_eq!(body["tz"], "Europe/Paris");
    let (code, body) = h.get("/api/stats?tz=Not/AZone").await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(body["tz"], "UTC");
    let (_, body) = h.get("/api/stats?tz=").await;
    assert_eq!(body["tz"], "UTC");
}

#[tokio::test]
async fn archived_projects_are_left_out_of_the_table_but_their_work_counts() {
    let h = Harness::new();
    h.post("/api/projects", json!({"id": "old", "name": "Old"}))
        .await;
    h.state
        .store
        .write(|tx| {
            let id = task_ops::create(tx, &task_ops::NewTask::new("x", "old"), "user")?;
            task_ops::move_to(tx, &id, "done", "user", None, None, None)
        })
        .unwrap();
    h.post("/api/projects/old/archive", json!({"archived": true}))
        .await;
    let (_, body) = h.get("/api/stats").await;
    assert_eq!(value(&body, "all", "cards_done"), 1);
    let ids: Vec<_> = body["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].clone())
        .collect();
    assert_eq!(ids, [json!("default")]);
}
