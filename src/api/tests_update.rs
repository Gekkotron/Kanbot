//! `/api/system/update` with a fake command runner: no update script ever runs.

use std::sync::Arc;

use axum::http::StatusCode;

use std::time::{Duration, Instant};

use serde_json::json;

use super::auto_tick;
use super::testutil::{Harness, keys};
use crate::ext::FakeCmd;
use crate::ext::cmd::CmdOutput;
use crate::selfupdate::auto::MIN_GAP;
use crate::store::command_ops;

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
            "commit",
            "method",
            "source",
            "behind",
            "behind_checked_at",
            "behind_error",
            "auto_update",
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
    // A release install counts nothing: there is no checkout to count in.
    assert!(body["commit"].is_null());
    assert!(body["behind"].is_null());
    assert!(body["behind_checked_at"].is_null());
    assert!(body["behind_error"].is_null());
    assert_eq!(body["auto_update"], false);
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

/// A board that updates from a checkout under its data dir, built from commit `b0`, with
/// a fake git whose `origin/main` is `m1`, 30 commits ahead.
fn checkout_board() -> (Harness, Arc<FakeCmd>, String) {
    let mut repo = String::new();
    let (h, fake) = board(|c| {
        let root = c.data_dir.join("kanbot");
        std::fs::create_dir_all(root.join("scripts")).unwrap();
        std::fs::write(root.join("scripts/update.sh"), "#!/bin/sh\n").unwrap();
        repo = root.to_string_lossy().into_owned();
        c.update.source_dir = Some(root);
        c.update.commit = Some("b0".into());
    });
    fake.on(&format!("git -C {repo} fetch"), CmdOutput::ok(""));
    fake.on(&format!("git -C {repo} rev-parse"), CmdOutput::ok("m1\n"));
    fake.on(&format!("git -C {repo} rev-list"), CmdOutput::ok("30\n"));
    (h, fake, repo)
}

fn later() -> Instant {
    Instant::now() + MIN_GAP + Duration::from_secs(60)
}

async fn auto_update_on(h: &Harness) {
    let (code, s) = h
        .req("PATCH", "/api/settings", Some(json!({"auto_update": true})))
        .await;
    assert_eq!(code, StatusCode::OK, "{s}");
    assert_eq!(s["auto_update"], true);
}

#[tokio::test]
async fn a_checkout_reports_how_far_main_is_ahead_without_fetching() {
    let (h, fake, repo) = checkout_board();
    let (code, body) = h.get("/api/system/update").await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(body["commit"], "b0");
    assert_eq!(body["method"], "checkout");
    assert_eq!(body["behind"], 30);
    assert!(body["behind_error"].is_null());
    assert!(body["behind_checked_at"].is_null());
    assert_eq!(
        fake.calls(),
        [
            format!("git -C {repo} rev-parse --verify --quiet origin/main^{{commit}}"),
            format!("git -C {repo} rev-list --count b0..m1"),
        ]
    );
    // The count is reused for a minute.
    h.get("/api/system/update").await;
    assert_eq!(fake.calls().len(), 2);
}

#[tokio::test]
async fn a_git_failure_never_fails_the_status() {
    let (h, fake) = board(|c| {
        c.update.source_dir = Some(c.data_dir.join("gone"));
        c.update.commit = Some("b0".into());
    });
    let (code, body) = h.get("/api/system/update").await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert!(body["behind"].is_null());
    assert!(
        body["behind_error"]
            .as_str()
            .unwrap()
            .starts_with("git not runnable"),
        "{body}"
    );
    assert_eq!(fake.calls().len(), 1);
}

#[tokio::test]
async fn the_tick_fetches_and_counts_but_does_not_update_while_off() {
    let (h, fake, repo) = checkout_board();
    let why = auto_tick(&h.state, later()).unwrap_err();
    assert_eq!(why, "automatic updates are off");
    assert_eq!(
        fake.calls()[0],
        format!("git -C {repo} fetch --quiet origin main")
    );
    let (_, body) = h.get("/api/system/update").await;
    assert_eq!(body["behind"], 30);
    assert!(body["behind_checked_at"].is_string());
    assert!(!fake.calls().iter().any(|c| c.contains("update.sh")));
}

#[tokio::test]
async fn the_tick_refuses_while_a_review_job_runs_then_updates_once_idle() {
    let (h, fake, repo) = checkout_board();
    auto_update_on(&h).await;
    let id = h.card("a card", "testing");
    h.state
        .store
        .write(|tx| command_ops::insert_running(tx, "review", &id, "review", "{}"))
        .unwrap();
    assert_eq!(
        auto_tick(&h.state, later()).unwrap_err(),
        "a review is running"
    );
    // Not 30 min since this server started.
    h.state
        .store
        .write(|tx| command_ops::delete_job(tx, "review", &id))
        .unwrap();
    assert_eq!(
        auto_tick(&h.state, Instant::now()).unwrap_err(),
        "the last update was less than 30 min ago"
    );
    let pid = auto_tick(&h.state, later()).unwrap();
    assert!(
        fake.calls()
            .iter()
            .any(|c| c == &format!("/bin/sh {repo}/scripts/update.sh")),
        "{:?}",
        fake.calls()
    );
    assert_eq!(
        auto_tick(&h.state, later()).unwrap_err(),
        "an update is running"
    );
    // A failed update of the same main is not tried again by itself.
    fake.release(pid, Some(1));
    h.state.updater.wait();
    assert_eq!(
        auto_tick(&h.state, later() + MIN_GAP).unwrap_err(),
        "the last update of this main failed"
    );
}

#[tokio::test]
async fn the_tick_does_nothing_for_a_release_install() {
    let (h, fake) = board(|_| {});
    auto_update_on(&h).await;
    assert_eq!(
        auto_tick(&h.state, later()).unwrap_err(),
        "updates come from GitHub Releases"
    );
    assert!(fake.calls().is_empty());
}
