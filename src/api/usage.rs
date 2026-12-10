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
use crate::usage::running_agents;

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/usage", get(get_usage))
}

#[utoipa::path(get, path = "/api/usage", responses((status = 200, description = "The Claude usage gate: windows, hold, forecast, agent cap, error")))]
pub async fn get_usage(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    state
        .blocking(|st| {
            let (s, agents) = st
                .store
                .read(|c| Ok((store_settings::current(c)?, running_agents(c)?)))?;
            st.usage.asked();
            st.usage.refresh(&s, agents);
            Ok(Json(st.usage.public(&s)))
        })
        .await
}
