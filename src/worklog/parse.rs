//! One line of a Claude Code session transcript (`<session>.jsonl`) into log entries
//! (docs/BEHAVIOR.md, A.3.4). Pure: no I/O.
//!
//! Only `user` and `assistant` lines with a `timestamp` count. Their content is a string or
//! a list of blocks: `text`, `tool_use` and `tool_result` become entries; `thinking`,
//! images and anything else are skipped, as are `isMeta` and `isSidechain` lines.

use serde::Serialize;
use serde_json::Value;

use crate::domain::time::normalize_iso;

/// Longest prompt or reply kept, in chars.
pub const TEXT_MAX: usize = 4000;
/// Longest tool output kept, in chars.
pub const RESULT_MAX: usize = 1000;
/// Longest tool input summary kept, in chars.
pub const TOOL_MAX: usize = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Text,
    ToolUse,
    ToolResult,
}

/// One timestamped line of a worker's log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Entry {
    /// Stored time format, 1 s resolution.
    pub at: String,
    /// Short session id: the first 8 chars of the transcript's file name.
    pub session: String,
    pub role: Role,
    pub kind: Kind,
    /// The tool's name, for `tool_use` only.
    pub tool: Option<String>,
    pub text: String,
}

/// A cheap check before parsing: transcripts also hold large request lines that are never
/// log entries.
pub fn may_hold_message(raw: &str) -> bool {
    ["\"type\":\"user\"", "\"type\":\"assistant\""]
        .iter()
        .chain(["\"type\": \"user\"", "\"type\": \"assistant\""].iter())
        .any(|p| raw.contains(p))
}

/// The entries of one transcript line; none for any line that is not a timed message.
pub fn parse_line(raw: &str, session: &str) -> Vec<Entry> {
    let Ok(v) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let role = match v.get("type").and_then(Value::as_str) {
        Some("user") => Role::User,
        Some("assistant") => Role::Assistant,
        _ => return Vec::new(),
    };
    let flag = |k: &str| v.get(k).and_then(Value::as_bool).unwrap_or(false);
    if flag("isMeta") || flag("isSidechain") {
        return Vec::new();
    }
    let Some(at) = v
        .get("timestamp")
        .and_then(Value::as_str)
        .and_then(normalize_iso)
    else {
        return Vec::new();
    };
    let entry = |kind, tool: Option<String>, text: String| Entry {
        at: at.clone(),
        session: session.to_string(),
        role,
        kind,
        tool,
        text,
    };
    let mut out = Vec::new();
    match v.pointer("/message/content") {
        Some(Value::String(s)) => out.push(entry(Kind::Text, None, cut_text(s, TEXT_MAX))),
        Some(Value::Array(blocks)) => {
            for b in blocks {
                match b.get("type").and_then(Value::as_str) {
                    Some("text") => {
                        let s = b.get("text").and_then(Value::as_str).unwrap_or("");
                        out.push(entry(Kind::Text, None, cut_text(s, TEXT_MAX)));
                    }
                    Some("tool_use") => {
                        let name = b.get("name").and_then(Value::as_str).map(String::from);
                        let input = b.get("input").cloned().unwrap_or(Value::Null);
                        let text = cut_text(&tool_summary(&input), TOOL_MAX);
                        out.push(entry(Kind::ToolUse, name, text));
                    }
                    Some("tool_result") => {
                        let text = result_text(b.get("content"));
                        out.push(entry(Kind::ToolResult, None, cut_text(&text, RESULT_MAX)));
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
    out.retain(|e| e.kind == Kind::ToolUse || !e.text.trim().is_empty());
    out
}

/// The field of a tool's input that says what it does, else the input as compact JSON.
pub fn tool_summary(input: &Value) -> String {
    const TELLING: [&str; 8] = [
        "command",
        "file_path",
        "notebook_path",
        "pattern",
        "url",
        "query",
        "description",
        "prompt",
    ];
    TELLING
        .iter()
        .find_map(|k| input.get(*k).and_then(Value::as_str))
        .map(String::from)
        .unwrap_or_else(|| match input {
            Value::Null => String::new(),
            v => v.to_string(),
        })
}

/// A tool result's text: a string, or its text blocks one per line.
fn result_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(blocks)) => blocks
            .iter()
            .filter_map(|b| b.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// `s` cut to `max` chars, with a marker saying how many were left out.
pub fn cut_text(s: &str, max: usize) -> String {
    let total = s.chars().count();
    if total <= max {
        return s.to_string();
    }
    let kept: String = s.chars().take(max).collect();
    format!("{kept}… [{} more chars]", total - max)
}

#[cfg(test)]
#[path = "parse_tests.rs"]
mod tests;
