//! `GET /api/agents`: workers in their slots, the board's own jobs, and why new work waits
//! for the load to drop or the Claude usage to fall (docs/BEHAVIOR.md, A.3.1). Read-only, no
//! subprocess.

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::State;
use chrono::{Duration, Utc};
use serde_json::{Value, json};

use super::AppState;
use super::errors::{ApiError, ApiResult};
use crate::domain::agent::{NEEDS_ME_STALE_SECONDS, needs_person};
use crate::domain::time::format_iso;
use crate::store::agent_status::{self, AgentStatus};
use crate::store::slots::running_slots;
use crate::store::{jobs, projects, tasks};
use crate::usage_gates::Snapshot;

/// The worker's agent state asks for a person and the status is fresh.
fn needs_me(agent: &Option<AgentStatus>, stale: bool) -> bool {
    !stale
        && agent
            .as_ref()
            .is_some_and(|a| needs_person(&a.state, a.detail.as_deref()))
}

#[utoipa::path(get, path = "/api/agents", responses((status = 200, description = "Workers, jobs and counts")))]
pub async fn get_agents(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    state
        .blocking(|st| {
            // The board looks: keep the usage fresh. Nothing is read here.
            st.usage.asked();
            let body = st
                .store
                .read(|c| {
                    let projects = projects::list(c, false)?;
                    let ids: Vec<String> = projects.iter().map(|p| p.id.clone()).collect();
                    let snap = Snapshot::read(c)?;
                    let slots = running_slots(c, Some(&ids))?;
                    let task_ids: Vec<String> = slots.keys().cloned().collect();
                    let agents = agent_status::for_tasks(c, &task_ids)?;
                    let cutoff = format_iso(Utc::now() - Duration::seconds(NEEDS_ME_STALE_SECONDS));
                    let mut workers: Vec<(bool, Value)> = slots
                        .values()
                        .map(|w| {
                            let agent = agents.get(&w.task_id).cloned();
                            let stale = agent.as_ref().is_some_and(|a| a.updated_at < cutoff);
                            let me = needs_me(&agent, stale);
                            let name = projects
                                .iter()
                                .find(|p| p.id == w.project_id)
                                .map(|p| p.name.clone());
                            let v = json!({
                                "project_id": w.project_id,
                                "project_name": name,
                                "task_id": w.task_id,
                                "title": w.title,
                                "label": w.label,
                                "branch": w.branch,
                                "worktree": w.worktree,
                                "started": w.started,
                                "agent": agent,
                                "stale": stale,
                                "provider": w.provider.as_str(),
                            });
                            (me, v)
                        })
                        .collect();
                    workers.sort_by(|a, b| {
                        let key = |(me, v): &(bool, Value)| {
                            (!*me, v["started"].as_str().unwrap_or("").to_string())
                        };
                        key(a).cmp(&key(b))
                    });
                    let mut by_project: BTreeMap<String, i64> = BTreeMap::new();
                    for (_, w) in &workers {
                        *by_project
                            .entry(w["project_id"].as_str().unwrap_or("").to_string())
                            .or_default() += 1;
                    }
                    let mut job_rows = Vec::new();
                    for j in jobs::list(c)? {
                        let card = tasks::get(c, &st.cfg.attachments_dir, &j.task_id, Some(0))?;
                        job_rows.push(json!({
                            "project_id": card.as_ref().map(|t| t.project_id.clone()),
                            "task_id": j.task_id,
                            "title": card.as_ref().map(|t| t.title.clone()),
                            "rule": j.rule,
                            "status": if j.running { "running" } else { "queued" },
                            "started_at": j.started_at,
                            "position": j.position,
                        }));
                    }
                    let running = job_rows.iter().filter(|j| j["status"] == "running").count();
                    Ok(json!({
                        "workers": workers.iter().map(|(_, w)| w.clone()).collect::<Vec<_>>(),
                        "jobs": job_rows,
                        "counts": {
                            "workers": workers.len(),
                            "workers_by_project": by_project,
                            "jobs_running": running,
                            "jobs_queued": job_rows.len() - running,
                            "needs_me": workers.iter().filter(|(me, _)| *me).count(),
                        },
                        "hold": st.load.shown().map(|h| h.public()),
                        "usage": st.usage.public(&snap),
                    }))
                })
                .map_err(ApiError::from)?;
            Ok(Json(body))
        })
        .await
}
