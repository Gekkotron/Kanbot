//! The Host and Origin guard (docs/BEHAVIOR.md, B.2.1). The board has no auth, so a web page
//! must not reach it: a foreign `Host` (DNS rebinding) is refused on every route, and a
//! foreign `Origin` (a cross-site form or fetch) on every state-changing one. Agents, curl
//! and `kanbot mcp` send no `Origin`, so they are not affected.

use axum::extract::{Request, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use super::{ApiError, AppState};
use crate::live::ws::origin_allowed;

/// A `host[:port]` authority without its port, brackets or case.
pub fn host_name(authority: &str) -> String {
    let a = authority.trim().to_lowercase();
    if let Some(rest) = a.strip_prefix('[') {
        return rest.split(']').next().unwrap_or("").to_string();
    }
    match a.rsplit_once(':') {
        // `::1` without brackets: the colons belong to the address.
        Some((h, _)) if h.contains(':') => a,
        Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) => h.to_string(),
        _ => a,
    }
}

/// The host of an `http://host[:port][/path]` URL, if it has one.
pub fn url_host(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let host = host_name(&rest[..end]);
    (!host.is_empty()).then_some(host)
}

/// Whether a request's `Host` may reach the board: absent, a loopback name, or one of the
/// configured `hosts`; a wildcard in `hosts` (`0.0.0.0`, `::`) takes any.
pub fn host_allowed(host: Option<&str>, hosts: &[String]) -> bool {
    let Some(host) = host else { return true };
    let name = host_name(host);
    matches!(name.as_str(), "localhost" | "127.0.0.1" | "::1")
        || hosts
            .iter()
            .map(|h| host_name(h))
            .any(|h| h == "0.0.0.0" || h == "::" || h == name)
}

/// Methods a cross-site page must not send.
fn changes_state(method: &Method) -> bool {
    !matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS)
}

/// The check itself, `None` when the request may go on.
pub fn refusal(method: &Method, headers: &HeaderMap, cfg: &super::ApiConfig) -> Option<String> {
    let text = |name| headers.get(name).and_then(|v| v.to_str().ok());
    let host = text(header::HOST);
    // A Host that is not text is foreign too.
    let unreadable = host.is_none() && headers.contains_key(header::HOST);
    if unreadable || !host_allowed(host, &cfg.hosts) {
        return Some(format!("host not allowed: {}", host.unwrap_or("")));
    }
    let origin = text(header::ORIGIN);
    if changes_state(method) && !origin_allowed(origin, host, &cfg.cors_origins) {
        return Some(format!("origin not allowed: {}", origin.unwrap_or("")));
    }
    None
}

/// The middleware: 403 `{"detail": ...}` for a refused request.
pub async fn guard(State(state): State<AppState>, req: Request, next: Next) -> Response {
    match refusal(req.method(), req.headers(), &state.cfg) {
        None => next.run(req).await,
        Some(msg) => {
            tracing::warn!("refused {} {}: {msg}", req.method(), req.uri().path());
            ApiError::status(StatusCode::FORBIDDEN, msg).into_response()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn host_names_drop_port_brackets_and_case() {
        assert_eq!(host_name("LocalHost:7777"), "localhost");
        assert_eq!(host_name("127.0.0.1"), "127.0.0.1");
        assert_eq!(host_name("[::1]:7777"), "::1");
        assert_eq!(host_name("[::]"), "::");
        assert_eq!(host_name("::1"), "::1");
        assert_eq!(host_name("board.lan:x"), "board.lan:x");
    }

    #[test]
    fn url_hosts() {
        assert_eq!(
            url_host("http://board.lan:7777/x").as_deref(),
            Some("board.lan")
        );
        assert_eq!(url_host("http://[::1]:7777").as_deref(), Some("::1"));
        assert_eq!(url_host("board.lan"), None);
        assert_eq!(url_host("http://"), None);
    }

    #[test]
    fn loopback_configured_and_wildcard_hosts() {
        assert!(host_allowed(None, &[]));
        assert!(host_allowed(Some("localhost:1"), &[]));
        assert!(host_allowed(Some("[::1]"), &[]));
        assert!(!host_allowed(Some("evil.example"), &[]));
        assert!(!host_allowed(Some("localhost.evil.example"), &[]));
        assert!(!host_allowed(Some("127.0.0.1.evil.example"), &[]));
        assert!(host_allowed(Some("Board.LAN:7777"), &list(&["board.lan"])));
        assert!(host_allowed(Some("10.0.0.2"), &list(&["0.0.0.0"])));
        assert!(host_allowed(Some("10.0.0.2"), &list(&["::"])));
        assert!(!host_allowed(Some("evil.example"), &list(&["board.lan"])));
    }

    #[test]
    fn the_listen_host_is_let_in_once() {
        let cfg = super::super::ApiConfig::for_tests(std::path::Path::new("/x"));
        let cfg = cfg
            .with_listen_addr("board.lan:7777")
            .with_listen_addr("board.lan:7777")
            .with_listen_addr("[::]:7777");
        assert_eq!(cfg.hosts, list(&["board.lan", "::"]));
    }

    #[test]
    fn origin_is_checked_only_on_state_changing_methods() {
        let cfg = super::super::ApiConfig::for_tests(std::path::Path::new("/x"));
        let mut h = HeaderMap::new();
        h.insert(header::HOST, "127.0.0.1:7777".parse().unwrap());
        h.insert(header::ORIGIN, "http://evil.example".parse().unwrap());
        assert_eq!(refusal(&Method::GET, &h, &cfg), None);
        assert_eq!(refusal(&Method::OPTIONS, &h, &cfg), None);
        for m in [Method::POST, Method::PUT, Method::PATCH, Method::DELETE] {
            assert_eq!(
                refusal(&m, &h, &cfg).as_deref(),
                Some("origin not allowed: http://evil.example")
            );
        }
        h.insert(header::ORIGIN, "http://127.0.0.1:7777".parse().unwrap());
        assert_eq!(refusal(&Method::POST, &h, &cfg), None);
    }
}
