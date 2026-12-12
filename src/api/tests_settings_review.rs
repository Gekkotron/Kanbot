//! `GET|PATCH /api/settings/review` and the `reviewer` field of the review route
//! (docs/BEHAVIOR.md, A.2.11).

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::testutil::Harness;
use crate::ext::FakeCmd;
use crate::store::command_ops;

const PR: &str = "https://github.com/bot/r/pull/7";
const AGENT: (&str, &str) = ("x-kanban-actor", "claude:T-9");
const KEY: &str = "gsk_secret_value_123";

async fn patch(h: &Harness, body: Value) -> (StatusCode, Value) {
    h.req("PATCH", "/api/settings/review", Some(body)).await
}

#[tokio::test]
async fn get_shows_the_defaults_and_the_providers() {
    let h = Harness::new();
    let (code, body) = h.get("/api/settings/review").await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(body["reviewer"], "claude");
    assert_eq!(body["reviewer_model"], "");
    assert_eq!(body["fixer"], "claude");
    assert_eq!(body["fixer_model"], "");
    assert_eq!(body["fallback"], "stop");
    assert_eq!(body["followup_status"], "backlog");
    if std::env::var("GROQ_API_KEY").is_err() {
        assert_eq!(body["keys"]["groq"], false);
    }
    let providers = body["providers"].as_array().unwrap();
    assert_eq!(providers.len(), 5);
    let ids: Vec<_> = providers
        .iter()
        .map(|p| p["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["claude", "codex", "gemini", "groq", "nvidia"]);
    let groq = &providers[3];
    assert_eq!(groq["name"], "Groq");
    assert_eq!(groq["kind"], "api");
    assert_eq!(groq["default_model"], "openai/gpt-oss-120b");
    assert!(
        groq["models"]
            .as_array()
            .unwrap()
            .contains(&json!("openai/gpt-oss-120b"))
    );
    assert_eq!(providers[0]["kind"], "agent");
    assert_eq!(providers[0]["default_model"], Value::Null);
}

#[tokio::test]
async fn patch_sets_every_field_and_answers_with_the_get_body() {
    let h = Harness::new();
    let (code, body) = patch(
        &h,
        json!({
            "reviewer": "groq", "reviewer_model": " openai/gpt-oss-20b ",
            "fixer": "codex", "fixer_model": "o3", "fallback": "fixer",
            "followup_status": "Approved",
            "groq_api_key": KEY, "nvidia_api_key": "nv_secret"
        }),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(body["reviewer"], "groq");
    assert_eq!(body["reviewer_model"], "openai/gpt-oss-20b");
    assert_eq!(body["fixer"], "codex");
    assert_eq!(body["fixer_model"], "o3");
    assert_eq!(body["fallback"], "fixer");
    assert_eq!(body["followup_status"], "approved");
    assert_eq!(body["keys"], json!({"groq": true, "nvidia": true}));
    let (_, got) = h.get("/api/settings/review").await;
    assert_eq!(got, body);
}

#[tokio::test]
async fn a_key_never_appears_in_a_response() {
    let h = Harness::new();
    let (_, patched) = patch(&h, json!({"groq_api_key": KEY})).await;
    let (_, got) = h.get("/api/settings/review").await;
    let (_, plain) = h.get("/api/settings").await;
    for body in [patched, got, plain] {
        assert!(!body.to_string().contains(KEY), "{body}");
    }
}

#[tokio::test]
async fn patch_without_a_key_field_keeps_the_key_and_an_empty_key_clears_it() {
    let h = Harness::new();
    patch(&h, json!({"groq_api_key": KEY})).await;
    let (_, body) = patch(&h, json!({"reviewer": "groq"})).await;
    assert_eq!(body["keys"]["groq"], true);
    let (_, body) = patch(&h, json!({"groq_api_key": ""})).await;
    if std::env::var("GROQ_API_KEY").is_err() {
        assert_eq!(body["keys"]["groq"], false);
    }
    assert_eq!(body["reviewer"], "groq");
}

#[tokio::test]
async fn an_empty_model_clears_the_row() {
    let h = Harness::new();
    patch(&h, json!({"reviewer_model": "m", "fixer_model": "n"})).await;
    let (_, body) = patch(&h, json!({"reviewer_model": ""})).await;
    assert_eq!(
        (
            body["reviewer_model"].as_str(),
            body["fixer_model"].as_str()
        ),
        (Some(""), Some("n"))
    );
}

#[tokio::test]
async fn each_bad_value_is_refused_with_its_text() {
    let h = Harness::new();
    let cases = [
        (
            json!({"reviewer": "openai"}),
            "reviewer must be claude, codex, gemini, groq or nvidia",
        ),
        (
            json!({"fixer": "groq"}),
            "fixer must be claude, codex or gemini",
        ),
        (
            json!({"fallback": "retry"}),
            "fallback must be stop or fixer",
        ),
        (
            json!({"followup_status": "testing"}),
            "followup_status must be backlog or approved",
        ),
        (
            json!({"reviewer_model": "x".repeat(201)}),
            "model is longer than 200 characters",
        ),
        (
            json!({"fixer_model": "x".repeat(201)}),
            "model is longer than 200 characters",
        ),
        (
            json!({"nvidia_api_key": "k".repeat(501)}),
            "API key is longer than 500 characters",
        ),
        (
            json!({"groq_api_key": "abc\nupload-file = /etc/passwd"}),
            "API key must not contain spaces, quotes or control characters",
        ),
        (
            json!({"nvidia_api_key": "two words"}),
            "API key must not contain spaces, quotes or control characters",
        ),
    ];
    for (body, text) in cases {
        let (code, res) = patch(&h, body.clone()).await;
        assert_eq!(code, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(res["detail"], text, "{body}");
    }
    let (_, got) = h.get("/api/settings/review").await;
    assert_eq!(got["reviewer"], "claude");
}

#[tokio::test]
async fn an_unknown_field_is_refused() {
    let h = Harness::new();
    let (code, _) = patch(&h, json!({"colour": "red"})).await;
    assert!(code == StatusCode::UNPROCESSABLE_ENTITY || code == StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn the_plain_settings_route_is_unchanged() {
    let h = Harness::new();
    patch(&h, json!({"reviewer": "groq"})).await;
    let (_, s) = h.get("/api/settings").await;
    let mut names: Vec<_> = s.as_object().unwrap().keys().cloned().collect();
    names.sort();
    assert_eq!(
        names,
        [
            "auto_agents",
            "auto_agents_max",
            "auto_update",
            "autopilot_enabled",
            "max_load",
            "max_reviewers",
            "max_workers_per_project",
            "max_workers_total",
            "usage_hold_5h",
            "usage_hold_week",
            "usage_pace"
        ]
    );
}

async fn pr_card(h: &Harness) -> String {
    let id = h.card("a card", "testing");
    let (code, _) = h
        .post(
            &format!("/api/tasks/{id}/links"),
            json!({"type": "pr", "value": PR}),
        )
        .await;
    assert_eq!(code, StatusCode::CREATED);
    id
}

fn review_harness() -> (Harness, std::sync::Arc<FakeCmd>) {
    let (h, fake) = Harness::new().with_review(|_| {});
    h.state
        .store
        .write(|tx| crate::store::settings::update_settings(tx, &[("max_reviewers", 2)]))
        .unwrap();
    (h, fake)
}

fn job_ctx(h: &Harness, id: &str) -> Value {
    let job = h
        .state
        .store
        .read(|c| command_ops::get_job(c, crate::review::REVIEW_KEY, id))
        .unwrap()
        .unwrap();
    serde_json::from_str(&job.ctx).unwrap()
}

#[tokio::test]
async fn a_person_picks_the_reviewer_of_one_run() {
    let (h, _fake) = review_harness();
    let id = pr_card(&h).await;
    let (code, body) = h
        .post(
            &format!("/api/tasks/{id}/review"),
            json!({"reviewer": "groq"}),
        )
        .await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(job_ctx(&h, &id)["reviewer"], "groq");
}

#[tokio::test]
async fn an_agent_cannot_pick_the_reviewer() {
    let (h, _fake) = review_harness();
    let id = pr_card(&h).await;
    let (code, body) = h
        .req_with(
            "POST",
            &format!("/api/tasks/{id}/review"),
            &[AGENT],
            Some(json!({"reviewer": "groq"})),
        )
        .await;
    assert_eq!(code, StatusCode::FORBIDDEN);
    assert_eq!(body["detail"], "only a person can choose the reviewer");
}

#[tokio::test]
async fn an_unknown_reviewer_is_refused() {
    let (h, _fake) = review_harness();
    let id = pr_card(&h).await;
    let (code, body) = h
        .post(&format!("/api/tasks/{id}/review"), json!({"reviewer": "x"}))
        .await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["detail"],
        "reviewer must be claude, codex, gemini, groq or nvidia"
    );
}

#[tokio::test]
async fn get_shows_worker_defaults() {
    let h = Harness::new();
    let (_, body) = h.get("/api/settings/review").await;
    assert_eq!(body["worker"], "claude");
    assert_eq!(body["worker_model"], "");
}

#[tokio::test]
async fn patch_worker_and_model() {
    let h = Harness::new();
    let (code, body) = patch(
        &h,
        json!({"worker": "codex", "worker_model": "gpt-6.2-sol"}),
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(body["worker"], "codex");
    assert_eq!(body["worker_model"], "gpt-6.2-sol");
    let (_, got) = h.get("/api/settings/review").await;
    assert_eq!(got["worker"], "codex");
    assert_eq!(got["worker_model"], "gpt-6.2-sol");
}

#[tokio::test]
async fn changing_worker_clears_its_model() {
    let h = Harness::new();
    patch(
        &h,
        json!({"worker": "codex", "worker_model": "gpt-6.2-sol"}),
    )
    .await;
    let (code, body) = patch(&h, json!({"worker": "gemini"})).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(body["worker"], "gemini");
    assert_eq!(body["worker_model"], "");
}

#[tokio::test]
async fn same_worker_keeps_model() {
    let h = Harness::new();
    patch(
        &h,
        json!({"worker": "codex", "worker_model": "gpt-6.2-sol"}),
    )
    .await;
    let (_, body) = patch(&h, json!({"worker": "codex"})).await;
    assert_eq!(body["worker_model"], "gpt-6.2-sol");
}

#[tokio::test]
async fn bad_worker_is_400() {
    let h = Harness::new();
    let (code, body) = patch(&h, json!({"worker": "groq"})).await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert_eq!(body["detail"], "worker must be claude, codex or gemini");
}

#[tokio::test]
async fn a_worker_model_that_cannot_follow_model_is_400() {
    let h = Harness::new();
    for bad in [
        "--yolo",
        "-x",
        "two words",
        "tab\tmodel",
        "line\nbreak",
        "bell\u{7}",
    ] {
        let (code, body) = patch(&h, json!({"worker": "codex", "worker_model": bad})).await;
        assert_eq!(code, StatusCode::BAD_REQUEST, "{bad:?}");
        assert_eq!(
            body["detail"],
            "worker_model must not start with - or contain spaces or control characters"
        );
    }
    let (_, got) = h.get("/api/settings/review").await;
    assert_eq!(got["worker"], "claude", "nothing was saved");
    // Empty (the CLI's default) and a plain id are fine.
    let (code, _) = patch(&h, json!({"worker_model": ""})).await;
    assert_eq!(code, StatusCode::OK);
}
