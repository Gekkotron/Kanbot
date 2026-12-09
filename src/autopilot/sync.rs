//! The sync pass, every 60 s while the autopilot is on (docs/BEHAVIOR.md, A.1.3): worker
//! state, PR and CI, the question relay, release of finished workers and worktree cleanup.
//! Writes use the actor `agent:kanban-sync`.

use std::path::Path;

use super::plan::{Actions, Snapshot, StatusPut, plan_card, record_push, worker_state};
use super::pr::{PrSources, resolve_pr_url};
use super::relay::{self, Answer};
use super::{Ctx, cleanup_run, es, release, reopen};
use crate::domain::actor::SYNC_ACTOR;
use crate::domain::ci::ci_state;
use crate::domain::question::extract_question;
use crate::domain::time::now_iso;
use crate::domain::worker::WorkerState;
use crate::ext::gh::Gh;
use crate::ext::se::Se;
use crate::store::agent_status::{self, NewAgentStatus};
use crate::store::worker_sync::{self, SyncMemo};
use crate::store::workers::Worker;
use crate::store::{StoreError, history, projects, task_ops, tasks, worker_ops};

/// Rows of history read when a worker waits (asks a question or is idle).
const HISTORY_ROWS: usize = 100;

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

/// The PR of a card and its CI: the number and the state. Errors leave the last known
/// values to the caller.
fn pr_and_ci(
    gh: &Gh,
    w: &Worker,
    card: &tasks::Task,
    worktree: &str,
) -> Result<(Option<String>, Option<i64>, String), String> {
    let src = PrSources {
        worker_pr: w.pr.as_deref(),
        links: &card.links,
        agent_pr: card.agent.as_ref().and_then(|a| a.pr_url.as_deref()),
    };
    let lookup = w.branch.as_deref().map(|b| (gh, Path::new(worktree), b));
    let url = resolve_pr_url(&src, lookup)?;
    let Some(u) = &url else {
        return Ok((None, None, "none".into()));
    };
    Ok(match gh.pr_view(u)? {
        Some(view) => (url.clone(), view.number, ci_state(&view.checks).into()),
        None => (url.clone(), None, "none".into()),
    })
}

/// One tracked card. `Ok(false)`: nothing to do for it (closed with nothing pushed);
/// `Err`: skipped this pass.
fn process_card(ctx: &Ctx, se: &Se, gh: &Gh, w: &Worker, now: &str) -> Result<bool, String> {
    let wt = w.worktree.as_deref().unwrap_or_default();
    let Some(card) = ctx
        .store
        .read(|c| tasks::get(c, &ctx.att_dir, &w.task_id, Some(0)))
        .map_err(es)?
    else {
        return Ok(false);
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
        return Ok(false);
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
        history: Vec::new(),
        last_text: None,
        running: w.state == WorkerState::Running,
    };
    if closed {
        let acts = plan_card(&snap, &memo, now);
        finish_closed(ctx, &acts, &w.task_id)?;
        return Ok(true);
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
    let (pr_url, pr_number, ci) = match pr_and_ci(gh, w, &card, wt) {
        Ok(found) => found,
        Err(e) => {
            tracing::warn!(
                "sync: {}: PR lookup failed, keeping last known: {e}",
                w.task_id
            );
            (
                memo.pr_url.clone(),
                memo.pr_number,
                memo.ci.clone().unwrap_or_else(|| "none".into()),
            )
        }
    };
    snap.state = state;
    snap.question = question.clone();
    snap.pr_url = pr_url.clone();
    snap.pr_number = pr_number;
    snap.ci = ci.clone();
    snap.last_text = text;
    if matches!(state, "question" | "idle") {
        snap.history = ctx
            .store
            .read(|c| history::for_task(c, &w.task_id, Some(HISTORY_ROWS)))
            .map_err(es)?;
    }
    let mut acts = plan_card(&snap, &memo, now);
    acts.memo.pr_url = pr_url;
    acts.memo.pr_number = pr_number;
    acts.memo.ci = Some(ci);
    execute(
        ctx,
        se,
        w,
        target.as_deref(),
        target_id.as_deref(),
        question.as_deref(),
        &acts,
        now,
    )?;
    Ok(true)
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

fn finish_closed(ctx: &Ctx, acts: &Actions, task_id: &str) -> Result<(), String> {
    if acts.delete {
        ctx.store
            .write(|tx| agent_status::clear(tx, task_id).map(|_| ()))
            .map_err(es)?;
        ctx.publish_agent(task_id);
    }
    ctx.store
        .write(|tx| worker_sync::put(tx, &acts.memo))
        .map_err(es)
}

/// Do the plan in order. Irreversible steps checkpoint the memo, so a later failure cannot
/// repeat them; the final memo is saved only when everything worked.
#[allow(clippy::too_many_arguments)]
fn execute(
    ctx: &Ctx,
    se: &Se,
    w: &Worker,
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
    }
    if let Some(msg) = &acts.notify {
        notify(ctx, msg);
    }
    ctx.store
        .write(|tx| worker_sync::put(tx, &memo))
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
    for w in &tracked {
        match process_card(ctx, &se, &gh, w, &now) {
            Ok(true) => synced += 1,
            Ok(false) => {}
            Err(e) => tracing::warn!("sync: {}: {e}", w.task_id),
        }
    }
    let mut msg = format!("synced {synced} card(s)");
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
