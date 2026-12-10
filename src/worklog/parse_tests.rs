use serde_json::json;

use super::*;

fn line(v: serde_json::Value) -> String {
    v.to_string()
}

fn one(raw: &str) -> Vec<Entry> {
    parse_line(raw, "abcd1234")
}

#[test]
fn a_typed_prompt_is_a_user_text_entry_with_the_stored_time_format() {
    let raw = line(json!({
        "type": "user", "timestamp": "2026-12-09T17:02:27.593Z", "sessionId": "abcd1234-full",
        "message": {"role": "user", "content": "Fix the thing"}
    }));
    assert_eq!(
        one(&raw),
        vec![Entry {
            at: "2026-12-09T17:02:27+00:00".into(),
            session: "abcd1234".into(),
            role: Role::User,
            kind: Kind::Text,
            tool: None,
            text: "Fix the thing".into(),
        }]
    );
}

#[test]
fn assistant_blocks_become_text_and_tool_use_entries_and_thinking_is_skipped() {
    let raw = line(json!({
        "type": "assistant", "timestamp": "2026-12-09T17:02:33Z",
        "message": {"role": "assistant", "content": [
            {"type": "thinking", "thinking": "secret"},
            {"type": "text", "text": "Running the tests."},
            {"type": "tool_use", "id": "t1", "name": "Bash",
             "input": {"command": "cargo test", "description": "Run tests"}}
        ]}
    }));
    let got = one(&raw);
    assert_eq!(got.len(), 2);
    assert_eq!((got[0].role, got[0].kind), (Role::Assistant, Kind::Text));
    assert_eq!(got[0].text, "Running the tests.");
    assert_eq!(
        (got[1].kind, got[1].tool.as_deref()),
        (Kind::ToolUse, Some("Bash"))
    );
    assert_eq!(got[1].text, "cargo test");
}

#[test]
fn a_tool_input_shows_its_most_telling_field_else_compact_json() {
    let cases = [
        (
            json!({"file_path": "/work/repo/src/a.rs", "content": "x"}),
            "/work/repo/src/a.rs",
        ),
        (json!({"pattern": "fn main", "path": "src"}), "fn main"),
        (
            json!({"url": "https://example.test"}),
            "https://example.test",
        ),
        (
            json!({"description": "Explore", "prompt": "Find things"}),
            "Explore",
        ),
        (json!({"a": 1}), "{\"a\":1}"),
    ];
    for (input, want) in cases {
        assert_eq!(tool_summary(&input), want, "{input}");
    }
}

#[test]
fn tool_results_take_a_string_or_text_blocks() {
    let raw = line(json!({
        "type": "user", "timestamp": "2026-12-09T17:02:49Z",
        "message": {"role": "user", "content": [
            {"type": "tool_result", "tool_use_id": "t1", "content": "ok: 3 passed"},
            {"type": "tool_result", "tool_use_id": "t2",
             "content": [{"type": "text", "text": "line one"}, {"type": "image"}, {"type": "text", "text": "line two"}]}
        ]}
    }));
    let got = one(&raw);
    assert_eq!(got.len(), 2);
    assert!(
        got.iter()
            .all(|e| e.kind == Kind::ToolResult && e.role == Role::User)
    );
    assert_eq!(got[0].text, "ok: 3 passed");
    assert_eq!(got[1].text, "line one\nline two");
}

#[test]
fn meta_sidechain_untimed_and_other_lines_give_nothing() {
    let skipped = [
        json!({"type": "user", "isMeta": true, "timestamp": "2026-12-09T17:00:00Z",
               "message": {"content": "<local-command-caveat>"}}),
        json!({"type": "assistant", "isSidechain": true, "timestamp": "2026-12-09T17:00:00Z",
               "message": {"content": [{"type": "text", "text": "sub"}]}}),
        json!({"type": "user", "message": {"content": "no time"}}),
        json!({"type": "attachment", "timestamp": "2026-12-09T17:00:00Z"}),
        json!({"type": "api-request", "timestamp": "2026-12-09T17:00:00Z"}),
        json!({"type": "assistant", "timestamp": "2026-12-09T17:00:00Z",
               "message": {"content": [{"type": "text", "text": "   "}]}}),
    ];
    for v in skipped {
        assert!(one(&line(v.clone())).is_empty(), "{v}");
    }
    assert!(one("not json").is_empty());
    assert!(one("").is_empty());
}

#[test]
fn long_texts_are_cut_with_a_marker_on_a_char_boundary() {
    let long = "é".repeat(TEXT_MAX + 10);
    let cut = cut_text(&long, TEXT_MAX);
    assert!(cut.starts_with(&"é".repeat(TEXT_MAX)));
    assert!(cut.ends_with("… [10 more chars]"), "{cut}");
    assert_eq!(cut_text("short", TEXT_MAX), "short");
}

#[test]
fn tool_results_are_cut_shorter_than_texts() {
    let raw = line(json!({
        "type": "user", "timestamp": "2026-12-09T17:02:49Z",
        "message": {"content": [{"type": "tool_result", "content": "x".repeat(RESULT_MAX + 1)}]}
    }));
    let got = one(&raw);
    assert!(got[0].text.ends_with("… [1 more chars]"));
}

#[test]
fn may_hold_a_message_prefilters_cheaply() {
    assert!(may_hold_message(r#"{"type":"user","message":{}}"#));
    assert!(may_hold_message(r#"{"x":1,"type": "assistant"}"#));
    assert!(!may_hold_message(
        r#"{"type":"api-request-blob","message":{"role":"user"}}"#
    ));
}

#[test]
fn entries_serialize_with_lowercase_role_and_snake_case_kind() {
    let e = Entry {
        at: "2026-12-09T17:02:49+00:00".into(),
        session: "abcd1234".into(),
        role: Role::Assistant,
        kind: Kind::ToolUse,
        tool: Some("Bash".into()),
        text: "ls".into(),
    };
    assert_eq!(
        serde_json::to_value(&e).unwrap(),
        json!({"at": "2026-12-09T17:02:49+00:00", "session": "abcd1234", "role": "assistant",
               "kind": "tool_use", "tool": "Bash", "text": "ls"})
    );
}
