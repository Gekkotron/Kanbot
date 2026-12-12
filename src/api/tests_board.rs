//! Board, agents, snapshot, kick, pages and the routes owned by later phases.

use axum::http::StatusCode;
use serde_json::json;

use super::testutil::{Harness, keys};
use crate::store::workers::{self, NewWorker};

#[tokio::test]
async fn board_shape_columns_and_cards() {
    let h = Harness::new();
    let a = h.card("first", "approved");
    h.card("second", "approved");
    let (code, body) = h.get("/api/board?project=default").await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(
        keys(&body),
        ["columns", "tasks", "project", "archived_count"]
    );
    assert_eq!(body["columns"].as_array().unwrap().len(), 9);
    assert_eq!(
        body["columns"][3],
        json!({"id": "in_progress", "title": "In progress", "owner": "agent"})
    );
    assert_eq!(keys(&body["tasks"]).len(), 9);
    let cards = body["tasks"]["approved"].as_array().unwrap();
    assert_eq!(cards.len(), 2);
    assert_eq!(
        keys(&cards[0]),
        [
            "id",
            "title",
            "status",
            "priority",
            "size",
            "assignee",
            "external_blocker",
            "blockers",
            "created_at",
            "moved_at",
            "archived_at",
            "project_id",
            "running",
            "queued",
            "agent",
            "worker",
            "attachments"
        ]
    );
    assert_eq!(cards[0]["id"], a.as_str());
    assert_eq!(cards[0]["attachments"], 0);
    assert_eq!(cards[0]["agent"], json!(null));
    assert_eq!(body["project"]["id"], "default");
    assert_eq!(body["archived_count"], 0);
}

#[tokio::test]
async fn board_defaults_to_the_default_project_and_accepts_the_alias() {
    let h = Harness::new();
    h.card("x", "backlog");
    let (_, plain) = h.get("/api/board").await;
    let (_, alias) = h.get("/api/board?project_id=default").await;
    assert_eq!(plain["tasks"]["backlog"].as_array().unwrap().len(), 1);
    assert_eq!(plain["tasks"], alias["tasks"]);
    let (code, body) = h.get("/api/board?project=nope").await;
    assert_eq!(
        (code, body),
        (
            StatusCode::NOT_FOUND,
            json!({"detail": "project nope not found"})
        )
    );
}

#[tokio::test]
async fn board_hides_archived_cards_and_counts_them() {
    let h = Harness::new();
    let a = h.card("gone", "done");
    h.card("kept", "done");
    h.post(&format!("/api/tasks/{a}/archive"), json!({})).await;
    let (_, body) = h.get("/api/board").await;
    assert_eq!(body["tasks"]["done"].as_array().unwrap().len(), 1);
    assert_eq!(body["archived_count"], 1);
    let (_, all) = h.get("/api/board?include_archived=true").await;
    assert_eq!(all["tasks"]["done"].as_array().unwrap().len(), 2);
    assert_eq!(all["archived_count"], 0);
    let (code, _) = h.get("/api/board?include_archived=maybe").await;
    assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn board_cards_carry_agent_worker_and_review_jobs() {
    let h = Harness::new();
    let a = h.card("busy", "analyst");
    h.req(
        "PUT",
        &format!("/api/tasks/{a}/agent-status"),
        Some(json!({"state": "working"})),
    )
    .await;
    h.state
        .store
        .write(|tx| {
            let mut w = NewWorker::claim(&a, "default", "2026-12-08T10:00:00+00:00");
            w.worktree = Some("/some/place/wt-9".into());
            w.branch = Some("feat/a".into());
            workers::insert(tx, &w)?;
            tx.execute("INSERT INTO command_jobs (rule_key, task_id, state, rule_name, ctx, queued_at) VALUES ('builtin:review', ?1, 'queued', 'review', '{}', '2026-12-08T10:00:00+00:00')", [&a])?;
            Ok(())
        })
        .unwrap();
    let (_, body) = h.get("/api/board").await;
    let card = &body["tasks"]["analyst"][0];
    assert_eq!(card["agent"]["state"], "working");
    assert_eq!(
        card["worker"],
        json!({"started": "2026-12-08T10:00:00+00:00", "branch": "feat/a", "worktree": "wt-9", "provider": "claude"})
    );
    assert_eq!(card["queued"], json!([{"rule": "review", "position": 1}]));
}

#[tokio::test]
async fn agents_list_the_worker_provider() {
    let h = Harness::new();
    let a = h.card("old", "in_progress");
    let b = h.card("new", "in_progress");
    h.state
        .store
        .write(|tx| {
            workers::insert(
                tx,
                &NewWorker::claim(&a, "default", "2026-12-08T09:00:00+00:00"),
            )?;
            let id = workers::insert(
                tx,
                &NewWorker::claim(&b, "default", "2026-12-08T10:00:00+00:00"),
            )?;
            tx.execute("UPDATE workers SET provider='codex' WHERE id=?1", [id])?;
            Ok(())
        })
        .unwrap();
    let (_, body) = h.get("/api/agents").await;
    let by: Vec<_> = body["workers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| (w["task_id"].clone(), w["provider"].clone()))
        .collect();
    assert_eq!(
        by,
        [(json!(a), json!("claude")), (json!(b), json!("codex"))]
    );
}

#[tokio::test]
async fn agents_lists_workers_jobs_and_counts() {
    let h = Harness::new();
    let a = h.card("asks", "in_progress");
    let b = h.card("works", "in_progress");
    h.req(
        "PUT",
        &format!("/api/tasks/{a}/agent-status"),
        Some(json!({"state": "question", "detail": "which?"})),
    )
    .await;
    h.state
        .store
        .write(|tx| {
            for (id, at) in [
                (&b, "2026-12-08T09:00:00+00:00"),
                (&a, "2026-12-08T10:00:00+00:00"),
            ] {
                workers::insert(tx, &NewWorker::claim(id, "default", at))?;
            }
            Ok(())
        })
        .unwrap();
    let (code, body) = h.get("/api/agents").await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(keys(&body), ["workers", "jobs", "counts", "hold", "usage"]);
    let ids: Vec<_> = body["workers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["task_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [a.as_str(), b.as_str()], "needs-me first");
    assert_eq!(
        keys(&body["workers"][0]),
        [
            "project_id",
            "project_name",
            "task_id",
            "title",
            "label",
            "branch",
            "worktree",
            "started",
            "agent",
            "stale",
            "provider"
        ]
    );
    assert_eq!(body["workers"][0]["stale"], false);
    assert_eq!(
        body["counts"],
        json!({"workers": 2, "workers_by_project": {"default": 2}, "jobs_running": 0, "jobs_queued": 0, "needs_me": 1})
    );
    assert_eq!(body["jobs"], json!([]));
}

#[tokio::test]
async fn snapshot_writes_a_file() {
    let h = Harness::new();
    h.card("x", "backlog");
    let (code, body) = h.req("POST", "/api/snapshot", None).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(body["ok"], true);
    let path = body["path"].as_str().unwrap();
    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(saved["tasks"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn kick_wakes_the_tail() {
    let h = Harness::new();
    let (code, body) = h.req("POST", "/api/_kick", None).await;
    assert_eq!((code, body), (StatusCode::OK, json!({"ok": true})));
    tokio::time::timeout(std::time::Duration::from_secs(1), h.state.kick.notified())
        .await
        .expect("kick leaves a permit");
}

#[tokio::test]
async fn openapi_lists_the_routes() {
    let h = Harness::new();
    let (code, doc) = h.get("/openapi.json").await;
    assert_eq!(code, StatusCode::OK);
    assert!(doc["openapi"].as_str().unwrap().starts_with("3."));
    assert_eq!(doc["info"]["title"], "Kanban");
    let paths = doc["paths"].as_object().unwrap();
    for p in [
        "/api/board",
        "/api/tasks/{id}/move",
        "/api/projects",
        "/api/settings",
        "/api/_kick",
    ] {
        assert!(paths.contains_key(p), "{p}");
    }
}

#[tokio::test]
async fn blocked_cards_say_why_they_are_blocked() {
    let h = Harness::new();
    let id = h.card("stuck", "testing");
    let created_blocked = h.card("born blocked", "blocked");
    let (code, _) = h
        .req_with(
            "POST",
            &format!("/api/tasks/{id}/move"),
            &[("x-kanban-actor", "agent:review")],
            Some(json!({"to_status": "blocked", "comment": "review: claude timed out"})),
        )
        .await;
    assert_eq!(code, StatusCode::OK);
    let (_, body) = h.get("/api/board?project=default").await;
    let cards = body["tasks"]["blocked"].as_array().unwrap();
    let card = |id: &str| cards.iter().find(|c| c["id"] == id).unwrap().clone();
    let why = &card(&id)["blocked_reason"];
    assert_eq!(keys(why), ["comment", "actor", "ts"]);
    assert_eq!(why["comment"], "review: claude timed out");
    assert_eq!(why["actor"], "agent:review");
    assert_eq!(card(&created_blocked)["blocked_reason"], json!(null));
    // Only blocked cards carry the field.
    let (_, body) = h.get("/api/board?project=default").await;
    assert!(body["tasks"]["testing"].as_array().unwrap().is_empty());
    h.card("other", "backlog");
    let (_, body) = h.get("/api/board?project=default").await;
    assert!(body["tasks"]["backlog"][0].get("blocked_reason").is_none());
}

#[tokio::test]
async fn board_cards_with_a_pr_link_carry_its_url() {
    let h = Harness::new();
    let a = h.card("linked", "testing");
    h.card("plain", "testing");
    let url = "https://github.com/o/r/pull/7";
    let (code, _) = h
        .post(
            &format!("/api/tasks/{a}/links"),
            json!({"type": "url", "value": "https://example.com/spec"}),
        )
        .await;
    assert_eq!(code, StatusCode::CREATED);
    h.post(
        &format!("/api/tasks/{a}/links"),
        json!({"type": "pr", "value": url}),
    )
    .await;
    let (_, body) = h.get("/api/board?project=default").await;
    let cards = body["tasks"]["testing"].as_array().unwrap();
    let linked = cards.iter().find(|c| c["id"] == a.as_str()).unwrap();
    assert_eq!(linked["pr_url"], url);
    let plain = cards.iter().find(|c| c["id"] != a.as_str()).unwrap();
    assert!(plain.get("pr_url").is_none(), "no key without a PR link");
}
