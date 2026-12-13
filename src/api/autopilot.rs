//! Autopilot routes: the status of the sync and the dispatcher, a manual run
//! (docs/BEHAVIOR.md, A.1.2), and a forced start of one card (A.1.8).

use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};

use super::AppState;
use super::actor::resolve_actor;
use super::errors::{ApiError, ApiResult};
use crate::store::{projects, task_ops, tasks, workers};

/// The comment a forced start leaves on the card, by whoever asked.
pub const START_COMMENT: &str =
    "start requested: the autopilot starts this card next, regardless of the worker caps";

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/autopilot/status", get(status))
        .route("/api/autopilot/run", post(run))
        .route("/api/tasks/{id}/start", post(start_task))
}

fn not_started() -> ApiError {
    ApiError::status(
        StatusCode::SERVICE_UNAVAILABLE,
        "autopilot runner not started",
    )
}

#[utoipa::path(get, path = "/api/autopilot/status", responses((status = 200, description = "Enabled, paused and the last sync and dispatch"), (status = 503, description = "The runner is not started")))]
pub async fn status(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let runner = state.autopilot.clone().ok_or_else(not_started)?;
    state.blocking(move |_| Ok(Json(runner.status()))).await
}

#[utoipa::path(post, path = "/api/autopilot/run", responses((status = 200, description = "One sync and one dispatch pass ran"), (status = 409, description = "A pass is running, the autopilot is off or paused"), (status = 503, description = "The runner is not started")))]
pub async fn run(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let runner = state.autopilot.clone().ok_or_else(not_started)?;
    state
        .blocking(move |_| match runner.run_now() {
            Ok(result) => Ok(Json(json!({"result": result}))),
            Err(e) => Err(ApiError::status(StatusCode::CONFLICT, e.text())),
        })
        .await
}

fn conflict(detail: impl Into<String>) -> ApiError {
    ApiError::status(StatusCode::CONFLICT, detail)
}

#[utoipa::path(post, path = "/api/tasks/{id}/start", responses(
    (status = 200, description = "The dispatcher starts the card next, regardless of the worker caps"),
    (status = 404, description = "No such card"),
    (status = 409, description = "The card cannot be started now; the detail says why"),
    (status = 503, description = "The runner is not started"),
))]
pub async fn start_task(
    State(state): State<AppState>,
    headers: HeaderMap,
    UrlPath(id): UrlPath<String>,
) -> ApiResult<Json<Value>> {
    let actor = resolve_actor(&headers, &state.cfg)?;
    state
        .blocking(move |st| {
            let runner = st.autopilot.clone().ok_or_else(not_started)?;
            let task = st
                .store
                .read(|c| tasks::get_required(c, &st.cfg.attachments_dir, &id, Some(0)))?;
            if task.status != "approved" || task.archived_at.is_some() {
                let place = if task.archived_at.is_some() {
                    "the archive"
                } else {
                    task.status.as_str()
                };
                return Err(conflict(format!(
                    "only an Approved card can be started; this one is in {place}"
                )));
            }
            if runner.cfg.excluded(&task.project_id) {
                return Err(conflict("its project is excluded from the autopilot"));
            }
            let project = st
                .store
                .read(|c| projects::get_required(c, &task.project_id))?;
            if let Some(problem) =
                runner.problem_for(&project.id, project.path.as_deref(), &project.launcher)
            {
                return Err(conflict(format!(
                    "its project cannot start workers: {problem}"
                )));
            }
            let running = st.store.read(workers::running)?;
            if running.iter().any(|w| w.task_id == id) {
                return Err(conflict("this card already has a running worker"));
            }
            runner.request_start(&id).map_err(|e| conflict(e.text()))?;
            st.store
                .write(|tx| task_ops::comment(tx, &id, START_COMMENT, &actor))?;
            Ok(())
        })
        .await?;
    state.kick();
    Ok(Json(json!({"result": "start queued"})))
}
