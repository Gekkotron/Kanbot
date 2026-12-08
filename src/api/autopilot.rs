//! Autopilot routes: the status of the sync and the dispatcher, and a manual run
//! (docs/BEHAVIOR.md, A.1.2).

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};

use super::AppState;
use super::errors::{ApiError, ApiResult};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/autopilot/status", get(status))
        .route("/api/autopilot/run", post(run))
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
