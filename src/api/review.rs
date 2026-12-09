//! `POST /api/tasks/{id}/review`: start or queue the review of a card (docs/BEHAVIOR.md,
//! A.2.1), and `POST /api/projects/{id}/recheck-blocked`: recheck its blocked cards (A.2.9).

use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{Value, json};

use super::AppState;
use super::actor::resolve_actor;
use super::errors::{ApiError, ApiResult};
use crate::domain::actor::is_machine_actor;
use crate::review::queue::{ReviewService, Submitted};
use crate::review::{Mode, REVIEW_RULE};
use crate::store::{jobs, tasks};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/tasks/{id}/review", post(review_task))
        .route("/api/projects/{id}/recheck-blocked", post(recheck_blocked))
}

fn review_service(st: &AppState) -> ApiResult<std::sync::Arc<ReviewService>> {
    st.review.clone().ok_or_else(|| {
        ApiError::status(StatusCode::SERVICE_UNAVAILABLE, "review queue not started")
    })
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
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    state
        .blocking(move |st| {
            let by_hand = !is_machine_actor(Some(&resolve_actor(&headers, &st.cfg)?));
            let svc = review_service(st)?;
            let task = st
                .store
                .read(|c| tasks::get_required(c, &st.cfg.attachments_dir, &id, Some(0)))?;
            if let Some(reason) = st.store.read(|c| svc.refusal(c, &task))? {
                return Err(ApiError::status(StatusCode::CONFLICT, reason));
            }
            // A person's click is a "try again": it gets a fresh run budget. An agent
            // calling the route stays capped by REVIEW_MAX_RUNS.
            let submitted = if by_hand {
                svc.submit_by_hand(&task)?
            } else {
                svc.submit_review(&task, Mode::Button)?
            };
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

#[utoipa::path(post, path = "/api/projects/{id}/recheck-blocked", responses(
    (status = 200, description = "What happened to each blocked card of the project"),
    (status = 404, description = "No such project"),
    (status = 503, description = "The review queue is not started"),
))]
pub async fn recheck_blocked(
    State(state): State<AppState>,
    UrlPath(id): UrlPath<String>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let actor = resolve_actor(&headers, &state.cfg)?;
    state
        .blocking(move |st| {
            let items = review_service(st)?.recheck_blocked(&id, &actor)?;
            Ok(Json(json!({"checked": items.len(), "items": items})))
        })
        .await
}
