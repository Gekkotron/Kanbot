use serde_json::{Map, Value, json};

use super::*;

fn obj(v: Value) -> Option<Map<String, Value>> {
    v.as_object().cloned()
}

fn err(tool: &str, args: Value) -> String {
    validate(find(tool).unwrap(), obj(args)).unwrap_err()
}

#[test]
fn there_are_sixteen_strict_tools() {
    let defs = definitions();
    assert_eq!(defs.len(), 16);
    for d in defs {
        assert_eq!(
            d.input_schema["additionalProperties"],
            json!(false),
            "{}",
            d.name
        );
        assert!(d.name.starts_with("kanban_"));
        assert!(!d.description.is_empty());
    }
}

#[test]
fn every_hint_names_the_intended_parameter() {
    let cases = [
        (
            "kanban_create",
            json!({"title": "x", "project": "p"}),
            "'project' (did you mean 'project_id'?)",
        ),
        (
            "kanban_create",
            json!({"title": "x", "column": "done"}),
            "'column' (did you mean 'status'?)",
        ),
        (
            "kanban_move",
            json!({"task_id": "T", "to_status": "x", "column": "done"}),
            "'column' (did you mean 'to_status'?)",
        ),
        (
            "kanban_move",
            json!({"task_id": "T", "status": "done"}),
            "'status' (did you mean 'to_status'?)",
        ),
        (
            "kanban_create",
            json!({"title": "x", "body": "b"}),
            "'body' (did you mean 'description'?)",
        ),
        (
            "kanban_comment",
            json!({"task_id": "T", "body": "b"}),
            "'body' (did you mean 'text'?)",
        ),
        (
            "kanban_comment",
            json!({"task_id": "T", "content": "b"}),
            "'content' (did you mean 'text'?)",
        ),
        (
            "kanban_create",
            json!({"title": "x", "content": "b"}),
            "'content' (did you mean 'description'?)",
        ),
        (
            "kanban_comment",
            json!({"task_id": "T", "message": "b"}),
            "'message' (did you mean 'text'?)",
        ),
        (
            "kanban_comment",
            json!({"task_id": "T", "text": "t", "comment": "b"}),
            "'comment' (did you mean 'text'?)",
        ),
        (
            "kanban_get",
            json!({"id": "T"}),
            "'id' (did you mean 'task_id'?)",
        ),
        (
            "kanban_get",
            json!({"task": "T"}),
            "'task' (did you mean 'task_id'?)",
        ),
        (
            "kanban_link",
            json!({"task_id": "T", "type": "pr", "value": "v"}),
            "'type' (did you mean 'link_type'?)",
        ),
        (
            "kanban_blockers",
            json!({"task_id": "T", "blockers": []}),
            "'blockers' (did you mean 'blocker_ids'?)",
        ),
        (
            "kanban_get",
            json!({"task_id": "T", "limit": 3}),
            "'limit' (did you mean 'history_limit'?)",
        ),
    ];
    for (tool, args, expected) in cases {
        let msg = err(tool, args);
        assert!(msg.contains(expected), "{tool}: {msg}");
    }
}

#[test]
fn the_message_lists_what_the_tool_accepts_sorted() {
    assert_eq!(
        err("kanban_get", json!({"id": "T-1"})),
        "unknown argument 'id' (did you mean 'task_id'?); kanban_get accepts: history_limit, task_id"
    );
    assert_eq!(
        err("kanban_columns", json!({"x": 1})),
        "unknown argument 'x'; kanban_columns accepts: "
    );
}

#[test]
fn several_unknown_names_are_joined() {
    let msg = err(
        "kanban_create",
        json!({"title": "x", "project": "p", "body": "b"}),
    );
    assert!(msg.starts_with(
        "unknown argument 'project' (did you mean 'project_id'?), 'body' (did you mean 'description'?); kanban_create accepts: "
    ), "{msg}");
}

#[test]
fn a_hint_to_a_parameter_the_tool_lacks_falls_back_to_the_closest_name() {
    // `message` hints text/comment; kanban_move has `comment`.
    assert!(
        err(
            "kanban_move",
            json!({"task_id": "T", "to_status": "x", "message": "m"})
        )
        .contains("'message' (did you mean 'comment'?)")
    );
    // `body` hints description/text; kanban_move has neither and nothing is close.
    assert_eq!(
        err(
            "kanban_move",
            json!({"task_id": "T", "to_status": "x", "body": "m"})
        )
        .split(';')
        .next()
        .unwrap(),
        "unknown argument 'body'"
    );
}

#[test]
fn close_names_are_matched_by_similarity() {
    let allowed = ["acceptance", "description", "title"];
    assert_eq!(suggestion("titel", &allowed), Some("title"));
    assert_eq!(suggestion("descriptoin", &allowed), Some("description"));
    assert_eq!(suggestion("acceptence", &allowed), Some("acceptance"));
    assert_eq!(suggestion("zzz", &allowed), None);
    assert_eq!(suggestion("", &allowed), None);
}

#[test]
fn defaults_are_filled_in_and_values_read_back() {
    let a = validate(find("kanban_create").unwrap(), obj(json!({"title": "t"}))).unwrap();
    assert_eq!(a.str("title"), "t");
    assert_eq!(a.str("status"), "backlog");
    assert_eq!(a.str("size"), "M");
    assert_eq!(a.str("description"), "");
    assert_eq!(a.opt_str("actor"), None);
    let a = validate(find("kanban_board").unwrap(), None).unwrap();
    assert_eq!(a.int("per_column"), 5);
    let a = validate(find("kanban_list").unwrap(), None).unwrap();
    assert!(!a.bool("include_archived"));
    let a = validate(
        find("kanban_history").unwrap(),
        obj(json!({"task_id": "T", "before_id": 9})),
    )
    .unwrap();
    assert_eq!((a.int("limit"), a.opt_int("before_id")), (50, Some(9)));
}

#[test]
fn missing_required_and_wrong_types_are_refused() {
    assert_eq!(
        err("kanban_get", json!({})),
        "missing required argument 'task_id'"
    );
    assert_eq!(
        err("kanban_assign", json!({"task_id": "T"})),
        "missing required argument 'assignee'"
    );
    assert_eq!(
        err("kanban_get", json!({"task_id": 5})),
        "argument 'task_id' must be a string"
    );
    assert_eq!(
        err("kanban_get", json!({"task_id": "T", "history_limit": "x"})),
        "argument 'history_limit' must be an integer"
    );
    assert_eq!(
        err(
            "kanban_move",
            json!({"task_id": "T", "to_status": "x", "comment": 3})
        ),
        "argument 'comment' must be a string or null"
    );
    assert_eq!(
        err(
            "kanban_blockers",
            json!({"task_id": "T", "blocker_ids": [1]})
        ),
        "argument 'blocker_ids' must be a list of strings"
    );
    assert_eq!(
        err("kanban_list", json!({"include_archived": "yes"})),
        "argument 'include_archived' must be a boolean"
    );
}

#[test]
fn null_is_fine_for_nullable_arguments() {
    let a = validate(
        find("kanban_assign").unwrap(),
        obj(json!({"task_id": "T", "assignee": null})),
    )
    .unwrap();
    assert_eq!(a.opt_str("assignee"), None);
    let a = validate(
        find("kanban_blockers").unwrap(),
        obj(json!({"task_id": "T", "blocker_ids": ["A", "B"]})),
    )
    .unwrap();
    assert_eq!(a.strings("blocker_ids"), vec!["A", "B"]);
}
