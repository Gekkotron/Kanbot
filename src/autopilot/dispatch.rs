//! The dispatcher: starts workers for Approved cards, replacing the LLM main agent
//! (docs/ARCHITECTURE.md, "Dispatcher"; docs/BEHAVIOR.md, A.1.8). One run is: read the
//! projects, release workers the board no longer wants, block dead ones, top Approved up
//! from agent-ready Backlog cards where a project asks for it, then claim and start cards
//! in pick order while the caps allow.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};

use super::caps::{Candidate, Caps, Refusal, sort_queue};
use super::discover::{ProjectInfo, blocked_blank, discover, high_candidates};
use super::dispatch_pace::{hold_and_pace, hold_on, provider_hold, worker_provider};
use super::dispatch_skip::{passed_over, start_waits};
use super::launch::refusal_text;
use super::start::{Start, start_card_at, start_forced_at};
use super::{Ctx, PassResult, launchers, reconcile, recover, recover_worker, refill, resume, wake};
use crate::domain::launcher::display;
use crate::domain::settings::Settings;
use crate::ext::se::AGENT_TIMEOUT;
use crate::store::settings as store_settings;
use crate::store::tasks;

/// The caps, from the settings; the built-in ones when the settings cannot be read. With
/// auto agents the total is the start value (no fresh reading) and the per-project default is
/// the auto ceiling.
fn read_settings(ctx: &Ctx) -> (Settings, Caps) {
    match ctx.store.read(store_settings::current) {
        Ok(s) => (
            s,
            Caps {
                total: s.agent_start(),
                per_project: s.project_default_cap(),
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

/// One dispatcher run. Never fails: problems become the result text, and the first start
/// that failed becomes the `error`.
pub fn run_dispatch(ctx: &Ctx) -> PassResult {
    run_dispatch_at(ctx, Utc::now())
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
    let kinds = match launchers::in_use(ctx) {
        Ok(k) => k,
        Err(e) => return PassResult::classify(format!("error: {e}")),
    };
    // One inventory per launcher in use. Only when none answers does the run stop; the
    // projects of one that does not answer wait (`<Name> not reachable`).
    let views = launchers::read_views(ctx, &kinds, AGENT_TIMEOUT);
    let down = views.down();
    if views.all_down() {
        return PassResult::classify(format!("skip: {}", down.join("; ")));
    }
    for (kind, view) in views.read() {
        ctx.se_cache.set(kind, view.primaries.clone());
        ctx.se_cache.set_blocked(kind, blocked_blank(&view.meta));
    }
    let projects = match discover(ctx, &views) {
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
    let load = ctx.load.check(&settings).map(|h| h.text());
    let (hold, pace, share) = hold_and_pace(ctx, &settings, load.as_deref(), &mut caps, now);
    // A worker brought back runs on its own CLI: that CLI's usage and refusal hold it, not
    // the worker setting's (T-611).
    let hold_for = |p| hold_on(ctx, &settings, load.as_deref(), p, now);
    // A refused worker CLI is named in the run's error while it holds the starts.
    let refused = provider_hold(ctx, now);
    let recovered = recover::recover_start_blocks(ctx, now);
    let room = recover_worker::Room {
        caps: &caps,
        high: &high,
        projects: &projects,
        hold: &hold_for,
    };
    // A card moved back holds its slot until the sync re-opens its worker: every claim counts
    // the rows the sync will re-open (`reopen::returning`), in this run and the next ones.
    let worker_blocks = recover_worker::recover_worker_blocks(ctx, now, &room);
    let resumed = resume::resume_gone(ctx, &views.answered_kinds());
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
        match discover(ctx, &views) {
            Ok(p) => p,
            Err(e) => return PassResult::classify(format!("error: {e}")),
        }
    };
    let high = high_candidates(&projects);
    // Comments first: a person waits on them, and they take slots like any start.
    let gates = wake::Gates {
        caps: &caps,
        high: &high,
        hold: &hold_for,
        starts_on: worker_provider(ctx),
    };
    let wakes = wake::wake_for_comments(ctx, &projects, &gates);
    let mut reviews_first = 0;
    let mut held = 0;
    let by_id: HashMap<&str, &ProjectInfo> = projects.iter().map(|p| (p.id.as_str(), p)).collect();
    let waits = start_waits(ctx);
    let mut closed_projects: HashSet<String> = HashSet::new();
    let (mut started, mut skipped, mut error) = (Vec::new(), 0, wakes.error.clone());
    if error.is_none() && refused.is_some() && hold == refused {
        error = refused.clone();
    }
    let order = ordered(ctx, queue(&projects));
    for (i, (cand, forced)) in order.iter().cloned().enumerate() {
        if !forced && hold.is_some() {
            held += 1;
            continue;
        }
        if !forced && closed_projects.contains(&cand.project_id) {
            continue;
        }
        if let Some(why) = passed_over(ctx, &waits, &cand, forced, now) {
            tracing::debug!("dispatch: {}: {why}", cand.card_id);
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
            Start::Refused(refusal) => {
                // The status line names the queued reviews only when their share is what
                // refused a card (T-616). A board-cap refusal ends the run, so it also asks
                // for the open projects later in the queue that have a card the loop would
                // have tried, not only ones in back-off or waiting (T-637).
                let mut asked = vec![project.id.as_str()];
                if matches!(refusal, Refusal::Total(_)) {
                    for (c, f) in &order[i + 1..] {
                        let id = c.project_id.as_str();
                        if !closed_projects.contains(id)
                            && !asked.contains(&id)
                            && passed_over(ctx, &waits, c, *f, now).is_none()
                        {
                            asked.push(id);
                        }
                    }
                }
                if share.refused_any(ctx, &caps, &high, asked.iter().map(|id| by_id[id])) {
                    reviews_first = share.queued;
                }
                match refusal {
                    Refusal::Total(why) => {
                        tracing::info!("dispatch: {why}");
                        break;
                    }
                    Refusal::Project(why) => {
                        tracing::info!("dispatch: {}: {why}", cand.project_id);
                        closed_projects.insert(cand.project_id.clone());
                    }
                }
            }
            Start::Skipped(why) => {
                tracing::info!("dispatch: {}: skipped ({why})", cand.card_id);
                skipped += 1;
            }
            Start::SeRefused(why, provider) => {
                let name = display(project.launcher);
                tracing::warn!("dispatch: {}: {name} refused: {why}", cand.card_id);
                if forced {
                    ctx.forced.add(&cand.card_id);
                }
                error = Some(refusal_text(project.launcher, provider, &why));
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
    // A launcher that did not answer while another did: its projects waited (the run is an
    // error, unless a start failed first).
    let rest = if down.is_empty() {
        rest
    } else {
        error.get_or_insert(format!("skip: {}", down.join("; ")));
        format!("{rest}; {}", down.join("; "))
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
#[path = "dispatch_auto_tests.rs"]
mod auto_tests;
#[cfg(test)]
#[path = "dispatch_backoff_tests.rs"]
mod backoff_tests;
#[cfg(test)]
#[path = "dispatch_forced_tests.rs"]
mod forced_tests;
#[cfg(test)]
#[path = "dispatch_gates_tests.rs"]
mod gates_tests;
#[cfg(test)]
#[path = "dispatch_hold_cli_tests.rs"]
mod hold_cli_tests;
#[cfg(test)]
#[path = "dispatch_load_tests.rs"]
mod load_tests;
#[cfg(test)]
#[path = "dispatch_pace_cli_tests.rs"]
mod pace_cli_tests;
#[cfg(test)]
#[path = "dispatch_provider_hold_tests.rs"]
mod provider_hold_tests;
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
#[path = "dispatch_review_share_tests.rs"]
mod review_share_tests;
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
