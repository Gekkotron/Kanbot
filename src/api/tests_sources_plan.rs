//! `POST /api/projects/{id}/source/plan-local`.

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::tests_sources::{board_with_dir, write};
use super::testutil::{Harness, keys};

const PLAN: &str = "# Plan\n\n## Backlog\n- [ ] first\n- [ ] second\n\n## In progress\n- [ ] third\n\n## Done\n- [x] fourth\n";

async fn titles(h: &Harness) -> Vec<(String, String)> {
    let (_, board) = h.get("/api/board").await;
    let mut out = Vec::new();
    for (status, cards) in board["tasks"].as_object().unwrap() {
        for c in cards.as_array().unwrap() {
            out.push((c["title"].as_str().unwrap().to_string(), status.clone()));
        }
    }
    out.sort();
    out
}

async fn local(h: &Harness, body: Value) -> (StatusCode, Value) {
    h.post("/api/projects/default/source/plan-local", body)
        .await
}

#[tokio::test]
async fn imports_the_files_and_registers_the_source() {
    let (h, dir) = board_with_dir().await;
    write(dir.path(), "PLAN.md", PLAN);
    write(
        dir.path(),
        "docs/TODO.md",
        "## Backlog\n- [ ] first\n- [ ] extra\n",
    );
    let (code, body) = local(&h, json!({"files": ["PLAN.md", "/docs/TODO.md"]})).await;
    assert_eq!(code, StatusCode::CREATED, "{body}");
    assert_eq!(keys(&body), ["ok", "imported", "per_file", "source"]);
    assert_eq!(body["imported"], json!({"created": 5, "skipped": 1}));
    assert_eq!(
        body["per_file"],
        json!([
            {"file": "PLAN.md", "created": 4, "skipped": 0},
            {"file": "docs/TODO.md", "created": 1, "skipped": 1},
        ])
    );
    assert_eq!(body["source"]["type"], "plan_md");
    assert_eq!(
        body["source"]["config"]["files"],
        json!(["PLAN.md", "docs/TODO.md"])
    );
    let absolute = body["source"]["config"]["absolute"].as_array().unwrap();
    assert_eq!(absolute.len(), 2);
    assert!(absolute[0].as_str().unwrap().ends_with("/PLAN.md"));
    assert!(body["source"]["last_sync_at"].is_string());
    let cards = titles(&h).await;
    assert_eq!(cards.len(), 5);
    assert!(cards.contains(&("fourth".into(), "done".into())));
    assert!(cards.contains(&("third".into(), "in_progress".into())));
    let claude = std::fs::read_to_string(dir.path().join("CLAUDE.md")).unwrap();
    assert!(claude.contains("`PLAN.md`, `docs/TODO.md` were imported into the board once"));
}

#[tokio::test]
async fn cards_are_created_by_the_plan_import_actor() {
    let (h, dir) = board_with_dir().await;
    write(dir.path(), "PLAN.md", PLAN);
    local(&h, json!({"files": ["PLAN.md"]})).await;
    let (_, board) = h.get("/api/board").await;
    let id = board["tasks"]["backlog"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (_, hist) = h.get(&format!("/api/tasks/{id}/history")).await;
    assert_eq!(hist["items"][0]["actor"], "plan-import");
    assert_eq!(hist["items"][0]["action"], "create");
}

#[tokio::test]
async fn a_second_import_is_idempotent() {
    let (h, dir) = board_with_dir().await;
    write(dir.path(), "PLAN.md", PLAN);
    local(&h, json!({"file": "PLAN.md"})).await;
    let (code, body) = local(&h, json!({"files": ["PLAN.md"]})).await;
    assert_eq!(code, StatusCode::CREATED);
    assert_eq!(body["imported"], json!({"created": 0, "skipped": 4}));
    assert_eq!(titles(&h).await.len(), 4);
    // The block is replaced, not repeated.
    let claude = std::fs::read_to_string(dir.path().join("CLAUDE.md")).unwrap();
    assert_eq!(claude.matches("<!-- KANBAN-BOARD-BLOCK -->\n").count(), 1);
}

#[tokio::test]
async fn file_is_added_after_files_and_blanks_are_dropped() {
    let (h, dir) = board_with_dir().await;
    write(dir.path(), "A.md", "## Backlog\n- [ ] a\n");
    write(dir.path(), "B.md", "## Backlog\n- [ ] b\n");
    let (code, body) = local(&h, json!({"files": ["A.md", "  "], "file": " B.md "})).await;
    assert_eq!(code, StatusCode::CREATED);
    assert_eq!(body["source"]["config"]["files"], json!(["A.md", "B.md"]));
    assert_eq!(body["per_file"][1]["file"], "B.md");
}

async fn error(h: &Harness, body: Value, code: StatusCode, detail: &str) {
    let (got, res) = local(h, body.clone()).await;
    assert_eq!((got, res), (code, json!({"detail": detail})), "{body}");
}

#[tokio::test]
async fn refuses_bad_requests_with_the_contract_texts() {
    let (h, dir) = board_with_dir().await;
    write(dir.path(), "PLAN.md", PLAN);
    write(dir.path(), "docs/Claude.MD", "x");
    write(dir.path(), "AGENTS.md", "x");
    let bad = StatusCode::BAD_REQUEST;
    error(&h, json!({}), bad, "specify at least one file in `files`").await;
    error(
        &h,
        json!({"files": []}),
        bad,
        "specify at least one file in `files`",
    )
    .await;
    error(
        &h,
        json!({"files": ["", "  "]}),
        bad,
        "specify at least one file in `files`",
    )
    .await;
    error(
        &h,
        json!({"files": ["PLAN.md", "docs/Claude.MD"]}),
        bad,
        "docs/Claude.MD holds agent instructions, not a plan — pick a plan/backlog file",
    )
    .await;
    error(
        &h,
        json!({"file": "AGENTS.md"}),
        bad,
        "AGENTS.md holds agent instructions, not a plan — pick a plan/backlog file",
    )
    .await;
    error(
        &h,
        json!({"files": ["../outside.md"]}),
        bad,
        "file must be inside project directory: ../outside.md",
    )
    .await;
    error(
        &h,
        json!({"files": ["docs/../../x.md"]}),
        bad,
        "file must be inside project directory: docs/../../x.md",
    )
    .await;
    error(
        &h,
        json!({"files": ["missing.md"]}),
        bad,
        "plan file does not exist: missing.md",
    )
    .await;
    error(
        &h,
        json!({"files": ["docs"]}),
        bad,
        "plan file does not exist: docs",
    )
    .await;
    // Nothing was imported or registered by the refused requests.
    assert!(titles(&h).await.is_empty());
    let (code, _) = h.get("/api/projects/default/source").await;
    assert_eq!(code, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_file_that_resolves_outside_through_a_link_is_refused() {
    let (h, dir) = board_with_dir().await;
    let outside = tempfile::tempdir().unwrap();
    write(outside.path(), "secret.md", "## Backlog\n- [ ] leak\n");
    std::os::unix::fs::symlink(outside.path().join("secret.md"), dir.path().join("link.md"))
        .unwrap();
    error(
        &h,
        json!({"files": ["link.md"]}),
        StatusCode::BAD_REQUEST,
        "file must be inside project directory: link.md",
    )
    .await;
}

#[tokio::test]
async fn unknown_project_no_path_and_wrong_types() {
    let h = Harness::new();
    let (code, body) = h
        .post(
            "/api/projects/ghost/source/plan-local",
            json!({"files": ["a.md"]}),
        )
        .await;
    assert_eq!(code, StatusCode::NOT_FOUND);
    assert_eq!(body, json!({"detail": "project ghost not found"}));
    let (code, body) = local(&h, json!({"files": ["a.md"]})).await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        json!({"detail": "project has no path — set a directory via PATCH /api/projects/{id}"})
    );
    let (code, body) = local(&h, json!({"files": "a.md"})).await;
    assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(body["detail"].is_array());
    // Extra fields are not rejected.
    let (code, _) = local(&h, json!({"files": ["a.md"], "extra": 1})).await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
}
