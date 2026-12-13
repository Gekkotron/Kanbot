//! Project, settings, automation and autopilot routes.

use axum::http::StatusCode;
use serde_json::json;

use super::testutil::{Harness, keys};

const PROJECT_KEYS: [&str; 19] = [
    "id",
    "name",
    "color",
    "icon",
    "sort_order",
    "archived",
    "created_at",
    "path",
    "task_counts",
    "total_tasks",
    "needs_me",
    "auto_merge",
    "max_workers",
    "priority",
    "description",
    "goal",
    "auto_refill",
    "refill_min",
    "launcher",
];

#[tokio::test]
async fn list_projects_has_counts_and_hides_archived() {
    let h = Harness::new();
    h.card("a", "backlog");
    h.card("b", "done");
    h.post("/api/projects", json!({"id": "old", "name": "Old"}))
        .await;
    h.post("/api/projects/old/archive", json!({"archived": true}))
        .await;
    let (code, body) = h.get("/api/projects").await;
    assert_eq!(code, StatusCode::OK);
    let list = body["projects"].as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(keys(&list[0]), PROJECT_KEYS);
    assert_eq!(list[0]["task_counts"], json!({"backlog": 1, "done": 1}));
    assert_eq!(list[0]["total_tasks"], 2);
    assert_eq!(list[0]["archived"], false);
    let (_, all) = h.get("/api/projects?include_archived=true").await;
    assert_eq!(all["projects"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn create_project_returns_201_and_publishes() {
    let h = Harness::new();
    let mut rx = h.state.hub.subscribe();
    let (code, p) = h
        .post("/api/projects", json!({"id": "demo-app", "name": "Demo", "path": "/work/../work/demo/", "description": "  d ", "goal": " g ", "extra": 1}))
        .await;
    assert_eq!(code, StatusCode::CREATED);
    assert_eq!(keys(&p), PROJECT_KEYS);
    assert_eq!(p["path"], "/work/demo");
    assert_eq!(
        (
            p["description"].as_str(),
            p["goal"].as_str(),
            p["icon"].as_str()
        ),
        (Some("d"), Some("g"), Some("D"))
    );
    assert_eq!(p["color"], "#F10D30");
    assert_eq!(
        rx.try_recv().unwrap(),
        json!({"type": "project", "id": "demo-app"})
    );
}

#[tokio::test]
async fn create_project_errors() {
    let h = Harness::new();
    let (code, body) = h
        .post("/api/projects", json!({"id": "Bad Id", "name": "x"}))
        .await;
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["detail"],
        "project id must match ^[a-z][a-z0-9-]{1,31}$ (lowercase slug)"
    );
    let (code, body) = h
        .post("/api/projects", json!({"id": "default", "name": "x"}))
        .await;
    assert_eq!(
        (code, body),
        (
            StatusCode::CONFLICT,
            json!({"detail": "project default already exists"})
        )
    );
    let (code, body) = h.post("/api/projects", json!({"id": "ok-one"})).await;
    assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(body["detail"].is_array());
    let (code, _) = h
        .post(
            "/api/projects",
            json!({"id": "ok-one", "name": "x", "description": "d".repeat(4001)}),
        )
        .await;
    assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY);
    let (code, _) = h
        .post(
            "/api/projects",
            json!({"id": "ok-one", "name": "x", "goal": 5}),
        )
        .await;
    assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn patch_project_fields_and_presence_semantics() {
    let h = Harness::new();
    let (code, p) = h
        .req("PATCH", "/api/projects/default", Some(json!({"name": "Main", "max_workers": 3, "priority": "high", "auto_merge": true, "path": "/srv/x"})))
        .await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(keys(&p), PROJECT_KEYS);
    assert_eq!(
        (
            p["name"].as_str(),
            p["max_workers"].as_i64(),
            p["priority"].as_str(),
            p["auto_merge"].as_bool()
        ),
        (Some("Main"), Some(3), Some("high"), Some(true))
    );
    assert_eq!(
        p["task_counts"],
        json!({}),
        "PATCH shows the project without counts"
    );
    let (_, p) = h
        .req(
            "PATCH",
            "/api/projects/default",
            Some(json!({"color": "#000"})),
        )
        .await;
    assert_eq!(p["max_workers"], 3, "absent leaves it");
    let (_, p) = h
        .req(
            "PATCH",
            "/api/projects/default",
            Some(json!({"max_workers": null, "path": ""})),
        )
        .await;
    assert_eq!(
        (p["max_workers"].clone(), p["path"].clone()),
        (json!(null), json!(null))
    );
}

/// Auto-refill (A.1.8): off with a minimum of 5 until set; the minimum is clamped to 1..=50.
#[tokio::test]
async fn patch_auto_refill_and_clamped_minimum() {
    let h = Harness::new();
    let (_, list) = h.get("/api/projects").await;
    let p = &list["projects"][0];
    assert_eq!(
        (&p["auto_refill"], &p["refill_min"]),
        (&json!(false), &json!(5))
    );
    let refill = |body: serde_json::Value| async {
        let (code, p) = h.req("PATCH", "/api/projects/default", Some(body)).await;
        assert_eq!(code, StatusCode::OK);
        (p["auto_refill"].clone(), p["refill_min"].clone())
    };
    let on = json!({"auto_refill": true, "refill_min": 8});
    assert_eq!(refill(on).await, (json!(true), json!(8)));
    assert_eq!(
        refill(json!({"refill_min": 0})).await,
        (json!(true), json!(1))
    );
    assert_eq!(
        refill(json!({"refill_min": 99})).await,
        (json!(true), json!(50))
    );
    assert_eq!(refill(json!({"name": "x"})).await, (json!(true), json!(50)));
    assert_eq!(
        refill(json!({"auto_refill": false})).await,
        (json!(false), json!(50))
    );
    for bad in [
        json!({"refill_min": 1.5}),
        json!({"refill_min": "7"}),
        json!({"auto_refill": "yes"}),
    ] {
        let (code, _) = h
            .req("PATCH", "/api/projects/default", Some(bad.clone()))
            .await;
        assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
    }
}

/// The launcher (docs/BEHAVIOR.md, B.2.3): `se` until set; only `se` and `orca` are accepted.
#[tokio::test]
async fn patch_launcher_accepts_se_and_orca_only() {
    let h = Harness::new();
    let (_, list) = h.get("/api/projects").await;
    assert_eq!(list["projects"][0]["launcher"], "se");
    for (value, want) in [("orca", "orca"), ("se", "se")] {
        let (code, p) = h
            .req(
                "PATCH",
                "/api/projects/default",
                Some(json!({"launcher": value})),
            )
            .await;
        assert_eq!((code, p["launcher"].as_str()), (StatusCode::OK, Some(want)));
    }
    h.req(
        "PATCH",
        "/api/projects/default",
        Some(json!({"launcher": "orca"})),
    )
    .await;
    let (_, p) = h
        .req("PATCH", "/api/projects/default", Some(json!({"name": "x"})))
        .await;
    assert_eq!(p["launcher"], "orca", "an absent field leaves it alone");
    for bad in [json!("codex"), json!("Orca"), json!(""), json!(null)] {
        let (code, body) = h
            .req(
                "PATCH",
                "/api/projects/default",
                Some(json!({"launcher": bad})),
            )
            .await;
        assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
        assert!(body.to_string().contains("launcher"), "{body}");
    }
    let (code, _) = h
        .req(
            "PATCH",
            "/api/projects/default",
            Some(json!({"launcher": 3})),
        )
        .await;
    assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY);
    let (_, list) = h.get("/api/projects").await;
    assert_eq!(
        list["projects"][0]["launcher"], "orca",
        "refused values change nothing"
    );
}

/// The sidebar's drag-and-drop reorder: PATCH `sort_order` on each moved project, then the
/// list follows (sort_order, name) and every change is published for other browsers.
#[tokio::test]
async fn patch_sort_order_reorders_the_project_list() {
    let h = Harness::new();
    for id in ["bravo", "charlie"] {
        h.post("/api/projects", json!({"id": id, "name": id})).await;
    }
    let ids = |body: &serde_json::Value| -> Vec<String> {
        body["projects"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["id"].as_str().unwrap().to_string())
            .collect()
    };
    let (_, before) = h.get("/api/projects").await;
    assert_eq!(ids(&before), ["default", "bravo", "charlie"]);
    let mut rx = h.state.hub.subscribe();
    for (id, order) in [("charlie", 0), ("default", 1), ("bravo", 2)] {
        let (code, p) = h
            .req(
                "PATCH",
                &format!("/api/projects/{id}"),
                Some(json!({"sort_order": order})),
            )
            .await;
        assert_eq!(
            (code, p["sort_order"].as_i64()),
            (StatusCode::OK, Some(order))
        );
        assert_eq!(rx.try_recv().unwrap(), json!({"type": "project", "id": id}));
    }
    let (_, after) = h.get("/api/projects").await;
    assert_eq!(ids(&after), ["charlie", "default", "bravo"]);
}

#[tokio::test]
async fn patch_project_errors() {
    let h = Harness::new();
    let (code, body) = h
        .req("PATCH", "/api/projects/nope", Some(json!({"name": "x"})))
        .await;
    assert_eq!(
        (code, body),
        (
            StatusCode::NOT_FOUND,
            json!({"detail": "project nope not found"})
        )
    );
    for bad in [
        json!({"max_workers": 0}),
        json!({"max_workers": 21}),
        json!({"max_workers": 1.5}),
        json!({"priority": "urgent"}),
        json!({"priority": null}),
    ] {
        let (code, _) = h
            .req("PATCH", "/api/projects/default", Some(bad.clone()))
            .await;
        assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
    }
}

#[tokio::test]
async fn archive_project_rules() {
    let h = Harness::new();
    let (code, body) = h
        .post("/api/projects/default/archive", json!({"archived": true}))
        .await;
    assert_eq!(
        (code, body),
        (
            StatusCode::BAD_REQUEST,
            json!({"detail": "cannot archive default project 'default'"})
        )
    );
    h.post("/api/projects", json!({"id": "side", "name": "Side"}))
        .await;
    let (code, p) = h
        .post("/api/projects/side/archive", json!({"archived": true}))
        .await;
    assert_eq!((code, p["archived"].clone()), (StatusCode::OK, json!(true)));
    let (_, p) = h
        .post("/api/projects/side/archive", json!({"archived": false}))
        .await;
    assert_eq!(p["archived"], false);
    let (code, _) = h.post("/api/projects/nope/archive", json!({})).await;
    assert_eq!(code, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn settings_get_and_patch() {
    let h = Harness::new();
    let (code, s) = h.get("/api/settings").await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(
        keys(&s),
        [
            "max_workers_total",
            "max_workers_per_project",
            "max_reviewers",
            "max_load",
            "usage_hold_5h",
            "usage_hold_week",
            "usage_pace",
            "autopilot_enabled",
            "auto_update",
            "auto_agents",
            "auto_agents_max"
        ]
    );
    assert_eq!(
        (
            s["max_workers_total"].as_i64(),
            s["max_workers_per_project"].as_i64(),
            s["autopilot_enabled"].as_bool()
        ),
        (Some(4), Some(2), Some(false))
    );
    let mut rx = h.state.hub.subscribe();
    let (code, s) = h
        .req(
            "PATCH",
            "/api/settings",
            Some(json!({"max_workers_total": 6, "autopilot_enabled": true})),
        )
        .await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(
        (
            s["max_workers_total"].as_i64(),
            s["autopilot_enabled"].as_bool()
        ),
        (Some(6), Some(true))
    );
    assert_eq!(rx.try_recv().unwrap(), json!({"type": "autopilot"}));
    h.req(
        "PATCH",
        "/api/settings",
        Some(json!({"autopilot_enabled": true})),
    )
    .await;
    assert!(rx.try_recv().is_err(), "no change, no message");
    assert_eq!(h.get("/api/settings").await.1["max_workers_total"], 6);
}

#[tokio::test]
async fn settings_validation_is_strict() {
    let h = Harness::new();
    for bad in [
        json!({"max_workers_total": 0}),
        json!({"max_reviewers": 21}),
        json!({"max_workers_per_project": true}),
        json!({"max_workers_total": 2.0}),
        json!({"autopilot_enabled": 1}),
        json!({"colour": 1}),
    ] {
        let (code, body) = h.req("PATCH", "/api/settings", Some(bad.clone())).await;
        assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
        assert!(body["detail"].is_array(), "{bad}");
    }
}

#[tokio::test]
async fn automation_status_and_pause() {
    let h = Harness::new();
    let (code, s) = h.get("/api/automation/status").await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(
        (s["paused"].clone(), s["rules"]["paused"].clone()),
        (json!(false), json!(false))
    );
    assert!(s["version"].is_string() && s["db"].is_string());
    let (code, body) = h
        .post("/api/automation/pause", json!({"paused": true}))
        .await;
    assert_eq!(
        (code, body),
        (StatusCode::OK, json!({"ok": true, "paused": true}))
    );
    assert_eq!(
        h.get("/api/automation/status").await.1["rules"]["paused"],
        true
    );
    let (_, body) = h
        .post("/api/automation/pause", json!({"paused": false}))
        .await;
    assert_eq!(body["paused"], false);
    let (_, body) = h.req("POST", "/api/automation/pause", None).await;
    assert_eq!(body["paused"], true, "paused defaults to true");
    let (code, _) = h
        .post("/api/automation/pause", json!({"paused": "yes"}))
        .await;
    assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY);
}
