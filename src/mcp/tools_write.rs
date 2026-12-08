//! The write tools (docs/BEHAVIOR.md, B.3.4).

use serde_json::json;

use super::args::Args;
use super::tools::{Ctx, Out, fail};
use crate::domain::links::LINK_TYPES;
use crate::domain::policy::check_agent_may_use;
use crate::domain::pyrepr::repr_list;
use crate::domain::status::parse_status;
use crate::store::task_ops::{self, NewTask, TaskPatch};
use crate::store::{blockers, claim, tasks};

pub(super) fn run(ctx: &Ctx, name: &str, a: &Args) -> Out {
    match name {
        "kanban_pull" => pull(ctx, a),
        "kanban_move" => move_task(ctx, a),
        "kanban_assign" => assign(ctx, a),
        "kanban_comment" => comment(ctx, a),
        "kanban_create" => create(ctx, a),
        "kanban_link" => link(ctx, a),
        "kanban_blockers" => set_blockers(ctx, a),
        "kanban_update" => update(ctx, a),
        other => Err(format!("unknown tool: {other}")),
    }
}

/// The canonical status, or the human-only refusal of B.3.3.
fn agent_status(ctx: &Ctx, raw: &str) -> Result<&'static str, String> {
    let status = parse_status(raw).map_err(|e| e.0)?;
    match check_agent_may_use(status, ctx.core.settings.human_only.as_deref()) {
        Some(refusal) => Err(refusal),
        None => Ok(status),
    }
}

fn pull(ctx: &Ctx, a: &Args) -> Out {
    let id = a.str("task_id");
    let who = ctx.actor(a.opt_str("assignee"));
    ctx.store
        .write(|tx| claim::pull(tx, &id, &who))
        .map_err(fail)?;
    let card = ctx
        .store
        .read(|c| tasks::get_required(c, &ctx.core.att_dir, &id, Some(10)))
        .map_err(fail)?;
    serde_json::to_value(&card).map_err(|e| e.to_string())
}

fn move_task(ctx: &Ctx, a: &Args) -> Out {
    let id = a.str("task_id");
    let to = agent_status(ctx, &a.str("to_status"))?;
    let who = ctx.actor(a.opt_str("actor"));
    let comment = a.opt_str("comment");
    let expected = a.opt_str("expected_from");
    ctx.store
        .write(|tx| {
            task_ops::move_to(
                tx,
                &id,
                to,
                &who,
                comment.as_deref(),
                None,
                expected.as_deref(),
            )
        })
        .map_err(fail)?;
    ctx.short_of(&id)
}

fn assign(ctx: &Ctx, a: &Args) -> Out {
    let id = a.str("task_id");
    let who = ctx.actor(a.opt_str("actor"));
    let assignee = a.opt_str("assignee");
    ctx.store
        .write(|tx| task_ops::assign(tx, &id, assignee.as_deref(), &who))
        .map_err(fail)?;
    ctx.short_of(&id)
}

fn comment(ctx: &Ctx, a: &Args) -> Out {
    let id = a.str("task_id");
    let who = ctx.actor(a.opt_str("actor"));
    let text = a.str("text");
    ctx.store
        .write(|tx| task_ops::comment(tx, &id, &text, &who))
        .map_err(fail)?;
    Ok(json!({"task_id": id, "comment_added": true}))
}

fn create(ctx: &Ctx, a: &Args) -> Out {
    let status = agent_status(ctx, &a.str("status"))?;
    let settings = &ctx.core.settings;
    let project = a
        .opt_str("project_id")
        .filter(|p| !p.is_empty())
        .or_else(|| settings.project_id.clone())
        .unwrap_or_else(|| settings.default_project_id.clone());
    let mut new = NewTask::new(&a.str("title"), &project);
    new.status = status.into();
    new.priority = a.str("priority");
    new.size = a.str("size");
    new.description = a.str("description");
    new.acceptance = a.str("acceptance");
    new.external_blocker = a.opt_str("external_blocker");
    let who = ctx.actor(a.opt_str("actor"));
    let id = ctx
        .store
        .write(|tx| task_ops::create(tx, &new, &who))
        .map_err(fail)?;
    ctx.short_of(&id)
}

fn link(ctx: &Ctx, a: &Args) -> Out {
    let id = a.str("task_id");
    let (kind, value) = (a.str("link_type"), a.str("value"));
    if !LINK_TYPES.contains(&kind.as_str()) {
        return Err(format!(
            "unknown link_type: {kind}; valid: {}",
            repr_list(&LINK_TYPES)
        ));
    }
    let added = ctx
        .store
        .write(|tx| task_ops::add_link(tx, &id, &kind, &value))
        .map_err(fail)?;
    Ok(json!({"task_id": id, "link": {"type": kind, "value": value}, "added": added}))
}

fn set_blockers(ctx: &Ctx, a: &Args) -> Out {
    let id = a.str("task_id");
    let who = ctx.actor(a.opt_str("actor"));
    let ids = a.strings("blocker_ids");
    let stored = ctx
        .store
        .write(|tx| blockers::set(tx, &id, &ids, &who))
        .map_err(fail)?;
    Ok(json!({"task_id": id, "blockers": stored}))
}

fn update(ctx: &Ctx, a: &Args) -> Out {
    let id = a.str("task_id");
    let who = ctx.actor(a.opt_str("actor"));
    let patch = TaskPatch {
        title: a.opt_str("title"),
        priority: a.opt_str("priority"),
        size: a.opt_str("size"),
        description: a.opt_str("description"),
        acceptance: a.opt_str("acceptance"),
        external_blocker: a.opt_str("external_blocker"),
    };
    ctx.store
        .write(|tx| task_ops::update_fields(tx, &id, &patch, &who))
        .map_err(fail)?;
    ctx.short_of(&id)
}
