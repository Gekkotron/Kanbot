//! The read tools, one at a time, through the in-process client.

use serde_json::json;

use super::testutil::Fixture;

#[tokio::test]
async fn columns_and_projects() {
    let f = Fixture::new().await;
    f.card("a", "proj", "backlog");
    let r = f.call("kanban_projects", json!({})).await;
    let ids: Vec<&str> = r["data"]["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&"proj") && ids.contains(&"other") && ids.contains(&"default"));
    let proj = r["data"]["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "proj")
        .unwrap();
    assert_eq!(proj["total_tasks"], 1);
    assert_eq!(proj["task_counts"]["backlog"], 1);
    assert_eq!(
        (&proj["auto_refill"], &proj["refill_min"]),
        (&json!(false), &json!(5))
    );
    let on = crate::store::projects::ProjectPatch {
        auto_refill: Some(true),
        refill_min: Some(12),
        ..Default::default()
    };
    f.store
        .write(|tx| crate::store::projects::update(tx, "proj", &on).map(|_| ()))
        .unwrap();
    let r = f.call("kanban_projects", json!({})).await;
    let proj = r["data"]["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "proj")
        .unwrap();
    assert_eq!(
        (&proj["auto_refill"], &proj["refill_min"]),
        (&json!(true), &json!(12))
    );
}

#[tokio::test]
async fn board_summarises_columns_and_slices_per_column() {
    let f = Fixture::with(|s| s.project_id = Some("proj".into())).await;
    for i in 0..3 {
        f.card(&format!("c{i}"), "proj", "in_progress");
    }
    f.card("other card", "other", "in_progress");
    let r = f.call("kanban_board", json!({"per_column": 2})).await;
    let d = &r["data"];
    assert_eq!(d["project"]["id"], "proj");
    assert_eq!(d["project"].as_object().unwrap().len(), 5);
    assert_eq!(d["total"], 3);
    let col = &d["by_status"]["in_progress"];
    assert_eq!(col["count"], 3);
    assert_eq!(col["first_5"].as_array().unwrap().len(), 2);
    assert_eq!(col["first_5"][0]["url"], "http://board.test/t/T-001");
    assert_eq!(
        d["by_status"].as_object().unwrap().len(),
        1,
        "empty columns are left out"
    );
    let neg = f.call("kanban_board", json!({"per_column": -4})).await;
    assert_eq!(
        neg["data"]["by_status"]["in_progress"]["first_5"],
        json!([])
    );
}

#[tokio::test]
async fn board_errors() {
    let f = Fixture::new().await;
    let r = f.call("kanban_board", json!({})).await;
    assert_eq!(
        r["error"],
        "project_id is required (or set KANBAN_PROJECT_ID)"
    );
    let r = f.call("kanban_board", json!({"project_id": "nope"})).await;
    assert_eq!(r["error"], "project nope not found");
}

#[tokio::test]
async fn list_filters_scopes_and_normalises_the_status() {
    let f = Fixture::with(|s| s.project_id = Some("proj".into())).await;
    let a = f.card("mine", "proj", "in_progress");
    f.card("theirs", "other", "in_progress");
    f.card("old", "proj", "backlog");
    f.call("kanban_assign", json!({"task_id": a, "assignee": "claude"}))
        .await;
    let titles = |r: &serde_json::Value| -> Vec<String> {
        r["data"]["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["title"].as_str().unwrap().to_string())
            .collect()
    };
    let scoped = f.call("kanban_list", json!({})).await;
    assert_eq!(titles(&scoped).len(), 2);
    let all = f.call("kanban_list", json!({"project_id": "*"})).await;
    assert_eq!(all["data"]["count"], 3);
    let status = f
        .call("kanban_list", json!({"status": "In Progress"}))
        .await;
    assert_eq!(titles(&status), vec!["mine"]);
    let who = f.call("kanban_list", json!({"assignee": "claude"})).await;
    assert_eq!(titles(&who), vec!["mine"]);
    let bad = f.call("kanban_list", json!({"status": "later"})).await;
    assert!(
        bad["error"]
            .as_str()
            .unwrap()
            .starts_with("unknown status: 'later'"),
        "{bad}"
    );
}

#[tokio::test]
async fn list_hides_archived_cards_unless_asked() {
    let f = Fixture::new().await;
    let id = f.card("gone", "default", "backlog");
    f.store
        .write(|tx| crate::store::task_ops::archive(tx, &id, true, "u", None))
        .unwrap();
    assert_eq!(f.call("kanban_list", json!({})).await["data"]["count"], 0);
    let r = f
        .call("kanban_list", json!({"include_archived": true}))
        .await;
    assert_eq!(r["data"]["count"], 1);
    assert_eq!(r["data"]["tasks"][0]["archived"], true);
}

#[tokio::test]
async fn search_matches_case_insensitively_and_rejects_short_queries() {
    let f = Fixture::new().await;
    f.card("Fix Login", "default", "backlog");
    f.card("unrelated", "default", "backlog");
    let r = f.call("kanban_search", json!({"query": " LOGIN "})).await;
    assert_eq!(r["data"]["count"], 1);
    assert_eq!(r["data"]["query"], " LOGIN ");
    let short = f.call("kanban_search", json!({"query": " a "})).await;
    assert_eq!(short["error"], "query must be at least 2 characters");
}

#[tokio::test]
async fn my_active_defaults_to_the_actor_and_the_three_working_statuses() {
    let f = Fixture::new().await;
    for (title, status) in [
        ("w", "in_progress"),
        ("t", "testing"),
        ("b", "backlog"),
        ("d", "uat"),
    ] {
        let id = f.card(title, "default", status);
        f.call(
            "kanban_assign",
            json!({"task_id": id, "assignee": "claude"}),
        )
        .await;
    }
    let r = f.call("kanban_my_active", json!({})).await;
    assert_eq!(r["data"]["assignee"], "claude");
    assert_eq!(r["data"]["count"], 2);
    let other = f
        .call("kanban_my_active", json!({"assignee": "agent:x"}))
        .await;
    assert_eq!(other["data"]["count"], 0);
    assert_eq!(other["data"]["assignee"], "agent:x");
}

#[tokio::test]
async fn get_returns_the_full_card_with_the_newest_history() {
    let f = Fixture::new().await;
    let id = f.card("x", "default", "backlog");
    for i in 0..4 {
        f.call(
            "kanban_comment",
            json!({"task_id": id, "text": format!("n{i}")}),
        )
        .await;
    }
    let r = f
        .call("kanban_get", json!({"task_id": id, "history_limit": 2}))
        .await;
    let d = &r["data"];
    assert_eq!(d["id"], id);
    assert_eq!(d["history_total"], 5);
    assert_eq!(d["history"].as_array().unwrap().len(), 2);
    assert_eq!(d["history"][1]["comment"], "n3");
    assert!(d["links"].is_array() && d["attachments"].is_array() && d["blockers"].is_array());
    let none = f
        .call("kanban_get", json!({"task_id": id, "history_limit": -3}))
        .await;
    assert_eq!(none["data"]["history"], json!([]));
    let default = f.call("kanban_get", json!({"task_id": id})).await;
    assert_eq!(default["data"]["history"].as_array().unwrap().len(), 5);
}

#[tokio::test]
async fn history_pages_go_back_in_time() {
    let f = Fixture::new().await;
    let id = f.card("x", "default", "backlog");
    for i in 0..4 {
        f.call(
            "kanban_comment",
            json!({"task_id": id, "text": format!("n{i}")}),
        )
        .await;
    }
    let first = f
        .call("kanban_history", json!({"task_id": id, "limit": 2}))
        .await;
    let d = &first["data"];
    assert_eq!(d["total"], 5);
    assert_eq!(d["items"][1]["comment"], "n3");
    let before = d["next_before_id"].as_i64().unwrap();
    assert_eq!(before, d["items"][0]["id"].as_i64().unwrap());
    let next = f
        .call(
            "kanban_history",
            json!({"task_id": id, "limit": 2, "before_id": before}),
        )
        .await;
    assert_eq!(next["data"]["items"][1]["comment"], "n1");
    let rest = f
        .call("kanban_history", json!({"task_id": id, "limit": 50}))
        .await;
    assert_eq!(rest["data"]["next_before_id"], json!(null));
    let missing = f.call("kanban_history", json!({"task_id": "T-404"})).await;
    assert_eq!(missing["error"], "task T-404 not found");
}
