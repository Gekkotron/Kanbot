//! The dispatcher: starts workers for Approved cards, replacing the LLM main agent
//! (docs/ARCHITECTURE.md, "Dispatcher"; docs/BEHAVIOR.md, A.1.8). One run is: read the
//! projects, release workers the board no longer wants, block dead ones, top Approved up
//! from agent-ready Backlog cards where a project asks for it, then claim and start cards
//! in pick order while the caps allow.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};

use super::caps::{Candidate, Caps, Refusal, sort_queue};
use super::discover::{ProjectInfo, blocked_blank, discover, high_candidates};
use super::start::{Start, start_card_at, start_forced_at};
use super::{Ctx, PassResult, reconcile, recover, recover_worker, refill, resume, wake};
use crate::domain::settings::Settings;
use crate::domain::time::parse_iso;
use crate::ext::se::{AGENT_TIMEOUT, primary_projects};
use crate::ext::se_workspace::project_meta;
use crate::store::command_ops;
use crate::store::recovery::{self, Episode, PATH_START};
use crate::store::settings as store_settings;
use crate::store::tasks;

/// The caps, from the settings; the built-in ones when the settings cannot be read.
fn read_settings(ctx: &Ctx) -> (Settings, Caps) {
    match ctx.store.read(store_settings::current) {
        Ok(s) => (
            s,
            Caps {
                total: s.max_workers_total,
                per_project: s.max_workers_per_project,
            },
        ),
        Err(e) => {
            tracing::warn!("dispatch: settings unavailable, using built-in caps: {e}");
            let mut s = Settings::defaults(None);
            s.autopilot_enabled = true;
            (s, Caps::default())
        }
    }
}

/// Every Approved card of a project without a problem, in pick order.
fn queue(projects: &[ProjectInfo]) -> Vec<Candidate> {
    let mut q: Vec<Candidate> = projects
        .iter()
        .filter(|p| p.problem.is_none())
        .flat_map(|p| p.approved.iter().cloned())
        .collect();
    sort_queue(&mut q);
    q
}

/// Whether a card is still waiting in Approved (not archived), read now.
fn still_approved(ctx: &Ctx, card_id: &str) -> bool {
    ctx.store
        .read(|c| tasks::get(c, &ctx.att_dir, card_id, Some(0)))
        .ok()
        .flatten()
        .is_some_and(|t| t.status == "approved" && t.archived_at.is_none())
}

/// The queue with the forced cards first (in pick order), each flagged. Forced requests for
/// cards that left Approved are dropped; those of a project with a problem wait in the set.
fn ordered(ctx: &Ctx, queue: Vec<Candidate>) -> Vec<(Candidate, bool)> {
    if !ctx.forced.is_empty() {
        ctx.forced.retain(|id| still_approved(ctx, id));
    }
    let (forced, rest): (Vec<_>, Vec<_>) = queue
        .into_iter()
        .partition(|c| ctx.forced.contains(&c.card_id));
    let forced = forced.into_iter().map(|c| (c, true));
    forced.chain(rest.into_iter().map(|c| (c, false))).collect()
}

/// Reviews now: (running, queued ones that could start now); none when the store cannot
/// say. The review queue runs at most `max_reviewers` at once, so a queued review past that
/// limit cannot take a slot yet and holds none.
fn reviews(ctx: &Ctx, max_reviewers: i64) -> (i64, i64) {
    let jobs = ctx
        .store
        .read(|c| command_ops::list_jobs(c, crate::review::REVIEW_KEY))
        .unwrap_or_default();
    let running = jobs.iter().filter(|j| j.running).count() as i64;
    let queued = jobs.len() as i64 - running;
    (running, queued.min((max_reviewers - running).max(0)))
}

/// What a run did, as the status line. `held`: why cards wait for the load to drop, and
/// how many. `reviews_first`: the queued reviews a card waited for. `paced`: why the worker
/// total is below the setting (the usage forecast).
#[allow(clippy::too_many_arguments)]
fn summary(
    started: &[String],
    cancelled: &[String],
    resumed: &[String],
    blocked: &[String],
    skipped: usize,
    held: Option<(String, usize)>,
    reviews_first: i64,
    paced: Option<&str>,
) -> String {
    let mut parts = Vec::new();
    if !started.is_empty() {
        parts.push(format!("started {}", started.join(", ")));
    }
    if !cancelled.is_empty() {
        parts.push(format!("released {} (cancelled)", cancelled.join(", ")));
    }
    if !resumed.is_empty() {
        parts.push(format!("resumed {} (worker gone)", resumed.join(", ")));
    }
    if !blocked.is_empty() {
        parts.push(format!("blocked {} (worker gone)", blocked.join(", ")));
    }
    if skipped > 0 {
        parts.push(format!("{skipped} card(s) skipped"));
    }
    if let Some((why, n)) = held.filter(|(_, n)| *n > 0) {
        parts.push(format!("{why} ({n} card(s) waiting)"));
    }
    if reviews_first > 0 {
        parts.push(format!(
            "waiting for {reviews_first} queued review(s) first"
        ));
    }
    if let Some(text) = paced.filter(|_| !parts.is_empty()) {
        parts.push(format!("usage: {text}"));
    }
    if parts.is_empty() {
        "nothing to start".into()
    } else {
        parts.join("; ")
    }
}

/// The status line with the cards taken back from a start block first (A.1.8, step 4).
fn with_recovered(recovered: &[String], rest: String) -> String {
    if recovered.is_empty() {
        return rest;
    }
    let part = format!(
        "tried again {} (transient start failure)",
        recovered.join(", ")
    );
    if rest == "nothing to start" {
        part
    } else {
        format!("{part}; {rest}")
    }
}

/// The run's status line with the auto-refill part first: `refilled 3 (demo 3); started …`.
fn with_refills(refilled: Option<String>, rest: String) -> String {
    match refilled {
        Some(r) if rest == "nothing to start" => r,
        Some(r) => format!("{r}; {rest}"),
        None => rest,
    }
}

/// Why starts wait, if they do (the machine overloaded: crate::load; the Claude usage:
/// crate::usage), and the usage forecast's lower worker total, which `caps` takes. Only forced
/// starts go while a hold lasts.
fn hold_and_pace(
    ctx: &Ctx,
    settings: &Settings,
    caps: &mut Caps,
) -> (Option<String>, Option<String>, i64) {
    let hold = ctx
        .load
        .check(settings)
        .map(|h| h.text())
        .or_else(|| ctx.usage.hold(settings));
    // A hold starts nothing, so a lower cap would only add noise to its line.
    let pace = ctx
        .usage
        .cap(settings, caps.total)
        .filter(|_| hold.is_none());
    // The cap counts workers and reviews: the running reviews take their share, and the
    // queued ones that can start now come first, since a review finishes a card and a
    // worker starts one (T-603).
    let mut queued_reviews = 0;
    if let Some(p) = &pace {
        let (running, queued) = reviews(ctx, settings.max_reviewers);
        queued_reviews = queued;
        caps.total = (p.cap - running - queued).max(0);
    }
    (hold, pace.map(|p| p.text), queued_reviews)
}

/// One dispatcher run. Never fails: problems become the result text, and the first start
/// that failed becomes the `error`.
pub fn run_dispatch(ctx: &Ctx) -> PassResult {
    run_dispatch_at(ctx, Utc::now())
}

/// Whether a card waits on a recoverable start failure at `now` (docs/BEHAVIOR.md, A.1.8,
/// step 4). A person's move since the failure ends the wait instead.
fn waiting(ctx: &Ctx, card_id: &str, row: &Episode, now: DateTime<Utc>) -> bool {
    let due = row.next_at.as_deref().and_then(parse_iso);
    if due.is_none_or(|due| due <= now) {
        return false;
    }
    let moved = ctx
        .store
        .read(|c| recovery::person_moved_since(c, card_id, &row.started_at))
        .unwrap_or(false);
    if moved && let Err(e) = ctx.store.write(|tx| recovery::end(tx, card_id, PATH_START)) {
        tracing::warn!("dispatch: {card_id}: cannot end the wait: {e}");
    }
    !moved
}

/// [`run_dispatch`] at a given time, which the waits of recoverable start failures read.
pub fn run_dispatch_at(ctx: &Ctx, now: DateTime<Utc>) -> PassResult {
    let (settings, mut caps) = read_settings(ctx);
    if !settings.autopilot_enabled {
        return PassResult::ok("skip: the autopilot is off");
    }
    if settings.automation_paused {
        return PassResult::ok("skip: automation is paused");
    }
    let (se_map, meta) = match ctx.se().workspace_list(AGENT_TIMEOUT) {
        Ok(data) => (
            primary_projects(&data, super::real_path),
            project_meta(&data),
        ),
        Err(e) => {
            return PassResult::classify(format!("skip: super.engineering not reachable ({e})"));
        }
    };
    ctx.se_cache.set(se_map.clone());
    ctx.se_cache.set_blocked(blocked_blank(&meta));
    let projects = match discover(ctx, &se_map, &meta) {
        Ok(p) => p,
        Err(e) => return PassResult::classify(format!("error: {e}")),
    };
    let cancelled = reconcile::reconcile(ctx).unwrap_or_else(|e| {
        tracing::warn!("dispatch: reconcile failed: {e}");
        Vec::new()
    });
    let high = high_candidates(&projects);
    // Before the recoveries, on purpose: a card coming back from a worker block asks the same
    // hold and the same paced total as a start (its `Room`). Reading them first has no other
    // effect: the pace only lowers `caps.total`, which no recovery before this point reads.
    let (hold, pace, queued_reviews) = hold_and_pace(ctx, &settings, &mut caps);
    let recovered = recover::recover_start_blocks(ctx, now);
    let room = recover_worker::Room {
        caps: &caps,
        high: &high,
        projects: &projects,
        held: hold.is_some(),
    };
    // A card moved back holds its slot until the sync re-opens its worker: every claim counts
    // the rows the sync will re-open (`reopen::returning`), in this run and the next ones.
    let worker_blocks = recover_worker::recover_worker_blocks(ctx, now, &room);
    let resumed = resume::resume_gone(ctx);
    let blocked = reconcile::block_dead(ctx).unwrap_or_else(|e| {
        tracing::warn!("dispatch: dead worker check failed: {e}");
        Vec::new()
    });
    // Auto-refill before the queue: a machine move into Approved wakes no dispatcher, so
    // this run must read the Approved lists again to start the promoted cards.
    let refilled = refill::refill(ctx, &projects);
    let projects = if refilled.is_empty() && recovered.is_empty() {
        projects
    } else {
        match discover(ctx, &se_map, &meta) {
            Ok(p) => p,
            Err(e) => return PassResult::classify(format!("error: {e}")),
        }
    };
    let high = high_candidates(&projects);
    // Comments first: a person waits on them, and they take slots like any start.
    let gates = wake::Gates {
        caps: &caps,
        high: &high,
        hold: hold.as_deref(),
    };
    let wakes = wake::wake_for_comments(ctx, &projects, &gates);
    let mut reviews_first = 0;
    let mut held = 0;
    let by_id: HashMap<&str, &ProjectInfo> = projects.iter().map(|p| (p.id.as_str(), p)).collect();
    let waits: HashMap<String, Episode> = ctx
        .store
        .read(|c| recovery::list(c, PATH_START))
        .unwrap_or_default()
        .into_iter()
        .map(|e| (e.task_id.clone(), e))
        .collect();
    let mut closed_projects: HashSet<String> = HashSet::new();
    let (mut started, mut skipped, mut error) = (Vec::new(), 0, wakes.error.clone());
    for (cand, forced) in ordered(ctx, queue(&projects)) {
        if !forced && hold.is_some() {
            held += 1;
            continue;
        }
        if !forced && closed_projects.contains(&cand.project_id) {
            continue;
        }
        if !forced && ctx.backoff.skip(&cand.card_id) {
            tracing::debug!(
                "dispatch: {}: in back-off after a failed start",
                cand.card_id
            );
            continue;
        }
        if let Some(row) = waits.get(&cand.card_id).filter(|_| !forced)
            && waiting(ctx, &cand.card_id, row, now)
        {
            tracing::debug!(
                "dispatch: {}: waiting after a recoverable start failure",
                cand.card_id
            );
            continue;
        }
        let project = by_id[cand.project_id.as_str()];
        let outcome = if forced {
            ctx.forced.take(&cand.card_id);
            tracing::info!("dispatch: {}: forced start", cand.card_id);
            start_forced_at(ctx, project, &cand, now)
        } else {
            start_card_at(ctx, &caps, &high, project, &cand, now)
        };
        match outcome {
            Start::Started(_) => started.push(cand.card_id.clone()),
            Start::Refused(Refusal::Total(why)) => {
                tracing::info!("dispatch: {why}");
                reviews_first = queued_reviews;
                break;
            }
            Start::Refused(Refusal::Project(why)) => {
                tracing::info!("dispatch: {}: {why}", cand.project_id);
                closed_projects.insert(cand.project_id.clone());
            }
            Start::Skipped(why) => {
                tracing::info!("dispatch: {}: skipped ({why})", cand.card_id);
                skipped += 1;
            }
            Start::SeRefused(why) => {
                tracing::warn!(
                    "dispatch: {}: super.engineering refused: {why}",
                    cand.card_id
                );
                if forced {
                    ctx.forced.add(&cand.card_id);
                }
                error = Some(format!(
                    "super.engineering refused to create a worktree: {why}"
                ));
                break;
            }
            Start::HalfStarted(why) => {
                tracing::warn!("dispatch: {}: worker did not start: {why}", cand.card_id);
                error = Some(format!("{}: could not start a worker: {why}", cand.card_id));
                break;
            }
            Start::Failed(why) | Start::Blocked(why) => {
                tracing::warn!("dispatch: {}: could not start: {why}", cand.card_id);
                error.get_or_insert(format!("{}: could not start a worker: {why}", cand.card_id));
            }
        }
    }
    let rest = summary(
        &started,
        &cancelled,
        &resumed,
        &blocked,
        skipped,
        hold.map(|h| (h, held)),
        reviews_first,
        pace.as_deref(),
    );
    let rest = match wakes.summary() {
        Some(w) if rest == "nothing to start" => w,
        Some(w) => format!("{w}; {rest}"),
        None => rest,
    };
    PassResult {
        result: with_refills(
            refill::summary(&refilled),
            recover_worker::with_worker_blocks(&worker_blocks, with_recovered(&recovered, rest)),
        ),
        error,
    }
}

#[cfg(test)]
#[path = "dispatch_backoff_tests.rs"]
mod backoff_tests;
#[cfg(test)]
#[path = "dispatch_forced_tests.rs"]
mod forced_tests;
#[cfg(test)]
#[path = "dispatch_load_tests.rs"]
mod load_tests;
#[cfg(test)]
#[path = "start_recovery_tests.rs"]
mod recovery_tests;
#[cfg(test)]
#[path = "dispatch_refill_tests.rs"]
mod refill_tests;
#[cfg(test)]
#[path = "dispatch_reserve_tests.rs"]
mod reserve_tests;
#[cfg(test)]
#[path = "dispatch_tests.rs"]
mod tests;
#[cfg(test)]
#[path = "dispatch_usage_tests.rs"]
mod usage_tests;
#[cfg(test)]
#[path = "dispatch_wake_route_tests.rs"]
mod wake_route_tests;
#[cfg(test)]
#[path = "dispatch_wake_tests.rs"]
mod wake_tests;
