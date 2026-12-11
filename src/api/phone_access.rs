//! `/api/phone-access*`: Settings › Phone access (docs/BEHAVIOR.md, B.7). Served on the
//! loopback listener only; the LAN listener answers 404, so the token and the QR code never
//! leave this machine and a phone cannot turn phone access off or rotate it.

use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;

use super::AppState;
use super::actor::resolve_actor;
use super::errors::{ApiError, ApiJson, ApiResult};
use crate::phone::{Status, qr};

const AGENT_REFUSED: &str = "only a person can change phone access";
const NOT_LISTENING: &str = "phone access is not listening";

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/phone-access",
            get(get_phone_access).patch(patch_phone_access),
        )
        .route("/api/phone-access/qr.svg", get(get_qr))
        .route("/api/phone-access/rotate", post(rotate_phone_access))
}

/// Phone access changes are a person's decision, like Update Kanbot: an agent (an
/// `X-Kanban-Actor` header, or the HTTP MCP bridge) is refused.
fn person_only(headers: &HeaderMap, state: &AppState) -> ApiResult<()> {
    if resolve_actor(headers, &state.cfg)? != state.cfg.default_actor {
        return Err(ApiError::status(StatusCode::FORBIDDEN, AGENT_REFUSED));
    }
    Ok(())
}

#[utoipa::path(get, path = "/api/phone-access", responses((status = 200, description = "Phone access: on or off, the pairing URL, the LAN address, the last error")))]
pub async fn get_phone_access(State(state): State<AppState>) -> impl IntoResponse {
    // The answer holds the token: no cache keeps it.
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(state.phone.status()),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Toggle {
    enabled: bool,
}

#[utoipa::path(patch, path = "/api/phone-access", responses((status = 200, description = "The new state"), (status = 403, description = "Requested by an agent"), (status = 409, description = "The board does not listen on loopback with a fixed port")))]
pub async fn patch_phone_access(
    State(state): State<AppState>,
    headers: HeaderMap,
    ApiJson(req): ApiJson<Toggle>,
) -> ApiResult<Json<Status>> {
    person_only(&headers, &state)?;
    state
        .blocking(move |st| {
            let status = if req.enabled {
                st.phone.turn_on(st)?
            } else {
                st.phone.turn_off(st)?
            };
            Ok(Json(status))
        })
        .await
}

#[utoipa::path(post, path = "/api/phone-access/rotate", responses((status = 200, description = "A new pairing code; paired phones are disconnected"), (status = 403, description = "Requested by an agent"), (status = 409, description = "Phone access is off")))]
pub async fn rotate_phone_access(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<Json<Status>> {
    person_only(&headers, &state)?;
    state.blocking(|st| Ok(Json(st.phone.rotate(st)?))).await
}

#[utoipa::path(get, path = "/api/phone-access/qr.svg", responses((status = 200, description = "The pairing URL as an SVG QR code"), (status = 409, description = "Phone access is not listening")))]
pub async fn get_qr(State(state): State<AppState>) -> ApiResult<Response> {
    let url = state
        .phone
        .status()
        .url
        .ok_or_else(|| ApiError::status(StatusCode::CONFLICT, NOT_LISTENING))?;
    let svg = qr::svg(&url).map_err(|e| ApiError::status(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let mut res = svg.into_response();
    let headers = res.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("image/svg+xml"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(res)
}
