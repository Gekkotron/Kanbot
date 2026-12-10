//! `/api/system/update` with a fake command runner: no update script ever runs.

use std::sync::Arc;

use axum::http::StatusCode;

use super::testutil::{Harness, keys};
use crate::ext::FakeCmd;

/// A board whose update goes through the returned fake, holding detached commands until
/// the test releases them.
fn board(tweak: impl FnOnce(&mut super::ApiConfig)) -> (Harness, Arc<FakeCmd>) {
    let mut h = Harness::with(tweak);
    let fake = Arc::new(FakeCmd::new());
    fake.hold_detached();
    h.state = h.state.clone().with_cmd(fake.clone());
    (h, fake)
}

#[tokio::test]
async fn status_before_any_update() {
    let (h, fake) = board(|_| {});
    let (code, body) = h.get("/api/system/update").await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(
        keys(&body),
        [
            "version",
            "started_at",
            "method",
            "source",
            "state",
            "exit_code",
            "log",
            "log_tail"
        ]
    );
    assert_eq!(body["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(body["started_at"], h.state.updater.started_at.as_str());
    assert_eq!(body["method"], "release");
    assert_eq!(body["source"], "GitHub Releases");
    assert_eq!(body["state"], "idle");
    assert!(body["exit_code"].is_null());
    assert!(
        body["log"]
            .as_str()
            .unwrap()
            .ends_with("logs/kanbot-update.log")
    );
    assert_eq!(body["log_tail"], serde_json::json!([]));
    assert!(fake.calls().is_empty());
}

#[tokio::test]
async fn start_runs_one_update_and_reports_it() {
    let (h, fake) = board(|_| {});
    let (code, body) = h.post("/api/system/update", serde_json::json!({})).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(keys(&body), ["ok", "pid", "log", "method", "source"]);
    assert_eq!(body["ok"], true);
    assert_eq!(body["method"], "release");
    let pid = u32::try_from(body["pid"].as_u64().unwrap()).unwrap();
    let calls = fake.calls();
    assert_eq!(calls.len(), 1);
    assert!(
        calls[0].starts_with("/bin/sh -c ") && calls[0].contains("set -eu"),
        "{}",
        calls[0]
    );

    let (_, status) = h.get("/api/system/update").await;
    assert_eq!(status["state"], "running");
    assert!(
        status["log_tail"][0]
            .as_str()
            .unwrap()
            .starts_with("update: started ")
    );

    let (code, body) = h.post("/api/system/update", serde_json::json!({})).await;
    assert_eq!(code, StatusCode::CONFLICT);
    assert_eq!(body["detail"], "an update is already running");
    assert_eq!(fake.calls().len(), 1);

    fake.release(pid, Some(1));
    h.state.updater.wait();
    let (_, status) = h.get("/api/system/update").await;
    assert_eq!(status["state"], "failed");
    assert_eq!(status["exit_code"], 1);
}

#[tokio::test]
async fn an_agent_may_not_update_the_board() {
    let (h, fake) = board(|_| {});
    let (code, body) = h
        .req_with(
            "POST",
            "/api/system/update",
            &[("x-kanban-actor", "claude:T-1")],
            None,
        )
        .await;
    assert_eq!(code, StatusCode::FORBIDDEN);
    assert_eq!(
        body["detail"],
        "only a person can update kanbot from the board"
    );
    assert!(fake.calls().is_empty());
}

#[tokio::test]
async fn a_source_dir_without_the_script_is_refused() {
    let (h, fake) = board(|c| {
        c.update.source_dir = Some(c.data_dir.join("not-a-checkout"));
    });
    let (_, status) = h.get("/api/system/update").await;
    assert_eq!(status["method"], "checkout");
    let (code, body) = h.post("/api/system/update", serde_json::json!({})).await;
    assert_eq!(code, StatusCode::CONFLICT);
    assert!(
        body["detail"]
            .as_str()
            .unwrap()
            .ends_with("has no scripts/update.sh"),
        "{body}"
    );
    assert!(fake.calls().is_empty());
}

#[tokio::test]
async fn a_command_that_cannot_start_is_a_server_error() {
    let (h, fake) = board(|_| {});
    fake.missing("/bin/sh");
    let (code, body) = h.post("/api/system/update", serde_json::json!({})).await;
    assert_eq!(code, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(
        body["detail"]
            .as_str()
            .unwrap()
            .starts_with("cannot start the update: "),
        "{body}"
    );
    let (_, status) = h.get("/api/system/update").await;
    assert_eq!(status["state"], "idle");
}
