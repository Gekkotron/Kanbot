//! Card links, blockers and the worker's agent status (docs/BEHAVIOR.md, B.2.3).

use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use super::AppState;
use super::actor::resolve_actor;
use super::errors::{ApiError, ApiJson, ApiResult};
use crate::store::agent_status::{self, NewAgentStatus};
use crate::store::task_ops;
use crate::store::tasks;
use crate::store::{blockers, tasks::require_exists};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/tasks/{id}/links", post(add_link))
        .route("/api/tasks/{id}/blockers", post(set_blockers))
        .route(
            "/api/tasks/{id}/agent-status",
            put(put_agent_status).delete(delete_agent_status),
        )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LinkRequest {
    #[serde(rename = "type")]
    type_: String,
    value: String,
}

#[utoipa::path(post, path = "/api/tasks/{id}/links", responses((status = 201, description = "Link added or already there")))]
pub async fn add_link(
    State(state): State<AppState>,
    UrlPath(id): UrlPath<String>,
    ApiJson(req): ApiJson<LinkRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let added = state
        .blocking(move |st| {
            let added = st
                .store
                .write(|tx| task_ops::add_link(tx, &id, &req.type_, &req.value))?;
            if added {
                let card = st
                    .store
                    .read(|c| tasks::get_required(c, &st.cfg.attachments_dir, &id, Some(0)))?;
                st.publish_task(&id, &card.project_id, "link");
                // A PR link on a Testing card counts like a move to Testing: a green worker
                // status starts the review now, otherwise GitHub's CI is read.
                if req.type_ == "pr" && card.status == "testing" && !st.hooks.maybe_auto_review(&id)
                {
                    st.hooks.check_github_soon(&id);
                }
            }
            Ok(added)
        })
        .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({"ok": true, "added": added})),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BlockersRequest {
    blocker_ids: Vec<String>,
}

#[utoipa::path(post, path = "/api/tasks/{id}/blockers", responses((status = 200, description = "The stored blockers")))]
pub async fn set_blockers(
    State(state): State<AppState>,
    headers: HeaderMap,
    UrlPath(id): UrlPath<String>,
    ApiJson(req): ApiJson<BlockersRequest>,
) -> ApiResult<Json<Value>> {
    let actor = resolve_actor(&headers, &state.cfg)?;
    let stored = state
        .blocking(move |st| {
            Ok(st
                .store
                .write(|tx| blockers::set(tx, &id, &req.blocker_ids, &actor))?)
        })
        .await?;
    state.kick();
    Ok(Json(json!({"ok": true, "blockers": stored})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AgentStatusIn {
    state: String,
    detail: Option<String>,
    worktree: Option<String>,
    pr_url: Option<String>,
    pr_number: Option<i64>,
    #[serde(default = "no_ci")]
    ci: String,
}

fn no_ci() -> String {
    "none".into()
}

#[utoipa::path(put, path = "/api/tasks/{id}/agent-status", responses((status = 200, description = "The agent status")))]
pub async fn put_agent_status(
    State(state): State<AppState>,
    headers: HeaderMap,
    UrlPath(id): UrlPath<String>,
    ApiJson(req): ApiJson<AgentStatusIn>,
) -> ApiResult<Json<Value>> {
    let source = resolve_actor(&headers, &state.cfg)?;
    let status = state
        .blocking(move |st| {
            let new = NewAgentStatus {
                state: req.state,
                detail: req.detail,
                worktree: req.worktree,
                pr_url: req.pr_url,
                pr_number: req.pr_number,
                ci: req.ci,
            };
            let status = st
                .store
                .write(|tx| agent_status::set(tx, &id, &new, &source))?;
            st.publish(json!({"type": "agent", "id": id}));
            st.hooks.maybe_auto_review(&id);
            Ok(status)
        })
        .await?;
    Ok(Json(json!(status)))
}

#[utoipa::path(delete, path = "/api/tasks/{id}/agent-status", responses((status = 200, description = "Agent status removed")))]
pub async fn delete_agent_status(
    State(state): State<AppState>,
    UrlPath(id): UrlPath<String>,
) -> ApiResult<Json<Value>> {
    let deleted = state
        .blocking(move |st| {
            let deleted = st.store.write(|tx| {
                require_exists(tx, &id)?;
                agent_status::clear(tx, &id)
            })?;
            st.publish(json!({"type": "agent", "id": id}));
            Ok::<_, ApiError>(deleted)
        })
        .await?;
    Ok(Json(json!({"ok": true, "deleted": deleted})))
}
