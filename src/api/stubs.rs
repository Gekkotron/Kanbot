//! Routes owned by later phases: they answer 501 `{"detail": "not implemented yet"}`.

use axum::Router;
use axum::routing::{any, get, post};

use super::AppState;
use super::errors::{ApiError, ApiResult};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/mcp", any(refuse))
        .route("/api/tasks/{id}/review", post(refuse))
        .route("/api/stats", get(refuse))
        .route("/api/projects/{id}/connect", post(refuse))
        .route("/api/projects/{id}/plan-candidates", get(refuse))
        .route("/api/projects/{id}/source", get(refuse).delete(refuse))
        .route("/api/projects/{id}/source/plan-new", post(refuse))
        .route("/api/projects/{id}/source/plan-local", post(refuse))
        .route("/api/system/list-md-files", get(refuse))
        .route("/api/system/claude-auth-status", get(refuse))
        .route("/api/system/claude-auth-login", post(refuse))
        .route("/api/system/pick-folder", post(refuse))
        .route("/api/system/pick-file", post(refuse))
}

async fn refuse() -> ApiResult<()> {
    Err(ApiError::not_implemented())
}
