//! A card whose earlier reviews used up the run budget (docs/BEHAVIOR.md, A.2.1 and A.2.2):
//! a person's Review & merge click starts a fresh budget, an agent's call stays capped; a
//! move out of Blocked by a person or an interactive session (`claude`) resets it, one by a
//! worker, an agent or automation does not.

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::testutil::Harness;
use crate::ext::FakeCmd;
use crate::review::{REVIEW_KEY, REVIEW_MAX_RUNS};
use crate::store::{command_ops, tasks};

const PR: &str = "https://github.com/bot/r/pull/7";

fn spawned(fake: &FakeCmd) -> Vec<String> {
    fake.calls()
        .into_iter()
        .filter(|c| c.starts_with("/opt/kanbot"))
        .collect()
}

/// A Testing card with a PR whose review already ran `REVIEW_MAX_RUNS` times, as after a
/// green review that said "needs your merge".
async fn spent_card(h: &Harness) -> String {
    let id = h.card("a card", "testing");
    let (code, _) = h
        .post(
            &format!("/api/tasks/{id}/links"),
            json!({"type": "pr", "value": PR}),
        )
        .await;
    assert_eq!(code, StatusCode::CREATED);
    h.state
        .store
        .write(|tx| command_ops::bump_runs(tx, REVIEW_KEY, &id, REVIEW_MAX_RUNS))
        .unwrap();
    id
}

fn status(h: &Harness, id: &str) -> String {
    h.state
        .store
        .read(|c| tasks::get_required(c, &h.state.cfg.attachments_dir, id, Some(0)))
        .unwrap()
        .status
}

fn runs(h: &Harness, id: &str) -> i64 {
    h.state
        .store
        .read(|c| command_ops::runs(c, REVIEW_KEY, id))
        .unwrap()
}

#[tokio::test]
async fn a_persons_click_on_a_spent_card_starts_a_review_and_never_blocks() {
    let (h, fake) = Harness::new().with_review(|_| {});
    let id = spent_card(&h).await;
    let (code, body) = h.post(&format!("/api/tasks/{id}/review"), json!({})).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(body["result"], "Review started");
    assert_eq!(spawned(&fake), [format!("/opt/kanbot review {id} button")]);
    assert_eq!(status(&h, &id), "testing");
    assert_eq!(runs(&h, &id), 1);
}

#[tokio::test]
async fn a_persons_click_on_a_spent_card_queues_when_the_reviewers_are_busy() {
    let (h, fake) = Harness::new().with_review(|_| {});
    h.state
        .store
        .write(|tx| crate::store::settings::update_settings(tx, &[("max_reviewers", 1)]))
        .unwrap();
    let busy = spent_card(&h).await;
    let id = spent_card(&h).await;
    h.post(&format!("/api/tasks/{busy}/review"), json!({}))
        .await;
    let (code, body) = h.post(&format!("/api/tasks/{id}/review"), json!({})).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(body["queued"]["position"], 1);
    assert_eq!(spawned(&fake).len(), 1);
    assert_eq!(status(&h, &id), "testing");
    assert_eq!(runs(&h, &id), 0);
}

#[tokio::test]
async fn an_agents_call_on_a_spent_card_still_blocks_it() {
    let (h, fake) = Harness::new().with_review(|_| {});
    let id = spent_card(&h).await;
    let (code, body) = h
        .req_with(
            "POST",
            &format!("/api/tasks/{id}/review"),
            &[("x-kanban-actor", "claude:T-1")],
            Some(json!({})),
        )
        .await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(
        body["result"],
        "review: max_runs reached (3 runs), card blocked"
    );
    assert!(spawned(&fake).is_empty());
    assert_eq!(status(&h, &id), "blocked");
}

/// A blocked card whose review used up its runs, as after `max_runs` blocked it.
async fn spent_blocked_card(h: &Harness) -> String {
    let id = spent_card(h).await;
    let (code, _) = h
        .post(
            &format!("/api/tasks/{id}/move"),
            json!({"to_status": "blocked"}),
        )
        .await;
    assert_eq!(code, StatusCode::OK);
    id
}

/// Move `id` as `actor` and check the board took it.
async fn move_as(h: &Harness, id: &str, actor: &str, to: &str) {
    let (code, body) = h
        .req_with(
            "POST",
            &format!("/api/tasks/{id}/move"),
            &[("x-kanban-actor", actor)],
            Some(json!({"to_status": to})),
        )
        .await;
    assert_eq!(code, StatusCode::OK, "{actor}: {body}");
}

/// Unblock a spent card as `actor`, send it back to Testing and ask a worker's review
/// (which never resets the budget itself): the review's answer.
async fn unblock_then_review(actor: &str) -> (Value, Vec<String>, String) {
    let (h, fake) = Harness::new().with_review(|_| {});
    let id = spent_blocked_card(&h).await;
    move_as(&h, &id, actor, "in_progress").await;
    move_as(&h, &id, actor, "testing").await;
    let (code, body) = h
        .req_with(
            "POST",
            &format!("/api/tasks/{id}/review"),
            &[("x-kanban-actor", "claude:T-9")],
            Some(json!({})),
        )
        .await;
    assert_eq!(code, StatusCode::OK);
    (body["result"].clone(), spawned(&fake), status(&h, &id))
}

#[tokio::test]
async fn a_person_or_an_interactive_session_unblocking_a_spent_card_resets_its_budget() {
    for actor in ["user", "alice", "claude"] {
        let (result, spawned, status) = unblock_then_review(actor).await;
        assert_eq!(result, "Review started", "{actor}");
        assert_eq!(spawned.len(), 1, "{actor}");
        assert_eq!(status, "testing", "{actor}");
    }
}

#[tokio::test]
async fn a_worker_an_agent_or_automation_unblocking_a_spent_card_keeps_it_capped() {
    for actor in [
        "claude:T-215",
        "codex:T-3",
        "agent:review",
        "autopilot",
        "automation",
    ] {
        let (result, spawned, status) = unblock_then_review(actor).await;
        assert_eq!(
            result, "review: max_runs reached (3 runs), card blocked",
            "{actor}"
        );
        assert!(spawned.is_empty(), "{actor}");
        assert_eq!(status, "blocked", "{actor}");
    }
}
