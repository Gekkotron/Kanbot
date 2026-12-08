//! The read tools and the dispatcher. Business rules live in `store/`; this file turns
//! arguments into store calls and results into the `data` payloads of B.3.4.

use serde_json::{Value, json};

use super::Core;
use super::args::Args;
use crate::domain::status::{STATUSES, parse_status, status_meta};
use crate::store::tasks::{self, ListQuery, Task};
use crate::store::{Store, StoreError, history, projects};

/// One tool call in flight.
pub(super) struct Ctx<'a> {
    pub core: &'a Core,
    pub store: Store,
    /// Who changes are recorded as unless the call names an `actor`.
    pub actor: &'a str,
}

pub(super) type Out = Result<Value, String>;

pub(super) fn fail(e: StoreError) -> String {
    e.to_string()
}

impl Ctx<'_> {
    /// An explicit actor (trimmed), else the default for this connection.
    pub fn actor(&self, explicit: Option<String>) -> String {
        match explicit.as_deref().map(str::trim) {
            Some(a) if !a.is_empty() => a.to_string(),
            _ => self.actor.to_string(),
        }
    }

    /// The project filter of read tools: `*` or `all` means none, a slug, else this
    /// agent's own project.
    pub fn scope(&self, project_id: Option<String>) -> Option<String> {
        match project_id.as_deref() {
            Some("*" | "all") => None,
            Some(p) if !p.is_empty() => Some(p.to_string()),
            _ => self.core.settings.project_id.clone(),
        }
    }

    pub fn url(&self, id: &str) -> String {
        format!("{}/t/{id}", self.core.settings.base_url)
    }

    /// The compact card of B.3.2.
    pub fn short(&self, t: &Task) -> Value {
        json!({
            "id": t.id,
            "title": t.title,
            "status": t.status,
            "priority": t.priority,
            "size": t.size,
            "assignee": t.assignee,
            "external_blocker": t.external_blocker,
            "moved_at": t.moved_at,
            "blockers": t.blockers,
            "project_id": t.project_id,
            "archived": t.archived_at.is_some(),
            "url": self.url(&t.id),
        })
    }

    /// The card as `short` shows it, read fresh.
    pub fn short_of(&self, id: &str) -> Out {
        let t = self
            .store
            .read(|c| tasks::get_required(c, &self.core.att_dir, id, Some(0)))
            .map_err(fail)?;
        Ok(self.short(&t))
    }

    pub fn list(&self, q: &ListQuery) -> Result<Vec<Task>, String> {
        self.store
            .read(|c| tasks::list(c, &self.core.att_dir, q))
            .map_err(fail)
    }

    fn shorts(&self, tasks: &[Task]) -> Vec<Value> {
        tasks.iter().map(|t| self.short(t)).collect()
    }
}

/// Tools that change the board; the board is nudged after each.
pub(super) fn is_write(name: &str) -> bool {
    matches!(
        name,
        "kanban_pull"
            | "kanban_move"
            | "kanban_assign"
            | "kanban_comment"
            | "kanban_create"
            | "kanban_link"
            | "kanban_blockers"
            | "kanban_update"
    )
}

pub(super) fn run(ctx: &Ctx, name: &str, a: &Args) -> Out {
    match name {
        "kanban_columns" => Ok(json!({"columns": status_meta(), "statuses": STATUSES})),
        "kanban_projects" => projects_tool(ctx),
        "kanban_board" => board(ctx, a),
        "kanban_list" => list(ctx, a),
        "kanban_search" => search(ctx, a),
        "kanban_my_active" => my_active(ctx, a),
        "kanban_get" => get(ctx, a),
        "kanban_history" => history_tool(ctx, a),
        _ => super::tools_write::run(ctx, name, a),
    }
}

fn projects_tool(ctx: &Ctx) -> Out {
    let all = ctx.store.read(|c| projects::list(c, false)).map_err(fail)?;
    Ok(json!({"projects": all}))
}

fn board(ctx: &Ctx, a: &Args) -> Out {
    let Some(pid) = ctx.scope(a.opt_str("project_id")) else {
        return Err("project_id is required (or set KANBAN_PROJECT_ID)".into());
    };
    let (project, cards) = ctx
        .store
        .read(|c| {
            let project = projects::get_required(c, &pid)?;
            let q = ListQuery {
                project_id: Some(&pid),
                ..ListQuery::default()
            };
            Ok((project, tasks::list(c, &ctx.core.att_dir, &q)?))
        })
        .map_err(fail)?;
    let per_column = a.int("per_column").max(0) as usize;
    let mut by_status = serde_json::Map::new();
    for status in STATUSES {
        let column: Vec<&Task> = cards.iter().filter(|t| t.status == status).collect();
        if column.is_empty() {
            continue;
        }
        let first: Vec<Value> = column
            .iter()
            .take(per_column)
            .map(|t| ctx.short(t))
            .collect();
        by_status.insert(
            status.to_string(),
            json!({"count": column.len(), "first_5": first}),
        );
    }
    Ok(json!({
        "project": {
            "id": project.id,
            "name": project.name,
            "path": project.path,
            "description": project.description,
            "goal": project.goal,
        },
        "total": cards.len(),
        "by_status": by_status,
    }))
}

fn list(ctx: &Ctx, a: &Args) -> Out {
    let status = a
        .opt_str("status")
        .map(|s| parse_status(&s).map_err(|e| e.0))
        .transpose()?;
    let assignee = a.opt_str("assignee");
    let project = ctx.scope(a.opt_str("project_id"));
    let found = ctx.list(&ListQuery {
        status,
        assignee: assignee.as_deref(),
        project_id: project.as_deref(),
        include_archived: a.bool("include_archived"),
    })?;
    Ok(json!({"tasks": ctx.shorts(&found), "count": found.len()}))
}

fn search(ctx: &Ctx, a: &Args) -> Out {
    let query = a.str("query");
    let needle = query.trim();
    if needle.chars().count() < 2 {
        return Err("query must be at least 2 characters".into());
    }
    let project = ctx.scope(a.opt_str("project_id"));
    let hits = ctx
        .store
        .read(|c| tasks::search(c, &ctx.core.att_dir, needle, project.as_deref()))
        .map_err(fail)?;
    Ok(json!({"tasks": ctx.shorts(&hits), "count": hits.len(), "query": query}))
}

fn my_active(ctx: &Ctx, a: &Args) -> Out {
    let who = ctx.actor(a.opt_str("assignee"));
    let project = ctx.scope(a.opt_str("project_id"));
    let found = ctx.list(&ListQuery {
        assignee: Some(&who),
        project_id: project.as_deref(),
        ..ListQuery::default()
    })?;
    let active: Vec<Task> = found
        .into_iter()
        .filter(|t| matches!(t.status.as_str(), "analyst" | "in_progress" | "testing"))
        .collect();
    Ok(json!({"tasks": ctx.shorts(&active), "count": active.len(), "assignee": who}))
}

fn get(ctx: &Ctx, a: &Args) -> Out {
    let id = a.str("task_id");
    let limit = a.int("history_limit").max(0) as usize;
    let t = ctx
        .store
        .read(|c| tasks::get_required(c, &ctx.core.att_dir, &id, Some(limit)))
        .map_err(fail)?;
    serde_json::to_value(&t).map_err(|e| e.to_string())
}

fn history_tool(ctx: &Ctx, a: &Args) -> Out {
    let id = a.str("task_id");
    let limit = a.int("limit");
    let (items, total) = ctx
        .store
        .read(|c| history::page(c, &id, limit, a.opt_int("before_id")))
        .map_err(fail)?;
    let full_page = items.len() as i64 == limit.clamp(1, 1000);
    let next = items.first().filter(|_| full_page).map(|h| h.id);
    Ok(json!({"items": items, "total": total, "next_before_id": next}))
}
