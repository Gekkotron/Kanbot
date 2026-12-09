//! `POST /api/tasks/{id}/review` and the hooks that start reviews, with a fake `Cmd` behind
//! the review queue: no real `gh`, `git` or `claude` can run.

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::testutil::{Harness, keys};
use crate::ext::FakeCmd;
use crate::ext::cmd::CmdOutput;
use crate::live::Tail;
use crate::store::settings as store_settings;

const PR: &str = "https://github.com/bot/r/pull/7";

fn spawned(fake: &FakeCmd) -> Vec<String> {
    fake.calls()
        .into_iter()
        .filter(|c| c.starts_with("/opt/kanbot"))
        .collect()
}

async fn pr_card(h: &Harness, status: &str) -> String {
    let id = h.card("a card", status);
    let (code, _) = h
        .post(
            &format!("/api/tasks/{id}/links"),
            json!({"type": "pr", "value": PR}),
        )
        .await;
    assert_eq!(code, StatusCode::CREATED);
    id
}

fn set(h: &Harness, k: &str, v: i64) {
    h.state
        .store
        .write(|tx| store_settings::update_settings(tx, &[(k, v)]))
        .unwrap();
}

async fn auto_merge(h: &Harness, on: bool) -> (StatusCode, Value) {
    h.req(
        "PATCH",
        "/api/projects/default",
        Some(json!({"auto_merge": on})),
    )
    .await
}

fn green(h: &Harness, id: &str) {
    h.state
        .store
        .write(|tx| {
            let s = crate::store::agent_status::NewAgentStatus {
                state: "working".into(),
                ci: "success".into(),
                ..Default::default()
            };
            crate::store::agent_status::set(tx, id, &s, "worker").map(|_| ())
        })
        .unwrap();
}

#[tokio::test]
async fn unknown_card_is_404_and_a_board_without_a_queue_is_503() {
    let (h, fake) = Harness::new().with_review(|_| {});
    let (code, body) = h.post("/api/tasks/nope/review", json!({})).await;
    assert_eq!(code, StatusCode::NOT_FOUND);
    assert_eq!(body, json!({"detail": "task nope not found"}));
    assert!(spawned(&fake).is_empty());
    let bare = Harness::new();
    let (code, body) = bare.post("/api/tasks/T-001/review", json!({})).await;
    assert_eq!(code, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body, json!({"detail": "review queue not started"}));
}

#[tokio::test]
async fn every_refusal_is_a_409_with_its_reason() {
    let (h, fake) = Harness::new().with_review(|_| {});
    let post = |id: String| {
        let h = &h;
        async move { h.post(&format!("/api/tasks/{id}/review"), json!({})).await }
    };
    let approved = pr_card(&h, "approved").await;
    let (code, body) = post(approved).await;
    assert_eq!(code, StatusCode::CONFLICT);
    assert_eq!(
        body,
        json!({"detail": "card must be in testing (is approved)"})
    );

    let no_pr = h.card("no pr", "testing");
    let (code, body) = post(no_pr).await;
    assert_eq!(code, StatusCode::CONFLICT);
    assert_eq!(
        body,
        json!({"detail": "card has no PR (agent status or pr link)"})
    );

    let archived = pr_card(&h, "testing").await;
    h.post(&format!("/api/tasks/{archived}/archive"), json!({}))
        .await;
    let (code, body) = post(archived).await;
    assert_eq!(code, StatusCode::CONFLICT);
    assert_eq!(body, json!({"detail": "card is archived"}));

    let busy = pr_card(&h, "testing").await;
    assert_eq!(post(busy.clone()).await.0, StatusCode::OK);
    let (code, body) = post(busy).await;
    assert_eq!(code, StatusCode::CONFLICT);
    assert_eq!(
        body,
        json!({"detail": "a review is already queued or running for this card"})
    );
    assert_eq!(spawned(&fake).len(), 1);
}

#[tokio::test]
async fn without_a_github_user_the_review_refuses() {
    let (h, fake) = Harness::new().with_review(|c| c.gh_user = None);
    let id = pr_card(&h, "testing").await;
    let (code, body) = h.post(&format!("/api/tasks/{id}/review"), json!({})).await;
    assert_eq!(code, StatusCode::CONFLICT);
    assert_eq!(
        body,
        json!({"detail": "set KANBAN_GH_USER to the GitHub account the workers push as"})
    );
    assert!(spawned(&fake).is_empty());
}

#[tokio::test]
async fn a_review_starts_and_shows_on_the_board_and_in_agents() {
    let (h, fake) = Harness::new().with_review(|_| {});
    let id = pr_card(&h, "testing").await;
    let (code, body) = h.post(&format!("/api/tasks/{id}/review"), json!({})).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(keys(&body), ["ok", "result", "queued"]);
    assert_eq!(body["ok"], true);
    assert!(body["queued"].is_null());
    assert_eq!(spawned(&fake), [format!("/opt/kanbot review {id} button")]);
    let (_, board) = h.get("/api/board").await;
    assert_eq!(board["tasks"]["testing"][0]["running"], json!(["review"]));
    let (_, agents) = h.get("/api/agents").await;
    assert_eq!(agents["jobs"][0]["status"], "running");
    assert_eq!(agents["jobs"][0]["rule"], "review");
    assert_eq!(agents["counts"]["jobs_running"], 1);
}

#[tokio::test]
async fn a_busy_reviewer_queues_the_card_with_its_place_in_line() {
    let (h, fake) = Harness::new().with_review(|_| {});
    set(&h, "max_reviewers", 1);
    let a = pr_card(&h, "testing").await;
    let b = pr_card(&h, "testing").await;
    let c = pr_card(&h, "testing").await;
    h.post(&format!("/api/tasks/{a}/review"), json!({})).await;
    let (code, body) = h.post(&format!("/api/tasks/{b}/review"), json!({})).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(
        body["result"],
        "Review queued: waiting for a free reviewer slot (next in line)"
    );
    assert_eq!(body["queued"], json!({"rule": "review", "position": 1}));
    let (_, body) = h.post(&format!("/api/tasks/{c}/review"), json!({})).await;
    assert_eq!(
        body["result"],
        "Review queued: waiting for a free reviewer slot (1 ahead of it)"
    );
    assert_eq!(body["queued"], json!({"rule": "review", "position": 2}));
    assert_eq!(spawned(&fake).len(), 1);
    let (_, board) = h.get("/api/board").await;
    let queued: Vec<&Value> = board["tasks"]["testing"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| !t["queued"].as_array().unwrap().is_empty())
        .collect();
    assert_eq!(queued.len(), 2);
}

#[tokio::test]
async fn a_pr_link_on_a_green_testing_card_starts_an_auto_review() {
    let (h, fake) = Harness::new().with_review(|_| {});
    assert_eq!(auto_merge(&h, true).await.0, StatusCode::OK);
    let id = h.card("green", "testing");
    green(&h, &id);
    h.post(
        &format!("/api/tasks/{id}/links"),
        json!({"type": "pr", "value": PR}),
    )
    .await;
    assert_eq!(spawned(&fake), [format!("/opt/kanbot review {id} auto")]);
}

#[tokio::test]
async fn a_pr_link_without_a_green_status_reads_github_in_the_background() {
    let (h, fake) = Harness::new().with_review(|_| {});
    auto_merge(&h, true).await;
    fake.on("gh auth token -u bot", CmdOutput::ok("tok\n"));
    fake.on(
        "gh pr checks",
        CmdOutput::ok(r#"[{"name":"ci","state":"SUCCESS","bucket":"pass"}]"#),
    );
    let id = pr_card(&h, "testing").await;
    let until = Instant::now() + Duration::from_secs(5);
    while spawned(&fake).is_empty() && Instant::now() < until {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(spawned(&fake), [format!("/opt/kanbot review {id} auto")]);
}

#[tokio::test]
async fn turning_auto_merge_on_reviews_every_green_testing_card() {
    let (h, fake) = Harness::new().with_review(|_| {});
    set(&h, "max_reviewers", 1);
    let a = pr_card(&h, "testing").await;
    let b = pr_card(&h, "testing").await;
    let idle = pr_card(&h, "testing").await;
    green(&h, &a);
    green(&h, &b);
    assert!(spawned(&fake).is_empty());
    auto_merge(&h, true).await;
    // One reviewer: the first card runs, the second waits; the card without a green status
    // is not reviewed.
    assert_eq!(spawned(&fake), [format!("/opt/kanbot review {a} auto")]);
    let (_, agents) = h.get("/api/agents").await;
    assert_eq!(agents["counts"]["jobs_queued"], 1);
    assert_eq!(agents["jobs"][1]["task_id"], b);
    assert_ne!(agents["jobs"][1]["task_id"], idle);
    // Already on: patching it again changes nothing.
    auto_merge(&h, true).await;
    assert_eq!(spawned(&fake).len(), 1);
}

#[tokio::test]
async fn an_agent_status_write_can_start_the_review() {
    let (h, fake) = Harness::new().with_review(|_| {});
    auto_merge(&h, true).await;
    let id = pr_card(&h, "testing").await;
    let (code, _) = h
        .req(
            "PUT",
            &format!("/api/tasks/{id}/agent-status"),
            Some(json!({"state": "working", "ci": "success"})),
        )
        .await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(spawned(&fake), [format!("/opt/kanbot review {id} auto")]);
}

#[tokio::test]
async fn raising_max_reviewers_starts_the_waiting_reviews() {
    let (h, fake) = Harness::new().with_review(|_| {});
    set(&h, "max_reviewers", 1);
    let a = pr_card(&h, "testing").await;
    let b = pr_card(&h, "testing").await;
    h.post(&format!("/api/tasks/{a}/review"), json!({})).await;
    h.post(&format!("/api/tasks/{b}/review"), json!({})).await;
    assert_eq!(spawned(&fake).len(), 1);
    let (code, _) = h
        .req("PATCH", "/api/settings", Some(json!({"max_reviewers": 2})))
        .await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(spawned(&fake).len(), 2);
}

#[tokio::test]
async fn the_history_tail_starts_the_review_of_a_card_entering_testing() {
    let (h, fake) = Harness::new().with_review(|_| {});
    auto_merge(&h, true).await;
    let id = h.card("on its way", "in_progress");
    h.post(
        &format!("/api/tasks/{id}/links"),
        json!({"type": "pr", "value": PR}),
    )
    .await;
    green(&h, &id);
    let mut tail = Tail::new(
        &h.state.store,
        h.state.hub.clone(),
        Arc::clone(&h.state.hooks),
        vec![],
    )
    .unwrap();
    h.post(
        &format!("/api/tasks/{id}/move"),
        json!({"to_status": "testing"}),
    )
    .await;
    assert_eq!(tail.poll(true).unwrap(), 1);
    assert_eq!(spawned(&fake), [format!("/opt/kanbot review {id} auto")]);
}

#[tokio::test]
async fn a_quiet_actor_move_does_not_start_one() {
    let (h, fake) = Harness::new().with_review(|_| {});
    auto_merge(&h, true).await;
    let id = h.card("imported", "in_progress");
    h.post(
        &format!("/api/tasks/{id}/links"),
        json!({"type": "pr", "value": PR}),
    )
    .await;
    green(&h, &id);
    let mut tail = Tail::new(
        &h.state.store,
        h.state.hub.clone(),
        Arc::clone(&h.state.hooks),
        vec!["plan-import".into()],
    )
    .unwrap();
    h.req_with(
        "POST",
        &format!("/api/tasks/{id}/move"),
        &[("x-kanban-actor", "plan-import")],
        Some(json!({"to_status": "testing"})),
    )
    .await;
    tail.poll(true).unwrap();
    assert!(spawned(&fake).is_empty());
}

#[tokio::test]
async fn recheck_blocked_moves_merged_cards_and_reports_every_card() {
    let (h, fake) = Harness::new().with_review(|_| {});
    let merged = pr_card(&h, "testing").await;
    let (code, _) = h
        .post(
            &format!("/api/tasks/{merged}/move"),
            json!({"to_status": "blocked", "comment": "review: merge refused: conflict"}),
        )
        .await;
    assert_eq!(code, StatusCode::OK);
    let stuck = h.card("no PR", "blocked");
    fake.on("gh auth token --user bot", CmdOutput::ok("tok\n"));
    fake.on("gh pr view", CmdOutput::ok(r#"{"state":"MERGED"}"#));
    let (code, body) = h
        .req_with(
            "POST",
            "/api/projects/default/recheck-blocked",
            &[("x-kanban-actor", "tester")],
            None,
        )
        .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(keys(&body), ["checked", "items"]);
    assert_eq!(body["checked"], 2);
    let item = |id: &str| {
        body["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["id"] == id)
            .unwrap()
            .clone()
    };
    assert_eq!(
        keys(&item(&merged)),
        ["id", "title", "action", "reason", "note"]
    );
    assert_eq!(item(&merged)["action"], "done");
    assert_eq!(item(&merged)["reason"], "review: merge refused: conflict");
    assert_eq!(item(&stuck)["action"], "left");
    let (_, card) = h.get(&format!("/api/tasks/{merged}?history_limit=1")).await;
    assert_eq!(card["status"], "done");
    assert_eq!(card["history"][0]["actor"], "tester");
}

#[tokio::test]
async fn recheck_blocked_needs_a_known_project_and_a_review_queue() {
    let (h, _) = Harness::new().with_review(|_| {});
    let (code, body) = h
        .post("/api/projects/nope/recheck-blocked", json!({}))
        .await;
    assert_eq!(code, StatusCode::NOT_FOUND, "{body}");
    let bare = Harness::new();
    let (code, body) = bare
        .post("/api/projects/default/recheck-blocked", json!({}))
        .await;
    assert_eq!(code, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body, json!({"detail": "review queue not started"}));
}
