//! A review whose verdict cannot be read: retried once, then blocked with the cause (T-675).

use crate::review::Mode;
use crate::review::testutil::*;

/// A reviewer's answer that is a tool call, not a verdict (T-373).
const TOOL_CALL: &str = r#"{"is_error":false,"result":"{\"path\":\"docs/A.md\"}","structured_output":{"path":"docs/A.md"}}"#;

#[test]
fn an_unreadable_verdict_is_asked_for_once_more() {
    let h = Harness::new();
    h.world().reviews = [TOOL_CALL, CLEAN].map(String::from).into();
    assert_eq!(h.run(Mode::Auto), 0);
    assert_eq!(h.called("--json-schema"), 2);
    assert_eq!(h.comments(), ["🔍 review round 1: clean"]);
    assert_eq!(h.moves()[0].0, "done");
}

#[test]
fn a_tool_call_twice_blocks_naming_the_cause() {
    let h = Harness::new();
    h.world().reviews = [TOOL_CALL.to_string()].into();
    assert_eq!(h.run(Mode::Auto), 0);
    assert_eq!(h.called("--json-schema"), 2);
    let moves = h.moves();
    assert_eq!(moves.len(), 1);
    assert_eq!(moves[0].0, "blocked");
    assert!(
        moves[0]
            .1
            .starts_with("review: could not read the review verdict: ")
    );
    assert!(
        moves[0]
            .1
            .contains("without a `findings` list (keys: path)")
    );
    assert!(!moves[0].1.contains("docs/A.md"), "{}", moves[0].1);
}

#[test]
fn a_failed_review_is_not_retried() {
    let h = Harness::new();
    h.world().reviews = [r#"{"is_error":true,"result":"oops"}"#.to_string()].into();
    assert_eq!(h.run(Mode::Auto), 0);
    assert_eq!(h.called("--json-schema"), 1);
}
