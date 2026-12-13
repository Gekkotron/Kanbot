//! Settings and the automation pause flag (docs/BEHAVIOR.md, B.2.3).

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use super::AppState;
use super::actor::resolve_actor;
use super::errors::{ApiError, ApiJson, ApiResult, check_range};
use crate::domain::settings::Settings;
use crate::load::LoadGate;
use crate::store::settings as store_settings;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/settings", get(get_settings).patch(patch_settings))
        .route("/api/automation/status", get(automation_status))
        .route("/api/automation/pause", post(automation_pause))
}

/// The highest `max_load` accepted (`0` turns the load hold off).
pub const MAX_LOAD_LIMIT: i64 = 1000;

/// The settings as the API shows them; `max_load` is the limit in force (`load`).
pub fn settings_public(s: &Settings, load: &LoadGate) -> Value {
    json!({
        "max_workers_total": s.max_workers_total,
        "max_workers_per_project": s.max_workers_per_project,
        "max_reviewers": s.max_reviewers,
        "max_load": load.max_load(s),
        "usage_hold_5h": s.usage_hold_5h,
        "usage_hold_week": s.usage_hold_week,
        "usage_pace": s.usage_pace,
        "autopilot_enabled": s.autopilot_enabled,
        "auto_update": s.auto_update,
        "auto_agents": s.auto_agents,
        "auto_agents_max": s.auto_agents_max,
    })
}

#[utoipa::path(get, path = "/api/settings", responses((status = 200, description = "Limits and the autopilot switch")))]
pub async fn get_settings(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    state
        .blocking(|st| {
            let s = st.store.read(store_settings::current)?;
            Ok(Json(settings_public(&s, &st.load)))
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingsUpdate {
    max_workers_total: Option<i64>,
    max_workers_per_project: Option<i64>,
    max_reviewers: Option<i64>,
    max_load: Option<i64>,
    usage_hold_5h: Option<i64>,
    usage_hold_week: Option<i64>,
    usage_pace: Option<bool>,
    autopilot_enabled: Option<bool>,
    auto_update: Option<bool>,
    auto_agents: Option<bool>,
    auto_agents_max: Option<i64>,
}

/// The highest `auto_agents_max` accepted.
pub const AUTO_AGENTS_LIMIT: i64 = 50;

#[utoipa::path(patch, path = "/api/settings", responses((status = 200, description = "The new settings"), (status = 403, description = "An agent changing auto_update")))]
pub async fn patch_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    ApiJson(req): ApiJson<SettingsUpdate>,
) -> ApiResult<Json<Value>> {
    // Turning the automatic update on or off is a person's call, as updating is.
    if req.auto_update.is_some() && resolve_actor(&headers, &state.cfg)? != state.cfg.default_actor
    {
        return Err(ApiError::status(
            StatusCode::FORBIDDEN,
            super::system_update::AGENT_REFUSED,
        ));
    }
    let limits = [
        ("max_workers_total", req.max_workers_total),
        ("max_workers_per_project", req.max_workers_per_project),
        ("max_reviewers", req.max_reviewers),
    ];
    for (name, v) in limits {
        if let Some(v) = v {
            check_range("body", name, v, 1, 20)?;
        }
    }
    if let Some(v) = req.max_load {
        check_range("body", "max_load", v, 0, MAX_LOAD_LIMIT)?;
    }
    if let Some(v) = req.auto_agents_max {
        check_range("body", "auto_agents_max", v, 1, AUTO_AGENTS_LIMIT)?;
    }
    for (name, v) in [
        ("usage_hold_5h", req.usage_hold_5h),
        ("usage_hold_week", req.usage_hold_week),
    ] {
        if let Some(v) = v {
            check_range("body", name, v, 0, 100)?;
        }
    }
    state
        .blocking(move |st| {
            let before = st.store.read(store_settings::current)?;
            let mut values: Vec<(&str, i64)> = limits
                .iter()
                .filter_map(|(k, v)| v.map(|v| (*k, v)))
                .collect();
            if let Some(on) = req.autopilot_enabled {
                values.push(("autopilot_enabled", i64::from(on)));
            }
            if let Some(n) = req.max_load {
                values.push(("max_load", n));
            }
            for (k, v) in [
                ("usage_hold_5h", req.usage_hold_5h),
                ("usage_hold_week", req.usage_hold_week),
            ] {
                if let Some(n) = v {
                    values.push((k, n));
                }
            }
            if let Some(on) = req.usage_pace {
                values.push(("usage_pace", i64::from(on)));
            }
            if let Some(on) = req.auto_update {
                values.push(("auto_update", i64::from(on)));
            }
            if let Some(on) = req.auto_agents {
                values.push(("auto_agents", i64::from(on)));
            }
            if let Some(n) = req.auto_agents_max {
                values.push(("auto_agents_max", n));
            }
            let after = st.store.write(|tx| {
                store_settings::update_settings(tx, &values)?;
                store_settings::current(tx)
            })?;
            if let Some(n) = req.max_reviewers {
                st.hooks.apply_review_limit(n);
            }
            let turned_on = req.autopilot_enabled == Some(true) && !before.autopilot_enabled;
            let load_changed = after.max_load != before.max_load;
            if load_changed {
                // A new limit holds or releases at once; the review tick drains the queue.
                st.load.check(&after);
            }
            let usage_changed = after.usage_limits() != before.usage_limits();
            // The auto ceiling moves the cap's "of" even when the limits stay the same.
            let auto_changed = after.auto_agents != before.auto_agents
                || after.auto_agents_max != before.auto_agents_max;
            let caps_changed = after.max_workers_total != before.max_workers_total
                || after.max_workers_per_project != before.max_workers_per_project
                || load_changed
                || usage_changed
                || auto_changed;
            if turned_on || caps_changed {
                st.hooks.wake_dispatcher();
            }
            if usage_changed
                || auto_changed
                || req
                    .autopilot_enabled
                    .is_some_and(|on| on != before.autopilot_enabled)
            {
                st.publish(json!({"type": "autopilot"}));
            }
            Ok(Json(settings_public(&after, &st.load)))
        })
        .await
}

#[utoipa::path(get, path = "/api/automation/status", responses((status = 200, description = "Pause flag and version")))]
pub async fn automation_status(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    state
        .blocking(|st| {
            let s = st.store.read(store_settings::current)?;
            Ok(Json(json!({
                "version": st.cfg.version,
                "db": st.cfg.db_path.to_string_lossy(),
                "paused": s.automation_paused,
                "rules": {"paused": s.automation_paused},
            })))
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PauseRequest {
    #[serde(default = "yes")]
    paused: bool,
}

fn yes() -> bool {
    true
}

#[utoipa::path(post, path = "/api/automation/pause", responses((status = 200, description = "The pause flag")))]
pub async fn automation_pause(
    State(state): State<AppState>,
    ApiJson(req): ApiJson<PauseRequest>,
) -> ApiResult<Json<Value>> {
    state
        .blocking(move |st| {
            let s = st.store.write(|tx| {
                store_settings::set_paused(tx, req.paused)?;
                store_settings::current(tx)
            })?;
            Ok::<_, ApiError>(Json(json!({"ok": true, "paused": s.automation_paused})))
        })
        .await
}
