//! The router's GET routes, read from the source. axum cannot list a router's routes, so
//! the coverage test reads every `.route("<path>", <method router>)` under `src/` and
//! compares the GET ones with the OpenAPI document. A registration this reader cannot
//! follow fails the test instead of being skipped.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// The calls a method router is built from; `any` serves GET too.
const METHODS: &[&str] = &[
    "get", "post", "put", "patch", "delete", "head", "options", "trace", "any",
];

/// Calls that add routes this reader does not follow.
const UNREAD: &[&str] = &[".nest(", ".nest_service(", ".route_service("];

/// The paths of the GET routes registered in `source`, or why a registration cannot be
/// read.
pub(crate) fn get_routes(source: &str) -> Result<Vec<String>, String> {
    if let Some(call) = UNREAD.iter().find(|c| source.contains(*c)) {
        return Err(format!("`{call}` adds routes this reader does not follow"));
    }
    let mut routes = Vec::new();
    for (start, call) in source.match_indices(".route(") {
        let args = source[start + call.len()..].trim_start();
        let Some(args) = args.strip_prefix('"') else {
            let head: String = args.chars().take(40).collect();
            return Err(format!("a route path is not a string literal: {head}"));
        };
        let (path, rest) = args
            .split_once('"')
            .ok_or("a route path has no closing quote")?;
        let rest = rest.trim_start().strip_prefix(',').unwrap_or(rest);
        let methods = top_level_calls(rest).ok_or(format!("{path}: no closing `)`"))?;
        if methods.is_empty() {
            return Err(format!("{path}: no method call such as get(...)"));
        }
        if let Some(m) = methods.iter().find(|m| !METHODS.contains(m)) {
            return Err(format!("{path}: cannot tell which methods `{m}` serves"));
        }
        if methods.iter().any(|m| *m == "get" || *m == "any") {
            routes.push(path.to_string());
        }
    }
    Ok(routes)
}

/// The names of the calls made outside any bracket in `args`, up to the `)` that closes
/// the `.route(` call: `get` and `delete` in `axum::routing::get(h).delete(d))`. None when
/// that `)` is missing.
fn top_level_calls(args: &str) -> Option<Vec<&str>> {
    let (mut calls, mut depth, mut name_start) = (Vec::new(), 0usize, None);
    let mut in_string = false;
    let mut chars = args.char_indices();
    while let Some((i, c)) = chars.next() {
        if in_string {
            match c {
                '\\' => {
                    chars.next();
                }
                '"' => in_string = false,
                _ => {}
            }
            continue;
        }
        let ident = c.is_alphanumeric() || c == '_';
        if depth == 0 && ident {
            name_start.get_or_insert(i);
            continue;
        }
        match c {
            '"' => in_string = true,
            '(' | '[' | '{' => {
                if depth == 0 && c == '(' {
                    calls.push(name_start.map_or("", |s| &args[s..i]));
                }
                depth += 1;
            }
            ')' | ']' | '}' => {
                if depth == 0 {
                    return Some(calls);
                }
                depth -= 1;
            }
            _ => {}
        }
        name_start = None;
    }
    None
}

/// Every GET route registered under `src/`, sorted; test files and this module's
/// directory are left out, since their routers (or strings) are not the app's.
pub(crate) fn router_get_routes() -> Vec<String> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut routes = BTreeSet::new();
    for file in source_files(&src) {
        let text = fs::read_to_string(&file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
        let found = get_routes(&text).unwrap_or_else(|e| {
            panic!(
                "{}: {e}; update src/contract_tests/routes.rs",
                file.display()
            )
        });
        routes.extend(found);
    }
    routes.into_iter().collect()
}

fn source_files(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())) {
        let path = entry.expect("a directory entry").path();
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if path.is_dir() {
            if name != "contract_tests" {
                files.extend(source_files(&path));
            }
        } else if name.ends_with(".rs") && !is_test_file(name) {
            files.push(path);
        }
    }
    files
}

fn is_test_file(name: &str) -> bool {
    name.starts_with("tests_")
        || name.ends_with("_tests.rs")
        || name == "tests.rs"
        || name == "testutil.rs"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn get_routes_are_read_with_their_paths() {
        let src = r#"
            Router::new()
                .route("/api/board", get(get_board))
                .route("/api/snapshot", post(post_snapshot))
                .route("/api/tasks/{id}", get(get_task).patch(update_task))
                .route("/api/projects", post(create).get(list))
                .route(
                    "/api/tasks/{id}/attachments/{att}",
                    axum::routing::get(get_attachment).delete(delete_attachment),
                )
                .route("/api/forget", post(forget_it))
        "#;
        assert_eq!(
            get_routes(src).unwrap(),
            [
                "/api/board",
                "/api/tasks/{id}",
                "/api/projects",
                "/api/tasks/{id}/attachments/{att}",
            ]
        );
    }

    #[test]
    fn any_serves_get_and_a_closure_body_is_not_read_as_methods() {
        let src = r#"Router::new().route(
            "/mcp",
            any(move |req: Request| {
                let s = service.get("(");
                async move { s.post(req).await }
            }),
        )"#;
        assert_eq!(get_routes(src).unwrap(), ["/mcp"]);
    }

    #[test]
    fn a_path_that_is_not_a_literal_fails() {
        let err = get_routes("Router::new().route(PATH, get(h))").unwrap_err();
        assert!(err.contains("not a string literal"), "{err}");
    }

    #[test]
    fn an_unknown_method_call_fails() {
        let err = get_routes(r#".route("/x", on(MethodFilter::GET, h))"#).unwrap_err();
        assert!(err.contains("/x") && err.contains("`on`"), "{err}");
        let err = get_routes(r#".route("/x", get_service(dir))"#).unwrap_err();
        assert!(err.contains("`get_service`"), "{err}");
    }

    #[test]
    fn a_route_with_no_method_call_fails() {
        let err = get_routes(r#".route("/x", handler)"#).unwrap_err();
        assert!(err.contains("/x"), "{err}");
    }

    #[test]
    fn a_nested_router_fails() {
        let err = get_routes(r#"Router::new().nest("/api", api())"#).unwrap_err();
        assert!(err.contains(".nest("), "{err}");
        assert!(get_routes(r#".route_service("/x", svc)"#).is_err());
    }

    #[test]
    fn an_unclosed_route_call_fails() {
        assert!(get_routes(r#".route("/x", get(h)"#).is_err());
    }

    #[test]
    fn test_files_are_not_read() {
        assert!(is_test_file("tests_board.rs"));
        assert!(is_test_file("agent_tests.rs"));
        assert!(is_test_file("testutil.rs"));
        assert!(!is_test_file("board.rs"));
    }

    #[test]
    fn the_app_router_is_read() {
        let routes = router_get_routes();
        for route in ["/api/board", "/ws", "/mcp", "/static/{*path}"] {
            assert!(routes.iter().any(|r| r == route), "{route}: {routes:?}");
        }
        assert!(!routes.iter().any(|r| r == "/api/snapshot"), "{routes:?}");
    }
}
