//! Project sources and plan files: the candidate scan, the plan-md source and its two
//! setups (docs/BEHAVIOR.md, B.2.3, B.2.4 and B.4).

use std::path::{Component, Path, PathBuf};

use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use super::AppState;
use super::errors::{ApiError, ApiJson, ApiQuery, ApiResult};
use super::projects::normalize_path;
use crate::plan::NOT_PLAN_FILES;
use crate::plan::import::{Counts, import_plan_md};
use crate::plan::scan::scan;
use crate::plan::setup::{self, BlockProject, PLAN_FILE};
use crate::store::projects::{self, Project};
use crate::store::sources;

const NO_PATH: &str = "project has no path — set a directory via PATCH /api/projects/{id}";

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/projects/{id}/plan-candidates", get(plan_candidates))
        .route("/api/system/list-md-files", get(list_md_files))
        .route(
            "/api/projects/{id}/source",
            get(get_source).delete(delete_source),
        )
        .route("/api/projects/{id}/source/plan-new", post(plan_new))
        .route("/api/projects/{id}/source/plan-local", post(plan_local))
}

fn io_error(e: std::io::Error) -> ApiError {
    ApiError::status(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
}

fn source_json(st: &AppState, id: &str) -> ApiResult<Value> {
    let source = st.store.read(|c| sources::get(c, id))?;
    Ok(json!(source))
}

/// The project and its directory; 404 for an unknown project, 400 without a path.
fn project_dir(st: &AppState, id: &str) -> ApiResult<(Project, PathBuf)> {
    let project = st.store.read(|c| projects::get_required(c, id))?;
    let Some(path) = project.path.clone() else {
        return Err(ApiError::bad_request(NO_PATH));
    };
    Ok((project, PathBuf::from(path)))
}

#[utoipa::path(get, path = "/api/projects/{id}/plan-candidates", responses((status = 200, description = "Plan-file candidates")))]
pub async fn plan_candidates(
    State(state): State<AppState>,
    UrlPath(id): UrlPath<String>,
) -> ApiResult<Json<Value>> {
    state
        .blocking(move |st| {
            let project = st.store.read(|c| projects::get_required(c, &id))?;
            let Some(path) = project.path else {
                return Ok(Json(json!({"items": [], "reason": "project has no path"})));
            };
            let root = PathBuf::from(path);
            if !root.exists() {
                let reason = format!("path does not exist: {}", root.display());
                return Ok(Json(json!({"items": [], "reason": reason})));
            }
            Ok(Json(
                json!({"items": scan(&root), "root": root.to_string_lossy()}),
            ))
        })
        .await
}

#[derive(Deserialize)]
struct ListQuery {
    path: String,
}

#[utoipa::path(get, path = "/api/system/list-md-files", responses((status = 200, description = "Plan-file candidates of a directory")))]
pub async fn list_md_files(
    State(state): State<AppState>,
    ApiQuery(q): ApiQuery<ListQuery>,
) -> ApiResult<Json<Value>> {
    state
        .blocking(move |_| {
            let root = normalize_path(&q.path).map(PathBuf::from);
            let Some(root) = root.filter(|r| r.is_dir()) else {
                return Ok(Json(json!({"items": [], "reason": "directory not found"})));
            };
            Ok(Json(
                json!({"items": scan(&root), "root": root.to_string_lossy()}),
            ))
        })
        .await
}

#[utoipa::path(get, path = "/api/projects/{id}/source", responses((status = 200, description = "The project's source")))]
pub async fn get_source(
    State(state): State<AppState>,
    UrlPath(id): UrlPath<String>,
) -> ApiResult<Json<Value>> {
    state
        .blocking(move |st| match st.store.read(|c| sources::get(c, &id))? {
            Some(source) => Ok(Json(json!(source))),
            None => Err(ApiError::not_found(format!(
                "no source configured for {id}"
            ))),
        })
        .await
}

#[utoipa::path(delete, path = "/api/projects/{id}/source", responses((status = 200, description = "Always ok")))]
pub async fn delete_source(
    State(state): State<AppState>,
    UrlPath(id): UrlPath<String>,
) -> ApiResult<Json<Value>> {
    state
        .blocking(move |st| {
            st.store.write(|tx| sources::delete(tx, &id))?;
            Ok(Json(json!({"ok": true})))
        })
        .await
}

#[utoipa::path(post, path = "/api/projects/{id}/source/plan-new", responses((status = 201, description = "PLAN.md created")))]
pub async fn plan_new(
    State(state): State<AppState>,
    UrlPath(id): UrlPath<String>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    state
        .blocking(move |st| {
            let (project, dir) = project_dir(st, &id)?;
            if !dir.exists() {
                let msg = format!("directory does not exist: {}", dir.display());
                return Err(ApiError::bad_request(msg));
            }
            let board_url = &st.cfg.connect_env.board_url;
            let plan = setup::init_plan_md(&dir, &project.name, &project.id, board_url)
                .map_err(io_error)?;
            let block = BlockProject {
                id: &project.id,
                name: &project.name,
                board_url,
            };
            let claude = setup::update_claude_md(&dir, &block, &[PLAN_FILE.to_string()])
                .map_err(io_error)?;
            let config = json!({"file": PLAN_FILE, "absolute": plan.to_string_lossy()});
            st.store
                .write(|tx| sources::set(tx, &id, "plan_md", &config))?;
            let body = json!({
                "ok": true,
                "plan_md": plan.to_string_lossy(),
                "claude_md": claude.to_string_lossy(),
                "source": source_json(st, &id)?,
            });
            Ok((StatusCode::CREATED, Json(body)))
        })
        .await
}

#[derive(Deserialize)]
struct PlanLocal {
    #[serde(default)]
    files: Option<Vec<String>>,
    #[serde(default)]
    file: Option<String>,
}

/// `dir/rel` with `.` and `..` resolved; symlinks are followed when the path exists.
fn resolve(root: &Path, rel: &str) -> PathBuf {
    let joined = root.join(rel);
    if let Ok(real) = joined.canonicalize() {
        return real;
    }
    let mut out = PathBuf::new();
    for part in joined.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// The requested files, cleaned: `file` after `files`, blanks dropped, leading `/` removed.
fn requested(req: PlanLocal) -> Vec<String> {
    let mut files = req.files.unwrap_or_default();
    files.extend(req.file.filter(|f| !f.trim().is_empty()));
    files
        .iter()
        .map(|f| f.trim().trim_start_matches('/').to_string())
        .filter(|f| !f.is_empty())
        .collect()
}

#[utoipa::path(post, path = "/api/projects/{id}/source/plan-local", responses((status = 201, description = "Plan files imported")))]
pub async fn plan_local(
    State(state): State<AppState>,
    UrlPath(id): UrlPath<String>,
    ApiJson(req): ApiJson<PlanLocal>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    state
        .blocking(move |st| {
            let (project, dir) = project_dir(st, &id)?;
            let files = requested(req);
            if files.is_empty() {
                return Err(ApiError::bad_request(
                    "specify at least one file in `files`",
                ));
            }
            for rel in &files {
                let name = Path::new(rel)
                    .file_name()
                    .map(|n| n.to_string_lossy().to_lowercase());
                if name.is_some_and(|n| NOT_PLAN_FILES.contains(&n.as_str())) {
                    return Err(ApiError::bad_request(format!(
                        "{rel} holds agent instructions, not a plan — pick a plan/backlog file"
                    )));
                }
            }
            let root = dir.canonicalize().unwrap_or_else(|_| dir.clone());
            let mut resolved = Vec::new();
            for rel in &files {
                let path = resolve(&root, rel);
                if !path.starts_with(&root) {
                    return Err(ApiError::bad_request(format!(
                        "file must be inside project directory: {rel}"
                    )));
                }
                if !path.is_file() {
                    return Err(ApiError::bad_request(format!(
                        "plan file does not exist: {rel}"
                    )));
                }
                resolved.push(path);
            }
            let mut total = Counts::default();
            let mut per_file = Vec::new();
            for (rel, path) in files.iter().zip(&resolved) {
                let counts = import_plan_md(&st.store, &id, path)?;
                total.add(counts);
                per_file.push(json!({
                    "file": rel, "created": counts.created, "skipped": counts.skipped
                }));
            }
            let block = BlockProject {
                id: &project.id,
                name: &project.name,
                board_url: &st.cfg.connect_env.board_url,
            };
            setup::update_claude_md(&dir, &block, &files).map_err(io_error)?;
            let absolute: Vec<_> = resolved.iter().map(|p| p.to_string_lossy()).collect();
            let config = json!({"files": files, "absolute": absolute});
            st.store.write(|tx| {
                sources::set(tx, &id, "plan_md", &config)?;
                sources::touch_sync(tx, &id)
            })?;
            let body = json!({
                "ok": true,
                "imported": {"created": total.created, "skipped": total.skipped},
                "per_file": per_file,
                "source": source_json(st, &id)?,
            });
            Ok((StatusCode::CREATED, Json(body)))
        })
        .await
}
