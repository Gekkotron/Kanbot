//! Who made a change: the `X-Kanban-Actor` header and the HTTP-MCP guard (docs/BEHAVIOR.md,
//! B.2.1).

use axum::http::{HeaderMap, StatusCode};

use super::ApiConfig;
use super::errors::{ApiError, ApiResult};
use crate::domain::policy::check_agent_may_use;
use crate::domain::status::parse_status;

pub const ACTOR_HEADER: &str = "x-kanban-actor";
pub const VIA_HEADER: &str = "x-kanban-via";
const MCP_VIA: &str = "mcp-http";
const MCP_ACTOR: &str = "agent:mcp-http";

fn header(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned())
}

/// Letters, digits, `. : @ ( ) - _` and space, 1 to 64 characters.
pub fn valid_actor(s: &str) -> bool {
    let n = s.chars().count();
    (1..=64).contains(&n)
        && s.chars().all(|c| {
            c.is_alphanumeric() || matches!(c, '_' | '.' | ':' | '@' | '(' | ')' | '-' | ' ')
        })
}

/// Whether the request comes from the HTTP MCP bridge.
pub fn via_mcp(headers: &HeaderMap) -> bool {
    header(headers, VIA_HEADER).as_deref() == Some(MCP_VIA)
}

/// The author recorded in history: the `X-Kanban-Actor` header (a label, not auth), else
/// `agent:mcp-http` for the HTTP MCP bridge, else `KANBAN_ACTOR`, else `user`.
pub fn resolve_actor(headers: &HeaderMap, cfg: &ApiConfig) -> ApiResult<String> {
    if let Some(raw) = header(headers, ACTOR_HEADER).filter(|h| !h.is_empty()) {
        let name = raw.trim();
        if !valid_actor(name) {
            return Err(ApiError::bad_request(
                "X-Kanban-Actor: 1-64 chars of letters, digits, . : @ ( ) - _ or space",
            ));
        }
        return Ok(name.to_string());
    }
    if via_mcp(headers) {
        return Ok(MCP_ACTOR.to_string());
    }
    Ok(cfg.default_actor.clone())
}

/// HTTP MCP clients are agents: they may not use the statuses in `KANBAN_MCP_HUMAN_ONLY`.
/// An unparseable status is left for the endpoint to report.
pub fn guard_human_only(headers: &HeaderMap, cfg: &ApiConfig, status: &str) -> ApiResult<()> {
    if !via_mcp(headers) {
        return Ok(());
    }
    let Ok(canonical) = parse_status(status) else {
        return Ok(());
    };
    match check_agent_may_use(canonical, cfg.human_only.as_deref()) {
        Some(msg) => Err(ApiError::status(StatusCode::FORBIDDEN, msg)),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;

    use super::*;

    fn cfg() -> ApiConfig {
        ApiConfig::for_tests(std::path::Path::new("/nowhere"))
    }

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.insert(*k, HeaderValue::from_str(v).unwrap());
        }
        h
    }

    #[test]
    fn actor_pattern() {
        for ok in ["agent:launcher", "claude (T-1)", "a.b@c-d_e", "éloïse", "x"] {
            assert!(valid_actor(ok), "{ok}");
        }
        for bad in ["", "a/b", "a;b", "<x>", &"x".repeat(65)] {
            assert!(!valid_actor(bad), "{bad}");
        }
    }

    #[test]
    fn header_wins_then_mcp_then_env_default() {
        let c = cfg();
        assert_eq!(
            resolve_actor(&headers(&[(ACTOR_HEADER, " agent:x ")]), &c).unwrap(),
            "agent:x"
        );
        let both = headers(&[(ACTOR_HEADER, "bob"), (VIA_HEADER, "mcp-http")]);
        assert_eq!(resolve_actor(&both, &c).unwrap(), "bob");
        assert_eq!(
            resolve_actor(&headers(&[(VIA_HEADER, "mcp-http")]), &c).unwrap(),
            "agent:mcp-http"
        );
        assert_eq!(resolve_actor(&headers(&[]), &c).unwrap(), "user");
        assert_eq!(
            resolve_actor(&headers(&[(ACTOR_HEADER, "")]), &c).unwrap(),
            "user"
        );
    }

    #[test]
    fn bad_header_is_a_400_with_the_contract_text() {
        let err = resolve_actor(&headers(&[(ACTOR_HEADER, "a/b")]), &cfg()).unwrap_err();
        match err {
            ApiError::Status(code, msg) => {
                assert_eq!(code, StatusCode::BAD_REQUEST);
                assert_eq!(
                    msg,
                    "X-Kanban-Actor: 1-64 chars of letters, digits, . : @ ( ) - _ or space"
                );
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn only_the_mcp_bridge_is_guarded() {
        let c = cfg();
        let mcp = headers(&[(VIA_HEADER, "mcp-http")]);
        assert!(guard_human_only(&headers(&[]), &c, "done").is_ok());
        assert!(guard_human_only(&mcp, &c, "testing").is_ok());
        assert!(guard_human_only(&mcp, &c, "nonsense").is_ok());
        let err = guard_human_only(&mcp, &c, "Closed").unwrap_err();
        assert!(matches!(err, ApiError::Status(StatusCode::FORBIDDEN, _)));
    }
}
