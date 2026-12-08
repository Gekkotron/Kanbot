//! Autopilot routes. The runner arrives with the autopilot phase; until then the status is
//! read from the settings and a run is refused.

use axum::extract::State;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};

use super::AppState;
use super::errors::{ApiError, ApiResult};
use crate::store::settings as store_settings;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/autopilot/status", get(status))
        .route("/api/autopilot/run", post(run))
        // The browser carried over from agent-kanban still posts here.
        .route("/api/autopilot/tick", post(run))
}

fn idle() -> Value {
    json!({"last_at": null, "last_result": null, "last_error": null, "running": false})
}

#[utoipa::path(get, path = "/api/autopilot/status", responses((status = 200, description = "Enabled, paused and the last sync and dispatch")))]
pub async fn status(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    state
        .blocking(|st| {
            let s = st.store.read(store_settings::current)?;
            Ok(Json(json!({
                "enabled": s.autopilot_enabled,
                "paused": s.automation_paused,
                "sync": idle(),
                "dispatch": idle(),
            })))
        })
        .await
}

#[utoipa::path(post, path = "/api/autopilot/run", responses((status = 501, description = "Not implemented yet")))]
pub async fn run() -> ApiResult<Json<Value>> {
    Err(ApiError::not_implemented())
}
