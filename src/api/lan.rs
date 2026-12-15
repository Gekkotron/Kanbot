//! The LAN listener's router (docs/BEHAVIOR.md, B.7): the board's routes without
//! `/api/phone-access*`, plus `GET /pair`, behind a token check. Auth is by listener: a
//! request that reached this router came over the network, whatever its peer address.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Router;
use axum::extract::{RawQuery, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use tokio::sync::watch;

use super::{ApiError, AppState, base_routes, finish};
use crate::phone::control::PhoneAccess;
use crate::phone::token;

/// The 401 text, as a page for navigations and as `detail` for API calls.
pub const NOT_PAIRED: &str =
    "This pairing code is no longer valid. Scan the QR code in Kanbot › Settings again.";

/// The board's router as the LAN listener on `addr` serves it.
pub fn lan_router(mut state: AppState, addr: SocketAddr) -> Router {
    let mut cfg = (*state.cfg).clone();
    let host = addr.ip().to_string();
    if !cfg.hosts.contains(&host) {
        cfg.hosts.push(host);
    }
    state.cfg = Arc::new(cfg);
    state.lan = true;
    let app = base_routes(&state).route("/pair", get(pair));
    finish(app, state.clone()).layer(axum::middleware::from_fn_with_state(state, gate))
}

/// Whether the phone-access routes are asked for (never served on the LAN listener).
fn phone_access_path(path: &str) -> bool {
    path == "/api/phone-access" || path.starts_with("/api/phone-access/")
}

/// A LAN WebSocket's view of phone access: it ends when the epoch moves past the one the
/// gate saw, so a revoke between the gate and the handler is not missed.
#[derive(Clone)]
pub struct Revocation(pub watch::Receiver<u64>);

/// What the gate decides for one LAN request.
pub enum Admission {
    /// `/pair`: no token needed.
    Pairing,
    /// No valid token: 401.
    Refused,
    /// A phone-access route: 404 on the LAN.
    NotFound,
    /// Served. `/ws` carries its [`Revocation`].
    Admitted { revocation: Option<Revocation> },
}

/// The gate's decision for `req`. The epoch receiver is taken before the token is checked:
/// a rotate or turn-off that lands after that point moves the epoch past this receiver's
/// mark, so the socket sees it even when it lands before the WebSocket handler runs.
pub fn admit(phone: &PhoneAccess, req: &Request) -> Admission {
    let path = req.uri().path();
    if path == "/pair" {
        return Admission::Pairing;
    }
    let closed = Revocation(phone.closed());
    if !phone.accepts(token::presented(req.headers())) {
        return Admission::Refused;
    }
    if phone_access_path(path) {
        return Admission::NotFound;
    }
    Admission::Admitted {
        revocation: (path == "/ws").then_some(closed),
    }
}

/// The token check in front of every LAN route but `/pair`. `/ws` is checked here too,
/// before the upgrade is accepted.
pub async fn gate(State(state): State<AppState>, mut req: Request, next: Next) -> Response {
    match admit(&state.phone, &req) {
        Admission::Pairing => next.run(req).await,
        Admission::Refused => not_paired(req.headers()),
        Admission::NotFound => ApiError::not_found("Not Found").into_response(),
        Admission::Admitted { revocation } => {
            if let Some(revocation) = revocation {
                req.extensions_mut().insert(revocation);
            }
            next.run(req).await
        }
    }
}

/// Whether the request is a page load (it accepts HTML), not an API call.
fn wants_html(headers: &HeaderMap) -> bool {
    headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|a| a.contains("text/html"))
}

fn page(text: &str) -> String {
    format!(
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>Kanbot</title></head>\
         <body style=\"font-family:system-ui,sans-serif;margin:2rem;line-height:1.5\">\
         <h1 style=\"font-size:1.3rem\">Kanbot</h1><p>{text}</p></body></html>"
    )
}

/// 401: the short page for a navigation, `{"detail": ...}` for an API call.
fn not_paired(headers: &HeaderMap) -> Response {
    let mut res = if wants_html(headers) {
        (StatusCode::UNAUTHORIZED, Html(page(NOT_PAIRED))).into_response()
    } else {
        ApiError::status(StatusCode::UNAUTHORIZED, NOT_PAIRED).into_response()
    };
    let h = res.headers_mut();
    h.insert(
        header::WWW_AUTHENTICATE,
        HeaderValue::from_static("Bearer realm=\"kanbot\""),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

/// The `token` parameter of a query string.
fn query_token(query: Option<&str>) -> Option<&str> {
    query?
        .split('&')
        .find_map(|pair| pair.strip_prefix("token="))
        .filter(|t| !t.is_empty())
}

/// `GET /pair?token=<t>`: a valid token sets the `kb_phone` cookie and sends the phone to
/// the board (303 to `/`, so the token does not stay in the address bar); anything else
/// gets the 401 page.
pub async fn pair(State(state): State<AppState>, RawQuery(query): RawQuery) -> Response {
    let Some(t) = query_token(query.as_deref()).filter(|t| state.phone.accepts([*t])) else {
        let mut res = (StatusCode::UNAUTHORIZED, Html(page(NOT_PAIRED))).into_response();
        res.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return res;
    };
    let mut res = StatusCode::SEE_OTHER.into_response();
    let h = res.headers_mut();
    h.insert(header::LOCATION, HeaderValue::from_static("/"));
    if let Ok(v) = HeaderValue::from_str(&token::set_cookie(t)) {
        h.insert(header::SET_COOKIE, v);
    }
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    tracing::info!("phone access: a phone paired");
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_token_is_read_from_the_query() {
        assert_eq!(query_token(Some("token=abc")), Some("abc"));
        assert_eq!(query_token(Some("x=1&token=abc")), Some("abc"));
        assert_eq!(query_token(Some("token=")), None);
        assert_eq!(query_token(Some("xtoken=abc")), None);
        assert_eq!(query_token(None), None);
    }

    #[test]
    fn phone_access_paths() {
        assert!(phone_access_path("/api/phone-access"));
        assert!(phone_access_path("/api/phone-access/qr.svg"));
        assert!(phone_access_path("/api/phone-access/rotate"));
        assert!(!phone_access_path("/api/phone-accessx"));
        assert!(!phone_access_path("/api/settings"));
    }

    #[test]
    fn html_is_for_navigations() {
        let mut h = HeaderMap::new();
        assert!(!wants_html(&h));
        h.insert(header::ACCEPT, "application/json".parse().unwrap());
        assert!(!wants_html(&h));
        h.insert(
            header::ACCEPT,
            "text/html,application/xhtml+xml;q=0.9".parse().unwrap(),
        );
        assert!(wants_html(&h));
    }
}
