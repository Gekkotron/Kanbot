//! The server as a client sees it: tool list, envelope, errors, lazy database.

use std::sync::Arc;

use serde_json::json;

use super::testutil::{Fixture, settings};
use super::{Core, kick};

#[tokio::test]
async fn lists_the_sixteen_strict_tools_with_their_descriptions() {
    let f = Fixture::new().await;
    let tools = f.tools().list_all_tools().await.unwrap();
    assert_eq!(tools.len(), 16);
    let names: Vec<&str> = tools.iter().map(|t| t.name.as_ref()).collect();
    assert_eq!(names[0], "kanban_columns");
    assert!(names.contains(&"kanban_my_active") && names.contains(&"kanban_blockers"));
    for t in &tools {
        assert_eq!(
            t.input_schema["additionalProperties"],
            json!(false),
            "{}",
            t.name
        );
    }
    let get = tools.iter().find(|t| t.name == "kanban_get").unwrap();
    assert!(
        get.description
            .as_deref()
            .unwrap()
            .starts_with("Full task card: description")
    );
    assert_eq!(get.input_schema["required"], json!(["task_id"]));
}

#[tokio::test]
async fn the_reply_is_the_envelope_as_indented_text_and_structured_content() {
    let f = Fixture::new().await;
    let r = f.raw("kanban_columns", json!({})).await;
    let text = r.content[0].as_text().unwrap().text.clone();
    assert!(
        text.starts_with("{\n  \"ok\": true,\n  \"data\": {"),
        "{text}"
    );
    let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(r.structured_content, Some(parsed.clone()));
    assert_eq!(parsed["data"]["statuses"].as_array().unwrap().len(), 9);
    assert_eq!(parsed["data"]["columns"][0]["id"], "backlog");
}

#[tokio::test]
async fn a_failure_is_an_envelope_not_a_protocol_error() {
    let f = Fixture::new().await;
    let r = f.call("kanban_get", json!({"task_id": "T-404"})).await;
    assert_eq!(r, json!({"ok": false, "error": "task T-404 not found"}));
}

#[tokio::test]
async fn an_unknown_tool_is_a_protocol_error() {
    let f = Fixture::new().await;
    let mut params = rmcp::model::CallToolRequestParams::new("kanban_nope");
    params.arguments = None;
    let err = f.tools().call_tool(params).await.unwrap_err();
    assert!(
        err.to_string().contains("unknown tool: kanban_nope"),
        "{err}"
    );
}

#[tokio::test]
async fn strict_arguments_reach_the_client_with_the_hint() {
    let f = Fixture::new().await;
    let r = f
        .call(
            "kanban_create",
            json!({"title": "x", "project": "proj", "body": "b"}),
        )
        .await;
    assert_eq!(r["ok"], false);
    let msg = r["error"].as_str().unwrap();
    assert!(
        msg.contains("'project' (did you mean 'project_id'?)"),
        "{msg}"
    );
    assert!(
        msg.contains("'body' (did you mean 'description'?)"),
        "{msg}"
    );
    assert!(msg.contains("kanban_create accepts: "), "{msg}");
    let listed = f.call("kanban_list", json!({"project_id": "*"})).await;
    assert_eq!(listed["data"]["count"], 0);
}

#[test]
fn a_missing_database_is_reported_on_use_and_never_created() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("nope.db");
    let core = Core::lazy(&db, dir.path(), settings(), kick::none());
    let r = core.call("claude", "kanban_columns", None);
    assert_eq!(r["ok"], false);
    assert!(
        r["error"]
            .as_str()
            .unwrap()
            .starts_with("kanban database not found: "),
        "{r}"
    );
    assert!(!db.exists());
}

#[test]
fn a_lazy_database_that_appears_later_is_picked_up() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("later.db");
    let core = Core::lazy(&db, dir.path(), settings(), kick::none());
    assert_eq!(core.call("claude", "kanban_columns", None)["ok"], false);
    crate::store::Store::open(&db, crate::store::OpenMode::Create).unwrap();
    assert_eq!(core.call("claude", "kanban_columns", None)["ok"], true);
}

#[tokio::test]
async fn only_successful_writes_kick_the_board() {
    let f = Fixture::new().await;
    let kicks = || f.kicks.load(std::sync::atomic::Ordering::SeqCst);
    f.call("kanban_list", json!({})).await;
    f.call("kanban_create", json!({"title": "x", "project_id": "proj"}))
        .await;
    assert_eq!(kicks(), 1);
    f.call(
        "kanban_create",
        json!({"title": "  ", "project_id": "proj"}),
    )
    .await;
    f.call("kanban_get", json!({"task_id": "T-001"})).await;
    assert_eq!(kicks(), 1);
}

#[test]
fn the_core_is_usable_without_a_runtime() {
    let (_dir, store) = crate::store::testutil::temp_store();
    let core = Arc::new(Core::new(
        store,
        std::path::Path::new("/none"),
        settings(),
        kick::none(),
    ));
    assert_eq!(core.call("a", "kanban_columns", None)["ok"], true);
}
