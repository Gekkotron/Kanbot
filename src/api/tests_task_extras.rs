//! Card routes, continued: assign, archive, comment, links, blockers, agent status.

use axum::http::StatusCode;
use serde_json::json;

use super::testutil::{Harness, keys};

#[tokio::test]
async fn assign_task_sets_and_clears() {
    let h = Harness::new();
    let id = h.card("c", "backlog");
    let uri = format!("/api/tasks/{id}/assign");
    let (code, t) = h.post(&uri, json!({"assignee": " bob "})).await;
    assert_eq!(
        (code, t["assignee"].clone()),
        (StatusCode::OK, json!("bob"))
    );
    let (_, t) = h.post(&uri, json!({"assignee": null})).await;
    assert_eq!(t["assignee"], json!(null));
    assert_eq!(
        h.post("/api/tasks/T-999/assign", json!({"assignee": "x"}))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        h.post(&uri, json!({"who": "x"})).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
}

#[tokio::test]
async fn archive_task_hides_and_restores() {
    let h = Harness::new();
    let id = h.card("c", "done");
    let uri = format!("/api/tasks/{id}/archive");
    let (code, t) = h.post(&uri, json!({"comment": "old"})).await;
    assert_eq!(code, StatusCode::OK);
    assert!(t["archived_at"].is_string());
    assert_eq!(t["status"], "done");
    let (_, t) = h.post(&uri, json!({"archived": false})).await;
    assert_eq!(t["archived_at"], json!(null));
    assert_eq!(
        h.post("/api/tasks/T-999/archive", json!({})).await.0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn comment_accepts_text_or_the_comment_alias() {
    let h = Harness::new();
    let id = h.card("c", "backlog");
    let uri = format!("/api/tasks/{id}/comment");
    for body in [json!({"text": "one"}), json!({"comment": "two"})] {
        let (code, res) = h.post(&uri, body).await;
        assert_eq!((code, res), (StatusCode::CREATED, json!({"ok": true})));
    }
    let (code, body) = h.post(&uri, json!({"text": "  "})).await;
    assert_eq!(
        (code, body),
        (
            StatusCode::BAD_REQUEST,
            json!({"detail": "comment text must not be empty"})
        )
    );
    assert_eq!(
        h.post("/api/tasks/T-999/comment", json!({"text": "x"}))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        h.post(&uri, json!({"text": "x", "comment": "y"})).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let (_, t) = h.get(&format!("/api/tasks/{id}")).await;
    assert_eq!(t["history_total"], 3);
}

#[tokio::test]
async fn links_report_added_and_publish() {
    let h = Harness::new();
    let id = h.card("c", "backlog");
    let mut rx = h.state.hub.subscribe();
    let uri = format!("/api/tasks/{id}/links");
    let (code, body) = h
        .post(&uri, json!({"type": "pr", "value": " http://x/pull/1 "}))
        .await;
    assert_eq!(
        (code, body),
        (StatusCode::CREATED, json!({"ok": true, "added": true}))
    );
    assert_eq!(
        rx.try_recv().unwrap(),
        json!({"type": "task", "id": id, "project_id": "default", "action": "link"})
    );
    let (code, body) = h
        .post(&uri, json!({"type": "pr", "value": "http://x/pull/1"}))
        .await;
    assert_eq!(
        (code, body),
        (StatusCode::CREATED, json!({"ok": true, "added": false}))
    );
    assert!(rx.try_recv().is_err());
    let (code, body) = h.post(&uri, json!({"type": "doc", "value": "x"})).await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert!(body["detail"].as_str().unwrap().contains("links[0].type"));
    assert_eq!(
        h.post(
            "/api/tasks/T-999/links",
            json!({"type": "pr", "value": "x"})
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    let (_, t) = h.get(&format!("/api/tasks/{id}")).await;
    assert_eq!(
        t["links"],
        json!([{"type": "pr", "value": "http://x/pull/1"}])
    );
}

#[tokio::test]
async fn blockers_set_and_validate() {
    let h = Harness::new();
    let (a, b) = (h.card("a", "backlog"), h.card("b", "backlog"));
    let uri = format!("/api/tasks/{a}/blockers");
    let (code, body) = h.post(&uri, json!({"blocker_ids": [b, b]})).await;
    assert_eq!(
        (code, body),
        (StatusCode::OK, json!({"ok": true, "blockers": [b]}))
    );
    let (_, t) = h.get(&format!("/api/tasks/{a}")).await;
    assert_eq!(t["blockers"], json!([b]));
    let (code, body) = h
        .post(
            &format!("/api/tasks/{b}/blockers"),
            json!({"blocker_ids": [a]}),
        )
        .await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["detail"],
        format!("blockers would create a cycle: {b} → {a} → {b}")
    );
    assert_eq!(
        h.post(&uri, json!({"blocker_ids": [a]})).await.1["detail"],
        format!("{a} cannot block itself")
    );
    assert_eq!(
        h.post(&uri, json!({"blocker_ids": ["T-999"]})).await.1["detail"],
        "unknown blocker task(s): T-999"
    );
    assert_eq!(
        h.post("/api/tasks/T-999/blockers", json!({"blocker_ids": []}))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        h.post(&uri, json!({"blockers": []})).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
}

#[tokio::test]
async fn agent_status_put_and_delete() {
    let h = Harness::new();
    let id = h.card("c", "in_progress");
    let uri = format!("/api/tasks/{id}/agent-status");
    let mut rx = h.state.hub.subscribe();
    let (code, st) = h
        .req_with(
            "PUT",
            &uri,
            &[("x-kanban-actor", "agent:worker")],
            Some(json!({"state": "question", "detail": "which db?", "pr_number": 7})),
        )
        .await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(
        keys(&st),
        [
            "task_id",
            "state",
            "detail",
            "worktree",
            "pr_url",
            "pr_number",
            "ci",
            "source",
            "updated_at"
        ]
    );
    assert_eq!(
        (
            st["source"].as_str(),
            st["ci"].as_str(),
            st["pr_number"].as_i64()
        ),
        (Some("agent:worker"), Some("none"), Some(7))
    );
    assert_eq!(rx.try_recv().unwrap(), json!({"type": "agent", "id": id}));
    let (_, t) = h.get(&format!("/api/tasks/{id}")).await;
    assert_eq!(t["agent"]["state"], "question");
    assert_eq!(t["history_total"], 1, "agent status writes no history");
    let (_, projects) = h.get("/api/projects").await;
    assert_eq!(projects["projects"][0]["needs_me"], 1);
    let (code, body) = h.req("PUT", &uri, Some(json!({"state": "dancing"}))).await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert!(
        body["detail"]
            .as_str()
            .unwrap()
            .starts_with("invalid state 'dancing'; expected one of (")
    );
    assert_eq!(
        h.req("PUT", &uri, Some(json!({"state": "idle", "ci": "red"})))
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        h.req(
            "PUT",
            &uri,
            Some(json!({"state": "idle", "detail": "x".repeat(2001)}))
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        h.req(
            "PUT",
            "/api/tasks/T-999/agent-status",
            Some(json!({"state": "idle"}))
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        h.req("PUT", &uri, Some(json!({"state": "idle", "extra": 1})))
            .await
            .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let (code, body) = h.req("DELETE", &uri, None).await;
    assert_eq!(
        (code, body),
        (StatusCode::OK, json!({"ok": true, "deleted": true}))
    );
    assert_eq!(
        h.req("DELETE", &uri, None).await.1,
        json!({"ok": true, "deleted": false})
    );
    assert_eq!(
        h.req("DELETE", "/api/tasks/T-999/agent-status", None)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
}
