//! Handing a person's comment to a released worker brought back for it (docs/BEHAVIOR.md,
//! A.1.8, "Comment wakes"): its worktree is opened again when super.engineering closed it,
//! then the comment goes to its agent when that one is idle, or a new session starts in the
//! same worktree and branch with the comment in its prompt.

use super::Ctx;
use super::plan::worker_state;
use crate::domain::question::MESSAGE_PREFIX;
use crate::store::workers::Worker;

/// How the comment reached the woken worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Delivered {
    /// Sent to its agent, which was idle.
    Sent,
    /// A new session in the same worktree got it in its prompt; its target, if the launch
    /// answer had one.
    Launched(Option<String>),
    /// Its agent is busy: the relay hands the comment over at its next idle.
    Busy,
}

/// The card's column as people read it.
fn column(status: &str) -> &str {
    match status {
        "testing" => "Testing",
        "uat" => "UAT",
        "blocked" => "Blocked",
        "analyst" => "Analyst",
        "in_progress" => "In progress",
        other => other,
    }
}

/// What the card was doing, for the worker: ` (it was in Testing; it is back in In
/// progress)` for a card moved back, nothing otherwise.
fn moved_note(status: &str, moved: bool) -> String {
    if moved {
        format!(" (it was in {}; it is back in In progress)", column(status))
    } else {
        String::new()
    }
}

/// The text sent to the worker's own idle agent.
pub fn message(card_id: &str, status: &str, moved: bool, text: &str) -> String {
    format!(
        "A person commented on card {card_id} after you stopped{}. When you are done, move the \
         card on as your brief says.\n\n{MESSAGE_PREFIX}{text}",
        moved_note(status, moved)
    )
}

/// The prompt of a new session in the worker's worktree: what happened, where to read, the
/// first brief, then the comment.
pub fn prompt(ctx: &Ctx, card_id: &str, status: &str, moved: bool, text: &str) -> String {
    let brief = std::fs::read_to_string(ctx.cfg.data_dir.join(format!("briefs/{card_id}.md")))
        .unwrap_or_default();
    let mut out = format!(
        "You are picking card {card_id} up again: a person commented on it after its worker \
         stopped{}. This is the same worktree and branch, with the earlier work in it. Read the \
         card and its history (the `kanban_get` MCP tool, or {}/api/tasks/{card_id}) and `git \
         log`, then act on the comment.",
        moved_note(status, moved),
        ctx.cfg.board_url
    );
    if !brief.trim().is_empty() {
        out.push_str(" The original brief follows.\n\n");
        out.push_str(brief.trim_end());
    }
    out.push_str(&format!("\n\n{MESSAGE_PREFIX}{text}"));
    out
}

/// The label of a new session: the row's, or the card id when it has none.
fn label(w: &Worker) -> String {
    if w.label.is_empty() {
        w.task_id.clone()
    } else {
        w.label.clone()
    }
}

/// Bring the comment to the worker `w` (its row is `running` again). `card_status` is the
/// card's column before the wake and `moved` whether it goes back to In progress. An error
/// is the launcher's text (the launcher of the worker's project): nothing was handed over.
pub fn deliver(
    ctx: &Ctx,
    w: &Worker,
    card_status: &str,
    moved: bool,
    text: &str,
) -> Result<Delivered, String> {
    let se = ctx.launcher_of(&w.project_id);
    let wt = w.worktree.as_deref().unwrap_or_default();
    if w.worktree_cleanup.as_deref() == Some("closed") {
        se.worktree_open(wt, None)?;
    }
    let label = label(w);
    let agent = se.agent(wt, w.target.as_deref(), Some(label.as_str()), w.provider())?;
    if let Some(a) = &agent {
        if worker_state(Some(a), None) != "idle" {
            return Ok(Delivered::Busy);
        }
        let id = a.stable_target_id.clone().or_else(|| w.target.clone());
        let body = message(&w.task_id, card_status, moved, text);
        if let Some(id) = id
            && se.send(wt, &id, &body)?
        {
            return Ok(Delivered::Sent);
        }
    }
    let prompt = prompt(ctx, &w.task_id, card_status, moved, text);
    let answer = se.launch(wt, w.provider(), w.model.as_deref(), &label, &prompt)?;
    Ok(Delivered::Launched(answer.target))
}
