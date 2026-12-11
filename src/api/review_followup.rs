//! `POST /api/tasks/{id}/review-followup` (Kanbot, T-561; docs/BEHAVIOR.md, A.2.3): the
//! review runner files the findings still open when it merged the card's PR as one
//! follow-up card. Filed once per PR: a second call answers with the first card.

use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{Value, json};

use super::AppState;
use super::actor::resolve_actor;
use super::errors::{ApiJson, ApiResult};
use crate::domain::followup::FollowUp;
use crate::store::followup;

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/tasks/{id}/review-followup", post(file_followup))
}

#[utoipa::path(post, path = "/api/tasks/{id}/review-followup", responses(
    (status = 201, description = "The follow-up card is filed: {id, created: true}"),
    (status = 200, description = "One was filed before for this PR: {id, created: false}"),
    (status = 400, description = "A bad pr_url, no findings, or no finding with a summary \
(a blank file is a PR-wide finding; a blank summary is left out)"),
    (status = 404, description = "No such card"),
))]
pub async fn file_followup(
    State(state): State<AppState>,
    UrlPath(id): UrlPath<String>,
    headers: HeaderMap,
    ApiJson(req): ApiJson<FollowUp>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let actor = resolve_actor(&headers, &state.cfg)?;
    let (card, created) = state
        .blocking(move |st| Ok(st.store.write(|tx| followup::file(tx, &id, &req, &actor))?))
        .await?;
    if !created {
        return Ok((StatusCode::OK, Json(json!({"id": card, "created": false}))));
    }
    state.kick();
    Ok((
        StatusCode::CREATED,
        Json(json!({"id": card, "created": true})),
    ))
}
