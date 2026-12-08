//! Plan-candidate scan, source get/delete and `plan-new`.

use std::path::Path;

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::testutil::{Harness, keys};

pub(super) fn write(dir: &Path, rel: &str, text: &str) {
    let path = dir.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A board whose default project points at a fresh directory.
pub(super) async fn board_with_dir() -> (Harness, tempfile::TempDir) {
    let h = Harness::new();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_string_lossy().into_owned();
    let (code, _) = h
        .req(
            "PATCH",
            "/api/projects/default",
            Some(json!({"path": path})),
        )
        .await;
    assert_eq!(code, StatusCode::OK);
    (h, dir)
}

fn count(v: &Value) -> usize {
    v.as_array().unwrap().len()
}

#[tokio::test]
async fn candidates_of_a_project_with_a_directory() {
    let (h, dir) = board_with_dir().await;
    write(dir.path(), "PLAN.md", "# plan\n");
    write(dir.path(), "README.md", "# readme\n");
    write(dir.path(), "docs/notes.md", "x");
    let (code, body) = h.get("/api/projects/default/plan-candidates").await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(keys(&body), ["items", "root"]);
    assert_eq!(body["root"], dir.path().to_string_lossy().as_ref());
    let items = body["items"].as_array().unwrap();
    assert_eq!(items.len(), 3);
    assert_eq!(keys(&items[0]), ["file", "size", "modified", "prio"]);
    assert_eq!(items[0]["file"], "PLAN.md");
    assert_eq!(items[0]["size"], 7);
    assert_eq!(items[0]["prio"], 1);
    assert!(items[0]["modified"].is_f64());
    assert_eq!(items[1]["file"], "README.md");
    assert_eq!(items[2]["file"], "docs/notes.md");
    assert_eq!(items[2]["prio"], 80);
}

#[tokio::test]
async fn candidates_reasons_and_unknown_project() {
    let h = Harness::new();
    let (code, body) = h.get("/api/projects/default/plan-candidates").await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(body, json!({"items": [], "reason": "project has no path"}));
    let (code, body) = h.get("/api/projects/ghost/plan-candidates").await;
    assert_eq!(code, StatusCode::NOT_FOUND);
    assert_eq!(body, json!({"detail": "project ghost not found"}));
    h.req(
        "PATCH",
        "/api/projects/default",
        Some(json!({"path": "/nonexistent-kanbot-dir"})),
    )
    .await;
    let (_, body) = h.get("/api/projects/default/plan-candidates").await;
    assert_eq!(
        body,
        json!({"items": [], "reason": "path does not exist: /nonexistent-kanbot-dir"})
    );
}

#[tokio::test]
async fn list_md_files_scans_any_directory() {
    let h = Harness::new();
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "BACKLOG.md", "x");
    write(dir.path(), "sub/ignored.md", "x");
    let uri = format!("/api/system/list-md-files?path={}", dir.path().display());
    let (code, body) = h.get(&uri).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(body["root"], dir.path().to_string_lossy().as_ref());
    assert_eq!(count(&body["items"]), 1);
    assert_eq!(body["items"][0]["file"], "BACKLOG.md");
    assert_eq!(body["items"][0]["prio"], 2);
    // `..` is resolved and a trailing slash does not matter.
    let dotted = format!(
        "/api/system/list-md-files?path={}/sub/..//",
        dir.path().display()
    );
    let (_, body) = h.get(&dotted).await;
    assert_eq!(count(&body["items"]), 1);
}

#[tokio::test]
async fn list_md_files_answers_a_reason_for_a_bad_directory() {
    let h = Harness::new();
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "a.md", "x");
    let file = format!(
        "/api/system/list-md-files?path={}/a.md",
        dir.path().display()
    );
    for uri in [
        "/api/system/list-md-files?path=/nonexistent-kanbot-dir".to_string(),
        file,
    ] {
        let (code, body) = h.get(&uri).await;
        assert_eq!(code, StatusCode::OK, "{uri}");
        assert_eq!(body, json!({"items": [], "reason": "directory not found"}));
    }
    let (code, body) = h.get("/api/system/list-md-files").await;
    assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(body["detail"].is_array());
}

#[tokio::test]
async fn source_get_and_delete() {
    let (h, _dir) = board_with_dir().await;
    let (code, body) = h.get("/api/projects/default/source").await;
    assert_eq!(code, StatusCode::NOT_FOUND);
    assert_eq!(body, json!({"detail": "no source configured for default"}));
    let (code, body) = h.get("/api/projects/ghost/source").await;
    assert_eq!(code, StatusCode::NOT_FOUND);
    assert_eq!(body, json!({"detail": "no source configured for ghost"}));
    let (code, body) = h
        .req("POST", "/api/projects/default/source/plan-new", None)
        .await;
    assert_eq!(code, StatusCode::CREATED, "{body}");
    let (code, body) = h.get("/api/projects/default/source").await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(
        keys(&body),
        ["project_id", "type", "config", "last_sync_at", "created_at"]
    );
    assert_eq!(body["type"], "plan_md");
    assert_eq!(body["last_sync_at"], Value::Null);
    let (code, body) = h.req("DELETE", "/api/projects/default/source", None).await;
    assert_eq!((code, body), (StatusCode::OK, json!({"ok": true})));
    let (code, _) = h.get("/api/projects/default/source").await;
    assert_eq!(code, StatusCode::NOT_FOUND);
    // Deleting nothing, even for an unknown project, is still ok.
    let (code, body) = h.req("DELETE", "/api/projects/ghost/source", None).await;
    assert_eq!((code, body), (StatusCode::OK, json!({"ok": true})));
}

#[tokio::test]
async fn plan_new_creates_plan_md_and_the_claude_block() {
    let (h, dir) = board_with_dir().await;
    let (code, body) = h
        .req("POST", "/api/projects/default/source/plan-new", None)
        .await;
    assert_eq!(code, StatusCode::CREATED, "{body}");
    assert_eq!(keys(&body), ["ok", "plan_md", "claude_md", "source"]);
    assert_eq!(body["ok"], true);
    let plan = dir.path().join("PLAN.md");
    assert_eq!(body["plan_md"], plan.to_string_lossy().as_ref());
    assert_eq!(
        body["claude_md"],
        dir.path().join("CLAUDE.md").to_string_lossy().as_ref()
    );
    assert_eq!(body["source"]["type"], "plan_md");
    assert_eq!(
        body["source"]["config"],
        json!({"file": "PLAN.md", "absolute": plan.to_string_lossy()})
    );
    let text = std::fs::read_to_string(&plan).unwrap();
    assert!(text.starts_with("# Default — Plan\n"), "{text}");
    assert!(text.contains("http://board.test/p/default"));
    let claude = std::fs::read_to_string(dir.path().join("CLAUDE.md")).unwrap();
    assert!(claude.contains("`PLAN.md` was imported into the board once"));
    assert!(claude.contains("Board: http://board.test/p/default"));
    assert!(claude.contains("MCP server `agent-kanban`"));
}

#[tokio::test]
async fn plan_new_keeps_an_existing_plan_and_the_detected_alias() {
    let (h, dir) = board_with_dir().await;
    write(dir.path(), "PLAN.md", "mine\n");
    write(
        dir.path(),
        ".mcp.json",
        r#"{"mcpServers": {"board": {"command": "/bin/kanbot", "args": ["mcp"]}}}"#,
    );
    write(dir.path(), "CLAUDE.md", "# Rules\n");
    let (code, _) = h
        .req("POST", "/api/projects/default/source/plan-new", None)
        .await;
    assert_eq!(code, StatusCode::CREATED);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("PLAN.md")).unwrap(),
        "mine\n"
    );
    let claude = std::fs::read_to_string(dir.path().join("CLAUDE.md")).unwrap();
    assert!(claude.starts_with("# Rules\n\n<!-- KANBAN-BOARD-BLOCK -->"));
    assert!(claude.contains("MCP server `board`"));
    // A second call replaces the block instead of adding another.
    h.req("POST", "/api/projects/default/source/plan-new", None)
        .await;
    let claude = std::fs::read_to_string(dir.path().join("CLAUDE.md")).unwrap();
    assert_eq!(claude.matches("<!-- KANBAN-BOARD-BLOCK -->\n").count(), 1);
}

#[tokio::test]
async fn plan_new_errors() {
    let h = Harness::new();
    let (code, body) = h
        .req("POST", "/api/projects/ghost/source/plan-new", None)
        .await;
    assert_eq!(code, StatusCode::NOT_FOUND);
    assert_eq!(body, json!({"detail": "project ghost not found"}));
    let (code, body) = h
        .req("POST", "/api/projects/default/source/plan-new", None)
        .await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        json!({"detail": "project has no path — set a directory via PATCH /api/projects/{id}"})
    );
    h.req(
        "PATCH",
        "/api/projects/default",
        Some(json!({"path": "/nonexistent-kanbot-dir"})),
    )
    .await;
    let (code, body) = h
        .req("POST", "/api/projects/default/source/plan-new", None)
        .await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        json!({"detail": "directory does not exist: /nonexistent-kanbot-dir"})
    );
}
