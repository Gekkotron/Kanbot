//! `POST /api/tasks/{id}/review`: start or queue the review of a card (docs/BEHAVIOR.md,
//! A.2.1), and `POST /api/projects/{id}/recheck-blocked`: recheck its blocked cards (A.2.9).

use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use super::AppState;
use super::actor::resolve_actor;
use super::errors::{ApiError, ApiJson, ApiResult};
use crate::domain::actor::is_machine_actor;
use crate::domain::provider::{Provider, REVIEWER_VALUES};
use crate::review::manual::{MAX_BRIEF_CHARS, Replaced, Request};
use crate::review::queue::{ReviewService, Submitted};
use crate::review::{Mode, REVIEW_RULE};
use crate::store::{jobs, task_ops, tasks};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/tasks/{id}/review", post(review_task))
        .route("/api/projects/{id}/recheck-blocked", post(recheck_blocked))
}

fn review_service(st: &AppState) -> ApiResult<std::sync::Arc<ReviewService>> {
    st.review.clone().ok_or_else(|| {
        ApiError::status(StatusCode::SERVICE_UNAVAILABLE, "review queue not started")
    })
}

const ALREADY: &str = "a review is already queued or running for this card";
const PEOPLE_ONLY: &str = "only a person can force a review or run a fix";
const REVIEWER_PEOPLE_ONLY: &str = "only a person can choose the reviewer";

/// The optional body of `POST /api/tasks/{id}/review` (docs/BEHAVIOR.md, A.2.10). Absent,
/// empty or `{}`: Review & merge as before.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct ReviewBody {
    /// `merge` (default), `review` or `fix`.
    pub mode: Option<String>,
    pub force: bool,
    /// The fix brief; required for `fix`.
    pub brief: Option<String>,
    /// The reviewer of this run: claude, codex, gemini, groq or nvidia.
    pub reviewer: Option<String>,
}

impl ReviewBody {
    fn request(self) -> ApiResult<Request> {
        let mode = match self.mode.as_deref().unwrap_or("merge") {
            "merge" => Mode::Button,
            "review" => Mode::ReviewOnly,
            "fix" => Mode::Fix,
            _ => return Err(ApiError::bad_request("mode must be merge, review or fix")),
        };
        let reviewer = match self.reviewer.as_deref() {
            None => None,
            Some(r) => {
                Some(Provider::parse(r).ok_or_else(|| ApiError::bad_request(REVIEWER_VALUES))?)
            }
        };
        let brief = if mode == Mode::Fix {
            let brief = self.brief.unwrap_or_default().trim().to_string();
            if brief.is_empty() {
                return Err(ApiError::bad_request("a fix needs a brief"));
            }
            if brief.chars().count() > MAX_BRIEF_CHARS {
                return Err(ApiError::bad_request(format!(
                    "the brief is longer than {MAX_BRIEF_CHARS} characters"
                )));
            }
            Some(brief)
        } else {
            None
        };
        Ok(Request {
            mode,
            force: self.force,
            brief,
            reviewer,
        })
    }
}

#[utoipa::path(post, path = "/api/tasks/{id}/review", responses(
    (status = 200, description = "The review was started or queued"),
    (status = 400, description = "Unknown mode, or a fix without a brief"),
    (status = 403, description = "An agent asked for force or a fix"),
    (status = 404, description = "No such card"),
    (status = 409, description = "The card cannot be reviewed now; the detail says why"),
))]
pub async fn review_task(
    State(state): State<AppState>,
    UrlPath(id): UrlPath<String>,
    headers: HeaderMap,
    ApiJson(body): ApiJson<ReviewBody>,
) -> ApiResult<Json<Value>> {
    let req = body.request()?;
    state
        .blocking(move |st| {
            let actor = resolve_actor(&headers, &st.cfg)?;
            let by_hand = !is_machine_actor(Some(&actor));
            let svc = review_service(st)?;
            let task = st
                .store
                .read(|c| tasks::get_required(c, &st.cfg.attachments_dir, &id, Some(0)))?;
            if !req.is_plain() {
                return on_demand(st, &svc, &task, &req, &actor, by_hand);
            }
            if let Some(reason) = st.store.read(|c| svc.refusal(c, &task))? {
                return Err(ApiError::status(StatusCode::CONFLICT, reason));
            }
            // A person's click is a "try again": it gets a fresh run budget. An agent
            // calling the route stays capped by REVIEW_MAX_RUNS.
            let submitted = if by_hand {
                svc.submit_by_hand(&task)?
            } else {
                svc.submit_review(&task, Mode::Button)?
            };
            answer(st, &id, submitted, "Review started")
        })
        .await
}

/// Review only, Fix now, or a forced request (A.2.10). Force and fix are for people only.
fn on_demand(
    st: &AppState,
    svc: &ReviewService,
    task: &tasks::Task,
    req: &Request,
    actor: &str,
    by_hand: bool,
) -> ApiResult<Json<Value>> {
    if !by_hand && req.reviewer.is_some() {
        return Err(ApiError::status(
            StatusCode::FORBIDDEN,
            REVIEWER_PEOPLE_ONLY,
        ));
    }
    if !by_hand && (req.force || req.mode == Mode::Fix) {
        return Err(ApiError::status(StatusCode::FORBIDDEN, PEOPLE_ONLY));
    }
    if let Some(reason) = st.store.read(|c| svc.request_refusal(c, task, req))? {
        return Err(ApiError::status(StatusCode::CONFLICT, reason));
    }
    let (submitted, replaced) = svc.submit_request(task, req, by_hand)?;
    let mut started = match req.mode {
        Mode::ReviewOnly => "Review only started".to_string(),
        Mode::Fix => "Fix round started".to_string(),
        _ => "Review started".to_string(),
    };
    if let Some(r) = replaced {
        let (note, what) = match r {
            Replaced::Running => (
                "review: stopped the running review to start over",
                "running",
            ),
            Replaced::Queued => ("review: dropped the queued review to start over", "queued"),
        };
        st.store
            .write(|tx| task_ops::comment(tx, &task.id, note, actor))?;
        started = format!("{started} (replaced the {what} review)");
    }
    answer(st, &task.id, submitted, &started)
}

/// The route's answer for what `submit` did.
fn answer(st: &AppState, id: &str, submitted: Submitted, started: &str) -> ApiResult<Json<Value>> {
    let mut result = started.to_string();
    let mut queued = Value::Null;
    match submitted {
        // The route answered "started" for a spawn failure before it was told apart: kept.
        Submitted::Started | Submitted::SpawnFailed => {}
        Submitted::AlreadyRunning | Submitted::AlreadyQueued => {
            return Err(ApiError::status(StatusCode::CONFLICT, ALREADY));
        }
        Submitted::MaxRuns(runs) => {
            result = format!("review: max_runs reached ({runs} runs), card blocked");
        }
        Submitted::Queued => {
            let mine = st
                .store
                .read(jobs::list)?
                .into_iter()
                .find(|j| j.task_id == id && j.rule == REVIEW_RULE && !j.running);
            if let Some(job) = mine {
                let ahead = job.position.unwrap_or(1) - 1;
                result = format!(
                    "Review queued: waiting for a free reviewer slot{}",
                    if ahead > 0 {
                        format!(" ({ahead} ahead of it)")
                    } else {
                        " (next in line)".to_string()
                    }
                );
                queued = json!({"rule": job.rule, "position": job.position});
            }
        }
    }
    Ok(Json(
        json!({"ok": true, "result": result, "queued": queued}),
    ))
}

#[utoipa::path(post, path = "/api/projects/{id}/recheck-blocked", responses(
    (status = 200, description = "What happened to each blocked card of the project"),
    (status = 404, description = "No such project"),
    (status = 503, description = "The review queue is not started"),
))]
pub async fn recheck_blocked(
    State(state): State<AppState>,
    UrlPath(id): UrlPath<String>,
    headers: HeaderMap,
) -> ApiResult<Json<Value>> {
    let actor = resolve_actor(&headers, &state.cfg)?;
    state
        .blocking(move |st| {
            let items = review_service(st)?.recheck_blocked(&id, &actor)?;
            Ok(Json(json!({"checked": items.len(), "items": items})))
        })
        .await
}
