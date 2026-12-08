//! `POST /api/tasks/{id}/start` (T-389): a person forces an Approved card to start.

use axum::http::StatusCode;
use serde_json::json;

use super::testutil::Harness;
use crate::domain::worker::WorkerState;
use crate::ext::cmd::CmdOutput;
use crate::store::workers::{self, NewWorker};

async fn enable(h: &Harness) {
    let (code, _) = h
        .req(
            "PATCH",
            "/api/settings",
            Some(json!({"autopilot_enabled": true})),
        )
        .await;
    assert_eq!(code, StatusCode::OK);
}

/// Give project `default` a repo that the fake super.engineering knows.
async fn with_repo(h: &Harness) -> std::path::PathBuf {
    let repo = h._dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let (code, _) = h
        .req(
            "PATCH",
            "/api/projects/default",
            Some(json!({"path": repo.to_string_lossy()})),
        )
        .await;
    assert_eq!(code, StatusCode::OK);
    std::fs::canonicalize(&repo).unwrap()
}

fn running_worker(h: &Harness, card: &str) {
    let mut w = NewWorker::claim(card, "default", "2026-12-01T00:00:00+00:00");
    w.state = WorkerState::Running;
    w.worktree = Some("/wt/busy".into());
    h.state.store.write(|tx| workers::insert(tx, &w)).unwrap();
}

async fn start(h: &Harness, card: &str) -> (StatusCode, serde_json::Value) {
    h.req_with(
        "POST",
        &format!("/api/tasks/{card}/start"),
        &[("X-Kanban-Actor", "alice")],
        None,
    )
    .await
}

#[tokio::test]
async fn without_a_runner_it_is_503() {
    let h = Harness::new();
    let card = h.card("a", "approved");
    let (code, body) = start(&h, &card).await;
    assert_eq!(code, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body, json!({"detail": "autopilot runner not started"}));
}

#[tokio::test]
async fn an_unknown_card_is_404() {
    let (h, _fake) = Harness::new().with_autopilot(|_| {});
    let (code, body) = start(&h, "T-999").await;
    assert_eq!(code, StatusCode::NOT_FOUND);
    assert_eq!(body, json!({"detail": "task T-999 not found"}));
}

#[tokio::test]
async fn only_a_startable_card_is_accepted() {
    let (h, fake) = Harness::new().with_autopilot(|_| {});
    let backlog = h.card("b", "backlog");
    let (code, body) = start(&h, &backlog).await;
    assert_eq!(code, StatusCode::CONFLICT);
    assert_eq!(
        body,
        json!({"detail": "only an Approved card can be started; this one is in backlog"})
    );

    let card = h.card("a", "approved");
    let (code, body) = start(&h, &card).await;
    assert_eq!(code, StatusCode::CONFLICT);
    assert_eq!(
        body,
        json!({"detail": "its project cannot start workers: board project has no repo path"})
    );

    with_repo(&h).await;
    let (code, body) = start(&h, &card).await;
    assert_eq!(code, StatusCode::CONFLICT);
    assert_eq!(body, json!({"detail": "the autopilot is off"}));

    enable(&h).await;
    running_worker(&h, &card);
    let (code, body) = start(&h, &card).await;
    assert_eq!(code, StatusCode::CONFLICT);
    assert_eq!(
        body,
        json!({"detail": "this card already has a running worker"})
    );
    assert!(fake.calls().is_empty(), "nothing ran");
}

#[tokio::test]
async fn an_excluded_project_is_refused() {
    let (h, _fake) = Harness::new().with_autopilot(|c| c.exclude = vec!["default".into()]);
    with_repo(&h).await;
    enable(&h).await;
    let card = h.card("a", "approved");
    let (code, body) = start(&h, &card).await;
    assert_eq!(code, StatusCode::CONFLICT);
    assert_eq!(
        body,
        json!({"detail": "its project is excluded from the autopilot"})
    );
}

#[tokio::test]
async fn a_forced_card_starts_on_the_next_run_even_when_the_board_is_full() {
    let (h, fake) = Harness::new().with_autopilot(|_| {});
    enable(&h).await;
    let (code, _) = h
        .req(
            "PATCH",
            "/api/settings",
            Some(json!({"max_workers_total": 1})),
        )
        .await;
    assert_eq!(code, StatusCode::OK);
    let real = with_repo(&h).await;
    let busy = h.card("busy", "in_progress");
    running_worker(&h, &busy);
    let card = h.card("Do it now", "approved");

    let (code, body) = start(&h, &card).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(body, json!({"result": "start queued"}));
    let (_, t) = h.get(&format!("/api/tasks/{card}?history_limit=5")).await;
    let last = t["history"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(last["actor"], "alice");
    assert_eq!(
        last["comment"],
        "start requested: the autopilot starts this card next, regardless of the worker caps"
    );

    fake.on("/fake/bin/se agents list", CmdOutput::ok("{}"));
    fake.on(
        "/fake/bin/se workspace list",
        CmdOutput::ok(
            json!({"workspaces": [{"id": "w0", "project_id": "se-1", "path": real, "is_primary": true}]})
                .to_string(),
        ),
    );
    let wt = h._dir.path().join("wt-1");
    fake.on(
        "/fake/bin/se worktree create",
        CmdOutput::ok(json!({"worktree_path": wt}).to_string()),
    );
    fake.on("/fake/bin/se layout run", CmdOutput::ok("{}"));
    fake.on("git -C", CmdOutput::ok("feat/x\n"));
    let (code, body) = h.req("POST", "/api/autopilot/run", None).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert!(
        body["result"]
            .as_str()
            .unwrap()
            .contains(&format!("started {card}")),
        "{body}"
    );
    let (_, t) = h.get(&format!("/api/tasks/{card}")).await;
    assert_eq!(t["status"], "analyst");
}
