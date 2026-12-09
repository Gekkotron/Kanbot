//! `GET /api/stats` (docs/BEHAVIOR.md, A.3.3): read-only, computed from history and the
//! `workers` table.

use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use chrono::Utc;
use serde::Deserialize;
use serde_json::Value;

use super::AppState;
use super::errors::{ApiQuery, ApiResult};
use crate::stats::{compute, parse_tz};
use crate::store::projects;
use crate::store::stats_rows;

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/stats", get(get_stats))
}

#[derive(Deserialize)]
struct StatsQuery {
    /// Project id; every project when omitted.
    project: Option<String>,
    /// IANA time zone for "today" and the daily series; UTC when absent or unknown.
    tz: Option<String>,
}

#[utoipa::path(get, path = "/api/stats", responses((status = 200, description = "Cards finished, workers started, agent hours, PRs opened and merged per period")))]
pub async fn get_stats(
    State(state): State<AppState>,
    ApiQuery(q): ApiQuery<StatsQuery>,
) -> ApiResult<Json<Value>> {
    state
        .blocking(move |st| {
            let tz = parse_tz(q.tz.as_deref());
            let (rows, slots, table) = st.store.read(|c| {
                if let Some(p) = &q.project {
                    projects::get_required(c, p)?;
                }
                let (rows, slots) = stats_rows::load(c)?;
                let table: Vec<(String, String)> = projects::list(c, false)?
                    .into_iter()
                    .map(|p| (p.id, p.name))
                    .collect();
                Ok((rows, slots, table))
            })?;
            let body = compute(&rows, &slots, &table, Utc::now(), &tz, q.project.as_deref());
            Ok(Json(body))
        })
        .await
}
