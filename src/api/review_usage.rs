//! `POST /api/tasks/{id}/review-usage` (Kanbot; docs/BEHAVIOR.md, B.2.3): the review runner
//! stores the tokens of one claude call. The card's sums come back in `GET /api/tasks/{id}`
//! and the stats page's `review_tokens`.

use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{Value, json};

use super::AppState;
use super::errors::{ApiJson, ApiResult};
use crate::domain::review_usage::ReviewCall;
use crate::domain::time::now_iso;
use crate::store::review_usage;

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/tasks/{id}/review-usage", post(add_review_usage))
}

#[utoipa::path(post, path = "/api/tasks/{id}/review-usage", responses((status = 201, description = "The call is stored")))]
pub async fn add_review_usage(
    State(state): State<AppState>,
    UrlPath(id): UrlPath<String>,
    ApiJson(call): ApiJson<ReviewCall>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    state
        .blocking(move |st| {
            let project = st.store.write(|tx| {
                review_usage::insert(tx, &id, &call, &now_iso())?;
                let project: String =
                    tx.query_row("SELECT project_id FROM tasks WHERE id = ?1", [&id], |r| {
                        r.get(0)
                    })?;
                Ok(project)
            })?;
            st.publish_task(&id, &project, "review_usage");
            Ok(())
        })
        .await?;
    Ok((StatusCode::CREATED, Json(json!({"ok": true}))))
}
