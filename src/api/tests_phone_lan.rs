//! Phone access on the LAN listener: the token gate, `/pair`, the 404 on
//! `/api/phone-access*`, `/ws`, and the real socket opening and closing (docs/BEHAVIOR.md,
//! B.7).

use std::net::SocketAddr;

use axum::body::Body;
use axum::http::{Request, Response, StatusCode};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tower::ServiceExt;

use super::lan::NOT_PAIRED;
use super::lan_router;
use super::tests_phone::{board_on, token_of, turn_on};
use super::testutil::{Harness, parse};

/// The LAN router as it would serve `lan` (oneshot; the real listener is tested below).
async fn lan_send(
    h: &Harness,
    lan: &str,
    method: &str,
    uri: &str,
    headers: &[(&str, &str)],
) -> Response<Body> {
    let mut req = Request::builder().method(method).uri(uri);
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let addr: SocketAddr = lan.parse().unwrap();
    lan_router(h.state.clone(), addr)
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap()
}

async fn off(h: &Harness) {
    h.req(
        "PATCH",
        "/api/phone-access",
        Some(json!({"enabled": false})),
    )
    .await;
}

#[tokio::test]
async fn without_a_valid_token_everything_is_401() {
    let (h, _) = board_on("127.0.0.1");
    let token = token_of(&turn_on(&h).await);
    let lan = "10.1.2.3:7777";
    let wrong = format!("kb_phone={}", "0".repeat(64));
    let bad_bearer = format!("Bearer {token}x");
    for headers in [
        vec![],
        vec![("cookie", wrong.as_str())],
        vec![("authorization", bad_bearer.as_str())],
    ] {
        let res = lan_send(&h, lan, "GET", "/api/board", &headers).await;
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "{headers:?}");
        assert_eq!(res.headers()["www-authenticate"], "Bearer realm=\"kanbot\"");
        assert_eq!(parse(res).await, json!({"detail": NOT_PAIRED}));
    }
    for uri in ["/mcp", "/api/_kick", "/openapi.json", "/static/js/main.js"] {
        let res = lan_send(&h, lan, "POST", uri, &[]).await;
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "{uri}");
    }
    // A page load gets the short page.
    let res = lan_send(&h, lan, "GET", "/", &[("accept", "text/html,*/*")]).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert!(
        res.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/html")
    );
    let page = parse(res).await;
    assert!(page.as_str().unwrap().contains(NOT_PAIRED));
    off(&h).await;
}

#[tokio::test]
async fn the_cookie_or_a_bearer_token_lets_requests_in() {
    let (h, _) = board_on("127.0.0.1");
    let token = token_of(&turn_on(&h).await);
    let lan = "10.1.2.3:7777";
    let cookie = format!("theme=dark; kb_phone={token}");
    let bearer = format!("Bearer {token}");
    for auth in [
        ("cookie", cookie.as_str()),
        ("authorization", bearer.as_str()),
    ] {
        let headers = [auth, ("host", lan)];
        let res = lan_send(&h, lan, "GET", "/api/board", &headers).await;
        assert_eq!(res.status(), StatusCode::OK, "{auth:?}");
        let res = lan_send(&h, lan, "GET", "/", &headers).await;
        assert_eq!(res.status(), StatusCode::OK);
    }
    // The phone is the same person as the Mac browser: a write as the default actor.
    let res = lan_send(
        &h,
        lan,
        "POST",
        "/api/settings",
        &[
            ("cookie", cookie.as_str()),
            ("origin", "http://10.1.2.3:7777"),
            ("host", lan),
        ],
    )
    .await;
    assert_ne!(
        res.status(),
        StatusCode::FORBIDDEN,
        "same-origin writes pass the guard"
    );
    off(&h).await;
}

#[tokio::test]
async fn phone_access_routes_are_404_on_the_lan_listener() {
    let (h, _) = board_on("127.0.0.1");
    let token = token_of(&turn_on(&h).await);
    let cookie = format!("kb_phone={token}");
    for (method, uri) in [
        ("GET", "/api/phone-access"),
        ("GET", "/api/phone-access/qr.svg"),
        ("PATCH", "/api/phone-access"),
        ("POST", "/api/phone-access/rotate"),
    ] {
        let res = lan_send(&h, "10.1.2.3:7777", method, uri, &[("cookie", &cookie)]).await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND, "{method} {uri}");
        let body = parse(res).await;
        assert!(!body.to_string().contains(&token));
    }
    // ... while the loopback listener serves them.
    assert_eq!(h.get("/api/phone-access").await.0, StatusCode::OK);
    off(&h).await;
}

#[tokio::test]
async fn pair_sets_the_cookie_and_redirects_home() {
    let (h, _) = board_on("127.0.0.1");
    let token = token_of(&turn_on(&h).await);
    let lan = "10.1.2.3:7777";
    let res = lan_send(&h, lan, "GET", &format!("/pair?token={token}"), &[]).await;
    assert_eq!(res.status(), StatusCode::SEE_OTHER);
    assert_eq!(res.headers()["location"], "/");
    assert_eq!(
        res.headers()["set-cookie"],
        format!("kb_phone={token}; HttpOnly; SameSite=Lax; Path=/; Max-Age=31536000")
    );
    assert_eq!(res.headers()["cache-control"], "no-store");
    assert_eq!(res.headers()["referrer-policy"], "no-referrer");
    for uri in ["/pair", "/pair?token=", "/pair?token=nope"] {
        let res = lan_send(&h, lan, "GET", uri, &[]).await;
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "{uri}");
        assert!(res.headers().get("set-cookie").is_none());
        let page = parse(res).await;
        assert!(page.as_str().unwrap().contains(NOT_PAIRED), "{uri}");
    }
    // /pair is a LAN route only.
    assert_eq!(
        h.get(&format!("/pair?token={token}")).await.0,
        StatusCode::NOT_FOUND
    );
    off(&h).await;
}

#[tokio::test]
async fn the_lan_address_passes_the_host_guard_only_on_the_lan_router() {
    let (h, _) = board_on("127.0.0.1");
    let token = token_of(&turn_on(&h).await);
    let auth = format!("Bearer {token}");
    let headers = [("authorization", auth.as_str()), ("host", "10.1.2.3:7777")];
    let res = lan_send(&h, "10.1.2.3:7777", "GET", "/api/board", &headers).await;
    assert_eq!(res.status(), StatusCode::OK);
    let (code, _) = h.req_with("GET", "/api/board", &headers, None).await;
    assert_eq!(code, StatusCode::FORBIDDEN);
    let evil = [("authorization", auth.as_str()), ("host", "evil.example")];
    let res = lan_send(&h, "10.1.2.3:7777", "GET", "/api/board", &evil).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    off(&h).await;
}

/// One HTTP/1.1 GET over a real socket; the status code.
async fn raw_get(addr: &str, path: &str, extra: &str) -> std::io::Result<u16> {
    let mut s = tokio::net::TcpStream::connect(addr).await?;
    let req = format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n{extra}\r\n");
    s.write_all(req.as_bytes()).await?;
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).await?;
    let text = String::from_utf8_lossy(&buf);
    Ok(text
        .split(' ')
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or(0))
}

#[tokio::test]
async fn the_real_listener_opens_checks_and_closes() {
    let (h, port) = board_on("127.0.0.1");
    let addr = format!("127.0.0.1:{port}");
    assert!(
        raw_get(&addr, "/api/board", "").await.is_err(),
        "closed while off"
    );
    let token = token_of(&turn_on(&h).await);
    assert_eq!(raw_get(&addr, "/api/board", "").await.unwrap(), 401);
    let cookie = format!("Cookie: kb_phone={token}\r\n");
    assert_eq!(raw_get(&addr, "/api/board", &cookie).await.unwrap(), 200);
    assert_eq!(
        raw_get(&addr, "/api/phone-access", &cookie).await.unwrap(),
        404
    );
    let pair = format!("/pair?token={token}");
    assert_eq!(raw_get(&addr, &pair, "").await.unwrap(), 303);
    off(&h).await;
    assert!(
        raw_get(&addr, "/api/board", &cookie).await.is_err(),
        "closed at once"
    );
}

#[tokio::test]
async fn a_rotate_after_the_gate_ends_the_socket_at_once() {
    use super::lan::{Admission, admit};

    let (h, _) = board_on("127.0.0.1");
    let token = token_of(&turn_on(&h).await);
    let req = Request::builder()
        .uri("/ws")
        .header("cookie", format!("kb_phone={token}"))
        .body(Body::empty())
        .unwrap();
    let Admission::Admitted {
        revocation: Some(revocation),
    } = admit(&h.state.phone, &req)
    else {
        panic!("the gate admits the socket's token");
    };
    let mut closed = revocation.0;
    // Nothing has changed yet: the socket stays open.
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(50), closed.changed())
            .await
            .is_err()
    );
    // Disconnect phones lands after the gate, before the handler subscribes.
    h.state.phone.rotate(&h.state).unwrap();
    let ended = tokio::time::timeout(std::time::Duration::from_secs(1), closed.changed()).await;
    assert!(
        matches!(ended, Ok(Ok(()))),
        "the handler sees the change at once"
    );
    off(&h).await;
}

#[tokio::test]
async fn ws_needs_the_cookie_and_ends_when_phones_are_disconnected() {
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;

    let (h, port) = board_on("127.0.0.1");
    let token = token_of(&turn_on(&h).await);
    let connect = |cookie: Option<String>| {
        let mut req = format!("ws://127.0.0.1:{port}/ws")
            .into_client_request()
            .unwrap();
        if let Some(c) = cookie {
            req.headers_mut().insert("cookie", c.parse().unwrap());
        }
        tokio_tungstenite::connect_async(req)
    };
    match connect(None).await {
        Err(tokio_tungstenite::tungstenite::Error::Http(res)) => {
            assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
        }
        other => panic!("expected a 401 before the upgrade, got {other:?}"),
    }
    let (mut ws, _) = connect(Some(format!("kb_phone={token}"))).await.unwrap();
    let hello = ws.next().await.unwrap().unwrap();
    assert_eq!(
        hello.into_text().unwrap().to_string(),
        r#"{"type":"hello"}"#
    );
    let (code, _) = h.req("POST", "/api/phone-access/rotate", None).await;
    assert_eq!(code, StatusCode::OK);
    let ended = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            match ws.next().await {
                None
                | Some(Err(_))
                | Some(Ok(tokio_tungstenite::tungstenite::Message::Close(_))) => {
                    return;
                }
                Some(Ok(_)) => {}
            }
        }
    })
    .await;
    assert!(ended.is_ok(), "the LAN WebSocket ends on Disconnect phones");
    assert!(connect(Some(format!("kb_phone={token}"))).await.is_err());
    off(&h).await;
}

/// Whether `closed` fires within `ms`.
async fn fires(closed: &mut tokio::sync::watch::Receiver<u64>, ms: u64) -> bool {
    let wait = std::time::Duration::from_millis(ms);
    matches!(
        tokio::time::timeout(wait, closed.changed()).await,
        Ok(Ok(()))
    )
}

#[tokio::test]
async fn ws_ends_on_a_revoke_by_the_gate_receiver_else_a_fresh_one_on_the_lan() {
    use super::lan::Revocation;
    use super::ws_route::revocation_of;

    let (h, _) = board_on("127.0.0.1");
    turn_on(&h).await;
    let mut lan = h.state.clone();
    lan.lan = true;

    // Loopback: no gate, nothing ends the socket.
    assert!(revocation_of(&h.state, None).is_none());

    // The gate's receiver is the one used: a rotate between the gate and the handler is
    // seen, which a receiver taken in the handler would mark as seen already.
    let gate = Revocation(h.state.phone.closed());
    h.state.phone.rotate(&h.state).unwrap();
    let mut closed = revocation_of(&lan, Some(gate)).expect("the gate's receiver");
    assert!(fires(&mut closed, 1000).await, "the rotate after the gate");

    // On the LAN without the gate's receiver (a path the gate did not take for `/ws`), a
    // fresh one still ends the socket on the next revoke.
    let mut closed = revocation_of(&lan, None).expect("the LAN falls back");
    assert!(!fires(&mut closed, 50).await, "nothing changed yet");
    h.state.phone.rotate(&h.state).unwrap();
    assert!(fires(&mut closed, 1000).await, "the next rotate");
    off(&h).await;
}
