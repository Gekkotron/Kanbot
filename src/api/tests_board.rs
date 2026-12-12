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
async fn pages_serve_the_embedded_index() {
    let h = Harness::new();
    for path in ["/", "/p/demo", "/p/demo/t/T-001", "/t/T-001"] {
        let res = h.send("GET", path, &[], Vec::new()).await;
        assert_eq!(res.status(), StatusCode::OK, "{path}");
        let ct = res.headers()["content-type"].to_str().unwrap().to_string();
        assert!(ct.starts_with("text/html"), "{ct}");
        let body = super::testutil::parse(res).await;
        let html = body.as_str().unwrap();
        assert!(html.contains("<html"), "{path}");
        // The Kanbot logo is the tab icon, with a PNG fallback and a home-screen icon.
        for link in [
            r#"<link rel="icon" type="image/svg+xml" href="/static/img/logo.svg" />"#,
            r#"<link rel="icon" type="image/png" sizes="32x32" href="/static/img/favicon-32.png" />"#,
            r#"<link rel="apple-touch-icon" href="/static/img/apple-touch-icon.png" />"#,
        ] {
            assert!(html.contains(link), "{path} lacks {link}");
        }
    }
}

#[tokio::test]
async fn the_page_inlines_every_partial() {
    let h = Harness::new();
    let res = h.send("GET", "/", &[], Vec::new()).await;
    let body = super::testutil::parse(res).await;
    let html = body.as_str().unwrap();
    assert!(!html.contains("<!-- include "), "an include line was left");
    // The modal ids of docs/BEHAVIOR.md, B.5.1.
    for id in [
        "modal",
        "new-modal",
        "stats-modal",
        "agents-modal",
        "settings-modal",
        "proj-modal",
    ] {
        assert!(html.contains(&format!(r#" id="{id}""#)), "no #{id}");
    }
    let dir = std::path::PathBuf::from(format!("{}/static/partials", env!("CARGO_MANIFEST_DIR")));
    let mut partials = Vec::new();
    static_files(&dir, "", &mut partials);
    assert!(!partials.is_empty());
    for file in partials {
        let text = std::fs::read_to_string(dir.join(&file)).unwrap();
        assert!(html.contains(text.trim_end()), "{file} is not in the page");
    }
}

#[tokio::test]
async fn favicon_ico_is_the_embedded_icon() {
    let h = Harness::new();
    let res = h.send("GET", "/favicon.ico", &[], Vec::new()).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["content-type"], "image/x-icon");
    let want = std::fs::read(format!(
        "{}/static/img/favicon.ico",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let got = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .unwrap();
    assert_eq!(got.as_ref(), want.as_slice());
}

/// Every file under `dir`, as paths relative to it, with `/` separators.
fn static_files(dir: &std::path::Path, prefix: &str, out: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
        if entry.file_type().unwrap().is_dir() {
            static_files(&entry.path(), &format!("{name}/"), out);
        } else {
            out.push(name);
        }
    }
}

#[tokio::test]
async fn static_files_are_served_unchanged() {
    let h = Harness::new();
    let root = std::path::PathBuf::from(format!("{}/static", env!("CARGO_MANIFEST_DIR")));
    let mut files = Vec::new();
    static_files(&root, "", &mut files);
    // The module entry, a nested module, an area stylesheet, the vendored script and the logo.
    for must in [
        "js/main.js",
        "js/core.js",
        "css/base.css",
        "css/stats.css",
        "vendor/Sortable.min.js",
        "img/logo.svg",
        "img/favicon-32.png",
        "img/apple-touch-icon.png",
        "img/favicon.ico",
    ] {
        assert!(files.iter().any(|f| f == must), "{must} is not in static/");
    }
    for file in files.iter().filter(|f| f.as_str() != "index.html") {
        let path = format!("/static/{file}");
        let want_ct = match file.rsplit('.').next().unwrap() {
            "js" => "text/javascript",
            "css" => "text/css",
            "html" => "text/html",
            "svg" => "image/svg+xml",
            "png" => "image/png",
            "ico" => "image/x-icon",
            other => panic!("unexpected static file type .{other}: {file}"),
        };
        let res = h.send("GET", &path, &[], Vec::new()).await;
        assert_eq!(res.status(), StatusCode::OK, "{path}");
        assert!(
            res.headers()["content-type"]
                .to_str()
                .unwrap()
                .starts_with(want_ct),
            "{path}"
        );
        let want = std::fs::read(root.join(file)).unwrap();
        let got = axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap();
        assert_eq!(got.as_ref(), want.as_slice(), "{path}");
    }
    let (code, body) = h.get("/static/nope.js").await;
    assert_eq!(
        (code, body),
        (StatusCode::NOT_FOUND, json!({"detail": "Not Found"}))
    );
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
