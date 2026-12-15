//! Project routes: list, create, patch, archive (docs/BEHAVIOR.md, B.2.3).

use std::path::{Component, Path, PathBuf};

use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use super::AppState;
use super::errors::{
    ApiError, ApiJson, ApiQuery, ApiResult, check_range, double_option, lenient_bool,
};
use crate::config::expand_home;
use crate::domain::gh_account::parse_gh_user;
use crate::domain::launcher::LAUNCHERS;
use crate::domain::priority::PROJECT_PRIORITIES;
use crate::store::projects::{self, NewProject, ProjectPatch};
use crate::store::tasks::{self, ListQuery};

const DESCRIPTION_MAX: usize = 4000;
const GOAL_MAX: usize = 2000;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/projects", get(list_projects).post(create_project))
        .route("/api/projects/{id}", axum::routing::patch(update_project))
        .route("/api/projects/{id}/archive", post(archive_project))
}

#[derive(Deserialize)]
struct ListQueryParams {
    #[serde(default, deserialize_with = "lenient_bool")]
    include_archived: bool,
}

#[utoipa::path(get, path = "/api/projects", responses((status = 200, description = "Projects with task counts")))]
pub async fn list_projects(
    State(state): State<AppState>,
    ApiQuery(q): ApiQuery<ListQueryParams>,
) -> ApiResult<Json<Value>> {
    state
        .blocking(move |st| {
            let mut list = st.store.read(|c| projects::list(c, q.include_archived))?;
            if let Some(runner) = &st.autopilot {
                for p in list.iter_mut().filter(|p| !p.archived) {
                    p.problem = runner.problem_for(p);
                }
            }
            Ok(Json(json!({"projects": list})))
        })
        .await
}

/// `~` expanded and the path made absolute with `.` and `..` resolved lexically; blank is
/// `None`. The directory need not exist.
pub fn normalize_path(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let home = directories::BaseDirs::new().map(|b| b.home_dir().to_path_buf());
    let expanded = expand_home(raw, home.as_deref());
    let abs = if expanded.is_absolute() {
        expanded
    } else {
        std::env::current_dir().unwrap_or_default().join(expanded)
    };
    let mut out = PathBuf::new();
    for part in abs.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    Some(Path::new(&out).to_string_lossy().into_owned())
}

#[derive(Deserialize)]
struct ProjectCreate {
    id: String,
    name: String,
    #[serde(default = "default_color")]
    color: String,
    #[serde(default)]
    icon: String,
    sort_order: Option<i64>,
    path: Option<String>,
    #[serde(default)]
    description: String,
    #[serde(default)]
    goal: String,
}

fn default_color() -> String {
    "#F10D30".into()
}

fn check_len(field: &str, value: &str, max: usize) -> ApiResult<()> {
    if value.chars().count() > max {
        return Err(ApiError::invalid_field(
            "body",
            field,
            format!("String should have at most {max} characters"),
        ));
    }
    Ok(())
}

#[utoipa::path(post, path = "/api/projects", responses((status = 201, description = "The new project")))]
pub async fn create_project(
    State(state): State<AppState>,
    ApiJson(req): ApiJson<ProjectCreate>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    check_len("description", &req.description, DESCRIPTION_MAX)?;
    check_len("goal", &req.goal, GOAL_MAX)?;
    let project = state
        .blocking(move |st| {
            let new = NewProject {
                id: req.id,
                name: req.name,
                color: req.color,
                icon: req.icon,
                sort_order: req.sort_order,
                path: req.path.as_deref().and_then(normalize_path),
                description: req.description.trim().to_string(),
                goal: req.goal.trim().to_string(),
            };
            Ok(st.store.write(|tx| projects::create(tx, &new))?)
        })
        .await?;
    state.publish(json!({"type": "project", "id": project.id}));
    Ok((StatusCode::CREATED, Json(json!(project))))
}

#[derive(Deserialize)]
struct ProjectUpdate {
    name: Option<String>,
    color: Option<String>,
    icon: Option<String>,
    sort_order: Option<i64>,
    path: Option<String>,
    auto_merge: Option<bool>,
    #[serde(default, deserialize_with = "double_option")]
    max_workers: Option<Option<i64>>,
    #[serde(default, deserialize_with = "double_option")]
    priority: Option<Option<String>>,
    description: Option<String>,
    goal: Option<String>,
    auto_refill: Option<bool>,
    refill_min: Option<i64>,
    #[serde(default, deserialize_with = "double_option")]
    launcher: Option<Option<String>>,
    #[serde(default, deserialize_with = "double_option")]
    gh_user: Option<Option<String>>,
}

/// The range of `refill_min`; a value outside is clamped, not refused.
const REFILL_MIN: (i64, i64) = (1, 50);

fn patch_from(req: ProjectUpdate) -> ApiResult<ProjectPatch> {
    if let Some(Some(n)) = req.max_workers {
        check_range("body", "max_workers", n, 1, 20)?;
    }
    let priority = match req.priority {
        None => None,
        Some(Some(p)) if PROJECT_PRIORITIES.contains(&p.as_str()) => Some(p),
        Some(_) => {
            return Err(ApiError::invalid_field(
                "body",
                "priority",
                "Input should be 'high', 'normal' or 'low'",
            ));
        }
    };
    let launcher = match req.launcher {
        None => None,
        Some(Some(l)) if LAUNCHERS.contains(&l.as_str()) => Some(l),
        Some(_) => {
            return Err(ApiError::invalid_field(
                "body",
                "launcher",
                "Input should be 'se' or 'orca'",
            ));
        }
    };
    // null or "" clears it; the store keeps a login, trimmed.
    let gh_user = match req.gh_user {
        None => None,
        Some(u) => {
            let u = u.unwrap_or_default();
            parse_gh_user(&u).map_err(|e| ApiError::invalid_field("body", "gh_user", &e.0))?;
            Some(u)
        }
    };
    if let Some(d) = &req.description {
        check_len("description", d, DESCRIPTION_MAX)?;
    }
    if let Some(g) = &req.goal {
        check_len("goal", g, GOAL_MAX)?;
    }
    Ok(ProjectPatch {
        name: req.name,
        color: req.color,
        icon: req.icon,
        sort_order: req.sort_order,
        path: req.path.map(|p| {
            if p.is_empty() {
                p
            } else {
                normalize_path(&p).unwrap_or_default()
            }
        }),
        auto_merge: req.auto_merge,
        max_workers: req.max_workers,
        priority,
        description: req.description.map(|d| d.trim().to_string()),
        goal: req.goal.map(|g| g.trim().to_string()),
        auto_refill: req.auto_refill,
        refill_min: req.refill_min.map(|n| n.clamp(REFILL_MIN.0, REFILL_MIN.1)),
        launcher,
        gh_user,
    })
}

#[utoipa::path(patch, path = "/api/projects/{id}", responses((status = 200, description = "The updated project")))]
pub async fn update_project(
    State(state): State<AppState>,
    UrlPath(id): UrlPath<String>,
    ApiJson(req): ApiJson<ProjectUpdate>,
) -> ApiResult<Json<Value>> {
    let patch = patch_from(req)?;
    let project = state
        .blocking(move |st| {
            let (after, turned_on, caps_changed) = st.store.write(|tx| {
                let before = projects::get(tx, &id)?;
                let after = projects::update(tx, &id, &patch)?;
                let turned_on = after.auto_merge && before.as_ref().is_some_and(|b| !b.auto_merge);
                let caps_changed = before.is_some_and(|b| {
                    b.max_workers != after.max_workers
                        || b.priority != after.priority
                        || b.auto_refill != after.auto_refill
                        || b.refill_min != after.refill_min
                        || b.gh_user != after.gh_user
                });
                Ok((after, turned_on, caps_changed))
            })?;
            if caps_changed {
                st.hooks.wake_dispatcher();
            }
            if turned_on {
                let query = ListQuery {
                    status: Some("testing"),
                    project_id: Some(&after.id),
                    ..ListQuery::default()
                };
                let cards = st
                    .store
                    .read(|c| tasks::list(c, &st.cfg.attachments_dir, &query))?;
                for card in cards {
                    st.hooks.maybe_auto_review(&card.id);
                }
            }
            Ok(after)
        })
        .await?;
    state.publish(json!({"type": "project", "id": project.id}));
    Ok(Json(json!(project)))
}

#[derive(Deserialize)]
struct ArchiveBody {
    #[serde(default = "yes")]
    archived: bool,
}

fn yes() -> bool {
    true
}

#[utoipa::path(post, path = "/api/projects/{id}/archive", responses((status = 200, description = "The project")))]
pub async fn archive_project(
    State(state): State<AppState>,
    UrlPath(id): UrlPath<String>,
    ApiJson(req): ApiJson<ArchiveBody>,
) -> ApiResult<Json<Value>> {
    if id == state.cfg.default_project_id && req.archived {
        return Err(ApiError::bad_request(format!(
            "cannot archive default project '{id}'"
        )));
    }
    let project = state
        .blocking(move |st| {
            Ok(st
                .store
                .write(|tx| projects::archive(tx, &id, req.archived))?)
        })
        .await?;
    state.publish(json!({"type": "project", "id": project.id}));
    Ok(Json(json!(project)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_absolute_and_lexically_clean() {
        assert_eq!(normalize_path("  "), None);
        assert_eq!(normalize_path("/a/b/../c/./d").as_deref(), Some("/a/c/d"));
        assert_eq!(normalize_path("/a/").as_deref(), Some("/a"));
        let rel = normalize_path("sub/dir").unwrap();
        assert!(rel.starts_with('/') && rel.ends_with("/sub/dir"), "{rel}");
    }
}
