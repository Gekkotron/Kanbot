//! The board, snapshots and the tail kick.

use std::collections::HashMap;

use axum::extract::State;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::errors::{ApiError, ApiQuery, ApiResult, lenient_bool};
use super::{AppState, agents};
use crate::domain::status::{STATUSES, status_meta};
use crate::store::projects;
use crate::store::slots::Slot;
use crate::store::tasks::{self, ListQuery};
use crate::store::{agent_status, history, jobs, settings, snapshot};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/board", get(get_board))
        .route("/api/agents", get(agents::get_agents))
        .route("/api/snapshot", post(post_snapshot))
}

#[derive(Deserialize)]
struct BoardQuery {
    project: Option<String>,
    project_id: Option<String>,
    #[serde(default, deserialize_with = "lenient_bool")]
    include_archived: bool,
}

/// The slice of a slot the board shows on a card.
pub fn worker_public(slot: &Slot) -> Value {
    json!({
        "started": slot.started,
        "branch": slot.branch,
        "worktree": slot.worktree,
        "provider": slot.provider.as_str(),
    })
}

#[utoipa::path(get, path = "/api/board", responses((status = 200, description = "Columns, cards and the project")))]
pub async fn get_board(
    State(state): State<AppState>,
    ApiQuery(q): ApiQuery<BoardQuery>,
) -> ApiResult<Json<Value>> {
    state
        .blocking(move |st| {
            let project_id = q
                .project
                .or(q.project_id)
                .unwrap_or_else(|| st.cfg.default_project_id.clone());
            let att = &st.cfg.attachments_dir;
            st.store
                .read(|c| {
                    let project = projects::get_required(c, &project_id)?;
                    let query = ListQuery {
                        project_id: Some(&project_id),
                        include_archived: q.include_archived,
                        ..ListQuery::default()
                    };
                    let cards = tasks::list(c, att, &query)?;
                    let ids: Vec<String> = cards.iter().map(|t| t.id.clone()).collect();
                    let agents = agent_status::for_tasks(c, &ids)?;
                    let slots = crate::store::slots::running_slots(
                        c,
                        Some(std::slice::from_ref(&project_id)),
                    )?;
                    let (running, queued) = card_jobs(&jobs::list(c)?);
                    let blocks = history::latest_blocks(c, &project_id)?;
                    let paused = settings::current(c)?.automation_paused;
                    let mut by_status: Map<String, Value> = STATUSES
                        .iter()
                        .map(|s| (s.to_string(), Value::Array(Vec::new())))
                        .collect();
                    for t in &cards {
                        let mut card = json!({
                            "id": t.id,
                            "title": t.title,
                            "status": t.status,
                            "priority": t.priority,
                            "size": t.size,
                            "assignee": t.assignee,
                            "external_blocker": t.external_blocker,
                            "blockers": t.blockers,
                            "created_at": t.created_at,
                            "moved_at": t.moved_at,
                            "archived_at": t.archived_at,
                            "project_id": t.project_id,
                            "running": running.get(&t.id).cloned().unwrap_or_default(),
                            "queued": queued.get(&t.id).cloned().unwrap_or_default(),
                            "agent": agents.get(&t.id),
                            "worker": slots.get(&t.id).map(worker_public),
                            "attachments": t.attachments.len(),
                        });
                        let link = t.links.iter().find(|l| l.type_ == "pr");
                        if let Some(pr) = link {
                            card["pr_url"] = json!(pr.value);
                        }
                        let has_pr = link.is_some()
                            || agents
                                .get(&t.id)
                                .and_then(|a| a.pr_url.as_deref())
                                .is_some_and(|u| !u.is_empty());
                        if let Some(review) = &st.review
                            && review.auto_review_open(c, t, has_pr, project.auto_merge, paused)?
                        {
                            card["auto_review"] = json!(true);
                        }
                        if t.status == "blocked" {
                            card["blocked_reason"] = blocks.get(&t.id).map_or(
                                Value::Null,
                                |r| json!({"comment": r.comment, "actor": r.actor, "ts": r.ts}),
                            );
                        }
                        let col = by_status
                            .entry(t.status.clone())
                            .or_insert_with(|| json!([]));
                        if let Some(col) = col.as_array_mut() {
                            col.push(card);
                        }
                    }
                    let archived = if q.include_archived {
                        0
                    } else {
                        tasks::archived_count(c, &project_id)?
                    };
                    Ok(json!({
                        "columns": status_meta(),
                        "tasks": by_status,
                        "project": project,
                        "archived_count": archived,
                    }))
                })
                .map(Json)
                .map_err(ApiError::from)
        })
        .await
}

type PerCard = HashMap<String, Vec<Value>>;

/// Per card: names of running jobs, and queued jobs with their place in line.
fn card_jobs(list: &[jobs::Job]) -> (PerCard, PerCard) {
    let mut running = PerCard::new();
    let mut queued = PerCard::new();
    for j in list {
        if j.running {
            running
                .entry(j.task_id.clone())
                .or_default()
                .push(json!(j.rule));
        } else {
            queued
                .entry(j.task_id.clone())
                .or_default()
                .push(json!({"rule": j.rule, "position": j.position}));
        }
    }
    (running, queued)
}

#[utoipa::path(post, path = "/api/snapshot", responses((status = 200, description = "Snapshot written")))]
pub async fn post_snapshot(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    state
        .blocking(|st| {
            let dir = st.cfg.data_dir.join("snapshots");
            let path = st
                .store
                .read(|c| snapshot::save(c, &st.cfg.attachments_dir, &dir))?;
            Ok(Json(json!({"ok": true, "path": path.to_string_lossy()})))
        })
        .await
}

/// `POST /api/_kick`: wake the history tail (sent by `kanbot mcp` after each write).
#[utoipa::path(post, path = "/api/_kick", responses((status = 200, description = "Tail woken")))]
pub async fn kick(State(state): State<AppState>) -> Json<Value> {
    state.kick();
    Json(json!({"ok": true}))
}
