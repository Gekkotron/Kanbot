//! `POST /api/tasks/{id}/review` with its optional body (docs/BEHAVIOR.md, A.2.10): Review
//! only, Fix now and Force, with a fake `Cmd` behind the review queue.

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::testutil::{Harness, parse};
use crate::ext::FakeCmd;
use crate::ext::cmd::CmdOutput;
use crate::review::manual::WORKER_ALIVE;
use crate::review::pending_brief_path;
use crate::store::history;
use crate::store::workers::{self, NewWorker};

const PR: &str = "https://github.com/bot/r/pull/7";
const AGENT: (&str, &str) = ("x-kanban-actor", "claude:T-9");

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

async fn review(h: &Harness, id: &str, body: Value) -> (StatusCode, Value) {
    h.post(&format!("/api/tasks/{id}/review"), body).await
}

async fn review_as_agent(h: &Harness, id: &str, body: Value) -> (StatusCode, Value) {
    h.req_with(
        "POST",
        &format!("/api/tasks/{id}/review"),
        &[AGENT],
        Some(body),
    )
    .await
}

fn reviewers(h: &Harness, n: i64) {
    h.state
        .store
        .write(|tx| crate::store::settings::update_settings(tx, &[("max_reviewers", n)]))
        .unwrap();
}

fn comments(h: &Harness, id: &str) -> Vec<(String, String)> {
    h.state
        .store
        .read(|c| history::for_task(c, id, None))
        .unwrap()
        .into_iter()
        .filter(|r| r.action == "comment")
        .map(|r| (r.actor, r.comment.unwrap_or_default()))
        .collect()
}

/// Contract (A.2.1): no body at all, as the board and agent-kanban clients send it, is
/// Review & merge exactly as before: same answer, same job, same refusals.
#[tokio::test]
async fn contract_a_post_with_no_body_is_review_and_merge_as_before() {
    let (h, fake) = Harness::new().with_review(|_| {});
    reviewers(&h, 5);
    let id = pr_card(&h, "testing").await;
    let res = h
        .send("POST", &format!("/api/tasks/{id}/review"), &[], Vec::new())
        .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        parse(res).await,
        json!({"ok": true, "result": "Review started", "queued": null})
    );
    assert_eq!(spawned(&fake), [format!("/opt/kanbot review {id} button")]);
    let res = h
        .send("POST", &format!("/api/tasks/{id}/review"), &[], Vec::new())
        .await;
    assert_eq!(res.status(), StatusCode::CONFLICT);
    assert_eq!(
        parse(res).await,
        json!({"detail": "a review is already queued or running for this card"})
    );
    let blocked = pr_card(&h, "blocked").await;
    let res = h
        .send(
            "POST",
            &format!("/api/tasks/{blocked}/review"),
            &[],
            Vec::new(),
        )
        .await;
    assert_eq!(res.status(), StatusCode::CONFLICT);
    assert_eq!(
        parse(res).await,
        json!({"detail": "card must be in testing (is blocked)"})
    );
    // `{"mode":"merge"}` without force is the same request.
    let other = pr_card(&h, "testing").await;
    let (code, body) = review(&h, &other, json!({"mode": "merge", "force": false})).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(body["result"], "Review started");
    assert_eq!(
        spawned(&fake)[1],
        format!("/opt/kanbot review {other} button")
    );
}

#[tokio::test]
async fn review_only_starts_the_review_mode_and_leaves_the_card_in_testing() {
    let (h, fake) = Harness::new().with_review(|_| {});
    let id = pr_card(&h, "testing").await;
    let (code, body) = review(&h, &id, json!({"mode": "review"})).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(
        body,
        json!({"ok": true, "result": "Review only started", "queued": null})
    );
    assert_eq!(spawned(&fake), [format!("/opt/kanbot review {id} review")]);
    let (_, card) = h.get(&format!("/api/tasks/{id}")).await;
    assert_eq!(card["status"], "testing");
}

#[tokio::test]
async fn an_agent_may_ask_for_a_review_only_but_not_force_or_fix() {
    let (h, fake) = Harness::new().with_review(|_| {});
    let id = pr_card(&h, "testing").await;
    for body in [
        json!({"mode": "review", "force": true}),
        json!({"mode": "fix", "brief": "x"}),
        json!({"mode": "merge", "force": true}),
    ] {
        let (code, answer) = review_as_agent(&h, &id, body).await;
        assert_eq!(code, StatusCode::FORBIDDEN);
        assert_eq!(
            answer,
            json!({"detail": "only a person can force a review or run a fix"})
        );
    }
    assert!(spawned(&fake).is_empty());
    let (code, _) = review_as_agent(&h, &id, json!({"mode": "review"})).await;
    assert_eq!(code, StatusCode::OK);
}

#[tokio::test]
async fn a_bad_mode_or_a_fix_without_a_brief_is_a_400() {
    let (h, fake) = Harness::new().with_review(|_| {});
    let id = pr_card(&h, "testing").await;
    let (code, body) = review(&h, &id, json!({"mode": "rebase"})).await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert_eq!(body, json!({"detail": "mode must be merge, review or fix"}));
    for brief in [json!(null), json!("  ")] {
        let (code, body) = review(&h, &id, json!({"mode": "fix", "brief": brief})).await;
        assert_eq!(code, StatusCode::BAD_REQUEST);
        assert_eq!(body, json!({"detail": "a fix needs a brief"}));
    }
    let long = "x".repeat(20_001);
    let (code, _) = review(&h, &id, json!({"mode": "fix", "brief": long})).await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    // A broken body never falls back to a merge.
    let res = h
        .send(
            "POST",
            &format!("/api/tasks/{id}/review"),
            &[("content-type", "application/json")],
            b"{\"mode\":".to_vec(),
        )
        .await;
    assert_eq!(res.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert!(spawned(&fake).is_empty());
}

#[tokio::test]
async fn fix_now_leaves_the_brief_for_the_runner_and_starts_the_fix_mode() {
    let (h, fake) = Harness::new().with_review(|_| {});
    let id = pr_card(&h, "testing").await;
    let (code, body) = review(&h, &id, json!({"mode": "fix", "brief": "  Rename foo\n"})).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(body["result"], "Fix round started");
    assert_eq!(spawned(&fake), [format!("/opt/kanbot review {id} fix")]);
    let svc = h.state.review.clone().unwrap();
    let pending = pending_brief_path(&svc.cfg.runs_dir, &id);
    assert_eq!(std::fs::read_to_string(pending).unwrap(), "Rename foo");
    assert!(
        spawned(&fake).iter().all(|c| !c.contains("Rename")),
        "the brief is never in argv"
    );
}

#[tokio::test]
async fn fix_is_refused_while_the_cards_worker_is_alive() {
    let (h, fake) = Harness::new().with_review(|_| {});
    let id = pr_card(&h, "in_progress").await;
    h.state
        .store
        .write(|tx| workers::insert(tx, &NewWorker::claim(&id, "default", "2026-12-09T10:00:00")))
        .unwrap();
    let (code, body) = review(
        &h,
        &id,
        json!({"mode": "fix", "force": true, "brief": "do it"}),
    )
    .await;
    assert_eq!(code, StatusCode::CONFLICT);
    assert_eq!(body, json!({"detail": WORKER_ALIVE}));
    assert!(spawned(&fake).is_empty());
}

#[tokio::test]
async fn without_force_review_only_keeps_the_testing_rule() {
    let (h, fake) = Harness::new().with_review(|_| {});
    let id = pr_card(&h, "in_progress").await;
    let (code, body) = review(&h, &id, json!({"mode": "review"})).await;
    assert_eq!(code, StatusCode::CONFLICT);
    assert_eq!(
        body,
        json!({"detail": "card must be in testing (is in_progress)"})
    );
    assert!(spawned(&fake).is_empty());
}

#[tokio::test]
async fn force_reviews_an_in_progress_or_blocked_card_but_merging_needs_testing() {
    let (h, fake) = Harness::new().with_review(|_| {});
    reviewers(&h, 5);
    for status in ["in_progress", "blocked"] {
        let id = pr_card(&h, status).await;
        let (code, body) = review(&h, &id, json!({"mode": "review", "force": true})).await;
        assert_eq!(code, StatusCode::OK, "{status}: {body}");
        assert!(spawned(&fake).contains(&format!("/opt/kanbot review {id} review")));
        let (_, card) = h.get(&format!("/api/tasks/{id}")).await;
        assert_eq!(card["status"], status);
    }
    let id = pr_card(&h, "blocked").await;
    let (code, body) = review(&h, &id, json!({"force": true})).await;
    assert_eq!(code, StatusCode::CONFLICT);
    assert_eq!(
        body,
        json!({"detail": "merging needs the card in testing (is blocked); use Review only or Fix now"})
    );
}

#[tokio::test]
async fn force_replaces_a_running_review_and_says_so_on_the_card() {
    let (h, fake) = Harness::new().with_review(|_| {});
    fake.on("ps -o lstart=", CmdOutput::ok("Mon Dec  8 10:00:00 2026\n"));
    fake.on("kill", CmdOutput::ok(""));
    let id = pr_card(&h, "testing").await;
    assert_eq!(review(&h, &id, json!({})).await.0, StatusCode::OK);
    let (code, body) = review(&h, &id, json!({"mode": "review", "force": true})).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(
        body["result"],
        "Review only started (replaced the running review)"
    );
    assert!(
        fake.calls()
            .iter()
            .any(|c| c.starts_with("kill -TERM -- -"))
    );
    assert_eq!(
        spawned(&fake),
        [
            format!("/opt/kanbot review {id} button"),
            format!("/opt/kanbot review {id} review"),
        ]
    );
    assert!(comments(&h, &id).contains(&(
        "user".to_string(),
        "review: stopped the running review to start over".to_string()
    )));
}
