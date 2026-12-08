//! `POST /api/tasks/{id}/review`: start or queue the review of a card (docs/BEHAVIOR.md,
//! A.2.1).

use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{Value, json};

use super::AppState;
use super::errors::{ApiError, ApiResult};
use crate::review::queue::Submitted;
use crate::review::{Mode, REVIEW_RULE};
use crate::store::{jobs, tasks};

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/tasks/{id}/review", post(review_task))
}

const ALREADY: &str = "a review is already queued or running for this card";

#[utoipa::path(post, path = "/api/tasks/{id}/review", responses(
    (status = 200, description = "The review was started or queued"),
    (status = 404, description = "No such card"),
    (status = 409, description = "The card cannot be reviewed now; the detail says why"),
))]
pub async fn review_task(
    State(state): State<AppState>,
    UrlPath(id): UrlPath<String>,
) -> ApiResult<Json<Value>> {
    state
        .blocking(move |st| {
            let svc = st.review.clone().ok_or_else(|| {
                ApiError::status(StatusCode::SERVICE_UNAVAILABLE, "review queue not started")
            })?;
            let task = st
                .store
                .read(|c| tasks::get_required(c, &st.cfg.attachments_dir, &id, Some(0)))?;
            if let Some(reason) = st.store.read(|c| svc.refusal(c, &task))? {
                return Err(ApiError::status(StatusCode::CONFLICT, reason));
            }
            let submitted = svc.submit_review(&task, Mode::Button)?;
            let mut result = "Review started".to_string();
            let mut queued = Value::Null;
            match submitted {
                Submitted::Started => {}
                Submitted::AlreadyRunning | Submitted::AlreadyQueued => {
                    return Err(ApiError::status(StatusCode::CONFLICT, ALREADY));
                }
                Submitted::MaxRuns(runs) => {
                    result = format!("review: max_runs reached ({runs} runs), card blocked");
                }
                Submitted::Queued => {
                    let mine = st
                        .store
                        .read(jobs::list)?
                        .into_iter()
                        .find(|j| j.task_id == id && j.rule == REVIEW_RULE && !j.running);
                    if let Some(job) = mine {
                        let ahead = job.position.unwrap_or(1) - 1;
                        result = format!(
                            "Review queued: waiting for a free reviewer slot{}",
                            if ahead > 0 {
                                format!(" ({ahead} ahead of it)")
                            } else {
                                " (next in line)".to_string()
                            }
                        );
                        queued = json!({"rule": job.rule, "position": job.position});
                    }
                }
            }
            Ok(Json(
                json!({"ok": true, "result": result, "queued": queued}),
            ))
        })
        .await
}
