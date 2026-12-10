//! `GET /api/stats` (docs/BEHAVIOR.md, A.3.3): read-only, computed from history, the
//! `workers` table and (Kanbot) `review_usage`.

use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use chrono::Utc;
use serde::Deserialize;
use serde_json::{Value, json};

use super::AppState;
use super::errors::{ApiQuery, ApiResult};
use crate::domain::time::format_iso;
use crate::stats::{compute, parse_tz};
use crate::store::stats_rows;
use crate::store::{StoreError, projects, review_usage};

/// Cards listed in `review_tokens`, and the window they are summed over.
pub const REVIEW_TOKEN_CARDS: usize = 10;
const REVIEW_TOKEN_HOURS: i64 = 24;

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

#[utoipa::path(get, path = "/api/stats", responses((status = 200, description = "Cards finished, workers started, agent hours, PRs opened and merged per period; review tokens by card over the last 24 h")))]
pub async fn get_stats(
    State(state): State<AppState>,
    ApiQuery(q): ApiQuery<StatsQuery>,
) -> ApiResult<Json<Value>> {
    state
        .blocking(move |st| {
            let tz = parse_tz(q.tz.as_deref());
            let now = Utc::now();
            let since = format_iso(now - chrono::Duration::hours(REVIEW_TOKEN_HOURS));
            let (rows, slots, table, top) = st.store.read(|c| {
                if let Some(p) = &q.project {
                    projects::get_required(c, p)?;
                }
                let (rows, slots) = stats_rows::load(c)?;
                let table: Vec<(String, String)> = projects::list(c, false)?
                    .into_iter()
                    .map(|p| (p.id, p.name))
                    .collect();
                let top =
                    review_usage::top_cards(c, &since, q.project.as_deref(), REVIEW_TOKEN_CARDS)?;
                Ok((rows, slots, table, top))
            })?;
            let mut body = compute(&rows, &slots, &table, now, &tz, q.project.as_deref());
            // Kanbot: the cards whose reviews spent the most in the last 24 h.
            body["review_tokens"] = json!({
                "since": since,
                "cards": serde_json::to_value(top).map_err(StoreError::from)?,
            });
            Ok(Json(body))
        })
        .await
}
