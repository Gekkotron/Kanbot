//! `POST /api/projects/{id}/connect`: write the project's `.mcp.json` and CLAUDE.md block
//! (docs/BEHAVIOR.md, B.2.3 and B.3.5).

use std::path::PathBuf;

use axum::extract::{Path as UrlPath, State};
use axum::routing::post;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::Value;

use super::AppState;
use super::errors::{ApiError, ApiJson, ApiResult};
use crate::mcp::connect::{self, ConnectError, Request};
use crate::store::projects;

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/projects/{id}/connect", post(connect_project))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConnectRequest {
    /// Server name in `.mcp.json`.
    alias: Option<String>,
    /// `KANBAN_ACTOR` (default: keep the existing one, else `claude`).
    actor: Option<String>,
}

#[utoipa::path(post, path = "/api/projects/{id}/connect", responses((status = 200, description = "What was written")))]
pub async fn connect_project(
    State(state): State<AppState>,
    UrlPath(id): UrlPath<String>,
    ApiJson(req): ApiJson<ConnectRequest>,
) -> ApiResult<Json<Value>> {
    state
        .blocking(move |st| {
            let project = st.store.read(|c| projects::get_required(c, &id))?;
            let Some(path) = project.path else {
                return Err(ApiError::bad_request(
                    "project has no path — set a directory via PATCH /api/projects/{id}",
                ));
            };
            let request = Request {
                dir: PathBuf::from(path),
                project_id: id,
                db: st.cfg.db_path.clone(),
                alias: req.alias,
                actor: req.actor,
                ..Request::default()
            };
            let out = connect::connect(&request, &st.cfg.connect_env).map_err(|e| match e {
                ConnectError::UnknownProject(msg) => ApiError::not_found(msg),
                ConnectError::Invalid(msg) => ApiError::bad_request(msg),
            })?;
            Ok(Json(out.json))
        })
        .await
}
