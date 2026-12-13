//! Comment wakes (docs/BEHAVIOR.md, A.1.8 step 3): a person's comment queued on a card
//! whose worker no longer runs reaches one. A released worker whose worktree is still on
//! disk is brought back in it (the card goes back to In progress); otherwise a new worker
//! starts on the card, its brief holding the comments. Both wait for the caps, the holds and
//! the project's problems, saying so once, and never drop the comment. Each outcome is one
//! machine comment on the card.

use std::collections::HashMap;
use std::path::Path;

use super::caps::{Candidate, Caps};
use super::discover::{ProjectInfo, with_target};
use super::start::{Start, no_workspace, refusal, start_for_comment, wake_refused};
use super::wake_deliver::{Delivered, deliver};
use super::{Ctx, basename, es};
use crate::domain::actor::AUTOPILOT_ACTOR;
use crate::domain::comment_route::{
    Autopilot, CardFacts, Route, STARTED, for_a_person, moves_back, noted, queued, route,
    woken_busy, woken_launched, woken_sent,
};
use crate::domain::provider::Provider;
use crate::domain::time::now_iso;
use crate::domain::worker::WorkerState;
use crate::ext::se::{is_refusal, is_unreachable};
use crate::store::history::HistoryRow;
use crate::store::tasks::Task;
use crate::store::workers::Worker;
use crate::store::{StoreError, history, task_ops, tasks, worker_ops, worker_sync, workers};

/// What the comment wakes of one dispatcher run did, by card id.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Wakes {
    pub woken: Vec<String>,
    pub started: Vec<String>,
    pub queued: Vec<String>,
    /// The first failure worth the run's `last_error`.
    pub error: Option<String>,
}

impl Wakes {
    /// `comments: woke T-1; started T-2; queued T-3`, `None` when nothing happened.
    pub fn summary(&self) -> Option<String> {
        let parts: Vec<String> = [
            ("woke", &self.woken),
            ("started", &self.started),
            ("queued", &self.queued),
        ]
        .iter()
        .filter(|(_, ids)| !ids.is_empty())
        .map(|(what, ids)| format!("{what} {}", ids.join(", ")))
        .collect();
        (!parts.is_empty()).then(|| format!("comments: {}", parts.join("; ")))
    }
}

/// What the caps, holds and project allow this run.
pub struct Gates<'a> {
    pub caps: &'a Caps,
    pub high: &'a [String],
    /// What holds the workers of a CLI (the load, its usage, its refusal), as its text.
    pub hold: &'a dyn Fn(Provider) -> Option<String>,
    /// The CLI new workers start on (the worker setting); a released worker wakes on its own.
    pub starts_on: Provider,
}

enum Outcome {
    Nothing,
    Woken,
    Started,
    Queued,
    Failed(String),
    /// The launcher refuses: the run stops trying. The run's error text.
    SeRefused(String),
}

/// Wake or start a worker for every card with comments waiting and no running worker.
pub fn wake_for_comments(ctx: &Ctx, projects: &[ProjectInfo], gates: &Gates) -> Wakes {
    let mut out = Wakes::default();
    let cards = match ctx.store.read(worker_sync::with_waiting) {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!("dispatch: cannot read the waiting comments: {e}");
            return out;
        }
    };
    let by_id: HashMap<&str, &ProjectInfo> = projects.iter().map(|p| (p.id.as_str(), p)).collect();
    for card_id in cards {
        match wake_card(ctx, &by_id, gates, &card_id) {
            Ok(Outcome::Nothing) => {}
            Ok(Outcome::Woken) => out.woken.push(card_id),
            Ok(Outcome::Started) => out.started.push(card_id),
            Ok(Outcome::Queued) => out.queued.push(card_id),
            Ok(Outcome::Failed(e)) => {
                out.error
                    .get_or_insert(format!("{card_id}: could not wake a worker: {e}"));
            }
            Ok(Outcome::SeRefused(e)) => {
                out.error = Some(e);
                break;
            }
            Err(e) => tracing::warn!("dispatch: {card_id}: comment wake failed: {e}"),
        }
    }
    out
}

/// Forget the waiting comments `done` (all of them when `None`), with the queued note.
fn settle(ctx: &Ctx, card_id: &str, done: Option<&[i64]>) -> Result<(), String> {
    ctx.store
        .write(|tx| settle_in(tx, card_id, done))
        .map_err(es)
}

fn settle_in(
    tx: &rusqlite::Connection,
    card_id: &str,
    done: Option<&[i64]>,
) -> crate::store::Result<()> {
    worker_sync::update(tx, card_id, |m| {
        match done {
            Some(ids) => {
                m.waiting.retain(|id| !ids.contains(id));
                m.relayed.extend(ids);
            }
            None => m.waiting.clear(),
        }
        m.waiting_note = None;
    })
}

/// Say once why the comments wait.
fn wait(ctx: &Ctx, card_id: &str, noted_before: bool, reason: &str) -> Result<Outcome, String> {
    if !noted_before {
        ctx.store
            .write(|tx| {
                task_ops::comment(tx, card_id, &queued(reason), AUTOPILOT_ACTOR)?;
                worker_sync::update(tx, card_id, |m| m.waiting_note = Some(reason.into()))
            })
            .map_err(es)?;
        tracing::info!("dispatch: {card_id}: comment waits ({reason})");
    }
    Ok(Outcome::Queued)
}

fn wake_card(
    ctx: &Ctx,
    by_id: &HashMap<&str, &ProjectInfo>,
    gates: &Gates,
    card_id: &str,
) -> Result<Outcome, String> {
    let (memo, current, card) = ctx
        .store
        .read(|c| {
            Ok((
                worker_sync::get(c, card_id)?,
                workers::current(c, card_id)?,
                tasks::get(c, &ctx.att_dir, card_id, Some(0))?,
            ))
        })
        .map_err(es)?;
    let Some(memo) = memo.filter(|m| !m.waiting.is_empty()) else {
        return Ok(Outcome::Nothing);
    };
    if current
        .as_ref()
        .is_some_and(|w| w.state == WorkerState::Running)
    {
        return Ok(Outcome::Nothing); // the relay's (A.1.4)
    }
    let Some(card) = card else {
        return Ok(Outcome::Nothing);
    };
    let pending = ctx
        .store
        .read(|c| history::human_comments_in(c, card_id, &memo.waiting))
        .map_err(es)?;
    if pending.is_empty() {
        settle(ctx, card_id, None)?;
        return Ok(Outcome::Nothing);
    }
    let project = by_id.get(card.project_id.as_str()).copied();
    let facts = CardFacts {
        status: &card.status,
        archived: card.archived_at.is_some(),
        excluded: project.is_none(),
        autopilot: Autopilot::On,
        running_worker: false,
        worked_by_autopilot: current.is_some(),
        for_a_person: for_a_person(card.assignee.as_deref()),
    };
    match route(facts) {
        Route::Queue => {}
        Route::Brief => {
            settle(ctx, card_id, None)?;
            return Ok(Outcome::Nothing);
        }
        Route::Note(why) => {
            ctx.store
                .write(|tx| {
                    task_ops::comment(tx, card_id, &noted(&why), AUTOPILOT_ACTOR)?;
                    settle_in(tx, card_id, None)
                })
                .map_err(es)?;
            return Ok(Outcome::Nothing);
        }
    }
    let project = project.expect("routed: the project is known");
    let noted_before = memo.waiting_note.is_some();
    if let Some(p) = &project.problem {
        let reason = format!("its project cannot start workers: {p}");
        return wait(ctx, card_id, noted_before, &reason);
    }
    let on_disk = current.filter(|w| w.worktree.as_deref().is_some_and(|p| Path::new(p).is_dir()));
    // A released worker wakes on its own CLI; a new one starts on the worker setting's.
    let cli = on_disk.as_ref().map_or(gates.starts_on, |w| w.provider());
    if let Some(hold) = held(gates, cli) {
        return wait(ctx, card_id, noted_before, &hold);
    }
    if ctx.backoff.skip(card_id) {
        return Ok(Outcome::Nothing);
    }
    match on_disk {
        Some(w) => wake_worker(ctx, gates, project, &card, &w, &pending, noted_before),
        None => start_new(ctx, gates, project, &card, &pending, noted_before),
    }
}

/// Why the workers of `cli` wait now, if they do, without the `held: ` of the status line.
fn held(gates: &Gates, cli: Provider) -> Option<String> {
    (gates.hold)(cli).map(|h| h.strip_prefix("held: ").map_or(h.clone(), str::to_string))
}

/// The comments as one text, and their ids.
fn joined(pending: &[HistoryRow]) -> (String, Vec<i64>) {
    let text = pending
        .iter()
        .map(|r| r.comment.clone().unwrap_or_default())
        .collect::<Vec<_>>()
        .join("\n\n");
    (text, pending.iter().map(|r| r.id).collect())
}

/// Case 2: the released worker `w` comes back in its worktree.
fn wake_worker(
    ctx: &Ctx,
    gates: &Gates,
    project: &ProjectInfo,
    card: &Task,
    w: &Worker,
    pending: &[HistoryRow],
    noted_before: bool,
) -> Result<Outcome, String> {
    let claimed = ctx
        .store
        .write(|tx| {
            if let Some(r) = refusal(tx, gates.caps, gates.high, project)? {
                return Ok(Err(r));
            }
            Ok(Ok(worker_ops::reawaken(tx, w.id)?))
        })
        .map_err(es)?;
    match claimed {
        Err(r) => {
            let reason = format!("worker caps full ({})", r.text());
            return wait(ctx, &card.id, noted_before, &reason);
        }
        Ok(false) => return Ok(Outcome::Nothing),
        Ok(true) => {}
    }
    let moved = moves_back(&card.status);
    let (text, ids) = joined(pending);
    match deliver(ctx, w, &card.status, moved, &text) {
        Ok(d) => {
            finish_wake(ctx, card, w, moved, &d, &ids)?;
            tracing::info!("dispatch: {}: worker woken for a comment ({d:?})", card.id);
            Ok(Outcome::Woken)
        }
        Err(e) => {
            ctx.store
                .write(|tx| worker_ops::restore_release(tx, w))
                .map_err(es)?;
            if is_refusal(&e) {
                return Ok(Outcome::SeRefused(wake_refused(project.launcher, &e)));
            }
            if is_unreachable(&e) {
                tracing::warn!("dispatch: {}: comment wake waits for se: {e}", card.id);
                return Ok(Outcome::Nothing);
            }
            // The worker cannot be reached in its worktree: a new one takes the comment, on
            // the worker setting's CLI, once nothing holds that CLI.
            tracing::warn!("dispatch: {}: cannot wake the worker: {e}", card.id);
            if let Some(hold) = held(gates, gates.starts_on) {
                return wait(ctx, &card.id, noted_before, &hold);
            }
            start_new(ctx, gates, project, card, pending, noted_before)
        }
    }
}

/// The wake worked: the card goes back to In progress with the one comment that says so.
fn finish_wake(
    ctx: &Ctx,
    card: &Task,
    w: &Worker,
    moved: bool,
    d: &Delivered,
    ids: &[i64],
) -> Result<(), String> {
    let wt = basename(w.worktree.as_deref().unwrap_or_default());
    let text = match d {
        Delivered::Sent => woken_sent(&wt),
        Delivered::Launched(_) => woken_launched(&wt),
        Delivered::Busy => woken_busy(&wt),
    };
    ctx.store
        .write(|tx| {
            if let Delivered::Launched(target) = d {
                worker_ops::set_resumed(tx, w.id, target.as_deref(), &now_iso())?;
            }
            let move_back = moved.then(|| {
                task_ops::move_to(
                    tx,
                    &card.id,
                    "in_progress",
                    AUTOPILOT_ACTOR,
                    Some(&text),
                    None,
                    Some(&card.status),
                )
            });
            match move_back {
                Some(Ok(())) => {}
                Some(Err(StoreError::Conflict(_))) | None => {
                    task_ops::comment(tx, &card.id, &text, AUTOPILOT_ACTOR)?
                }
                Some(Err(e)) => return Err(e),
            }
            // Busy: the relay sends them at the worker's next idle, in a new episode.
            let done = (*d != Delivered::Busy).then_some(ids);
            worker_sync::update(tx, &card.id, |m| {
                if let Some(ids) = done {
                    m.waiting.retain(|id| !ids.contains(id));
                    m.relayed.extend(ids);
                }
                m.waiting_note = None;
                m.q_key = None;
                m.q_at = None;
                m.delivered = false;
            })
        })
        .map_err(es)
}

/// Case 3: no worker can be reached; a new one starts on the card, its brief holding the
/// comments.
fn start_new(
    ctx: &Ctx,
    gates: &Gates,
    project: &ProjectInfo,
    card: &Task,
    pending: &[HistoryRow],
    noted_before: bool,
) -> Result<Outcome, String> {
    // The start would be skipped, run after run: say once that the comment waits, as for
    // any project problem (T-612).
    if project.se_project.is_none() || project.se_workspace.is_none() {
        let reason = no_workspace(project.launcher);
        let reason = format!("its project cannot start workers: {reason}");
        return wait(ctx, &card.id, noted_before, &reason);
    }
    let cand = Candidate {
        project_id: project.id.clone(),
        project_priority: project.priority.clone(),
        card_id: card.id.clone(),
        title: card.title.clone(),
        priority: card.priority.clone(),
        moved_at: card.moved_at.clone(),
    };
    let ids: Vec<i64> = pending.iter().map(|r| r.id).collect();
    let project = with_target(ctx, project);
    let start = start_for_comment(ctx, gates.caps, gates.high, &project, &cand, &card.status);
    match start {
        Start::Started(_) => {
            ctx.store
                .write(|tx| {
                    task_ops::comment(tx, &card.id, STARTED, AUTOPILOT_ACTOR)?;
                    settle_in(tx, &card.id, Some(&ids))
                })
                .map_err(es)?;
            tracing::info!("dispatch: {}: new worker started for a comment", card.id);
            Ok(Outcome::Started)
        }
        Start::Refused(r) => {
            let reason = format!("worker caps full ({})", r.text());
            wait(ctx, &card.id, noted_before, &reason)
        }
        // A worker runs now (the relay's), or a person moved the card meanwhile (the next
        // run routes the comments from its new column): nothing to say yet.
        Start::Skipped(why) => {
            tracing::info!("dispatch: {}: comment start skipped ({why})", card.id);
            Ok(Outcome::Nothing)
        }
        Start::SeRefused(e, _) => Ok(Outcome::SeRefused(wake_refused(project.launcher, &e))),
        // Back where it was, in the back-off: tried again after it.
        Start::Failed(e) => Ok(Outcome::Failed(e)),
        // Blocked with the reason: a person takes it from there.
        Start::Blocked(e) | Start::HalfStarted(e) => {
            settle(ctx, &card.id, None)?;
            Ok(Outcome::Failed(e))
        }
    }
}
