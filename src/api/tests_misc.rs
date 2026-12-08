//! Attachments, the actor header, the human-only guard and the WebSocket.

use axum::http::StatusCode;
use serde_json::json;

use super::testutil::{Harness, PNG, keys, parse};
use crate::live::ws::Hub;

async fn upload(
    h: &Harness,
    id: &str,
    query: &str,
    data: &[u8],
) -> (StatusCode, serde_json::Value) {
    let res = h
        .send(
            "POST",
            &format!("/api/tasks/{id}/attachments{query}"),
            &[("content-type", "image/png")],
            data.to_vec(),
        )
        .await;
    let code = res.status();
    (code, parse(res).await)
}

#[tokio::test]
async fn attachment_upload_get_and_delete() {
    let h = Harness::new();
    let id = h.card("c", "backlog");
    let mut rx = h.state.hub.subscribe();
    let (code, att) = upload(&h, &id, "?filename=dir/shot.png", PNG).await;
    assert_eq!(code, StatusCode::CREATED);
    assert_eq!(
        keys(&att),
        [
            "id",
            "filename",
            "mime",
            "size",
            "created_at",
            "actor",
            "url",
            "path"
        ]
    );
    assert_eq!(
        (
            att["filename"].as_str(),
            att["mime"].as_str(),
            att["size"].as_i64(),
            att["actor"].as_str()
        ),
        (
            Some("shot.png"),
            Some("image/png"),
            Some(PNG.len() as i64),
            Some("user")
        )
    );
    let url = att["url"].as_str().unwrap().to_string();
    assert_eq!(
        url,
        format!(
            "/api/tasks/{id}/attachments/{}",
            att["id"].as_str().unwrap()
        )
    );
    assert_eq!(
        rx.try_recv().unwrap(),
        json!({"type": "task", "id": id, "project_id": "default", "action": "attach"})
    );

    let res = h.send("GET", &url, &[], Vec::new()).await;
    assert_eq!(res.status(), StatusCode::OK);
    let hd = res.headers().clone();
    assert_eq!(hd["content-type"], "image/png");
    assert_eq!(hd["x-content-type-options"], "nosniff");
    assert_eq!(hd["cache-control"], "private, max-age=31536000, immutable");
    assert_eq!(hd["content-disposition"], "inline");
    assert_eq!(
        axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap()
            .as_ref(),
        PNG
    );

    let (_, board) = h.get("/api/board").await;
    assert_eq!(board["tasks"]["backlog"][0]["attachments"], 1);
    let (_, t) = h.get(&format!("/api/tasks/{id}")).await;
    assert_eq!(t["attachments"][0]["url"], url.as_str());

    let (code, body) = h.req("DELETE", &url, None).await;
    assert_eq!((code, body), (StatusCode::OK, json!({"ok": true})));
    assert_eq!(rx.try_recv().unwrap()["action"], "detach");
    let (code, body) = h.req("GET", &url, None).await;
    assert_eq!(code, StatusCode::NOT_FOUND);
    assert_eq!(
        body["detail"].as_str().unwrap(),
        format!("image {} not found on {id}", att["id"].as_str().unwrap())
    );
    assert_eq!(h.req("DELETE", &url, None).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn attachment_errors() {
    let h = Harness::new();
    let id = h.card("c", "backlog");
    let (code, body) = upload(&h, &id, "", b"not an image").await;
    assert_eq!(
        (code, body["detail"].as_str()),
        (
            StatusCode::BAD_REQUEST,
            Some("only PNG, JPEG, GIF or WebP images can be attached")
        )
    );
    assert_eq!(upload(&h, "T-999", "", PNG).await.0, StatusCode::NOT_FOUND);
    let long = "x".repeat(256);
    assert_eq!(
        upload(&h, &id, &format!("?filename={long}"), PNG).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    for _ in 0..20 {
        assert_eq!(upload(&h, &id, "", PNG).await.0, StatusCode::CREATED);
    }
    let (code, body) = upload(&h, &id, "", PNG).await;
    assert_eq!(
        (code, body["detail"].as_str()),
        (
            StatusCode::BAD_REQUEST,
            Some("a card holds at most 20 images; remove one first")
        )
    );
}

#[tokio::test]
async fn attachment_over_ten_megabytes_is_413() {
    let h = Harness::new();
    let id = h.card("c", "backlog");
    let mut big = PNG.to_vec();
    big.resize(10 * 1024 * 1024 + 1, 0);
    let (code, body) = upload(&h, &id, "", &big).await;
    assert_eq!(
        (code, body),
        (
            StatusCode::PAYLOAD_TOO_LARGE,
            json!({"detail": "image is over the 10 MB limit"})
        )
    );
    let res = h
        .send(
            "POST",
            &format!("/api/tasks/{id}/attachments"),
            &[("content-length", "20000000")],
            PNG.to_vec(),
        )
        .await;
    assert_eq!(res.status(), StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn actor_comes_from_the_header_then_the_environment_default() {
    let h = Harness::with(|c| c.default_actor = "env-user".into());
    let actor = |t: &serde_json::Value| t["history"][0]["actor"].as_str().unwrap().to_string();
    let (_, t) = h.post("/api/tasks", json!({"title": "a"})).await;
    assert_eq!(actor(&t), "env-user");
    let (_, t) = h
        .req_with(
            "POST",
            "/api/tasks",
            &[("x-kanban-actor", " agent:launcher ")],
            Some(json!({"title": "b"})),
        )
        .await;
    assert_eq!(actor(&t), "agent:launcher");
    let (_, t) = h
        .req_with(
            "POST",
            "/api/tasks",
            &[("x-kanban-via", "mcp-http")],
            Some(json!({"title": "c"})),
        )
        .await;
    assert_eq!(actor(&t), "agent:mcp-http");
    let (code, body) = h
        .req_with(
            "POST",
            "/api/tasks",
            &[("x-kanban-actor", "bad/actor")],
            Some(json!({"title": "d"})),
        )
        .await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["detail"],
        "X-Kanban-Actor: 1-64 chars of letters, digits, . : @ ( ) - _ or space"
    );
}

#[tokio::test]
async fn the_mcp_bridge_may_not_use_human_only_statuses() {
    let h = Harness::new();
    let via = [("x-kanban-via", "mcp-http")];
    let (code, body) = h
        .req_with(
            "POST",
            "/api/tasks",
            &via,
            Some(json!({"title": "x", "status": "done"})),
        )
        .await;
    assert_eq!(code, StatusCode::FORBIDDEN);
    assert!(
        body["detail"]
            .as_str()
            .unwrap()
            .starts_with("'done' is reserved for a human (KANBAN_MCP_HUMAN_ONLY=done).")
    );
    let id = h.card("c", "testing");
    let (code, _) = h
        .req_with(
            "POST",
            &format!("/api/tasks/{id}/move"),
            &via,
            Some(json!({"to_status": "closed"})),
        )
        .await;
    assert_eq!(code, StatusCode::FORBIDDEN, "aliases are resolved first");
    let (code, _) = h
        .req_with(
            "POST",
            &format!("/api/tasks/{id}/move"),
            &via,
            Some(json!({"to_status": "uat"})),
        )
        .await;
    assert_eq!(code, StatusCode::OK);
    let (code, _) = h
        .post(
            &format!("/api/tasks/{id}/move"),
            json!({"to_status": "done"}),
        )
        .await;
    assert_eq!(code, StatusCode::OK, "people are not guarded");
    let open = Harness::with(|c| c.human_only = Some(String::new()));
    let (code, _) = open
        .req_with(
            "POST",
            "/api/tasks",
            &via,
            Some(json!({"title": "x", "status": "done"})),
        )
        .await;
    assert_eq!(code, StatusCode::CREATED);
}

#[tokio::test]
async fn cors_headers_only_when_origins_are_configured() {
    let plain = Harness::new();
    let res = plain
        .send(
            "GET",
            "/api/projects",
            &[("origin", "https://web.example")],
            Vec::new(),
        )
        .await;
    assert!(res.headers().get("access-control-allow-origin").is_none());
    let h = Harness::with(|c| c.cors_origins = vec!["https://web.example".into()]);
    let res = h
        .send(
            "GET",
            "/api/projects",
            &[("origin", "https://web.example")],
            Vec::new(),
        )
        .await;
    assert_eq!(
        res.headers()["access-control-allow-origin"],
        "https://web.example"
    );
    let res = h
        .send(
            "GET",
            "/api/projects",
            &[("origin", "https://other.example")],
            Vec::new(),
        )
        .await;
    assert!(res.headers().get("access-control-allow-origin").is_none());
}

#[tokio::test]
async fn websocket_says_hello_then_forwards_messages_and_checks_the_origin() {
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;

    let h = Harness::new();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = h.app();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let connect = |origin: Option<&str>| {
        let mut req = format!("ws://{addr}/ws").into_client_request().unwrap();
        if let Some(o) = origin {
            req.headers_mut().insert("origin", o.parse().unwrap());
        }
        tokio_tungstenite::connect_async(req)
    };
    let text = |m: tokio_tungstenite::tungstenite::Message| m.into_text().unwrap().to_string();

    let (mut ws, _) = connect(None).await.unwrap();
    assert_eq!(
        text(ws.next().await.unwrap().unwrap()),
        r#"{"type":"hello"}"#
    );
    h.state.publish(json!({"type": "project", "id": "x"}));
    assert_eq!(
        text(ws.next().await.unwrap().unwrap()),
        r#"{"type":"project","id":"x"}"#
    );

    let (mut same, _) = connect(Some(&format!("http://{addr}"))).await.unwrap();
    assert_eq!(
        text(same.next().await.unwrap().unwrap()),
        r#"{"type":"hello"}"#
    );

    let (mut evil, _) = connect(Some("http://evil.example")).await.unwrap();
    match evil.next().await {
        Some(Ok(tokio_tungstenite::tungstenite::Message::Close(Some(frame)))) => {
            assert_eq!(u16::from(frame.code), 1008);
        }
        other => panic!("expected a 1008 close, got {other:?}"),
    }
    let _ = Hub::new();
}
