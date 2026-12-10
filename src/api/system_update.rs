//! `/api/system/update`: Kanbot updating itself from Settings › Update (docs/BEHAVIOR.md,
//! B.2.3). The update command goes through the state's [`Cmd`](crate::ext::Cmd).

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{Value, json};

use super::AppState;
use super::actor::resolve_actor;
use super::errors::{ApiError, ApiResult};
use crate::selfupdate::{LOG_FILE, StartError, describe, log_tail, plan};

/// Lines of the update log the status carries.
const TAIL_LINES: usize = 20;
const AGENT_REFUSED: &str = "only a person can update kanbot from the board";
const BUSY: &str = "an update is already running";

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/system/update", get(update_status).post(start_update))
}

fn log_path(st: &AppState) -> std::path::PathBuf {
    st.cfg.data_dir.join("logs").join(LOG_FILE)
}

#[utoipa::path(get, path = "/api/system/update", responses((status = 200, description = "The running version, where an update comes from, and the last update started by this server")))]
pub async fn update_status(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    state
        .blocking(|st| {
            let (method, source) = describe(&st.cfg.update.source());
            let run = st.updater.state();
            let log = log_path(st);
            Ok(Json(json!({
                "version": st.cfg.version,
                "started_at": st.updater.started_at,
                "method": method,
                "source": source,
                "state": run.word(),
                "exit_code": run.exit_code(),
                "log": log.to_string_lossy(),
                "log_tail": log_tail(&log, TAIL_LINES),
            })))
        })
        .await
}

#[utoipa::path(post, path = "/api/system/update", responses((status = 200, description = "Update started in the background"), (status = 403, description = "Requested by an agent"), (status = 409, description = "Already running, or no way to update")))]
pub async fn start_update(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    if resolve_actor(&headers, &state.cfg)? != state.cfg.default_actor {
        return Err(ApiError::status(StatusCode::FORBIDDEN, AGENT_REFUSED));
    }
    state
        .blocking(|st| {
            let plan =
                plan(&st.cfg.update).map_err(|msg| ApiError::status(StatusCode::CONFLICT, msg))?;
            let log = log_path(st);
            let pid = st
                .updater
                .start(&*st.cmd, &plan, &log)
                .map_err(|e| match e {
                    StartError::Busy => ApiError::status(StatusCode::CONFLICT, BUSY),
                    StartError::Spawn(e) => ApiError::status(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        format!("cannot start the update: {e}"),
                    ),
                })?;
            tracing::info!(pid, method = plan.method, source = %plan.source, "update started");
            Ok(Json(json!({
                "ok": true,
                "pid": pid,
                "log": log.to_string_lossy(),
                "method": plan.method,
                "source": plan.source,
            })))
        })
        .await
}
