//! `GET /api/tasks/{id}/worker/log` (docs/BEHAVIOR.md, A.3.4): the timestamped messages
//! and tool calls of a card's current worker, read from its Claude Code session files.
//! Read-only, no subprocess.

use axum::extract::{Path as UrlPath, State};
use axum::routing::get;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use super::AppState;
use super::errors::{ApiError, ApiQuery, ApiResult, check_range};
use crate::domain::provider::Provider;
use crate::store::{tasks, workers};
use crate::worklog::{self, Log};

/// Only Claude Code's session files are read; other CLIs get an empty log and this.
const NON_CLAUDE_NOTE: &str = "The worker log is available for Claude Code workers only.";

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/tasks/{id}/worker/log", get(get_worker_log))
}

#[derive(Deserialize)]
struct LogParams {
    /// Newest entries kept, 1..=1000 (default 200).
    limit: Option<i64>,
}

#[utoipa::path(get, path = "/api/tasks/{id}/worker/log", responses(
    (status = 200, description = "The current worker's timestamped log, oldest first"),
    (status = 404, description = "Unknown card, or a card that never had a worker"),
))]
pub async fn get_worker_log(
    State(state): State<AppState>,
    UrlPath(id): UrlPath<String>,
    ApiQuery(q): ApiQuery<LogParams>,
) -> ApiResult<Json<Value>> {
    let limit = q.limit.unwrap_or(200);
    check_range("query", "limit", limit, 1, 1000)?;
    state
        .blocking(move |st| {
            let worker = st.store.read(|c| {
                tasks::get_required(c, &st.cfg.attachments_dir, &id, Some(0))?;
                workers::current(c, &id)
            })?;
            let w = worker.ok_or_else(|| ApiError::not_found(format!("{id} has no worker")))?;
            if w.provider() != Provider::Claude {
                return Ok(Json(json!({
                    "task_id": id,
                    "worktree": w.worktree,
                    "started": w.started,
                    "sessions": [],
                    "entries": [],
                    "total": 0,
                    "truncated": false,
                    "partial": false,
                    "note": NON_CLAUDE_NOTE,
                })));
            }
            let log = match (&w.worktree, &st.cfg.claude_dir) {
                (Some(wt), Some(dir)) => worklog::read(dir, wt, &w.started, limit as usize)
                    .map_err(|e| {
                        ApiError::status(
                            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                            format!("cannot read the worker's transcript: {e}"),
                        )
                    })?,
                _ => Log::default(),
            };
            let truncated = log.total > log.entries.len();
            Ok(Json(json!({
                "task_id": id,
                "worktree": w.worktree,
                "started": w.started,
                "sessions": log.sessions,
                "entries": log.entries,
                "total": log.total,
                "truncated": truncated,
                "partial": log.partial,
            })))
        })
        .await
}
