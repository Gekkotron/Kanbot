//! `/api/system/update`: Kanbot updating itself from Settings › Update (docs/BEHAVIOR.md,
//! B.2.3), how far the running build is behind `origin/main`, and the update tick that
//! updates by itself when idle. Every command goes through the state's
//! [`Cmd`](crate::ext::Cmd).

use std::time::{Duration, Instant};

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{Value, json};

use super::AppState;
use super::actor::resolve_actor;
use super::errors::{ApiError, ApiResult};
use crate::ext::git;
use crate::selfupdate::auto::{Moment, refusal};
use crate::selfupdate::behind::{COUNT_FRESH, Drift, FETCH_EVERY};
use crate::selfupdate::hold::HELD;
use crate::selfupdate::{LOG_FILE, RunState, Source, StartError, describe, log_tail, plan};
use crate::store::settings as store_settings;
use crate::store::workers;

/// Lines of the update log the status carries.
const TAIL_LINES: usize = 20;
/// Also refuses an agent's `auto_update` change (`PATCH /api/settings`).
pub const AGENT_REFUSED: &str = "only a person can update kanbot from the board";
const BUSY: &str = "an update is already running";

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/system/update", get(update_status).post(start_update))
}

fn log_path(st: &AppState) -> std::path::PathBuf {
    st.cfg.data_dir.join("logs").join(LOG_FILE)
}

/// How far the running build is behind `origin/main` of its checkout, counted again when
/// the last count is `max_age` old; `None` for a release install. Never fetches.
fn drift(st: &AppState, now: Instant, max_age: Duration) -> Option<Drift> {
    let env = &st.cfg.update;
    let Source::Checkout(dir) = env.source() else {
        return None;
    };
    let path = env.tool_path();
    let commit = env.commit.as_deref();
    Some(
        st.updater
            .behind
            .drift(&*st.cmd, &path, &dir, commit, now, max_age),
    )
}

fn start_error(e: StartError) -> (StatusCode, String) {
    match e {
        StartError::Busy => (StatusCode::CONFLICT, BUSY.into()),
        StartError::Spawn(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("cannot start the update: {e}"),
        ),
    }
}

/// The source checkout's branch and commit (`<branch>@<sha>`); `None` when git cannot
/// tell. A failed update is not tried again by itself until this changes.
fn checkout_state(st: &AppState, dir: &std::path::Path) -> Option<String> {
    let path = st.cfg.update.tool_path();
    let branch = git::current_branch(&*st.cmd, &path, dir).ok()?;
    let head = git::head_commit(&*st.cmd, &path, dir).ok()?;
    Some(format!("{branch}@{head}"))
}

/// One pass of the update tick (`kanbot serve`, every minute): fetch `origin/main` when
/// due, count, and start the update when `auto_update` is on, automation is not paused
/// and the board is idle ([`refusal`]), then when no failed update holds it (checked last:
/// it reads the checkout). The checkout as a failure left it is recorded first, on the
/// first pass after the failure, whatever the refusal. The pid of the update it started,
/// else why it did not.
pub fn auto_tick(st: &AppState, now: Instant) -> Result<u32, String> {
    let env = &st.cfg.update;
    let Source::Checkout(dir) = env.source() else {
        return Err("updates come from GitHub Releases".into());
    };
    let log = log_path(st);
    st.updater.note_failure(&log, || checkout_state(st, &dir));
    st.updater
        .behind
        .fetch_if_due(&*st.cmd, &env.tool_path(), &dir, now);
    let drift = drift(st, now, FETCH_EVERY).unwrap_or_default();
    let s = st
        .store
        .read(store_settings::current)
        .map_err(|e| e.to_string())?;
    let (workers, jobs) = st
        .store
        .read(workers::running_work)
        .map_err(|e| e.to_string())?;
    let moment = Moment {
        enabled: s.auto_update,
        paused: s.automation_paused,
        behind: drift.behind,
        update_running: st.updater.state() == RunState::Running,
        installed: st.updater.state() == RunState::Done,
        workers,
        jobs,
        since_last: st.updater.since_last(now),
    };
    if let Some(why) = refusal(&moment) {
        return Err(why.into());
    }
    if st.updater.held(&log, || checkout_state(st, &dir)) {
        return Err(HELD.into());
    }
    let plan = plan(env)?;
    let pid = st
        .updater
        .start_auto(&*st.cmd, &plan, &log)
        .map_err(|e| start_error(e).1)?;
    tracing::info!(
        pid,
        behind = drift.behind,
        "update: started by itself, the board being idle and behind main"
    );
    Ok(pid)
}

#[utoipa::path(get, path = "/api/system/update", responses((status = 200, description = "The running version, where an update comes from, and the last update started by this server")))]
pub async fn update_status(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    state
        .blocking(|st| {
            let from = st.cfg.update.source();
            let (method, source) = describe(&from);
            let run = st.updater.state();
            let log = log_path(st);
            let drift = drift(st, Instant::now(), COUNT_FRESH).unwrap_or_default();
            let s = st.store.read(store_settings::current)?;
            // Only an automatic update can be held; with it off the checkout is not read.
            let held = match &from {
                Source::Checkout(dir) if s.auto_update => {
                    st.updater.held(&log, || checkout_state(st, dir))
                }
                _ => false,
            };
            Ok(Json(json!({
                "version": st.cfg.version,
                "started_at": st.updater.started_at,
                "commit": st.cfg.update.commit,
                "method": method,
                "source": source,
                "behind": drift.behind,
                "behind_checked_at": st.updater.behind.checked_at(),
                "behind_error": drift.error,
                "auto_update": s.auto_update,
                "held": held,
                "held_reason": held.then_some(HELD),
                "state": run.word(),
                "exit_code": run.exit_code(),
                "log": log.to_string_lossy(),
                "log_tail": log_tail(&log, TAIL_LINES),
            })))
        })
        .await
}

#[utoipa::path(post, path = "/api/system/update", responses((status = 200, description = "Update started in the background"), (status = 403, description = "Requested by an agent"), (status = 409, description = "Already running, or no way to update")))]
pub async fn start_update(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    if resolve_actor(&headers, &state.cfg)? != state.cfg.default_actor {
        return Err(ApiError::status(StatusCode::FORBIDDEN, AGENT_REFUSED));
    }
    state
        .blocking(|st| {
            let plan =
                plan(&st.cfg.update).map_err(|msg| ApiError::status(StatusCode::CONFLICT, msg))?;
            let log = log_path(st);
            let pid = st.updater.start(&*st.cmd, &plan, &log).map_err(|e| {
                let (code, msg) = start_error(e);
                ApiError::status(code, msg)
            })?;
            tracing::info!(pid, method = plan.method, source = %plan.source, "update started");
            Ok(Json(json!({
                "ok": true,
                "pid": pid,
                "log": log.to_string_lossy(),
                "method": plan.method,
                "source": plan.source,
            })))
        })
        .await
}
