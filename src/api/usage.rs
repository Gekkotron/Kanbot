//! `GET /api/usage`: the Claude subscription usage gate (docs/BEHAVIOR.md, A.1.6). It marks
//! the board as looking, reads the usage first when the last read is old enough, and answers
//! with the same object `GET /api/agents` shows in `usage`.

use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use serde_json::Value;

use super::AppState;
use super::errors::ApiResult;
use crate::store::settings as store_settings;

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/usage", get(get_usage))
}

#[utoipa::path(get, path = "/api/usage", responses((status = 200, description = "The Claude usage gate: windows, hold, pace cap, error")))]
pub async fn get_usage(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    state
        .blocking(|st| {
            let s = st.store.read(store_settings::current)?;
            st.usage.asked();
            st.usage.refresh(&s);
            Ok(Json(st.usage.public(&s)))
        })
        .await
}
