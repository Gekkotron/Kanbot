//! The autopilot routes and the project `problem` field, with a fake `Cmd` behind the runner.

use axum::http::StatusCode;
use serde_json::json;

use super::testutil::{Harness, keys};
use crate::ext::cmd::CmdOutput;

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

#[tokio::test]
async fn without_a_runner_status_and_run_are_503() {
    let h = Harness::new();
    for (method, uri) in [
        ("GET", "/api/autopilot/status"),
        ("POST", "/api/autopilot/run"),
    ] {
        let (code, body) = h.req(method, uri, None).await;
        assert_eq!(code, StatusCode::SERVICE_UNAVAILABLE, "{uri}");
        assert_eq!(body, json!({"detail": "autopilot runner not started"}));
    }
}

#[tokio::test]
async fn status_has_the_documented_shape() {
    let (h, _fake) = Harness::new().with_autopilot(|_| {});
    let (code, s) = h.get("/api/autopilot/status").await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(keys(&s), ["enabled", "paused", "sync", "dispatch"]);
    for kind in ["sync", "dispatch"] {
        assert_eq!(
            keys(&s[kind]),
            ["last_at", "last_result", "last_error", "running"]
        );
        assert_eq!(s[kind]["running"], false);
        assert!(s[kind]["last_at"].is_null());
    }
    assert_eq!(
        (s["enabled"].as_bool(), s["paused"].as_bool()),
        (Some(false), Some(false))
    );
    enable(&h).await;
    h.post("/api/automation/pause", json!({"paused": true}))
        .await;
    let (_, s) = h.get("/api/autopilot/status").await;
    assert_eq!(
        (s["enabled"].as_bool(), s["paused"].as_bool()),
        (Some(true), Some(true))
    );
}

#[tokio::test]
async fn run_is_409_while_off_or_paused() {
    let (h, fake) = Harness::new().with_autopilot(|_| {});
    let (code, body) = h.req("POST", "/api/autopilot/run", None).await;
    assert_eq!(code, StatusCode::CONFLICT);
    assert_eq!(body, json!({"detail": "the autopilot is off"}));
    enable(&h).await;
    h.post("/api/automation/pause", json!({"paused": true}))
        .await;
    let (code, body) = h.req("POST", "/api/autopilot/run", None).await;
    assert_eq!(code, StatusCode::CONFLICT);
    assert_eq!(body, json!({"detail": "automation is paused"}));
    assert!(fake.calls().is_empty(), "nothing ran");
}

#[tokio::test]
async fn run_does_one_sync_and_one_dispatch_through_the_fake() {
    let (h, fake) = Harness::new().with_autopilot(|_| {});
    enable(&h).await;
    fake.on("/fake/bin/se agents list", CmdOutput::ok("{}"));
    fake.on(
        "/fake/bin/se workspace list",
        CmdOutput::ok(r#"{"workspaces":[]}"#),
    );
    let (code, body) = h.req("POST", "/api/autopilot/run", None).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({"result": "sync: synced 0 card(s); dispatch: nothing to start"})
    );
    assert_eq!(
        fake.calls(),
        [
            format!(
                "/fake/bin/se agents list --worktree {} --output json",
                h._dir.path().display()
            ),
            "/fake/bin/se workspace list --json".to_string(),
        ]
    );
    let (_, s) = h.get("/api/autopilot/status").await;
    assert_eq!(s["sync"]["last_result"], "synced 0 card(s)");
    assert_eq!(s["dispatch"]["last_result"], "nothing to start");
    assert!(s["sync"]["last_at"].is_string());
    assert!(s["sync"]["last_error"].is_null());
}

#[tokio::test]
async fn run_starts_an_approved_card_with_the_fake_and_nothing_real() {
    let (h, fake) = Harness::new().with_autopilot(|_| {});
    enable(&h).await;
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
    let card = h.card("Do the thing", "approved");
    let real = std::fs::canonicalize(&repo).unwrap();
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
        CmdOutput::ok(json!({"worktree_path": wt, "stable_target_id": "t:1"}).to_string()),
    );
    fake.on("/fake/bin/se layout run", CmdOutput::ok("{}"));
    fake.on("git -C", CmdOutput::ok("feat/x\n"));
    let (code, body) = h.req("POST", "/api/autopilot/run", None).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert!(
        body["result"]
            .as_str()
            .unwrap()
            .contains(&format!("started {card}"))
    );
    let (_, t) = h.get(&format!("/api/tasks/{card}")).await;
    assert_eq!(t["status"], "analyst");
    assert_eq!(t["worker"]["worktree"], "wt-1");
    let (_, agents) = h.get("/api/agents").await;
    assert_eq!(agents["workers"][0]["task_id"], card.as_str());
    assert_eq!(agents["workers"][0]["branch"], "feat/x");
}

#[tokio::test]
async fn projects_show_the_autopilot_problem() {
    let (h, fake) = Harness::new().with_autopilot(|c| c.gh_user = None);
    let repo = h._dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    // no path
    let (_, body) = h.get("/api/projects").await;
    assert_eq!(
        body["projects"][0]["problem"],
        "board project has no repo path"
    );
    // a path, super.engineering not read yet: only the missing user shows
    h.req(
        "PATCH",
        "/api/projects/default",
        Some(json!({"path": repo.to_string_lossy()})),
    )
    .await;
    let (_, body) = h.get("/api/projects").await;
    assert_eq!(
        body["projects"][0]["problem"],
        "set KANBAN_GH_USER to the GitHub account the workers push as"
    );
    // the project's own account is enough (B.1.9)
    h.req(
        "PATCH",
        "/api/projects/default",
        Some(json!({"gh_user": "alt"})),
    )
    .await;
    let (_, body) = h.get("/api/projects").await;
    assert_eq!(body["projects"][0]["gh_user"], "alt");
    assert!(body["projects"][0].get("problem").is_none(), "{body}");
    // after a dispatcher run that read super.engineering and did not find the repo
    enable(&h).await;
    fake.on("/fake/bin/se agents list", CmdOutput::ok("{}"));
    fake.on(
        "/fake/bin/se workspace list",
        CmdOutput::ok(r#"{"workspaces":[]}"#),
    );
    h.req("POST", "/api/autopilot/run", None).await;
    let (_, body) = h.get("/api/projects").await;
    assert_eq!(
        body["projects"][0]["problem"],
        "repo not registered in super.engineering"
    );
}

#[tokio::test]
async fn a_healthy_project_has_no_problem_field() {
    let (h, fake) = Harness::new().with_autopilot(|_| {});
    let repo = h._dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    h.req(
        "PATCH",
        "/api/projects/default",
        Some(json!({"path": repo.to_string_lossy()})),
    )
    .await;
    enable(&h).await;
    let real = std::fs::canonicalize(&repo).unwrap();
    fake.on("/fake/bin/se agents list", CmdOutput::ok("{}"));
    fake.on(
        "/fake/bin/se workspace list",
        CmdOutput::ok(
            json!({"w": [{"id":"w0","project_id":"p","path":real,"is_primary":true}]}).to_string(),
        ),
    );
    h.req("POST", "/api/autopilot/run", None).await;
    let (_, body) = h.get("/api/projects").await;
    assert!(body["projects"][0].get("problem").is_none());
}

#[tokio::test]
async fn excluded_projects_and_boards_without_a_runner_have_no_problem() {
    let (h, _fake) = Harness::new().with_autopilot(|c| c.exclude = vec!["default".into()]);
    let (_, body) = h.get("/api/projects").await;
    assert!(body["projects"][0].get("problem").is_none());
    let plain = Harness::new();
    let (_, body) = plain.get("/api/projects").await;
    assert!(body["projects"][0].get("problem").is_none());
}

#[tokio::test]
async fn setting_and_project_cap_changes_wake_the_dispatcher() {
    let (h, fake) = Harness::new().with_autopilot(|_| {});
    fake.on("/fake/bin/se agents list", CmdOutput::ok("{}"));
    fake.on(
        "/fake/bin/se workspace list",
        CmdOutput::ok(r#"{"workspaces":[]}"#),
    );
    let runner = h.state.autopilot.clone().unwrap();
    let dispatches = || {
        fake.calls()
            .iter()
            .filter(|c| c.contains("workspace list"))
            .count()
    };
    enable(&h).await; // turning it on wakes the dispatcher
    runner.tick();
    assert_eq!(
        dispatches(),
        1,
        "first tick: the sync is due, the dispatcher follows"
    );
    runner.tick();
    assert_eq!(dispatches(), 1, "nothing is due");
    h.req(
        "PATCH",
        "/api/settings",
        Some(json!({"max_workers_total": 6})),
    )
    .await;
    runner.tick();
    assert_eq!(dispatches(), 2, "a cap change wakes it");
    h.req(
        "PATCH",
        "/api/settings",
        Some(json!({"max_workers_total": 6})),
    )
    .await;
    runner.tick();
    assert_eq!(dispatches(), 2, "an unchanged cap does not");
    h.req(
        "PATCH",
        "/api/projects/default",
        Some(json!({"max_workers": 3})),
    )
    .await;
    runner.tick();
    assert_eq!(dispatches(), 3, "a project cap change wakes it");
    h.req(
        "PATCH",
        "/api/projects/default",
        Some(json!({"name": "Renamed"})),
    )
    .await;
    runner.tick();
    assert_eq!(dispatches(), 3);
    h.req(
        "PATCH",
        "/api/projects/default",
        Some(json!({"auto_refill": true})),
    )
    .await;
    runner.tick();
    assert_eq!(dispatches(), 4, "turning auto-refill on wakes it");
    h.req(
        "PATCH",
        "/api/projects/default",
        Some(json!({"refill_min": 9})),
    )
    .await;
    runner.tick();
    assert_eq!(dispatches(), 5, "a new refill minimum wakes it");
}
