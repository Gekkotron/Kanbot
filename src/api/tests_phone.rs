//! Phone access on the loopback listener: `/api/phone-access*`, the switch, the token and
//! the LAN listener's lifecycle (docs/BEHAVIOR.md, B.7).

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::testutil::{Harness, keys};
use crate::phone::{PhoneAccess, addr};
use crate::store::phone as stored;

/// A board whose phone access listens on 127.0.0.1 (standing in for the LAN address), the
/// board itself "listening" on `host` at the same port. The port is bound here, before phone
/// access exists, and held until phone access first listens on it, so no other test can
/// take it before the first start. A start after an off binds it again: a parallel test
/// that binds port 0 can only get it if the kernel hands that just-freed port out then.
pub(crate) fn board_on(host: &str) -> (Harness, u16) {
    let socket = tokio::net::TcpSocket::new_v4().unwrap();
    socket
        .bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
        .unwrap();
    let port = socket.local_addr().unwrap().port();
    let mut h = Harness::new();
    let phone = PhoneAccess::with_reserved(
        &format!("{host}:{port}"),
        addr::fixed(Ipv4Addr::LOCALHOST),
        socket,
    );
    h.state = h.state.clone().with_phone(Arc::new(phone));
    (h, port)
}

pub(crate) fn token_of(status: &Value) -> String {
    let url = status["url"].as_str().expect("a pairing url");
    url.split_once("/pair?token=")
        .expect("pairing url")
        .1
        .to_string()
}

pub(crate) async fn turn_on(h: &Harness) -> Value {
    let (code, body) = h
        .req("PATCH", "/api/phone-access", Some(json!({"enabled": true})))
        .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    body
}

#[tokio::test]
async fn off_by_default() {
    let (h, _) = board_on("127.0.0.1");
    let (code, body) = h.get("/api/phone-access").await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(keys(&body), ["enabled", "url", "listening_on", "error"]);
    assert_eq!(
        body,
        json!({"enabled": false, "url": null, "listening_on": null, "error": null})
    );
    assert_eq!(
        h.get("/api/phone-access/qr.svg").await.0,
        StatusCode::CONFLICT
    );
}

#[tokio::test]
async fn turning_on_makes_a_token_and_listens() {
    let (h, port) = board_on("127.0.0.1");
    let body = turn_on(&h).await;
    let token = token_of(&body);
    assert_eq!(token.len(), 64);
    assert_eq!(body["enabled"], true);
    assert_eq!(body["listening_on"], format!("127.0.0.1:{port}"));
    assert_eq!(
        body["url"],
        format!("http://127.0.0.1:{port}/pair?token={token}")
    );
    assert_eq!(body["error"], Value::Null);
    let saved = h.state.store.read(stored::saved).unwrap();
    assert!(saved.enabled);
    assert_eq!(saved.token.as_deref(), Some(token.as_str()));
    // Turning on again keeps the token.
    assert_eq!(token_of(&turn_on(&h).await), token);
    h.req(
        "PATCH",
        "/api/phone-access",
        Some(json!({"enabled": false})),
    )
    .await;
}

#[tokio::test]
async fn the_port_is_held_from_the_start_until_phone_access_listens() {
    // Another socket cannot take the board's port between the test picking it and phone
    // access binding it: that race made the phone LAN tests fail on CI.
    let (h, port) = board_on("127.0.0.1");
    assert!(
        std::net::TcpListener::bind(("127.0.0.1", port)).is_err(),
        "port {port} is taken by the test board, not free"
    );
    let body = turn_on(&h).await;
    assert_eq!(body["listening_on"], format!("127.0.0.1:{port}"));
    assert_eq!(body["error"], Value::Null);
}

#[tokio::test]
async fn a_reserved_socket_bound_elsewhere_than_the_lan_address_is_refused() {
    // The LAN address read at start is 127.0.0.2, the socket is bound to 127.0.0.1: serving
    // on it would show a listening_on, a pairing url and a host guard for 127.0.0.2.
    let socket = tokio::net::TcpSocket::new_v4().unwrap();
    socket
        .bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
        .unwrap();
    let port = socket.local_addr().unwrap().port();
    let mut h = Harness::new();
    let phone = PhoneAccess::with_reserved(
        &format!("127.0.0.1:{port}"),
        addr::fixed(Ipv4Addr::new(127, 0, 0, 2)),
        socket,
    );
    h.state = h.state.clone().with_phone(Arc::new(phone));
    let body = turn_on(&h).await;
    assert_eq!(body["enabled"], true);
    assert_eq!(body["listening_on"], Value::Null);
    assert_eq!(body["url"], Value::Null);
    assert_eq!(
        body["error"],
        format!(
            "cannot listen on 127.0.0.2:{port}: the reserved socket is bound to 127.0.0.1:{port}"
        )
    );
}

#[tokio::test]
async fn off_deletes_the_token_and_on_makes_a_new_one() {
    let (h, _) = board_on("127.0.0.1");
    let first = token_of(&turn_on(&h).await);
    let (code, body) = h
        .req(
            "PATCH",
            "/api/phone-access",
            Some(json!({"enabled": false})),
        )
        .await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(
        body,
        json!({"enabled": false, "url": null, "listening_on": null, "error": null})
    );
    assert_eq!(
        h.state.store.read(stored::saved).unwrap(),
        stored::Saved::default()
    );
    assert!(!h.state.phone.accepts([first.as_str()]));
    let second = token_of(&turn_on(&h).await);
    assert_ne!(first, second);
    assert!(h.state.phone.accepts([second.as_str()]));
    assert!(!h.state.phone.accepts([first.as_str()]));
    h.req(
        "PATCH",
        "/api/phone-access",
        Some(json!({"enabled": false})),
    )
    .await;
}

#[tokio::test]
async fn rotate_invalidates_the_old_token() {
    let (h, port) = board_on("127.0.0.1");
    let (code, body) = h.post("/api/phone-access/rotate", json!({})).await;
    assert_eq!(code, StatusCode::CONFLICT);
    assert_eq!(body["detail"], "phone access is off");
    let old = token_of(&turn_on(&h).await);
    let (code, body) = h.req("POST", "/api/phone-access/rotate", None).await;
    assert_eq!(code, StatusCode::OK);
    let new = token_of(&body);
    assert_ne!(old, new);
    assert_eq!(body["listening_on"], format!("127.0.0.1:{port}"));
    assert!(!h.state.phone.accepts([old.as_str()]));
    assert!(h.state.phone.accepts([new.as_str()]));
    assert_eq!(
        h.state.store.read(stored::saved).unwrap().token.as_deref(),
        Some(new.as_str())
    );
    h.req(
        "PATCH",
        "/api/phone-access",
        Some(json!({"enabled": false})),
    )
    .await;
}

#[tokio::test]
async fn a_non_loopback_host_refuses_to_turn_on() {
    for host in ["0.0.0.0", "192.168.1.20"] {
        let (h, port) = board_on(host);
        let (code, body) = h
            .req("PATCH", "/api/phone-access", Some(json!({"enabled": true})))
            .await;
        assert_eq!(code, StatusCode::CONFLICT, "{host}");
        let detail = body["detail"].as_str().unwrap();
        assert!(detail.contains("loopback"), "{detail}");
        assert!(detail.contains(&format!("{host}:{port}")), "{detail}");
        assert_eq!(
            h.state.store.read(stored::saved).unwrap(),
            stored::Saved::default()
        );
        let (_, status) = h.get("/api/phone-access").await;
        assert_eq!(status["enabled"], false);
        assert_eq!(status["error"], detail, "the reason shows in Settings");
    }
}

#[tokio::test]
async fn a_bind_failure_is_shown_and_not_retried() {
    // Another listener holds the port before phone access starts.
    let _taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = _taken.local_addr().unwrap().port();
    let mut h = Harness::new();
    let phone = PhoneAccess::new(
        &format!("127.0.0.1:{port}"),
        addr::fixed(Ipv4Addr::LOCALHOST),
    );
    h.state = h.state.clone().with_phone(Arc::new(phone));
    let body = turn_on(&h).await;
    assert_eq!(body["enabled"], true);
    assert_eq!(body["listening_on"], Value::Null);
    assert_eq!(body["url"], Value::Null);
    let err = body["error"].as_str().unwrap();
    assert!(
        err.starts_with(&format!("cannot listen on 127.0.0.1:{port}: ")),
        "{err}"
    );
    assert_eq!(
        h.get("/api/phone-access/qr.svg").await.0,
        StatusCode::CONFLICT
    );
}

#[tokio::test]
async fn no_lan_address_is_shown() {
    let mut h = Harness::new();
    let none: addr::LanIp = Arc::new(|| Err(addr::NO_LAN.to_string()));
    // Never bound: the missing LAN address stops the start first.
    let phone = PhoneAccess::new("127.0.0.1:7777", none);
    h.state = h.state.clone().with_phone(Arc::new(phone));
    let body = turn_on(&h).await;
    assert_eq!(body["enabled"], true);
    assert_eq!(body["error"], addr::NO_LAN);
}

#[tokio::test]
async fn the_qr_code_is_an_svg_of_the_pairing_url() {
    let (h, _) = board_on("127.0.0.1");
    turn_on(&h).await;
    let res = h
        .send("GET", "/api/phone-access/qr.svg", &[], Vec::new())
        .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["content-type"], "image/svg+xml");
    assert_eq!(res.headers()["cache-control"], "no-store");
    let body = super::testutil::parse(res).await;
    assert!(body.as_str().unwrap().contains("<svg"));
    let res = h.send("GET", "/api/phone-access", &[], Vec::new()).await;
    assert_eq!(res.headers()["cache-control"], "no-store");
    h.req(
        "PATCH",
        "/api/phone-access",
        Some(json!({"enabled": false})),
    )
    .await;
}

#[tokio::test]
async fn agents_cannot_change_phone_access() {
    let (h, _) = board_on("127.0.0.1");
    for (method, uri, body) in [
        ("PATCH", "/api/phone-access", Some(json!({"enabled": true}))),
        ("POST", "/api/phone-access/rotate", None),
    ] {
        let (code, out) = h
            .req_with(method, uri, &[("X-Kanban-Actor", "claude:T-1")], body)
            .await;
        assert_eq!(code, StatusCode::FORBIDDEN, "{uri}");
        assert_eq!(out["detail"], "only a person can change phone access");
    }
    assert!(!h.state.store.read(stored::saved).unwrap().enabled);
}

#[tokio::test]
async fn bad_bodies_are_refused() {
    let (h, _) = board_on("127.0.0.1");
    for body in [
        json!({}),
        json!({"enabled": "yes"}),
        json!({"enabled": true, "x": 1}),
    ] {
        let (code, _) = h
            .req("PATCH", "/api/phone-access", Some(body.clone()))
            .await;
        assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    }
}

#[tokio::test]
async fn restart_keeps_the_stored_token() {
    let (h, port) = board_on("127.0.0.1");
    h.state
        .store
        .write(|tx| stored::turn_on(tx, "kept-token"))
        .unwrap();
    let state = h.state.clone();
    let status = tokio::task::spawn_blocking(move || state.phone.restore(&state))
        .await
        .unwrap()
        .unwrap();
    assert!(status.enabled);
    assert_eq!(status.listening_on, Some(format!("127.0.0.1:{port}")));
    assert!(h.state.phone.accepts(["kept-token"]));
    h.req(
        "PATCH",
        "/api/phone-access",
        Some(json!({"enabled": false})),
    )
    .await;
}

#[tokio::test]
async fn restart_without_a_token_makes_one_and_off_stays_off() {
    let (h, _) = board_on("127.0.0.1");
    let state = h.state.clone();
    let off = tokio::task::spawn_blocking(move || state.phone.restore(&state))
        .await
        .unwrap()
        .unwrap();
    assert!(!off.enabled && off.listening_on.is_none());
    h.state
        .store
        .write(|tx| {
            tx.execute(
                "INSERT INTO settings (key, value) VALUES ('phone_access_enabled', '1')",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    let state = h.state.clone();
    let on = tokio::task::spawn_blocking(move || state.phone.restore(&state))
        .await
        .unwrap()
        .unwrap();
    assert!(on.enabled);
    let token = h.state.store.read(stored::saved).unwrap().token.unwrap();
    assert_eq!(token.len(), 64);
    assert!(h.state.phone.accepts([token.as_str()]));
    h.req(
        "PATCH",
        "/api/phone-access",
        Some(json!({"enabled": false})),
    )
    .await;
}

#[tokio::test]
async fn the_loopback_listener_never_asks_for_a_token() {
    let (h, _) = board_on("127.0.0.1");
    turn_on(&h).await;
    assert_eq!(h.get("/api/board").await.0, StatusCode::OK);
    assert_eq!(h.get("/").await.0, StatusCode::OK);
    assert_eq!(h.get("/api/settings").await.0, StatusCode::OK);
    h.req(
        "PATCH",
        "/api/phone-access",
        Some(json!({"enabled": false})),
    )
    .await;
}
