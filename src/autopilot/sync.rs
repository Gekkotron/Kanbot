//! The sync pass, every 60 s while the autopilot is on (docs/BEHAVIOR.md, A.1.3): worker
//! state, PR and CI, the question relay, release of finished workers and worktree cleanup.
//! Writes use the actor `agent:kanban-sync`.

use super::plan::{Actions, Snapshot, StatusPut, plan_card, record_push, worker_state};
use super::relay::{self, Answer};
use super::{Ctx, cleanup_run, es, intake, pr_lookup, release, reopen};
use crate::domain::actor::SYNC_ACTOR;
use crate::domain::comment_route::Autopilot;
use crate::domain::question::extract_question;
use crate::domain::time::now_iso;
use crate::domain::worker::WorkerState;
use crate::ext::gh::Gh;
use crate::ext::se::{Se, is_unreachable};
use crate::store::agent_status::{self, NewAgentStatus};
use crate::store::worker_sync::{self, SyncMemo};
use crate::store::workers::Worker;
use crate::store::{StoreError, history, projects, task_ops, tasks, worker_ops};

/// Characters of the first card error kept in the pass message.
const FIRST_ERROR_CHARS: usize = 200;

/// `text` on one line, cut to `max` characters (with `…` when cut).
fn clip(text: &str, max: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(max) {
        Some((at, _)) => format!("{}…", &line[..at]),
        None => line,
    }
}

/// Post a comment as the sync.
pub(super) fn post_comment(ctx: &Ctx, task_id: &str, text: &str) -> Result<(), String> {
    ctx.store
        .write(|tx| task_ops::comment(tx, task_id, text, SYNC_ACTOR))
        .map_err(es)
}

/// Change a card's memo in one transaction (a card without one starts from an empty memo).
pub(super) fn checkpoint(
    ctx: &Ctx,
    task_id: &str,
    change: impl FnOnce(&mut SyncMemo),
) -> Result<(), StoreError> {
    ctx.store.write(|tx| {
        let mut memo = worker_sync::get(tx, task_id)?.unwrap_or_else(|| SyncMemo {
            task_id: task_id.into(),
            ..Default::default()
        });
        change(&mut memo);
        worker_sync::put(tx, &memo)
    })
}

fn put_status(ctx: &Ctx, task_id: &str, put: &StatusPut) -> Result<(), String> {
    let new = NewAgentStatus {
        state: put.state.clone(),
        detail: put.detail.clone(),
        worktree: Some(put.worktree.clone()),
        pr_url: put.pr_url.clone(),
        pr_number: put.pr_number,
        ci: put.ci.clone(),
    };
    ctx.store
        .write(|tx| agent_status::set(tx, task_id, &new, SYNC_ACTOR).map(|_| ()))
        .map_err(es)?;
    ctx.publish_agent(task_id);
    ctx.hooks.maybe_auto_review(task_id);
    Ok(())
}

/// A best-effort desktop notification.
fn notify(ctx: &Ctx, msg: &str) {
    let script = format!("display notification \"{msg}\" with title \"Kanban\"");
    let spec = crate::ext::CmdSpec::new("osascript")
        .args(["-e", &script])
        .env("PATH", ctx.cfg.tool_path())
        .timeout(crate::ext::se::AGENT_TIMEOUT);
    if let Err(e) = ctx.cmd.run(&spec) {
        tracing::debug!("sync: notify failed: {e}");
    }
}

/// What one tracked card's sync did.
#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    /// Nothing to do (closed with nothing pushed, or the card is gone).
    Untouched,
    Synced,
    /// Needs `se`, which stopped answering earlier in this pass: left for the next one.
    Deferred,
}

/// One tracked card; `se_up` is false once `se` stopped answering this pass. `Err`: skipped
/// this pass.
fn process_card(
    ctx: &Ctx,
    se: &Se,
    gh: &Gh,
    w: &Worker,
    now: &str,
    se_up: bool,
) -> Result<Outcome, String> {
    let wt = w.worktree.as_deref().unwrap_or_default();
    let Some(card) = ctx
        .store
        .read(|c| tasks::get(c, &ctx.att_dir, &w.task_id, Some(0)))
        .map_err(es)?
    else {
        return Ok(Outcome::Untouched);
    };
    let memo = ctx
        .store
        .read(|c| worker_sync::get(c, &w.task_id))
        .map_err(es)?
        .unwrap_or_else(|| SyncMemo {
            task_id: w.task_id.clone(),
            ..Default::default()
        });
    let closed = matches!(card.status.as_str(), "done" | "cancelled") || card.archived_at.is_some();
    if closed && memo.pushed.as_deref().is_none_or(str::is_empty) {
        return Ok(Outcome::Untouched);
    }
    if !closed && !se_up {
        return Ok(Outcome::Deferred);
    }
    let mut snap = Snapshot {
        card_id: w.task_id.clone(),
        card_status: card.status.clone(),
        archived: card.archived_at.is_some(),
        worktree: wt.to_string(),
        state: "gone",
        question: None,
        pr_url: None,
        pr_number: None,
        ci: "none".into(),
        pending: Vec::new(),
        last_text: None,
        running: w.state == WorkerState::Running,
    };
    if closed {
        let acts = plan_card(&snap, &memo, now);
        finish_closed(ctx, &acts, &memo, &w.task_id)?;
        return Ok(Outcome::Synced);
    }

    let label = Some(w.label.as_str()).filter(|l| !l.is_empty());
    let agent = se.agent(wt, w.target.as_deref(), label)?;
    let new_id = agent.as_ref().and_then(|a| a.stable_target_id.clone());
    let mut target = w.target.clone();
    // Store the worker's id once found (a launch answer may not give it) or when it changed
    // after a restart, so later passes and the relay pick the same agent.
    if let Some(new) = &new_id
        && w.target.as_deref() != Some(new.as_str())
    {
        let old = w.target.as_deref();
        let moved = ctx
            .store
            .write(|tx| worker_ops::set_target(tx, w.id, wt, old, new))
            .map_err(es)?;
        if moved {
            tracing::info!(
                "sync: {}: worker found ({} -> {new})",
                w.task_id,
                old.unwrap_or("no id")
            );
        }
        target = Some(new.clone());
    }
    let target_id = new_id.or_else(|| target.clone());
    let text = match (&agent, &target_id) {
        (Some(_), Some(id)) => se.last_text(wt, id)?,
        _ => None,
    };
    mark_gone(ctx, w, agent.is_none(), now)?;
    let state = worker_state(agent.as_ref(), text.as_deref());
    let question = (state == "question")
        .then(|| text.as_deref().and_then(extract_question))
        .flatten();
    let found = pr_lookup::lookup(ctx, gh, w, &card, &memo, now)?;
    let (pr_url, pr_number, ci) = (found.url, found.number, found.ci);
    snap.state = state;
    snap.question = question.clone();
    snap.pr_url = pr_url.clone();
    snap.pr_number = pr_number;
    snap.ci = ci.clone();
    snap.last_text = text;
    if matches!(state, "question" | "idle") && !memo.waiting.is_empty() {
        snap.pending = ctx
            .store
            .read(|c| history::human_comments_in(c, &w.task_id, &memo.waiting))
            .map_err(es)?;
    }
    let mut acts = plan_card(&snap, &memo, now);
    acts.memo.pr_url = pr_url;
    acts.memo.pr_number = pr_number;
    acts.memo.ci = Some(ci);
    acts.memo.pr_denied = found.denied;
    execute(
        ctx,
        se,
        w,
        &memo,
        target.as_deref(),
        target_id.as_deref(),
        question.as_deref(),
        &acts,
        now,
    )?;
    Ok(Outcome::Synced)
}

/// Set or clear the worker's `gone_since` when it changed.
fn mark_gone(ctx: &Ctx, w: &Worker, gone: bool, now: &str) -> Result<(), String> {
    if gone == w.gone_since.is_some() {
        return Ok(());
    }
    ctx.store
        .write(|tx| worker_ops::set_gone_since(tx, w.id, gone.then_some(now)))
        .map_err(es)
}

fn finish_closed(ctx: &Ctx, acts: &Actions, base: &SyncMemo, task_id: &str) -> Result<(), String> {
    if acts.delete {
        ctx.store
            .write(|tx| agent_status::clear(tx, task_id).map(|_| ()))
            .map_err(es)?;
        ctx.publish_agent(task_id);
    }
    ctx.store
        .write(|tx| worker_sync::put_merged(tx, base, &acts.memo))
        .map_err(es)
}

/// Do the plan in order. Irreversible steps checkpoint the memo, so a later failure cannot
/// repeat them; the final memo is saved only when everything worked, merged with the
/// comments a comment wake or the intake changed since `base` was read (T-612).
#[allow(clippy::too_many_arguments)]
fn execute(
    ctx: &Ctx,
    se: &Se,
    w: &Worker,
    base: &SyncMemo,
    stored_target: Option<&str>,
    target_id: Option<&str>,
    question: Option<&str>,
    acts: &Actions,
    now: &str,
) -> Result<(), String> {
    let wt = w.worktree.as_deref().unwrap_or_default();
    let mut memo = acts.memo.clone();
    if let Some(put) = &acts.put {
        put_status(ctx, &w.task_id, put)?;
    }
    for text in &acts.comments {
        post_comment(ctx, &w.task_id, text)?;
        let (q_key, q_at) = (acts.memo.q_key.clone(), acts.memo.q_at.clone());
        checkpoint(ctx, &w.task_id, move |m| {
            m.q_key = q_key;
            m.q_at = q_at;
            m.relayed = Vec::new();
            m.delivered = false;
        })
        .map_err(es)?;
    }
    if let Some(send) = &acts.send {
        let tid = target_id.ok_or("no agent id to send to")?;
        let delivered = relay::deliver(
            ctx,
            se,
            &Answer {
                task_id: &w.task_id,
                worktree: wt,
                stored_target,
                label: Some(w.label.as_str()).filter(|l| !l.is_empty()),
                target_id: tid,
                question,
                send,
                memo: &acts.memo,
            },
        )?;
        if delivered && let Some(put) = &acts.sent {
            put_status(ctx, &w.task_id, put)?;
            record_push(&mut memo, put, now);
            memo.last_state = Some(put.state.clone());
        }
        if !delivered && send.message {
            // The worker moved on: the comments wait for its next idle, never dropped.
            memo.relayed.retain(|id| !send.ids.contains(id));
            memo.waiting.extend(&send.ids);
            memo.waiting.sort_unstable();
            memo.delivered = false;
        }
    }
    if let Some(msg) = &acts.notify {
        notify(ctx, msg);
    }
    ctx.store
        .write(|tx| worker_sync::put_merged(tx, base, &memo))
        .map_err(es)
}

/// Whether `se` and the board answer at all.
fn preflight(ctx: &Ctx) -> Result<(), String> {
    ctx.store.read(|c| projects::list(c, false)).map_err(es)?;
    ctx.se().probe(&ctx.cfg.root)
}

/// One full sync pass; the message for the status line. Never fails: problems become
/// `skip:` or `error:` messages.
pub fn run_sync(ctx: &Ctx) -> String {
    if let Err(e) = preflight(ctx) {
        return format!("skip: board or super.engineering not reachable ({e})");
    }
    // The comment intake (A.1.3 step 2): this pass already relays the new comments.
    if let Err(e) = intake::run_intake(ctx, Autopilot::On) {
        tracing::warn!("sync: comment intake failed: {e}");
    }
    let now = now_iso();
    // Before the cards are read, so this pass already relays to a re-opened worker.
    let reopened = match reopen::reopen_returned(ctx) {
        Ok(ids) => ids,
        Err(e) => return format!("error: {e}"),
    };
    let tracked = match ctx.store.read(worker_ops::tracked) {
        Ok(t) => t,
        Err(e) => return format!("error: {e}"),
    };
    let se = ctx.se();
    let gh = ctx.gh();
    let mut synced = 0;
    let mut failed: Vec<(&str, String)> = Vec::new();
    // The first error saying `se` stopped answering, confirmed by a second probe: the open
    // cards after it wait for the next pass instead of each waiting for its own `se` call to
    // fail. Without the probe, one hung agent timing out would hold back every later card.
    let mut down: Option<String> = None;
    let mut skipped: Vec<&str> = Vec::new();
    for w in &tracked {
        match process_card(ctx, &se, &gh, w, &now, down.is_none()) {
            Ok(Outcome::Synced) => synced += 1,
            Ok(Outcome::Untouched) => {}
            Ok(Outcome::Deferred) => skipped.push(&w.task_id),
            Err(e) if down.is_none() && is_unreachable(&e) && se.still_down(&ctx.cfg.root) => {
                skipped.push(&w.task_id);
                down = Some(e);
            }
            Err(e) => {
                tracing::warn!("sync: {}: {e}", w.task_id);
                failed.push((&w.task_id, e));
            }
        }
    }
    let mut msg = match &down {
        Some(e) => {
            tracing::warn!(
                "sync: super.engineering stopped answering, skipping {} card(s) ({}): {e}",
                skipped.len(),
                skipped.join(", ")
            );
            format!(
                "skip: super.engineering not reachable mid-pass ({}); skipped {}; synced {synced} card(s)",
                clip(e, FIRST_ERROR_CHARS),
                skipped.join(", ")
            )
        }
        None => format!("synced {synced} card(s)"),
    };
    if let Some((id, e)) = failed.first() {
        msg.push_str(&format!(
            "; {} failed (first: {id}: {})",
            failed.len(),
            clip(e, FIRST_ERROR_CHARS)
        ));
    }
    if !reopened.is_empty() {
        msg.push_str(&format!("; re-opened {}", reopened.join(", ")));
    }
    match release::release_finished(ctx) {
        Ok(released) if !released.is_empty() => {
            let list: Vec<String> = released
                .iter()
                .map(|(id, s)| format!("{id} ({})", s.as_str()))
                .collect();
            msg.push_str(&format!("; released {}", list.join(", ")));
        }
        Ok(_) => {}
        Err(e) => return format!("error: {e}"),
    }
    if down.is_some() {
        // the cleanup lists and deletes through `se`
        return msg;
    }
    match cleanup_run::cleanup_released(ctx, &gh, &now) {
        Ok(cleaned) if !cleaned.is_empty() => {
            let list: Vec<String> = cleaned
                .iter()
                .map(|(id, _, result)| format!("{id} ({result})"))
                .collect();
            msg.push_str(&format!("; worktrees {}", list.join(", ")));
        }
        Ok(_) => {}
        Err(e) => {
            tracing::warn!("sync: worktree cleanup failed: {e}");
            msg.push_str(&format!("; worktree cleanup failed: {e}"));
        }
    }
    msg
}

#[cfg(test)]
#[path = "sync_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "sync_denied_tests.rs"]
mod denied_tests;

#[cfg(test)]
#[path = "sync_outage_tests.rs"]
mod outage_tests;
