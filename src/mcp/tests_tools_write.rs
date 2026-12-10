//! The write tools, one at a time, through the in-process client.

use serde_json::json;

use super::testutil::Fixture;

#[tokio::test]
async fn pull_claims_an_approved_card_and_returns_it() {
    let f = Fixture::new().await;
    let id = f.card("work", "default", "approved");
    let r = f
        .call(
            "kanban_pull",
            json!({"task_id": id, "assignee": "agent:dev"}),
        )
        .await;
    assert_eq!(r["data"]["status"], "analyst");
    assert_eq!(r["data"]["assignee"], "agent:dev");
    assert_eq!(
        r["data"]["history"].as_array().unwrap().last().unwrap()["comment"],
        "pulled"
    );
    let again = f.call("kanban_pull", json!({"task_id": id})).await;
    assert_eq!(
        again["error"],
        format!("task {id} already assigned to agent:dev")
    );
    let other = f.card("o", "default", "backlog");
    let r = f.call("kanban_pull", json!({"task_id": other})).await;
    assert_eq!(
        r["error"],
        format!("task {other} is in 'backlog', not 'approved'")
    );
    assert_eq!(
        f.call("kanban_pull", json!({"task_id": "T-404"})).await["error"],
        "task T-404 not found"
    );
}

#[tokio::test]
async fn pull_defaults_to_the_actor() {
    let f = Fixture::new().await;
    let id = f.card("work", "default", "approved");
    let r = f.call("kanban_pull", json!({"task_id": id})).await;
    assert_eq!(r["data"]["assignee"], "claude");
}

#[tokio::test]
async fn move_is_compact_normalised_and_attributed() {
    let f = Fixture::new().await;
    let id = f.card("x", "default", "backlog");
    let r = f.call("kanban_move", json!({"task_id": id, "to_status": "In Progress", "comment": "go", "actor": "agent:dev"})).await;
    let d = &r["data"];
    assert_eq!(d["status"], "in_progress");
    assert!(d.get("history").is_none());
    assert_eq!(d["url"], format!("http://board.test/t/{id}"));
    let last = f.history(&id).pop().unwrap();
    assert_eq!(
        last,
        json!({"actor": "agent:dev", "action": "move", "comment": "go"})
    );
    let bad = f
        .call("kanban_move", json!({"task_id": id, "to_status": "later"}))
        .await;
    assert!(
        bad["error"]
            .as_str()
            .unwrap()
            .starts_with("unknown status: 'later'")
    );
    let missing = f
        .call(
            "kanban_move",
            json!({"task_id": "T-404", "to_status": "testing"}),
        )
        .await;
    assert_eq!(missing["error"], "task T-404 not found");
}

#[tokio::test]
async fn done_is_for_humans_by_default_and_the_list_is_configurable() {
    let f = Fixture::new().await;
    let id = f.card("x", "default", "testing");
    let r = f
        .call("kanban_move", json!({"task_id": id, "to_status": "closed"}))
        .await;
    assert!(
        r["error"]
            .as_str()
            .unwrap()
            .starts_with("'done' is reserved for a human (KANBAN_MCP_HUMAN_ONLY=done). "),
        "{r}"
    );
    let made = f
        .call("kanban_create", json!({"title": "y", "status": "done"}))
        .await;
    assert_eq!(made["ok"], false);
    assert_eq!(
        f.call("kanban_list", json!({"status": "done"})).await["data"]["count"],
        0
    );
    // Not applied to the other tools.
    assert_eq!(
        f.call("kanban_update", json!({"task_id": id, "title": "z"}))
            .await["ok"],
        true
    );

    let open = Fixture::with(|s| s.human_only = Some("".into())).await;
    let id = open.card("x", "default", "testing");
    assert_eq!(
        open.call("kanban_move", json!({"task_id": id, "to_status": "done"}))
            .await["data"]["status"],
        "done"
    );

    let both = Fixture::with(|s| s.human_only = Some("uat, done".into())).await;
    let id = both.card("x", "default", "testing");
    let r = both
        .call("kanban_move", json!({"task_id": id, "to_status": "uat"}))
        .await;
    assert!(
        r["error"]
            .as_str()
            .unwrap()
            .contains("KANBAN_MCP_HUMAN_ONLY=done,uat)"),
        "{r}"
    );
}

#[tokio::test]
async fn move_conflict_and_expected_from() {
    let f = Fixture::new().await;
    let id = f.card("x", "default", "backlog");
    let r = f
        .call(
            "kanban_move",
            json!({"task_id": id, "to_status": "testing", "expected_from": "in_progress"}),
        )
        .await;
    assert_eq!(
        r["error"],
        format!(
            "task {id} is in 'backlog', not 'in_progress' — someone else moved it; re-read the card before acting"
        )
    );
    let ok = f
        .call(
            "kanban_move",
            json!({"task_id": id, "to_status": "testing", "expected_from": "Backlog"}),
        )
        .await;
    assert_eq!(ok["data"]["status"], "testing");
}

#[tokio::test]
async fn assign_sets_and_clears() {
    let f = Fixture::new().await;
    let id = f.card("x", "default", "backlog");
    let r = f
        .call(
            "kanban_assign",
            json!({"task_id": id, "assignee": "agent:reviewer"}),
        )
        .await;
    assert_eq!(r["data"]["assignee"], "agent:reviewer");
    let r = f
        .call("kanban_assign", json!({"task_id": id, "assignee": null}))
        .await;
    assert_eq!(r["data"]["assignee"], json!(null));
    let r = f
        .call(
            "kanban_assign",
            json!({"task_id": "T-404", "assignee": "x"}),
        )
        .await;
    assert_eq!(r["error"], "task T-404 not found");
}

#[tokio::test]
async fn comment_lands_in_history_with_the_right_actor() {
    let f = Fixture::with(|s| s.actor = "agent:env".into()).await;
    let id = f.card("x", "default", "backlog");
    let r = f
        .call("kanban_comment", json!({"task_id": id, "text": "plan"}))
        .await;
    assert_eq!(r["data"], json!({"task_id": id, "comment_added": true}));
    f.call(
        "kanban_comment",
        json!({"task_id": id, "text": "named", "actor": " me "}),
    )
    .await;
    let h = f.history(&id);
    assert_eq!(
        h[1],
        json!({"actor": "agent:env", "action": "comment", "comment": "plan"})
    );
    assert_eq!(h[2]["actor"], "me");
    let r = f
        .call("kanban_comment", json!({"task_id": id, "text": "  "}))
        .await;
    assert_eq!(r["error"], "comment text must not be empty");
}

#[tokio::test]
async fn create_uses_the_scope_defaults_and_validates() {
    let f = Fixture::with(|s| s.project_id = Some("proj".into())).await;
    let r = f
        .call(
            "kanban_create",
            json!({"title": "mine", "description": "d", "priority": "high", "size": "S"}),
        )
        .await;
    let d = &r["data"];
    assert_eq!(
        (
            d["project_id"].as_str(),
            d["status"].as_str(),
            d["priority"].as_str()
        ),
        (Some("proj"), Some("backlog"), Some("high"))
    );
    assert_eq!(d["size"], "S");
    let explicit = f
        .call(
            "kanban_create",
            json!({"title": "o", "project_id": "other", "external_blocker": "waiting"}),
        )
        .await;
    assert_eq!(explicit["data"]["project_id"], "other");
    assert_eq!(explicit["data"]["external_blocker"], "waiting");
    let unknown = f
        .call("kanban_create", json!({"title": "x", "project_id": "typo"}))
        .await;
    assert!(
        unknown["error"]
            .as_str()
            .unwrap()
            .starts_with("unknown project: typo"),
        "{unknown}"
    );
    let empty = f.call("kanban_create", json!({"title": " "})).await;
    assert_eq!(empty["error"], "title must not be empty");
    let id = d["id"].as_str().unwrap();
    assert_eq!(f.history(id)[0]["actor"], "claude");
}

#[tokio::test]
async fn create_falls_back_to_the_default_project() {
    let f = Fixture::new().await;
    let r = f.call("kanban_create", json!({"title": "x"})).await;
    assert_eq!(r["data"]["project_id"], "default");
}

#[tokio::test]
async fn link_adds_once_and_rejects_unknown_types() {
    let f = Fixture::new().await;
    let id = f.card("x", "default", "backlog");
    let r = f
        .call(
            "kanban_link",
            json!({"task_id": id, "link_type": "pr", "value": "https://example.test/pull/1"}),
        )
        .await;
    assert_eq!(
        r["data"],
        json!({"task_id": id, "link": {"type": "pr", "value": "https://example.test/pull/1"}, "added": true})
    );
    let again = f
        .call(
            "kanban_link",
            json!({"task_id": id, "link_type": "pr", "value": "https://example.test/pull/1"}),
        )
        .await;
    assert_eq!(again["data"]["added"], false);
    let bad = f
        .call(
            "kanban_link",
            json!({"task_id": id, "link_type": "gist", "value": "v"}),
        )
        .await;
    assert_eq!(
        bad["error"],
        "unknown link_type: gist; valid: ['memory', 'file', 'pr', 'url', 'plan']"
    );
    let card = f.call("kanban_get", json!({"task_id": id})).await;
    assert_eq!(card["data"]["links"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn blockers_replace_and_refuse_cycles() {
    let f = Fixture::new().await;
    let a = f.card("a", "default", "backlog");
    let b = f.card("b", "default", "backlog");
    let r = f
        .call("kanban_blockers", json!({"task_id": a, "blocker_ids": [b]}))
        .await;
    assert_eq!(r["data"], json!({"task_id": a, "blockers": [b]}));
    let cycle = f
        .call("kanban_blockers", json!({"task_id": b, "blocker_ids": [a]}))
        .await;
    assert!(
        cycle["error"]
            .as_str()
            .unwrap()
            .starts_with("blockers would create a cycle: "),
        "{cycle}"
    );
    let unknown = f
        .call(
            "kanban_blockers",
            json!({"task_id": a, "blocker_ids": ["T-404"]}),
        )
        .await;
    assert_eq!(unknown["error"], "unknown blocker task(s): T-404");
    let cleared = f
        .call("kanban_blockers", json!({"task_id": a, "blocker_ids": []}))
        .await;
    assert_eq!(cleared["data"]["blockers"], json!([]));
}

#[tokio::test]
async fn update_changes_only_the_given_fields() {
    let f = Fixture::new().await;
    let id = f.card("old", "default", "backlog");
    let r = f.call("kanban_update", json!({"task_id": id, "title": "new", "priority": "critical", "external_blocker": "vendor"})).await;
    assert_eq!(
        (
            r["data"]["title"].as_str(),
            r["data"]["priority"].as_str(),
            r["data"]["external_blocker"].as_str()
        ),
        (Some("new"), Some("critical"), Some("vendor"))
    );
    let cleared = f
        .call(
            "kanban_update",
            json!({"task_id": id, "external_blocker": ""}),
        )
        .await;
    assert_eq!(cleared["data"]["external_blocker"], json!(null));
    let bad = f
        .call(
            "kanban_update",
            json!({"task_id": id, "priority": "urgent!"}),
        )
        .await;
    assert_eq!(bad["ok"], false);
    let missing = f
        .call("kanban_update", json!({"task_id": "T-404", "title": "x"}))
        .await;
    assert_eq!(missing["error"], "task T-404 not found");
}

#[tokio::test]
async fn a_card_created_unsized_is_sized_by_update() {
    let f = Fixture::new().await;
    let r = f
        .call("kanban_create", json!({"title": "unsized", "size": ""}))
        .await;
    assert_eq!(r["data"]["size"], "");
    let id = r["data"]["id"].as_str().unwrap().to_string();
    let sized = f
        .call("kanban_update", json!({"task_id": id, "size": "xl"}))
        .await;
    assert_eq!(sized["data"]["size"], "XL");
}
