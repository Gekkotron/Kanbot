//! Card routes: one test per route, plus the error paths that matter.

use axum::http::StatusCode;
use serde_json::json;

use super::testutil::{Harness, keys};

const TASK_KEYS: [&str; 20] = [
    "id",
    "title",
    "status",
    "priority",
    "size",
    "assignee",
    "description",
    "acceptance",
    "external_blocker",
    "created_at",
    "moved_at",
    "column_order",
    "project_id",
    "archived_at",
    "links",
    "history",
    "history_total",
    "blockers",
    "agent",
    "attachments",
];

#[tokio::test]
async fn create_task_returns_201_with_the_full_card() {
    let h = Harness::new();
    let (code, t) = h
        .post("/api/tasks", json!({"title": " New ", "status": "todo", "priority": "medium", "size": "l",
            "assignee": "bob", "links": [{"type": "url", "value": "http://x"}], "description": "d"}))
        .await;
    assert_eq!(code, StatusCode::CREATED);
    assert_eq!(keys(&t), TASK_KEYS);
    assert_eq!(
        (t["id"].as_str(), t["title"].as_str(), t["status"].as_str()),
        (Some("T-001"), Some("New"), Some("backlog"))
    );
    assert_eq!(
        (
            t["priority"].as_str(),
            t["size"].as_str(),
            t["assignee"].as_str()
        ),
        (Some("normal"), Some("L"), Some("bob"))
    );
    assert_eq!(t["links"], json!([{"type": "url", "value": "http://x"}]));
    assert_eq!(t["history"][0]["action"], "create");
    assert_eq!(t["history"][0]["actor"], "user");
    assert_eq!(
        (
            t["history_total"].clone(),
            t["agent"].clone(),
            t["attachments"].clone()
        ),
        (json!(1), json!(null), json!([]))
    );
}

#[tokio::test]
async fn a_card_can_be_created_without_a_size_and_sized_later() {
    let h = Harness::new();
    let (_, t) = h.post("/api/tasks", json!({"title": "default"})).await;
    assert_eq!(t["size"], "M", "omitting the size keeps the default");
    let (code, t) = h
        .post("/api/tasks", json!({"title": "unsized", "size": ""}))
        .await;
    assert_eq!((code, t["size"].as_str()), (StatusCode::CREATED, Some("")));
    let uri = format!("/api/tasks/{}", t["id"].as_str().unwrap());
    let (_, t) = h.req("PATCH", &uri, Some(json!({"size": "s"}))).await;
    assert_eq!(t["size"], "S");
    let (_, t) = h.req("PATCH", &uri, Some(json!({"size": ""}))).await;
    assert_eq!(t["size"], "");
}

#[tokio::test]
async fn create_task_errors() {
    let h = Harness::new();
    let cases = [
        (
            json!({"title": "x", "status": "later"}),
            StatusCode::BAD_REQUEST,
            "unknown status: 'later'; valid: backlog, approved, analyst, in_progress, testing, uat, done, blocked, cancelled",
        ),
        (
            json!({"title": "x", "priority": "urgent"}),
            StatusCode::BAD_REQUEST,
            "unknown priority: 'urgent'; valid: critical, high, normal, low",
        ),
        (
            json!({"title": "x", "size": "XXL"}),
            StatusCode::BAD_REQUEST,
            "unknown size: 'XXL'; valid: S, M, L, XL",
        ),
        (
            json!({"title": "  "}),
            StatusCode::BAD_REQUEST,
            "title must not be empty",
        ),
        (
            json!({"title": "x", "project_id": "nope"}),
            StatusCode::BAD_REQUEST,
            "unknown project: nope",
        ),
        (
            json!({"title": "x", "links": [{"type": "doc", "value": "v"}]}),
            StatusCode::BAD_REQUEST,
            "links[0].type must be one of ['memory', 'file', 'pr', 'url', 'plan'], got 'doc'",
        ),
    ];
    for (body, want_code, want) in cases {
        let (code, res) = h.post("/api/tasks", body.clone()).await;
        assert_eq!(
            (code, res["detail"].as_str()),
            (want_code, Some(want)),
            "{body}"
        );
    }
    for bad in [
        json!({}),
        json!({"title": 5}),
        json!({"title": "x", "body": "oops"}),
        json!({"title": "x", "links": [{"type": "url", "value": "v", "x": 1}]}),
    ] {
        let (code, res) = h.post("/api/tasks", bad.clone()).await;
        assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
        assert!(res["detail"].is_array());
    }
}

#[tokio::test]
async fn get_task_has_worker_and_limits_history() {
    let h = Harness::new();
    let id = h.card("c", "backlog");
    for i in 0..3 {
        h.post(
            &format!("/api/tasks/{id}/comment"),
            json!({"text": format!("c{i}")}),
        )
        .await;
    }
    let (code, t) = h.get(&format!("/api/tasks/{id}")).await;
    assert_eq!(code, StatusCode::OK);
    let mut want = TASK_KEYS.to_vec();
    want.push("worker");
    assert_eq!(keys(&t), want);
    assert_eq!(t["worker"], json!(null));
    assert_eq!(t["history"].as_array().unwrap().len(), 4);
    let (_, t) = h.get(&format!("/api/tasks/{id}?history_limit=1")).await;
    assert_eq!(
        (
            t["history"].as_array().unwrap().len(),
            t["history_total"].clone()
        ),
        (1, json!(4))
    );
    let (_, t) = h.get(&format!("/api/tasks/{id}?history_limit=0")).await;
    assert_eq!(t["history"], json!([]));
    assert_eq!(
        h.get(&format!("/api/tasks/{id}?history_limit=5001"))
            .await
            .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        h.get(&format!("/api/tasks/{id}?history_limit=-1")).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let (code, body) = h.get("/api/tasks/T-999").await;
    assert_eq!(
        (code, body),
        (
            StatusCode::NOT_FOUND,
            json!({"detail": "task T-999 not found"})
        )
    );
}

#[tokio::test]
async fn history_pages_and_next_before_id() {
    let h = Harness::new();
    let id = h.card("c", "backlog");
    for i in 0..4 {
        h.post(
            &format!("/api/tasks/{id}/comment"),
            json!({"text": format!("c{i}")}),
        )
        .await;
    }
    let (code, p) = h.get(&format!("/api/tasks/{id}/history?limit=2")).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(keys(&p), ["items", "total", "next_before_id"]);
    assert_eq!(p["total"], 5);
    let texts: Vec<_> = p["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["comment"].as_str().unwrap())
        .collect();
    assert_eq!(texts, ["c2", "c3"]);
    let before = p["items"][0]["id"].as_i64().unwrap();
    assert_eq!(p["next_before_id"], before);
    let (_, older) = h
        .get(&format!(
            "/api/tasks/{id}/history?limit=2&before_id={before}"
        ))
        .await;
    assert_eq!(older["items"].as_array().unwrap().len(), 2);
    let (_, all) = h.get(&format!("/api/tasks/{id}/history")).await;
    assert_eq!(
        all["next_before_id"],
        json!(null),
        "a short page has no next"
    );
    assert_eq!(
        h.get(&format!("/api/tasks/{id}/history?limit=0")).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        h.get("/api/tasks/T-999/history").await.0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn patch_task_updates_and_clears_fields() {
    let h = Harness::new();
    let id = h.card("c", "backlog");
    let uri = format!("/api/tasks/{id}");
    let (code, t) = h
        .req(
            "PATCH",
            &uri,
            Some(json!({"title": "New title", "priority": "HIGH", "external_blocker": "waiting"})),
        )
        .await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(
        (
            t["title"].as_str(),
            t["priority"].as_str(),
            t["external_blocker"].as_str()
        ),
        (Some("New title"), Some("high"), Some("waiting"))
    );
    assert_eq!(t["history"], json!([]), "history trimmed to nothing");
    let (_, t) = h
        .req("PATCH", &uri, Some(json!({"external_blocker": ""})))
        .await;
    assert_eq!(t["external_blocker"], json!(null));
    let (_, h2) = h.get(&format!("{uri}/history")).await;
    assert_eq!(
        h2["items"].as_array().unwrap().last().unwrap()["comment"],
        "external_blocker"
    );
    let (code, body) = h.req("PATCH", &uri, Some(json!({"title": " "}))).await;
    assert_eq!(
        (code, body),
        (
            StatusCode::BAD_REQUEST,
            json!({"detail": "title must not be empty"})
        )
    );
    assert_eq!(
        h.req("PATCH", &uri, Some(json!({"status": "done"})))
            .await
            .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        h.req("PATCH", "/api/tasks/T-999", Some(json!({"title": "x"})))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn move_task_moves_orders_and_checks_expected_from() {
    let h = Harness::new();
    let a = h.card("a", "backlog");
    let b = h.card("b", "approved");
    let (code, t) = h
        .post(
            &format!("/api/tasks/{a}/move"),
            json!({"to_status": "In Progress", "comment": "go"}),
        )
        .await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(
        (t["status"].as_str(), t["history_total"].clone()),
        (Some("in_progress"), json!(2))
    );
    let (_, t) = h
        .post(
            &format!("/api/tasks/{a}/move"),
            json!({"to_status": "approved", "column_order": 0}),
        )
        .await;
    assert_eq!(t["column_order"], 0);
    let (_, board) = h.get("/api/board").await;
    let order: Vec<_> = board["tasks"]["approved"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect();
    assert_eq!(order, [a.as_str(), b.as_str()]);
    let (code, body) = h
        .post(
            &format!("/api/tasks/{a}/move"),
            json!({"to_status": "testing", "expected_from": "backlog"}),
        )
        .await;
    assert_eq!(code, StatusCode::CONFLICT);
    assert_eq!(
        body["detail"],
        format!(
            "task {a} is in 'approved', not 'backlog' — someone else moved it; re-read the card before acting"
        )
    );
    let (code, _) = h
        .post(
            &format!("/api/tasks/{a}/move"),
            json!({"to_status": "testing", "expected_from": "approved"}),
        )
        .await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(
        h.post(
            &format!("/api/tasks/{a}/move"),
            json!({"to_status": "later"})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        h.post("/api/tasks/T-999/move", json!({"to_status": "done"}))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        h.post(&format!("/api/tasks/{a}/move"), json!({})).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
}
