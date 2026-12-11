//! Auto-refill (docs/BEHAVIOR.md, A.1.8 step 3; docs/ARCHITECTURE.md, "Dispatcher"): a
//! project that opts in gets its Approved column topped up to `refill_min` from agent-ready
//! Backlog cards, so workers do not sit idle while nobody is there to approve cards.
//! Deterministic: no LLM decides what is ready, the card's own fields do.

use std::collections::HashSet;

use super::discover::ProjectInfo;
use super::{Ctx, es};
use crate::domain::actor::AUTOPILOT_ACTOR;
use crate::domain::priority::card_rank;
use crate::domain::status::RESOLVED_STATUSES;
use crate::store::task_ops;
use crate::store::tasks::{self, ListQuery, Task};

/// The assignee that marks a card as a step only a person can do.
pub const HUMAN_ASSIGNEE: &str = "user";

/// Whether a Backlog card can go to a worker without a person looking at it first: it says
/// what done means (`acceptance`), is sized, is not assigned to the human, waits on nothing
/// outside the board, and is not archived. `open_blocker`: one of its blockers is neither
/// done nor cancelled.
pub fn agent_ready(t: &Task, open_blocker: bool) -> bool {
    let blank = |v: &Option<String>| v.as_deref().is_none_or(|s| s.trim().is_empty());
    !t.acceptance.trim().is_empty()
        && !t.size.trim().is_empty()
        && !t
            .assignee
            .as_deref()
            .is_some_and(|a| a.trim().eq_ignore_ascii_case(HUMAN_ASSIGNEE))
        && blank(&t.external_blocker)
        && !open_blocker
        && t.archived_at.is_none()
}

/// Up to `n` agent-ready cards of `backlog`, in pick order: card priority, then oldest
/// `moved_at` (the Approved queue's order within a project). `open` holds the cards that
/// have an open blocker.
pub fn pick(mut backlog: Vec<Task>, open: &HashSet<String>, n: usize) -> Vec<Task> {
    backlog.retain(|t| agent_ready(t, open.contains(&t.id)));
    // Stable: equal cards keep their column order.
    backlog.sort_by(|a, b| {
        (card_rank(&a.priority), &a.moved_at).cmp(&(card_rank(&b.priority), &b.moved_at))
    });
    backlog.truncate(n);
    backlog
}

/// How many cards a project asks for: `refill_min` minus its Approved cards, or 0 when it
/// does not refill (off, or a project the dispatcher cannot start workers on).
pub fn wanted(p: &ProjectInfo) -> usize {
    if !p.auto_refill || p.problem.is_some() {
        return 0;
    }
    usize::try_from(p.refill_min - p.approved.len() as i64).unwrap_or(0)
}

/// The cards of `cards` with a blocker that is neither done nor cancelled (archived or not).
fn open_blocked(ctx: &Ctx, cards: &[Task]) -> Result<HashSet<String>, String> {
    let blockers: HashSet<&String> = cards.iter().flat_map(|t| &t.blockers).collect();
    if blockers.is_empty() {
        return Ok(HashSet::new());
    }
    let mut open = HashSet::new();
    for b in blockers {
        let status = ctx
            .store
            .read(|c| tasks::get(c, &ctx.att_dir, b, Some(0)))
            .map_err(es)?
            .map(|t| t.status);
        if status.is_none_or(|s| !RESOLVED_STATUSES.contains(&s.as_str())) {
            open.insert(b.clone());
        }
    }
    Ok(cards
        .iter()
        .filter(|t| t.blockers.iter().any(|b| open.contains(b)))
        .map(|t| t.id.clone())
        .collect())
}

/// Promote one project's cards; returns the ids that moved.
fn refill_project(ctx: &Ctx, p: &ProjectInfo, n: usize) -> Result<Vec<String>, String> {
    let q = ListQuery {
        status: Some("backlog"),
        project_id: Some(&p.id),
        ..ListQuery::default()
    };
    let backlog = ctx
        .store
        .read(|c| tasks::list(c, &ctx.att_dir, &q))
        .map_err(es)?;
    let open = open_blocked(ctx, &backlog)?;
    let comment = format!("autopilot: auto-refill (Approved below {})", p.refill_min);
    let mut moved = Vec::new();
    for card in pick(backlog, &open, n) {
        let done = ctx.store.write(|tx| {
            task_ops::move_to(
                tx,
                &card.id,
                "approved",
                AUTOPILOT_ACTOR,
                Some(&comment),
                None,
                Some("backlog"),
            )
        });
        match done {
            Ok(()) => {
                tracing::info!("dispatch: {}: refilled (backlog -> approved)", card.id);
                moved.push(card.id);
            }
            // Someone moved or changed it meanwhile: it is no longer ours to promote.
            Err(e) => tracing::debug!("dispatch: {}: not refilled: {e}", card.id),
        }
    }
    Ok(moved)
}

/// Top up every project that asks for it. Returns `(project id, promoted cards)` for the
/// projects that got at least one card. A project that cannot be read is skipped.
pub fn refill(ctx: &Ctx, projects: &[ProjectInfo]) -> Vec<(String, Vec<String>)> {
    let mut out = Vec::new();
    for p in projects {
        let n = wanted(p);
        if n == 0 {
            continue;
        }
        match refill_project(ctx, p, n) {
            Ok(moved) if !moved.is_empty() => out.push((p.id.clone(), moved)),
            Ok(_) => {}
            Err(e) => tracing::warn!("dispatch: {}: auto-refill failed: {e}", p.id),
        }
    }
    out
}

/// The status line part: `refilled 3 (nidoo 2, pinson 1)`, or `None` when nothing moved.
pub fn summary(refilled: &[(String, Vec<String>)]) -> Option<String> {
    let total: usize = refilled.iter().map(|(_, c)| c.len()).sum();
    (total > 0).then(|| {
        let per: Vec<String> = refilled
            .iter()
            .map(|(p, c)| format!("{p} {}", c.len()))
            .collect();
        format!("refilled {total} ({})", per.join(", "))
    })
}

#[cfg(test)]
#[path = "refill_tests.rs"]
mod tests;
