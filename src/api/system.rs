//! `/api/system/*`: the `claude` login helpers and the native pickers (docs/BEHAVIOR.md,
//! B.2.3). Every external program goes through the state's [`Cmd`](crate::ext::Cmd).

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use super::AppState;
use super::errors::{ApiError, ApiQuery, ApiResult};
use crate::ext::claude_auth::{auth_login, auth_status, find_bin};
use crate::ext::picker::{self, Pick, Unsupported};

const NOT_FOUND: &str = "claude binary not found";
const LOGIN_LOG: &str = "claude-auth-login.log";
const LOGIN_NOTE: &str = "Open the browser if it does not launch automatically and finish OAuth.";

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/system/claude-auth-status", get(claude_auth_status))
        .route("/api/system/claude-auth-login", post(claude_auth_login))
        .route("/api/system/pick-folder", post(pick_folder))
        .route("/api/system/pick-file", post(pick_file))
}

#[utoipa::path(get, path = "/api/system/claude-auth-status", responses((status = 200, description = "Whether the claude CLI is installed and logged in")))]
pub async fn claude_auth_status(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    state
        .blocking(|st| {
            let Some(bin) = find_bin(&*st.cmd, &st.cfg.claude) else {
                return Ok(Json(json!({"available": false, "reason": NOT_FOUND})));
            };
            Ok(Json(auth_status(&*st.cmd, &bin)))
        })
        .await
}

#[utoipa::path(post, path = "/api/system/claude-auth-login", responses((status = 200, description = "Login started")))]
pub async fn claude_auth_login(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    state
        .blocking(|st| {
            let Some(bin) = find_bin(&*st.cmd, &st.cfg.claude) else {
                return Err(ApiError::not_found(NOT_FOUND));
            };
            let log = st.cfg.data_dir.join("logs").join(LOGIN_LOG);
            let pid = auth_login(&*st.cmd, &bin, &log)
                .map_err(|e| ApiError::status(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
            Ok(Json(json!({
                "ok": true, "pid": pid, "log": log.to_string_lossy(), "note": LOGIN_NOTE
            })))
        })
        .await
}

fn picked(result: Result<Pick, Unsupported>) -> ApiResult<Json<Value>> {
    match result {
        Ok(Pick::Chosen(path)) => Ok(Json(json!({"path": path, "cancelled": false}))),
        Ok(Pick::Cancelled) => Ok(Json(json!({"path": null, "cancelled": true}))),
        Ok(Pick::TimedOut) => Ok(Json(
            json!({"path": null, "cancelled": true, "reason": "timeout"}),
        )),
        Err(Unsupported(msg)) => Err(ApiError::status(StatusCode::NOT_IMPLEMENTED, msg)),
    }
}

#[utoipa::path(post, path = "/api/system/pick-folder", responses((status = 200, description = "The chosen directory, or cancelled")))]
pub async fn pick_folder(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    state
        .blocking(|st| picked(picker::pick_folder(&*st.cmd, std::env::consts::OS)))
        .await
}

#[derive(Deserialize)]
struct PickFileQuery {
    #[serde(default)]
    default_location: String,
}

#[utoipa::path(post, path = "/api/system/pick-file", responses((status = 200, description = "The chosen file, or cancelled")))]
pub async fn pick_file(
    State(state): State<AppState>,
    ApiQuery(q): ApiQuery<PickFileQuery>,
) -> ApiResult<Json<Value>> {
    state
        .blocking(move |st| {
            picked(picker::pick_file(
                &*st.cmd,
                std::env::consts::OS,
                &q.default_location,
            ))
        })
        .await
}
