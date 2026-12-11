//! Card routes: read, history, create, patch, move, assign, archive, comment, comment edit
//! (docs/BEHAVIOR.md, B.2.3).

use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use super::AppState;
use super::actor::{guard_human_only, resolve_actor};
use super::board::worker_public;
use super::errors::{ApiError, ApiJson, ApiQuery, ApiResult, check_range};
use crate::store::comment_edit;
use crate::store::slots::running_slots;
use crate::store::task_ops::{self, NewTask, TaskPatch};
use crate::store::tasks::{self, Task};
use crate::store::{StoreError, history, projects, review_usage};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/tasks", post(create_task))
        .route("/api/tasks/{id}", get(get_task).patch(update_task))
        .route("/api/tasks/{id}/history", get(get_history))
        .route("/api/tasks/{id}/move", post(move_task))
        .route("/api/tasks/{id}/assign", post(assign_task))
        .route("/api/tasks/{id}/archive", post(archive_task))
        .route("/api/tasks/{id}/comment", post(add_comment))
        .route("/api/tasks/{id}/comment/{hid}", patch(edit_comment))
}

fn to_json(task: &Task) -> Value {
    serde_json::to_value(task).unwrap_or(Value::Null)
}

#[derive(Deserialize)]
struct GetParams {
    history_limit: Option<i64>,
}

#[utoipa::path(get, path = "/api/tasks/{id}", responses((status = 200, description = "The card with its newest history")))]
pub async fn get_task(
    State(state): State<AppState>,
    UrlPath(id): UrlPath<String>,
    ApiQuery(q): ApiQuery<GetParams>,
) -> ApiResult<Json<Value>> {
    let limit = q.history_limit.unwrap_or(200);
    check_range("query", "history_limit", limit, 0, 5000)?;
    state
        .blocking(move |st| {
            let att = &st.cfg.attachments_dir;
            let (task, slot, usage) = st.store.read(|c| {
                let task = tasks::get_required(c, att, &id, Some(limit as usize))?;
                let usage = review_usage::card_totals(c, &task.id)?;
                let slots = running_slots(c, Some(std::slice::from_ref(&task.project_id)))?;
                let known = projects::get(c, &task.project_id)?.is_some();
                let slot = known
                    .then(|| slots.get(&task.id).map(worker_public))
                    .flatten();
                Ok((task, slot, usage))
            })?;
            let mut body = to_json(&task);
            body["worker"] = slot.unwrap_or(Value::Null);
            // Kanbot: only on a card the review runner spent tokens on.
            if let Some(u) = usage {
                body["review_usage"] = serde_json::to_value(u).map_err(StoreError::from)?;
            }
            Ok(Json(body))
        })
        .await
}

#[derive(Deserialize)]
struct HistoryParams {
    limit: Option<i64>,
    before_id: Option<i64>,
}

#[utoipa::path(get, path = "/api/tasks/{id}/history", responses((status = 200, description = "One page of history")))]
pub async fn get_history(
    State(state): State<AppState>,
    UrlPath(id): UrlPath<String>,
    ApiQuery(q): ApiQuery<HistoryParams>,
) -> ApiResult<Json<Value>> {
    let limit = q.limit.unwrap_or(100);
    check_range("query", "limit", limit, 1, 1000)?;
    state
        .blocking(move |st| {
            let (items, total) = st
                .store
                .read(|c| history::page(c, &id, limit, q.before_id))?;
            let next = items
                .first()
                .filter(|h| h.id > 0 && items.len() as i64 == limit)
                .map(|h| h.id);
            Ok(Json(
                json!({"items": items, "total": total, "next_before_id": next}),
            ))
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LinkIn {
    #[serde(rename = "type")]
    type_: String,
    value: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskCreate {
    title: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    acceptance: String,
    #[serde(default = "backlog")]
    status: String,
    #[serde(default = "normal")]
    priority: String,
    #[serde(default = "medium")]
    size: String,
    assignee: Option<String>,
    external_blocker: Option<String>,
    #[serde(default)]
    links: Vec<LinkIn>,
    project_id: Option<String>,
}

fn backlog() -> String {
    "backlog".into()
}
fn normal() -> String {
    "normal".into()
}
fn medium() -> String {
    "M".into()
}

#[utoipa::path(post, path = "/api/tasks", responses((status = 201, description = "The new card")))]
pub async fn create_task(
    State(state): State<AppState>,
    headers: HeaderMap,
    ApiJson(req): ApiJson<TaskCreate>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    crate::domain::status::parse_status(&req.status)?;
    guard_human_only(&headers, &state.cfg, &req.status)?;
    let actor = resolve_actor(&headers, &state.cfg)?;
    let task = state
        .blocking(move |st| {
            let project_id = req
                .project_id
                .unwrap_or_else(|| st.cfg.default_project_id.clone());
            let known = st.store.read(|c| projects::get(c, &project_id))?;
            if known.is_none() {
                return Err(ApiError::bad_request(format!(
                    "unknown project: {project_id}"
                )));
            }
            let new = NewTask {
                title: req.title,
                status: req.status,
                priority: req.priority,
                size: req.size,
                description: req.description,
                acceptance: req.acceptance,
                assignee: req.assignee,
                external_blocker: req.external_blocker,
                links: req
                    .links
                    .iter()
                    .map(|l| json!({"type": l.type_, "value": l.value}))
                    .collect(),
                id: None,
                project_id,
            };
            Ok(st.store.write(|tx| {
                let id = task_ops::create(tx, &new, &actor)?;
                tasks::get_required(tx, &st.cfg.attachments_dir, &id, None)
            })?)
        })
        .await?;
    state.kick();
    Ok((StatusCode::CREATED, Json(to_json(&task))))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskUpdate {
    title: Option<String>,
    description: Option<String>,
    acceptance: Option<String>,
    priority: Option<String>,
    size: Option<String>,
    external_blocker: Option<String>,
}

#[utoipa::path(patch, path = "/api/tasks/{id}", responses((status = 200, description = "The updated card")))]
pub async fn update_task(
    State(state): State<AppState>,
    headers: HeaderMap,
    UrlPath(id): UrlPath<String>,
    ApiJson(req): ApiJson<TaskUpdate>,
) -> ApiResult<Json<Value>> {
    let actor = resolve_actor(&headers, &state.cfg)?;
    let patch = TaskPatch {
        title: req.title,
        priority: req.priority,
        size: req.size,
        description: req.description,
        acceptance: req.acceptance,
        external_blocker: req.external_blocker,
    };
    write_and_get(&state, id, move |tx, id| {
        task_ops::update_fields(tx, id, &patch, &actor)
    })
    .await
}

/// Run one card write and return the card (history trimmed to nothing), then kick the tail.
async fn write_and_get<F>(state: &AppState, id: String, write: F) -> ApiResult<Json<Value>>
where
    F: FnOnce(&rusqlite::Connection, &str) -> crate::store::Result<()> + Send + 'static,
{
    let task = state
        .blocking(move |st| {
            Ok(st.store.write(|tx| {
                write(tx, &id)?;
                tasks::get_required(tx, &st.cfg.attachments_dir, &id, Some(0))
            })?)
        })
        .await?;
    state.kick();
    Ok(Json(to_json(&task)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MoveRequest {
    to_status: String,
    column_order: Option<i64>,
    comment: Option<String>,
    expected_from: Option<String>,
}

#[utoipa::path(post, path = "/api/tasks/{id}/move", responses((status = 200, description = "The moved card"), (status = 409, description = "The card is not in expected_from")))]
pub async fn move_task(
    State(state): State<AppState>,
    headers: HeaderMap,
    UrlPath(id): UrlPath<String>,
    ApiJson(req): ApiJson<MoveRequest>,
) -> ApiResult<Json<Value>> {
    guard_human_only(&headers, &state.cfg, &req.to_status)?;
    let actor = resolve_actor(&headers, &state.cfg)?;
    write_and_get(&state, id, move |tx, id| {
        task_ops::move_to(
            tx,
            id,
            &req.to_status,
            &actor,
            req.comment.as_deref(),
            req.column_order,
            req.expected_from.as_deref(),
        )
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AssignRequest {
    assignee: Option<String>,
}

#[utoipa::path(post, path = "/api/tasks/{id}/assign", responses((status = 200, description = "The card")))]
pub async fn assign_task(
    State(state): State<AppState>,
    headers: HeaderMap,
    UrlPath(id): UrlPath<String>,
    ApiJson(req): ApiJson<AssignRequest>,
) -> ApiResult<Json<Value>> {
    let actor = resolve_actor(&headers, &state.cfg)?;
    write_and_get(&state, id, move |tx, id| {
        task_ops::assign(tx, id, req.assignee.as_deref(), &actor)
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ArchiveRequest {
    #[serde(default = "yes")]
    archived: bool,
    comment: Option<String>,
}

fn yes() -> bool {
    true
}

#[utoipa::path(post, path = "/api/tasks/{id}/archive", responses((status = 200, description = "The card")))]
pub async fn archive_task(
    State(state): State<AppState>,
    headers: HeaderMap,
    UrlPath(id): UrlPath<String>,
    ApiJson(req): ApiJson<ArchiveRequest>,
) -> ApiResult<Json<Value>> {
    let actor = resolve_actor(&headers, &state.cfg)?;
    write_and_get(&state, id, move |tx, id| {
        task_ops::archive(tx, id, req.archived, &actor, req.comment.as_deref())
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CommentRequest {
    #[serde(alias = "comment")]
    text: String,
}

#[utoipa::path(post, path = "/api/tasks/{id}/comment", responses((status = 201, description = "Comment added")))]
pub async fn add_comment(
    State(state): State<AppState>,
    headers: HeaderMap,
    UrlPath(id): UrlPath<String>,
    ApiJson(req): ApiJson<CommentRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let actor = resolve_actor(&headers, &state.cfg)?;
    state
        .blocking(move |st| {
            Ok(st
                .store
                .write(|tx| task_ops::comment(tx, &id, &req.text, &actor))?)
        })
        .await?;
    state.kick();
    Ok((StatusCode::CREATED, Json(json!({"ok": true}))))
}

/// Fix one's own comment within a minute of posting it, unless it already went to a worker
/// (docs/BEHAVIOR.md, B.1.5 `edit_comment`). The text changes in place, so the history tail
/// does not see it: the handler publishes the `task` message itself.
#[utoipa::path(patch, path = "/api/tasks/{id}/comment/{hid}", responses((status = 200, description = "Comment edited")))]
pub async fn edit_comment(
    State(state): State<AppState>,
    headers: HeaderMap,
    UrlPath((id, hid)): UrlPath<(String, i64)>,
    ApiJson(req): ApiJson<CommentRequest>,
) -> ApiResult<Json<Value>> {
    let actor = resolve_actor(&headers, &state.cfg)?;
    let (row, project_id) = state
        .blocking(move |st| {
            Ok(st.store.write(|tx| {
                let now = chrono::Utc::now();
                let row = comment_edit::edit_comment(tx, &id, hid, &req.text, &actor, now)?;
                let project_id: String =
                    tx.query_row("SELECT project_id FROM tasks WHERE id=?1", [&id], |r| {
                        r.get(0)
                    })?;
                Ok((row, project_id))
            })?)
        })
        .await?;
    state.publish_task(&row.task_id, &project_id, "comment_edit");
    Ok(Json(json!({"ok": true, "comment": row})))
}
