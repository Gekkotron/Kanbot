//! Which provider reviews and fixes pull requests (docs/BEHAVIOR.md, A.2.11), and where the
//! follow-up card of open findings starts (A.2.3). The API keys are write-only: a response
//! only says whether one is set.

use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use super::AppState;
use super::errors::{ApiError, ApiJson, ApiResult};
use crate::config::env_var;
use crate::domain::model_id::valid_model;
use crate::domain::provider::{
    FALLBACK_VALUES, FIXER_VALUES, Fallback, Provider, REVIEWER_VALUES, WORKER_VALUES, key_is_safe,
};
use crate::domain::review_settings::{
    FOLLOWUP_VALUES, KEY_FALLBACK, KEY_FIXER, KEY_FIXER_MODEL, KEY_FOLLOWUP, KEY_GROQ, KEY_NVIDIA,
    KEY_REVIEWER, KEY_REVIEWER_MODEL, ReviewSettings, parse_followup_status,
};
use crate::domain::worker_settings::{KEY_WORKER, KEY_WORKER_MODEL, WorkerSettings};
use crate::store::settings as store_settings;

pub fn routes() -> Router<AppState> {
    Router::new().route(
        "/api/settings/review",
        get(get_review_settings).patch(patch_review_settings),
    )
}

const MAX_MODEL_CHARS: usize = 200;
/// Refusal of a worker model that cannot follow `--model` (the filter of
/// `KANBAN_WORKER_MODELS`).
const WORKER_MODEL_VALUES: &str =
    "worker_model must not start with - or contain spaces or control characters";
const MAX_KEY_CHARS: usize = 500;

/// A key is set when the board stores one or the server's environment has one.
fn key_set(stored: &Option<String>, p: Provider) -> bool {
    stored.is_some() || p.key_env().and_then(env_var).is_some()
}

fn public(s: &ReviewSettings, w: &WorkerSettings) -> Value {
    let providers: Vec<Value> = Provider::ALL
        .iter()
        .map(|p| {
            json!({
                "id": p.as_str(),
                "name": p.name(),
                "kind": if p.is_agent() { "agent" } else { "api" },
                "default_model": p.default_model(),
                "models": p.suggested_models(),
            })
        })
        .collect();
    json!({
        "reviewer": s.reviewer.as_str(),
        "reviewer_model": s.reviewer_model,
        "fixer": s.fixer.as_str(),
        "fixer_model": s.fixer_model,
        "worker": w.provider.as_str(),
        "worker_model": w.model,
        "fallback": s.fallback.as_str(),
        "followup_status": s.followup_status,
        "keys": {
            "groq": key_set(&s.groq_key, Provider::Groq),
            "nvidia": key_set(&s.nvidia_key, Provider::Nvidia),
        },
        "providers": providers,
    })
}

#[utoipa::path(get, path = "/api/settings/review", responses((status = 200, description = "The reviewer, the fixer, the fallback, the follow-up column, which keys are set and the providers")))]
pub async fn get_review_settings(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    state
        .blocking(|st| {
            let (review, worker) = st.store.read(|c| {
                Ok((
                    store_settings::review_settings(c)?,
                    store_settings::worker_settings(c)?,
                ))
            })?;
            Ok(Json(public(&review, &worker)))
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewSettingsUpdate {
    reviewer: Option<String>,
    reviewer_model: Option<String>,
    fixer: Option<String>,
    fixer_model: Option<String>,
    worker: Option<String>,
    worker_model: Option<String>,
    fallback: Option<String>,
    followup_status: Option<String>,
    groq_api_key: Option<String>,
    nvidia_api_key: Option<String>,
}

fn model(v: &str) -> ApiResult<&str> {
    let v = v.trim();
    if v.chars().count() > MAX_MODEL_CHARS {
        return Err(ApiError::bad_request(format!(
            "model is longer than {MAX_MODEL_CHARS} characters"
        )));
    }
    Ok(v)
}

fn api_key(v: &str) -> ApiResult<&str> {
    let v = v.trim();
    if v.chars().count() > MAX_KEY_CHARS {
        return Err(ApiError::bad_request(format!(
            "API key is longer than {MAX_KEY_CHARS} characters"
        )));
    }
    if !v.is_empty() && !key_is_safe(v) {
        return Err(ApiError::bad_request(
            "API key must not contain spaces, quotes or control characters",
        ));
    }
    Ok(v)
}

#[utoipa::path(patch, path = "/api/settings/review", responses(
    (status = 200, description = "The new settings, as the GET route shows them"),
    (status = 400, description = "An unknown provider, worker or fallback, or a value that is too long"),
))]
pub async fn patch_review_settings(
    State(state): State<AppState>,
    ApiJson(req): ApiJson<ReviewSettingsUpdate>,
) -> ApiResult<Json<Value>> {
    let mut rows: Vec<(&'static str, String)> = Vec::new();
    if let Some(v) = &req.reviewer {
        let p = Provider::parse(v).ok_or_else(|| ApiError::bad_request(REVIEWER_VALUES))?;
        rows.push((KEY_REVIEWER, p.as_str().to_string()));
    }
    if let Some(v) = &req.fixer {
        let p = Provider::parse(v)
            .filter(|p| p.is_agent())
            .ok_or_else(|| ApiError::bad_request(FIXER_VALUES))?;
        rows.push((KEY_FIXER, p.as_str().to_string()));
    }
    if let Some(v) = &req.fallback {
        let f = Fallback::parse(v).ok_or_else(|| ApiError::bad_request(FALLBACK_VALUES))?;
        rows.push((KEY_FALLBACK, f.as_str().to_string()));
    }
    if let Some(v) = &req.followup_status {
        let s = parse_followup_status(v).ok_or_else(|| ApiError::bad_request(FOLLOWUP_VALUES))?;
        rows.push((KEY_FOLLOWUP, s.to_string()));
    }
    let new_worker = match &req.worker {
        Some(v) => Some(
            Provider::parse(v)
                .filter(|p| p.is_agent())
                .ok_or_else(|| ApiError::bad_request(WORKER_VALUES))?,
        ),
        None => None,
    };
    if let Some(p) = new_worker {
        rows.push((KEY_WORKER, p.as_str().to_string()));
    }
    if let Some(v) = &req.worker_model
        && !v.trim().is_empty()
        && !valid_model(v.trim())
    {
        return Err(ApiError::bad_request(WORKER_MODEL_VALUES));
    }
    for (key, v) in [
        (KEY_REVIEWER_MODEL, &req.reviewer_model),
        (KEY_FIXER_MODEL, &req.fixer_model),
        (KEY_WORKER_MODEL, &req.worker_model),
    ] {
        if let Some(v) = v {
            rows.push((key, model(v)?.to_string()));
        }
    }
    for (key, v) in [
        (KEY_GROQ, &req.groq_api_key),
        (KEY_NVIDIA, &req.nvidia_api_key),
    ] {
        if let Some(v) = v {
            rows.push((key, api_key(v)?.to_string()));
        }
    }
    state
        .blocking(move |st| {
            let (review, worker) = st.store.write(|tx| {
                let mut rows = rows.clone();
                // A model belongs to its agent: switching agents clears it unless one is given.
                if let Some(p) = new_worker
                    && store_settings::worker_settings(tx)?.provider != p
                    && !rows.iter().any(|(k, _)| *k == KEY_WORKER_MODEL)
                {
                    rows.push((KEY_WORKER_MODEL, String::new()));
                }
                let rows: Vec<(&str, Option<&str>)> =
                    rows.iter().map(|(k, v)| (*k, Some(v.as_str()))).collect();
                store_settings::set_text_settings(tx, &rows)?;
                Ok((
                    store_settings::review_settings(tx)?,
                    store_settings::worker_settings(tx)?,
                ))
            })?;
            Ok(Json(public(&review, &worker)))
        })
        .await
}
