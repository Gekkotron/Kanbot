//! Card image attachments (docs/BEHAVIOR.md, B.1.8 and B.2.3).

use axum::body::{Body, to_bytes};
use axum::extract::{DefaultBodyLimit, Path as UrlPath, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use super::AppState;
use super::actor::resolve_actor;
use super::errors::{ApiError, ApiQuery, ApiResult};
use crate::store::attachments::{self, MAX_BYTES};
use crate::store::tasks;

const OVER_LIMIT: &str = "image is over the 10 MB limit";
const FILENAME_MAX: usize = 255;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/tasks/{id}/attachments", post(add_attachment))
        .route(
            "/api/tasks/{id}/attachments/{att}",
            axum::routing::get(get_attachment).delete(delete_attachment),
        )
        .layer(DefaultBodyLimit::disable())
}

#[derive(Deserialize)]
struct AddParams {
    filename: Option<String>,
}

#[utoipa::path(post, path = "/api/tasks/{id}/attachments", responses((status = 201, description = "The attachment"), (status = 413, description = "Over 10 MB")))]
pub async fn add_attachment(
    State(state): State<AppState>,
    headers: HeaderMap,
    UrlPath(id): UrlPath<String>,
    ApiQuery(q): ApiQuery<AddParams>,
    req: Request,
) -> ApiResult<(StatusCode, Json<Value>)> {
    if q.filename
        .as_ref()
        .is_some_and(|f| f.chars().count() > FILENAME_MAX)
    {
        return Err(ApiError::invalid_field(
            "query",
            "filename",
            format!("String should have at most {FILENAME_MAX} characters"),
        ));
    }
    let declared: Option<usize> = req
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok());
    if declared.is_some_and(|n| n > MAX_BYTES) {
        return Err(ApiError::status(StatusCode::PAYLOAD_TOO_LARGE, OVER_LIMIT));
    }
    let actor = resolve_actor(&headers, &state.cfg)?;
    let data = to_bytes(req.into_body(), MAX_BYTES)
        .await
        .map_err(|_| ApiError::status(StatusCode::PAYLOAD_TOO_LARGE, OVER_LIMIT))?;
    let task_id = id.clone();
    let (att, project_id) = state
        .blocking(move |st| {
            let dir = &st.cfg.attachments_dir;
            st.store
                .write(|tx| {
                    let att = attachments::add(tx, dir, &id, &data, q.filename.as_deref(), &actor)?;
                    let card = tasks::get_required(tx, dir, &id, Some(0))?;
                    Ok((att, card.project_id))
                })
                .map_err(ApiError::from)
        })
        .await?;
    state.kick();
    state.publish_task(&task_id, &project_id, "attach");
    Ok((StatusCode::CREATED, Json(json!(att))))
}

fn missing(task: &str, att: &str) -> ApiError {
    ApiError::not_found(format!("image {att} not found on {task}"))
}

#[utoipa::path(get, path = "/api/tasks/{id}/attachments/{att}", responses((status = 200, description = "The image bytes")))]
pub async fn get_attachment(
    State(state): State<AppState>,
    UrlPath((id, att)): UrlPath<(String, String)>,
) -> ApiResult<Response> {
    let (task, att_id) = (id.clone(), att.clone());
    let found = state
        .blocking(move |st| {
            Ok(st
                .store
                .read(|c| attachments::get(c, &st.cfg.attachments_dir, &task, &att_id))?)
        })
        .await?;
    let (meta, path) = found.ok_or_else(|| missing(&id, &att))?;
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|_| missing(&id, &att))?;
    let mut res = Body::from(bytes).into_response();
    let h = res.headers_mut();
    let mime = HeaderValue::from_str(&meta.mime).unwrap_or(HeaderValue::from_static("image/png"));
    h.insert(header::CONTENT_TYPE, mime);
    h.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=31536000, immutable"),
    );
    h.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_static("inline"),
    );
    Ok(res)
}

#[utoipa::path(delete, path = "/api/tasks/{id}/attachments/{att}", responses((status = 200, description = "Image removed")))]
pub async fn delete_attachment(
    State(state): State<AppState>,
    headers: HeaderMap,
    UrlPath((id, att)): UrlPath<(String, String)>,
) -> ApiResult<Json<Value>> {
    let actor = resolve_actor(&headers, &state.cfg)?;
    let (task, att_id) = (id.clone(), att.clone());
    let project_id = state
        .blocking(move |st| {
            let dir = &st.cfg.attachments_dir;
            st.store
                .write(|tx| {
                    if !attachments::delete(tx, dir, &task, &att_id, &actor)? {
                        return Ok(None);
                    }
                    Ok(Some(
                        tasks::get_required(tx, dir, &task, Some(0))?.project_id,
                    ))
                })
                .map_err(ApiError::from)
        })
        .await?
        .ok_or_else(|| missing(&id, &att))?;
    state.kick();
    state.publish_task(&id, &project_id, "detach");
    Ok(Json(json!({"ok": true})))
}
