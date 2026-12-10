//! The Host and Origin guard (docs/BEHAVIOR.md, B.2.1) through the real router.

use axum::http::StatusCode;
use serde_json::json;

use super::testutil::Harness;

async fn get_with(h: &Harness, headers: &[(&str, &str)]) -> (StatusCode, serde_json::Value) {
    h.req_with("GET", "/api/projects", headers, None).await
}

async fn create_with(h: &Harness, headers: &[(&str, &str)]) -> (StatusCode, serde_json::Value) {
    h.req_with("POST", "/api/tasks", headers, Some(json!({"title": "x"})))
        .await
}

#[tokio::test]
async fn a_foreign_host_gets_403_on_any_route() {
    let h = Harness::new();
    let (status, body) = get_with(&h, &[("host", "evil.example:7777")]).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body,
        json!({"detail": "host not allowed: evil.example:7777"})
    );
    let (status, _) = h
        .req_with("GET", "/", &[("host", "evil.example")], None)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = create_with(&h, &[("host", "evil.example:7777")]).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(h.get("/api/tasks/T-001").await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn loopback_hosts_and_a_missing_host_pass() {
    let h = Harness::new();
    for host in [
        "localhost",
        "localhost:7777",
        "LOCALHOST:7777",
        "127.0.0.1",
        "127.0.0.1:7777",
        "[::1]",
        "[::1]:7777",
    ] {
        let (status, _) = get_with(&h, &[("host", host)]).await;
        assert_eq!(status, StatusCode::OK, "{host}");
    }
    assert_eq!(get_with(&h, &[]).await.0, StatusCode::OK);
}

#[tokio::test]
async fn a_configured_host_passes_and_a_wildcard_bind_takes_any() {
    let h = Harness::with(|c| c.hosts = vec!["board.lan".into()]);
    assert_eq!(
        get_with(&h, &[("host", "board.lan:7777")]).await.0,
        StatusCode::OK
    );
    assert_eq!(
        get_with(&h, &[("host", "evil.example")]).await.0,
        StatusCode::FORBIDDEN
    );

    let h = Harness::with(|c| c.hosts = vec!["0.0.0.0".into()]);
    assert_eq!(
        get_with(&h, &[("host", "192.168.1.5:7777")]).await.0,
        StatusCode::OK
    );
}

#[tokio::test]
async fn a_post_with_a_foreign_origin_gets_403() {
    let h = Harness::new();
    let headers = [
        ("host", "127.0.0.1:7777"),
        ("origin", "https://evil.example"),
    ];
    let (status, body) = create_with(&h, &headers).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        body,
        json!({"detail": "origin not allowed: https://evil.example"})
    );
    // A body-less POST, the kind a cross-site form can send.
    let (status, _) = h.req_with("POST", "/api/_kick", &headers, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = h
        .req_with("POST", "/api/_kick", &[("origin", "null")], None)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(h.get("/api/tasks/T-001").await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_get_with_a_foreign_origin_is_left_to_cors() {
    let h = Harness::new();
    let headers = [
        ("host", "127.0.0.1:7777"),
        ("origin", "https://evil.example"),
    ];
    assert_eq!(get_with(&h, &headers).await.0, StatusCode::OK);
}

#[tokio::test]
async fn a_post_without_origin_passes() {
    let h = Harness::new();
    let (status, _) = create_with(&h, &[("host", "127.0.0.1:7777")]).await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, _) = create_with(&h, &[]).await;
    assert_eq!(status, StatusCode::CREATED);
}

#[tokio::test]
async fn a_same_origin_or_listed_origin_post_passes() {
    let h = Harness::with(|c| c.cors_origins = vec!["https://web.example".into()]);
    let (status, _) = create_with(
        &h,
        &[
            ("host", "localhost:7777"),
            ("origin", "http://localhost:7777"),
        ],
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, _) = h
        .req_with(
            "PATCH",
            "/api/tasks/T-001",
            &[
                ("host", "localhost:7777"),
                ("origin", "https://web.example"),
            ],
            Some(json!({"title": "y"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = h
        .req_with(
            "DELETE",
            "/api/projects/nope",
            &[
                ("host", "localhost:7777"),
                ("origin", "http://localhost:8888"),
            ],
            None,
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn the_websocket_is_refused_for_a_foreign_host() {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;

    let h = Harness::new();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = h.app();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let mut req = format!("ws://{addr}/ws").into_client_request().unwrap();
    req.headers_mut()
        .insert("host", "evil.example:7777".parse().unwrap());
    req.headers_mut()
        .insert("origin", "http://evil.example:7777".parse().unwrap());
    match tokio_tungstenite::connect_async(req).await {
        Err(tokio_tungstenite::tungstenite::Error::Http(res)) => {
            assert_eq!(res.status(), StatusCode::FORBIDDEN);
        }
        other => panic!("expected a 403, got {other:?}"),
    }
}
