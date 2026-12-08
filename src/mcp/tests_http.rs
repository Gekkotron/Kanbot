//! `/mcp` over HTTP, through the real router.

use axum::http::StatusCode;
use http_body_util::BodyExt;
use serde_json::{Value, json};

use crate::api::testutil::Harness;

const HEADERS: [(&str, &str); 3] = [
    ("host", "localhost:7777"),
    ("content-type", "application/json"),
    ("accept", "application/json, text/event-stream"),
];

async fn rpc(h: &Harness, extra: &[(&str, &str)], body: Value) -> (StatusCode, Value) {
    let mut headers = HEADERS.to_vec();
    headers.extend_from_slice(extra);
    let res = h
        .send("POST", "/mcp", &headers, body.to_string().into_bytes())
        .await;
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let text = String::from_utf8_lossy(&bytes).into_owned();
    // Plain JSON, or an event stream whose data line carries the answer.
    let json_text = text
        .lines()
        .find_map(|l| {
            l.strip_prefix("data:")
                .filter(|d| d.trim_start().starts_with('{'))
        })
        .unwrap_or(&text);
    (
        status,
        serde_json::from_str(json_text.trim()).unwrap_or(Value::String(text)),
    )
}

fn call(name: &str, args: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": name, "arguments": args}})
}

fn envelope(reply: &Value) -> Value {
    let text = reply["result"]["content"][0]["text"]
        .as_str()
        .expect("text content");
    serde_json::from_str(text).unwrap()
}

#[tokio::test]
async fn initialize_names_the_server_and_offers_tools() {
    let h = Harness::new();
    let init = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": "2025-06-18", "capabilities": {},
        "clientInfo": {"name": "test", "version": "0"}}});
    let (status, reply) = rpc(&h, &[], init).await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    assert_eq!(reply["result"]["serverInfo"]["name"], "agent-kanban");
    assert!(reply["result"]["capabilities"]["tools"].is_object());
}

#[tokio::test]
async fn tools_list_has_the_sixteen_tools() {
    let h = Harness::new();
    let (status, reply) = rpc(
        &h,
        &[],
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{reply}");
    let tools = reply["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 16);
    assert!(
        tools
            .iter()
            .all(|t| t["inputSchema"]["additionalProperties"] == json!(false))
    );
}

#[tokio::test]
async fn calls_are_attributed_to_the_header_or_the_http_agent() {
    let h = Harness::new();
    let (_, made) = rpc(&h, &[], call("kanban_create", json!({"title": "via http"}))).await;
    let env = envelope(&made);
    assert_eq!(env["ok"], true, "{made}");
    let id = env["data"]["id"].as_str().unwrap().to_string();
    let (_, named) = rpc(
        &h,
        &[("x-kanban-actor", "agent:claude-desktop")],
        call("kanban_comment", json!({"task_id": id, "text": "hello"})),
    )
    .await;
    assert_eq!(envelope(&named)["ok"], true, "{named}");
    let (_, got) = rpc(&h, &[], call("kanban_get", json!({"task_id": id}))).await;
    let history = &envelope(&got)["data"]["history"];
    assert_eq!(history[0]["actor"], "agent:mcp-http");
    assert_eq!(history[1]["actor"], "agent:claude-desktop");
}

#[tokio::test]
async fn the_human_only_rule_holds_and_a_bad_actor_header_is_refused() {
    let h = Harness::new();
    let (_, made) = rpc(
        &h,
        &[],
        call("kanban_create", json!({"title": "x", "status": "testing"})),
    )
    .await;
    let id = envelope(&made)["data"]["id"].as_str().unwrap().to_string();
    let (_, moved) = rpc(
        &h,
        &[],
        call("kanban_move", json!({"task_id": id, "to_status": "done"})),
    )
    .await;
    let env = envelope(&moved);
    assert_eq!(env["ok"], false);
    assert!(
        env["error"]
            .as_str()
            .unwrap()
            .contains("reserved for a human")
    );
    let (_, bad) = rpc(
        &h,
        &[("x-kanban-actor", "bad/name")],
        call("kanban_columns", json!({})),
    )
    .await;
    assert!(
        envelope(&bad)["error"]
            .as_str()
            .unwrap()
            .starts_with("X-Kanban-Actor: ")
    );
}

#[tokio::test]
async fn an_mcp_write_wakes_the_history_tail() {
    let h = Harness::new();
    let waiting = h.state.kick.clone();
    let woke = tokio::spawn(async move { waiting.notified().await });
    rpc(&h, &[], call("kanban_create", json!({"title": "x"}))).await;
    tokio::time::timeout(std::time::Duration::from_secs(5), woke)
        .await
        .unwrap()
        .unwrap();
}
