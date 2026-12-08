//! `POST /api/projects/{id}/connect`.

use axum::http::StatusCode;
use serde_json::json;

use super::testutil::Harness;
use crate::store::projects::{self, NewProject};

fn with_project(h: &Harness, id: &str, path: Option<&std::path::Path>) {
    h.state
        .store
        .write(|tx| {
            let mut n = NewProject::new(id, id);
            n.path = path.map(|p| p.to_string_lossy().into_owned());
            projects::create(tx, &n).map(|_| ())
        })
        .unwrap();
}

#[tokio::test]
async fn connect_writes_the_files_and_returns_the_result() {
    let h = Harness::new();
    let dir = tempfile::tempdir().unwrap();
    with_project(&h, "app", Some(dir.path()));
    let (code, body) = h
        .post("/api/projects/app/connect", json!({"actor": "agent:dev"}))
        .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(body["alias"], "agent-kanban");
    assert_eq!(body["project_id"], "app");
    assert_eq!(body["dry_run"], false);
    assert_eq!(body["claude_md"].as_array().unwrap().len(), 1);
    let mcp: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.path().join(".mcp.json")).unwrap())
            .unwrap();
    let entry = &mcp["mcpServers"]["agent-kanban"];
    assert_eq!(entry["command"], "/test/bin/kanbot");
    assert_eq!(entry["env"]["KANBAN_ACTOR"], "agent:dev");
    assert_eq!(entry["env"]["KANBAN_PROJECT_ID"], "app");
    let claude = std::fs::read_to_string(dir.path().join("CLAUDE.md")).unwrap();
    assert!(claude.contains("Board: http://board.test/p/app"));
}

#[tokio::test]
async fn connect_honours_the_alias_and_an_empty_body() {
    let h = Harness::new();
    let dir = tempfile::tempdir().unwrap();
    with_project(&h, "app", Some(dir.path()));
    let (code, body) = h.req("POST", "/api/projects/app/connect", None).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    let (_, named) = h
        .post("/api/projects/app/connect", json!({"alias": "mine"}))
        .await;
    assert_eq!(named["alias"], "mine");
}

#[tokio::test]
async fn connect_errors_map_to_404_and_400() {
    let h = Harness::new();
    let (code, body) = h.post("/api/projects/nope/connect", json!({})).await;
    assert_eq!(
        (code, &body["detail"]),
        (StatusCode::NOT_FOUND, &json!("project nope not found"))
    );
    with_project(&h, "bare", None);
    let (code, body) = h.post("/api/projects/bare/connect", json!({})).await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert!(
        body["detail"]
            .as_str()
            .unwrap()
            .starts_with("project has no path")
    );
    with_project(
        &h,
        "ghost",
        Some(std::path::Path::new("/nonexistent-kanbot-dir")),
    );
    let (code, body) = h.post("/api/projects/ghost/connect", json!({})).await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert!(
        body["detail"]
            .as_str()
            .unwrap()
            .starts_with("not a directory: ")
    );
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(".mcp.json"), "{oops").unwrap();
    with_project(&h, "broken", Some(dir.path()));
    let (code, _) = h.post("/api/projects/broken/connect", json!({})).await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    let (code, _) = h
        .post("/api/projects/broken/connect", json!({"bogus": 1}))
        .await;
    assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY);
}
