//! The dispatcher: starts workers for Approved cards, replacing the LLM main agent
//! (docs/ARCHITECTURE.md, "Dispatcher"; docs/BEHAVIOR.md, A.1.8). One run is: read the
//! projects, release workers the board no longer wants, block dead ones, top Approved up
//! from agent-ready Backlog cards where a project asks for it, then claim and start cards
//! in pick order while the caps allow.

use std::collections::{HashMap, HashSet};

use super::caps::{Candidate, Caps, Refusal, sort_queue};
use super::discover::{ProjectInfo, blocked_blank, discover, high_candidates};
use super::start::{Start, start_card, start_forced};
use super::{Ctx, PassResult, reconcile, refill, resume, wake};
use crate::domain::settings::Settings;
use crate::ext::se::{AGENT_TIMEOUT, primary_projects};
use crate::ext::se_workspace::project_meta;
use crate::store::command_ops;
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
    let resumed = resume::resume_gone(ctx);
    let blocked = reconcile::block_dead(ctx).unwrap_or_else(|e| {
        tracing::warn!("dispatch: dead worker check failed: {e}");
        Vec::new()
    });
    // Auto-refill before the queue: a machine move into Approved wakes no dispatcher, so
    // this run must read the Approved lists again to start the promoted cards.
    let refilled = refill::refill(ctx, &projects);
    let projects = if refilled.is_empty() {
        projects
    } else {
        match discover(ctx, &se_map, &meta) {
            Ok(p) => p,
            Err(e) => return PassResult::classify(format!("error: {e}")),
        }
    };
    let high = high_candidates(&projects);
    // While the machine is overloaded only forced starts go (crate::load).
    // The same for the Claude usage (crate::usage), whose forecast also caps the agents.
    let hold = ctx
        .load
        .check(&settings)
        .map(|h| h.text())
        .or_else(|| ctx.usage.hold(&settings));
    // A hold starts nothing, so a lower cap would only add noise to its line.
    let pace = ctx
        .usage
        .cap(&settings, settings.agent_ceiling())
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
        let project = by_id[cand.project_id.as_str()];
        let outcome = if forced {
            ctx.forced.take(&cand.card_id);
            tracing::info!("dispatch: {}: forced start", cand.card_id);
            start_forced(ctx, project, &cand)
        } else {
            start_card(ctx, &caps, &high, project, &cand)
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
        pace.as_ref().map(|p| p.text.as_str()),
    );
    let rest = match wakes.summary() {
        Some(w) if rest == "nothing to start" => w,
        Some(w) => format!("{w}; {rest}"),
        None => rest,
    };
    PassResult {
        result: with_refills(refill::summary(&refilled), rest),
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
#[path = "dispatch_load_tests.rs"]
mod load_tests;
#[cfg(test)]
#[path = "dispatch_refill_tests.rs"]
mod refill_tests;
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
