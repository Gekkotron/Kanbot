//! `GET /api/tasks/{id}/worker/log` (T-425): a worker's timestamped log.

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::testutil::{Harness, keys};
use crate::domain::worker::WorkerState;
use crate::store::workers::{self, NewWorker};
use crate::worklog::transcript_dir;

const WT: &str = "/wt/kb-t-1-fix";

fn worker(h: &Harness, card: &str, started: &str, worktree: Option<&str>) {
    let mut w = NewWorker::claim(card, "default", started);
    w.state = WorkerState::Running;
    w.worktree = worktree.map(String::from);
    h.state.store.write(|tx| workers::insert(tx, &w)).unwrap();
}

fn transcript(h: &Harness, session: &str, lines: &[Value]) {
    let claude = h.state.cfg.claude_dir.clone().expect("claude dir");
    let dir = transcript_dir(&claude, WT);
    std::fs::create_dir_all(&dir).unwrap();
    let body: Vec<String> = lines.iter().map(Value::to_string).collect();
    std::fs::write(dir.join(format!("{session}.jsonl")), body.join("\n")).unwrap();
}

fn lines() -> Vec<Value> {
    vec![
        json!({"type": "user", "timestamp": "2026-12-09T10:00:01.500Z",
               "message": {"content": "You are a worker on card T-1"}}),
        json!({"type": "assistant", "timestamp": "2026-12-09T10:00:05Z",
               "message": {"content": [
                   {"type": "thinking", "thinking": "hm"},
                   {"type": "text", "text": "Reading the code."},
                   {"type": "tool_use", "name": "Bash", "input": {"command": "ls src"}}]}}),
        json!({"type": "user", "timestamp": "2026-12-09T10:00:06Z",
               "message": {"content": [{"type": "tool_result", "content": "main.rs"}]}}),
    ]
}

#[tokio::test]
async fn the_log_lists_the_workers_entries_oldest_first() {
    let h = Harness::new();
    let card = h.card("a", "in_progress");
    worker(&h, &card, "2026-12-09T10:00:00+00:00", Some(WT));
    transcript(&h, "0ae8c5d4-aaaa", &lines());
    let (code, body) = h.get(&format!("/api/tasks/{card}/worker/log")).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(
        keys(&body),
        [
            "task_id",
            "worktree",
            "started",
            "sessions",
            "entries",
            "total",
            "truncated",
            "partial"
        ]
    );
    assert_eq!(body["task_id"], json!(card));
    assert_eq!(body["worktree"], json!(WT));
    assert_eq!(body["started"], json!("2026-12-09T10:00:00+00:00"));
    assert_eq!(body["sessions"], json!(["0ae8c5d4"]));
    assert_eq!(
        (body["total"].clone(), body["truncated"].clone()),
        (json!(4), json!(false))
    );
    assert_eq!(body["partial"], json!(false));
    assert_eq!(
        body["entries"],
        json!([
            {"at": "2026-12-09T10:00:01+00:00", "session": "0ae8c5d4", "role": "user",
             "kind": "text", "tool": null, "text": "You are a worker on card T-1"},
            {"at": "2026-12-09T10:00:05+00:00", "session": "0ae8c5d4", "role": "assistant",
             "kind": "text", "tool": null, "text": "Reading the code."},
            {"at": "2026-12-09T10:00:05+00:00", "session": "0ae8c5d4", "role": "assistant",
             "kind": "tool_use", "tool": "Bash", "text": "ls src"},
            {"at": "2026-12-09T10:00:06+00:00", "session": "0ae8c5d4", "role": "user",
             "kind": "tool_result", "tool": null, "text": "main.rs"},
        ])
    );
}

#[tokio::test]
async fn log_of_a_codex_worker_has_the_note() {
    let h = Harness::new();
    let card = h.card("a", "in_progress");
    worker(&h, &card, "2026-12-09T10:00:00+00:00", Some(WT));
    h.state
        .store
        .write(|tx| {
            tx.execute("UPDATE workers SET provider='codex'", [])
                .map_err(Into::into)
        })
        .unwrap();
    transcript(&h, "0ae8c5d4", &lines());
    let (code, body) = h.get(&format!("/api/tasks/{card}/worker/log")).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    assert_eq!(
        body["note"],
        json!("The worker log is available for Claude Code workers only.")
    );
    assert_eq!(body["entries"], json!([]));
    assert_eq!(body["total"], json!(0));
    assert_eq!(body["worktree"], json!(WT));
}

#[tokio::test]
async fn limit_keeps_the_newest_entries_and_says_so() {
    let h = Harness::new();
    let card = h.card("a", "in_progress");
    worker(&h, &card, "2026-12-09T10:00:00+00:00", Some(WT));
    transcript(&h, "0ae8c5d4", &lines());
    let (code, body) = h
        .get(&format!("/api/tasks/{card}/worker/log?limit=1"))
        .await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(body["entries"].as_array().unwrap().len(), 1);
    assert_eq!(body["entries"][0]["kind"], "tool_result");
    assert_eq!(
        (body["total"].clone(), body["truncated"].clone()),
        (json!(4), json!(true))
    );
}

#[tokio::test]
async fn limit_is_checked() {
    let h = Harness::new();
    let card = h.card("a", "in_progress");
    for bad in ["0", "1001"] {
        let (code, _) = h
            .get(&format!("/api/tasks/{card}/worker/log?limit={bad}"))
            .await;
        assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY, "limit={bad}");
    }
}

#[tokio::test]
async fn entries_from_before_the_current_worker_started_are_left_out() {
    let h = Harness::new();
    let card = h.card("a", "in_progress");
    worker(&h, &card, "2026-12-08T09:00:00+00:00", Some(WT));
    worker(&h, &card, "2026-12-09T10:00:05+00:00", Some(WT));
    transcript(&h, "0ae8c5d4", &lines());
    let (_, body) = h.get(&format!("/api/tasks/{card}/worker/log")).await;
    assert_eq!(body["started"], json!("2026-12-09T10:00:05+00:00"));
    assert_eq!(body["total"], json!(3));
}

#[tokio::test]
async fn no_transcript_yet_is_an_empty_log() {
    let h = Harness::new();
    let card = h.card("a", "analyst");
    worker(&h, &card, "2026-12-09T10:00:00+00:00", Some(WT));
    let (code, body) = h.get(&format!("/api/tasks/{card}/worker/log")).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(body["entries"], json!([]));
    assert_eq!(body["sessions"], json!([]));
    assert_eq!(body["total"], json!(0));
}

#[tokio::test]
async fn a_worker_without_a_worktree_yet_is_an_empty_log() {
    let h = Harness::new();
    let card = h.card("a", "analyst");
    worker(&h, &card, "2026-12-09T10:00:00+00:00", None);
    let (code, body) = h.get(&format!("/api/tasks/{card}/worker/log")).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(body["worktree"], Value::Null);
    assert_eq!(body["entries"], json!([]));
}

#[tokio::test]
async fn an_unknown_card_or_a_card_without_a_worker_is_404() {
    let h = Harness::new();
    let (code, body) = h.get("/api/tasks/T-999/worker/log").await;
    assert_eq!(code, StatusCode::NOT_FOUND);
    assert_eq!(body, json!({"detail": "task T-999 not found"}));
    let card = h.card("a", "backlog");
    let (code, body) = h.get(&format!("/api/tasks/{card}/worker/log")).await;
    assert_eq!(code, StatusCode::NOT_FOUND);
    assert_eq!(body, json!({"detail": format!("{card} has no worker")}));
}
