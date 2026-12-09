//! `PATCH /api/tasks/{id}/comment/{hid}`: editing a comment within its first minute.

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::testutil::Harness;
use crate::domain::question::SENT;
use crate::store::history;

/// Post a comment as `actor` (the default `user` when `None`) and return its history id.
async fn comment(h: &Harness, id: &str, text: &str, actor: Option<&str>) -> i64 {
    let headers: Vec<(&str, &str)> = actor.map(|a| ("x-kanban-actor", a)).into_iter().collect();
    let (code, _) = h
        .req_with(
            "POST",
            &format!("/api/tasks/{id}/comment"),
            &headers,
            Some(json!({ "text": text })),
        )
        .await;
    assert_eq!(code, StatusCode::CREATED);
    h.state.store.read(history::max_id).expect("max id")
}

async fn edit(h: &Harness, id: &str, hid: i64, body: Value) -> (StatusCode, Value) {
    h.req(
        "PATCH",
        &format!("/api/tasks/{id}/comment/{hid}"),
        Some(body),
    )
    .await
}

#[tokio::test]
async fn edits_a_fresh_comment_and_publishes() {
    let h = Harness::new();
    let id = h.card("c", "in_progress");
    let hid = comment(&h, &id, "frist", None).await;
    let mut rx = h.state.hub.subscribe();
    let (code, body) = edit(&h, &id, hid, json!({"text": "first"})).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(body["ok"], true);
    assert_eq!(body["comment"]["id"], hid);
    assert_eq!(body["comment"]["comment"], "first");
    assert_eq!(body["comment"]["actor"], "user");
    assert_eq!(
        rx.try_recv().unwrap(),
        json!({"type": "task", "id": id, "project_id": "default", "action": "comment_edit"})
    );
    let (_, card) = h.get(&format!("/api/tasks/{id}")).await;
    let last = card["history"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(
        (last["id"].as_i64(), last["comment"].as_str()),
        (Some(hid), Some("first"))
    );
}

#[tokio::test]
async fn the_comment_alias_is_accepted_and_extras_are_refused() {
    let h = Harness::new();
    let id = h.card("c", "backlog");
    let hid = comment(&h, &id, "a", None).await;
    let (code, _) = edit(&h, &id, hid, json!({"comment": "b"})).await;
    assert_eq!(code, StatusCode::OK);
    let (code, _) = edit(&h, &id, hid, json!({"text": "c", "x": 1})).await;
    assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn someone_else_s_comment_is_403() {
    let h = Harness::new();
    let id = h.card("c", "backlog");
    let hid = comment(&h, &id, "mine", Some("claude:T-1")).await;
    let (code, body) = edit(&h, &id, hid, json!({"text": "yours"})).await;
    assert_eq!(
        (code, body),
        (
            StatusCode::FORBIDDEN,
            json!({"detail": "only the comment's author can edit it"})
        )
    );
}

#[tokio::test]
async fn a_comment_sent_to_the_worker_is_409() {
    let h = Harness::new();
    let id = h.card("c", "in_progress");
    let hid = comment(&h, &id, "answer", None).await;
    comment(&h, &id, SENT, Some("agent:kanban-sync")).await;
    let (code, body) = edit(&h, &id, hid, json!({"text": "better"})).await;
    assert_eq!(
        (code, body),
        (
            StatusCode::CONFLICT,
            json!({"detail": "the comment was already sent to the worker"})
        )
    );
}

#[tokio::test]
async fn an_old_comment_is_409() {
    let h = Harness::new();
    let id = h.card("c", "backlog");
    let hid = h
        .state
        .store
        .write(|tx| {
            history::insert(
                tx,
                &id,
                "2026-01-01T00:00:00+00:00",
                "user",
                "comment",
                (None, None),
                Some("old"),
            )?;
            Ok(tx.last_insert_rowid())
        })
        .unwrap();
    let (code, body) = edit(&h, &id, hid, json!({"text": "new"})).await;
    assert_eq!(
        (code, body),
        (
            StatusCode::CONFLICT,
            json!({"detail": "the comment can only be edited within 60 s of posting"})
        )
    );
}

#[tokio::test]
async fn unknown_comment_card_and_empty_text() {
    let h = Harness::new();
    let id = h.card("c", "backlog");
    let hid = comment(&h, &id, "a", None).await;
    let (code, body) = edit(&h, &id, hid + 1, json!({"text": "b"})).await;
    assert_eq!(code, StatusCode::NOT_FOUND);
    assert_eq!(
        body["detail"],
        format!("comment {} not found on task {id}", hid + 1)
    );
    let (code, _) = edit(&h, "T-999", hid, json!({"text": "b"})).await;
    assert_eq!(code, StatusCode::NOT_FOUND);
    let (code, body) = edit(&h, &id, hid, json!({"text": " "})).await;
    assert_eq!(
        (code, body),
        (
            StatusCode::BAD_REQUEST,
            json!({"detail": "comment text must not be empty"})
        )
    );
}
