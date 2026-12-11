//! Coverage: every GET route of the OpenAPI document and every MCP tool of `tools.json`
//! has a recorded fixture (`tests/contract/routes.json`, `mcp_calls.json`), so a new read
//! route or tool cannot ship without a compatibility check (docs/ARCHITECTURE.md, Testing).
//! The OpenAPI document is a hand-kept list, so every GET route the router serves must be
//! in it too, or in [`NON_API_GET_ROUTES`].
//!
//! A route that cannot have a fixture is listed in [`ROUTES_WITHOUT_FIXTURE`] with the
//! reason; an entry that is no longer needed fails the test too.

use serde_json::Value;

use super::routes::router_get_routes;
use super::{contract_dir, read_json};
use crate::api::testutil::Harness;

/// GET routes the router serves outside the REST API, so with no OpenAPI entry.
pub(crate) const NON_API_GET_ROUTES: &[(&str, &str)] = &[
    ("/", "the board page"),
    ("/p/{project_id}", "the board page, opened on a project"),
    (
        "/p/{project_id}/t/{task_id}",
        "the board page, opened on a card",
    ),
    ("/t/{task_id}", "the board page, opened on a card"),
    ("/static/{*path}", "the page's static files"),
    ("/favicon.ico", "the page's icon"),
    ("/openapi.json", "the OpenAPI document itself"),
    ("/ws", "the board's WebSocket"),
    (
        "/pair",
        "the phone pairing link on the LAN listener: sets the cookie and redirects to the board",
    ),
    (
        "/mcp",
        "the MCP endpoint (any method); every_mcp_tool_has_a_fixture covers its tools",
    ),
];

/// GET routes with no recorded fixture, each with the reason.
pub(crate) const ROUTES_WITHOUT_FIXTURE: &[(&str, &str)] = &[
    (
        "/api/system/claude-auth-status",
        "the answer depends on the host's claude CLI (installed, logged in), so no recording \
         is portable; the API tests cover each case with a fake Cmd",
    ),
    (
        "/api/settings/review",
        "Kanbot only (docs/BEHAVIOR.md A.2.11): agent-kanban has no such route to record; \
         src/api/tests_settings_review.rs covers it",
    ),
    (
        "/api/system/update",
        "Kanbot only (docs/ARCHITECTURE.md, Update Kanbot in Settings): agent-kanban has no \
         such route to record; src/api/tests_update.rs covers it",
    ),
    (
        "/api/usage",
        "Kanbot only (docs/BEHAVIOR.md A.1.6): agent-kanban has no such route; \
         src/api/tests_usage.rs covers it",
    ),
    (
        "/api/phone-access",
        "Kanbot only (docs/BEHAVIOR.md B.7): agent-kanban has no phone access to record; \
         src/api/tests_phone.rs covers the shape and every state",
    ),
    (
        "/api/phone-access/qr.svg",
        "Kanbot only (docs/BEHAVIOR.md B.7), and an image, not JSON; \
         src/api/tests_phone.rs covers it",
    ),
    (
        "/api/tasks/{id}/worker/log",
        "Kanbot only (docs/BEHAVIOR.md A.3.4): agent-kanban has no such route to record; \
         src/api/tests_worker_log.rs covers it",
    ),
];

/// Whether the OpenAPI `template` (`/api/tasks/{id}`) matches the recorded `path`; the
/// query string is ignored.
fn template_matches(template: &str, path: &str) -> bool {
    let path = path.split('?').next().unwrap_or_default();
    let (t, p): (Vec<_>, Vec<_>) = (template.split('/').collect(), path.split('/').collect());
    t.len() == p.len()
        && t.iter()
            .zip(&p)
            .all(|(t, p)| if is_param(t) { !p.is_empty() } else { t == p })
}

/// The template the router picks for `path`: from the left, a literal segment beats a
/// `{param}`, so `/api/projects/archived` is not a call of `/api/projects/{id}`.
fn best_template<'a>(templates: &'a [String], path: &str) -> Option<&'a str> {
    templates
        .iter()
        .filter(|t| template_matches(t, path))
        .max_by_key(|t| t.split('/').map(|s| !is_param(s)).collect::<Vec<_>>())
        .map(String::as_str)
}

fn is_param(segment: &str) -> bool {
    segment.starts_with('{') && segment.ends_with('}')
}

/// One line per GET route with neither a recorded path nor an allowance, and per
/// allowance that names no GET route or a route that has a fixture.
fn route_gaps(templates: &[String], recorded: &[String], allow: &[(&str, &str)]) -> Vec<String> {
    let covered = |t: &str| {
        recorded
            .iter()
            .any(|p| best_template(templates, p) == Some(t))
    };
    let allowed = |t: &str| allow.iter().any(|(a, _)| *a == t);
    let mut gaps: Vec<String> = templates
        .iter()
        .filter(|t| !covered(t) && !allowed(t))
        .map(|t| format!("GET {t}: no fixture in tests/contract/routes.json"))
        .collect();
    for (route, reason) in allow {
        if !templates.iter().any(|t| t == route) {
            gaps.push(format!(
                "GET {route} is allowed ({reason}) but is not a GET route"
            ));
        } else if covered(route) {
            gaps.push(format!(
                "GET {route} is allowed ({reason}) but has a fixture"
            ));
        }
    }
    gaps
}

/// One line per GET route the router serves that is neither in the OpenAPI document nor
/// in `non_api`, per documented GET route the router does not serve, and per `non_api`
/// entry that the router does not serve or that the document has.
fn router_gaps(router: &[String], documented: &[String], non_api: &[(&str, &str)]) -> Vec<String> {
    let has = |list: &[String], route: &str| list.iter().any(|r| r == route);
    let is_non_api = |route: &str| non_api.iter().any(|(n, _)| *n == route);
    let mut gaps: Vec<String> = router
        .iter()
        .filter(|r| !has(documented, r) && !is_non_api(r))
        .map(|r| {
            format!(
                "GET {r} is served but not in the OpenAPI document: annotate its handler with \
                 #[utoipa::path] and add it to paths(...) in src/api/openapi.rs, or list it \
                 in NON_API_GET_ROUTES"
            )
        })
        .collect();
    for d in documented.iter().filter(|d| !has(router, d)) {
        gaps.push(format!(
            "GET {d} is in the OpenAPI document but the router serves no such GET route"
        ));
    }
    for (n, reason) in non_api {
        if !has(router, n) {
            gaps.push(format!(
                "{n} is in NON_API_GET_ROUTES ({reason}) but the router serves no such GET route"
            ));
        } else if has(documented, n) {
            gaps.push(format!(
                "{n} is in NON_API_GET_ROUTES ({reason}) but is in the OpenAPI document"
            ));
        }
    }
    gaps
}

/// One line per tool that no recorded call uses.
fn tool_gaps(tools: &[String], called: &[String]) -> Vec<String> {
    tools
        .iter()
        .filter(|t| !called.contains(t))
        .map(|t| format!("{t}: no call in tests/contract/mcp_calls.json"))
        .collect()
}

fn strings(values: &Value, key: &str) -> Vec<String> {
    values
        .as_array()
        .expect("an array")
        .iter()
        .map(|v| v[key].as_str().expect(key).to_string())
        .collect()
}

/// The paths of the OpenAPI document that have a GET operation.
async fn documented_get_routes() -> Vec<String> {
    let (_, doc) = Harness::new().get("/openapi.json").await;
    let templates: Vec<String> = doc["paths"]
        .as_object()
        .expect("paths")
        .iter()
        .filter(|(_, ops)| ops.get("get").is_some())
        .map(|(path, _)| path.clone())
        .collect();
    assert!(templates.iter().any(|t| t == "/api/board"), "{templates:?}");
    templates
}

#[tokio::test]
async fn every_router_get_route_is_documented_or_not_api() {
    let gaps = router_gaps(
        &router_get_routes(),
        &documented_get_routes().await,
        NON_API_GET_ROUTES,
    );
    assert!(gaps.is_empty(), "{}", gaps.join("\n"));
}

#[tokio::test]
async fn every_get_route_has_a_fixture_or_a_reason() {
    let templates = documented_get_routes().await;
    let recorded = strings(&read_json(&contract_dir().join("routes.json")), "path");
    let gaps = route_gaps(&templates, &recorded, ROUTES_WITHOUT_FIXTURE);
    assert!(
        gaps.is_empty(),
        "record a fixture (scripts/record_contract.py) or give a reason in \
         ROUTES_WITHOUT_FIXTURE:\n{}",
        gaps.join("\n")
    );
}

#[test]
fn every_mcp_tool_has_a_fixture() {
    let tools: Value = serde_json::from_str(include_str!("../mcp/tools.json")).expect("tools.json");
    let tools = strings(&tools, "name");
    assert!(!tools.is_empty(), "src/mcp/tools.json lists no tool");
    let calls = read_json(&contract_dir().join("mcp_calls.json"));
    let called = strings(&calls["calls"], "tool");
    let gaps = tool_gaps(&tools, &called);
    assert!(
        gaps.is_empty(),
        "record a fixture (scripts/record_contract.py):\n{}",
        gaps.join("\n")
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owned(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_template_matches_paths_with_any_segment_value() {
        assert!(template_matches("/api/tasks/{id}", "/api/tasks/T-002"));
        assert!(template_matches(
            "/api/tasks/{id}/history",
            "/api/tasks/T-002/history"
        ));
        assert!(template_matches(
            "/api/board",
            "/api/board?project_id=alpha"
        ));
        assert!(!template_matches(
            "/api/tasks/{id}/history",
            "/api/tasks/T-002"
        ));
        assert!(!template_matches("/api/tasks/{id}", "/api/tasks/"));
        assert!(!template_matches("/api/board", "/api/boards"));
    }

    #[test]
    fn a_get_route_without_a_fixture_is_named() {
        let templates = owned(&["/api/board", "/api/new/{id}"]);
        let recorded = owned(&["/api/board?project_id=alpha"]);
        let gaps = route_gaps(&templates, &recorded, &[]);
        assert_eq!(
            gaps,
            ["GET /api/new/{id}: no fixture in tests/contract/routes.json"]
        );
    }

    #[test]
    fn an_allowed_route_needs_no_fixture() {
        let templates = owned(&["/api/board", "/api/local"]);
        let recorded = owned(&["/api/board"]);
        assert!(route_gaps(&templates, &recorded, &[("/api/local", "why")]).is_empty());
    }

    #[test]
    fn an_allowance_no_longer_needed_is_named() {
        let templates = owned(&["/api/board"]);
        let recorded = owned(&["/api/board"]);
        let gaps = route_gaps(
            &templates,
            &recorded,
            &[("/api/board", "why"), ("/api/gone", "old")],
        );
        assert_eq!(
            gaps,
            [
                "GET /api/board is allowed (why) but has a fixture",
                "GET /api/gone is allowed (old) but is not a GET route",
            ]
        );
    }

    #[test]
    fn a_literal_path_covers_only_the_literal_route() {
        let templates = owned(&["/api/projects/{id}", "/api/projects/archived"]);
        let recorded = owned(&["/api/projects/archived?x=1"]);
        assert_eq!(
            route_gaps(&templates, &recorded, &[]),
            ["GET /api/projects/{id}: no fixture in tests/contract/routes.json"]
        );
        let recorded = owned(&["/api/projects/alpha"]);
        assert_eq!(
            route_gaps(&templates, &recorded, &[]),
            ["GET /api/projects/archived: no fixture in tests/contract/routes.json"]
        );
    }

    #[test]
    fn the_leftmost_literal_segment_wins() {
        let templates = owned(&["/api/{a}/x", "/api/b/{c}"]);
        assert_eq!(best_template(&templates, "/api/b/x"), Some("/api/b/{c}"));
        assert_eq!(best_template(&templates, "/api/q/r"), None);
    }

    #[test]
    fn a_served_get_route_missing_from_the_document_is_named() {
        let router = owned(&["/", "/api/board", "/api/foo"]);
        let documented = owned(&["/api/board"]);
        let gaps = router_gaps(&router, &documented, &[("/", "page")]);
        assert_eq!(gaps.len(), 1, "{gaps:?}");
        assert!(gaps[0].starts_with("GET /api/foo is served but not in the OpenAPI document"));
    }

    #[test]
    fn a_documented_route_the_router_does_not_serve_is_named() {
        let router = owned(&["/api/board"]);
        let documented = owned(&["/api/board", "/api/gone"]);
        assert_eq!(
            router_gaps(&router, &documented, &[]),
            ["GET /api/gone is in the OpenAPI document but the router serves no such GET route"]
        );
    }

    #[test]
    fn a_stale_or_documented_non_api_entry_is_named() {
        let router = owned(&["/", "/api/board"]);
        let documented = owned(&["/api/board"]);
        let gaps = router_gaps(
            &router,
            &documented,
            &[("/", "page"), ("/old", "gone"), ("/api/board", "api")],
        );
        assert_eq!(
            gaps,
            [
                "/old is in NON_API_GET_ROUTES (gone) but the router serves no such GET route",
                "/api/board is in NON_API_GET_ROUTES (api) but is in the OpenAPI document",
            ]
        );
    }

    #[test]
    fn a_tool_without_a_call_is_named() {
        let tools = owned(&["kanban_list", "kanban_new"]);
        let called = owned(&["kanban_list", "kanban_list"]);
        assert_eq!(
            tool_gaps(&tools, &called),
            ["kanban_new: no call in tests/contract/mcp_calls.json"]
        );
    }
}
