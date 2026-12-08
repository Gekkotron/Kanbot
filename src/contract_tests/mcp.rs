//! MCP tools: the recorded session is replayed in order on the fixture board.

use std::collections::BTreeSet;

use serde_json::{Value, json};

use super::{assert_matches, contract_dir, localize, read_json, seed};
use crate::mcp::testutil::Fixture;

/// The envelope of a call: the Python board puts strict-argument errors in `isError`,
/// Kanbot in `{ok:false,error}`; the recorded tools never hit that case.
async fn envelope(fx: &Fixture, tool: &str, args: Value) -> Value {
    let result = fx.raw(tool, args).await;
    let text = result.content[0].as_text().expect("text").text.clone();
    let response = serde_json::from_str(&text).unwrap_or(Value::String(text));
    json!({
        "tool": tool,
        "is_error": result.is_error.unwrap_or(false),
        "response": response,
    })
}

#[tokio::test]
async fn tool_calls_match_the_python_board() {
    let spec = read_json(&contract_dir().join("mcp_calls.json"));
    let fx = Fixture::with(|s| {
        s.actor = "claude".into();
        s.base_url = "http://board.test".into();
    })
    .await;
    fx.store
        .write(|tx| {
            tx.execute("DELETE FROM projects WHERE id IN ('proj', 'other')", [])?;
            Ok(())
        })
        .expect("drop the helper projects");
    seed(&fx.store);

    let mut used = BTreeSet::new();
    let mut failures = Vec::new();
    for (i, call) in spec["calls"].as_array().expect("calls").iter().enumerate() {
        let name = call["name"].as_str().expect("call name");
        let file = format!("mcp/{i:02}-{name}.json");
        let mut recorded = read_json(&contract_dir().join("fixtures").join(&file));
        assert_eq!(
            recorded["tool"], call["tool"],
            "{file}: the recording is out of date"
        );
        recorded.as_object_mut().expect("object").remove("args");
        let actual = envelope(
            &fx,
            call["tool"].as_str().expect("tool"),
            call["args"].clone(),
        )
        .await;
        let actual = localize(&actual, fx._dir.path());
        assert_matches(&file, &recorded, &actual, &mut used, &mut failures);
    }
    assert!(
        failures.is_empty(),
        "Kanbot differs from the recorded Python board:\n{}",
        failures.join("\n")
    );
}

#[tokio::test]
async fn tools_list_names_and_arguments_match_the_python_board() {
    let recorded = read_json(&contract_dir().join("fixtures/mcp/tools-list.json"));
    let fx = Fixture::new().await;
    let listed = fx.tools().list_all_tools().await.expect("tools/list");
    let mut actual: Vec<(String, BTreeSet<String>)> = listed
        .iter()
        .map(|t| {
            let props = t.input_schema.get("properties").and_then(Value::as_object);
            let keys = props
                .map(|p| p.keys().cloned().collect())
                .unwrap_or_default();
            (t.name.to_string(), keys)
        })
        .collect();
    actual.sort();
    let mut expected: Vec<(String, BTreeSet<String>)> = recorded
        .as_array()
        .expect("array")
        .iter()
        .map(|t| {
            let props = t["inputSchema"]["properties"].as_object();
            let keys = props
                .map(|p| p.keys().cloned().collect())
                .unwrap_or_default();
            (t["name"].as_str().expect("name").to_string(), keys)
        })
        .collect();
    expected.sort();
    assert_eq!(actual, expected);
}
