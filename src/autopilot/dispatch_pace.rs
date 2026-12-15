//! What the dispatcher reads before it starts anything: why starts wait (the machine load,
//! the Claude usage) and the paced worker total (docs/BEHAVIOR.md, A.1.8).

use chrono::{DateTime, Utc};

use super::Ctx;
use super::caps::Caps;
use super::discover::ProjectInfo;
use super::launch::provider_refused_text;
use super::start;
use crate::domain::provider::Provider;
use crate::domain::settings::Settings;
use crate::store::{command_ops, workers};

/// The queued reviews' share of a paced cap: how many come before new workers, and the
/// workers' total the run would have had without them.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct ReviewShare {
    pub queued: i64,
    pub total_without: i64,
}

impl ReviewShare {
    /// Whether this share is what refused a claim on `project`: the same check with the
    /// total it had without the queued reviews would have let it through (T-616). Running
    /// workers that fill the cap anyway, a full project, or a slot held for a high-priority
    /// project at that total are not the reviews' doing.
    pub fn refused(&self, ctx: &Ctx, caps: &Caps, high: &[String], project: &ProjectInfo) -> bool {
        if self.queued == 0 {
            return false;
        }
        let without = Caps {
            total: self.total_without,
            ..*caps
        };
        ctx.store
            .read(|c| start::refusal(c, &without, high, project))
            .is_ok_and(|r| r.is_none())
    }

    /// [`Self::refused`] for any of `projects`: a board-cap refusal ends the run, so the
    /// reviews are named when their share kept any project still in the queue waiting.
    pub fn refused_any<'a>(
        &self,
        ctx: &Ctx,
        caps: &Caps,
        high: &[String],
        projects: impl IntoIterator<Item = &'a ProjectInfo>,
    ) -> bool {
        projects
            .into_iter()
            .any(|p| self.refused(ctx, caps, high, p))
    }
}

/// What the gate of the worker CLI `p` counts now: its running and queued reviews, and the
/// running workers on other CLIs (they fill no slot of `p`'s cap but still count toward the
/// board total).
struct OnProvider {
    reviews_running: i64,
    reviews_queued: i64,
    workers_elsewhere: i64,
}

/// The reviews and workers now, split by `p`: a review is `p`'s when its reviewer or its
/// fixer runs on `p` (the reviewer of a job is its ctx `reviewer`, else the review setting;
/// the fixer is the review setting, like `workers::running_agents_on`); none when the store
/// cannot say. The review queue runs at most `max_reviewers` at once, so a queued review
/// past that limit cannot take a slot yet and holds none.
fn on_provider(ctx: &Ctx, p: Provider, max_reviewers: i64) -> OnProvider {
    let (setting, fixer) = ctx
        .store
        .read(crate::store::settings::review_settings)
        .map_or((Provider::Claude, Provider::Claude), |r| {
            (r.reviewer, r.fixer)
        });
    let jobs = ctx
        .store
        .read(|c| command_ops::list_jobs(c, crate::review::REVIEW_KEY))
        .unwrap_or_default();
    let running_all = jobs.iter().filter(|j| j.running).count() as i64;
    let mine = |ctx_json: &str| {
        fixer == p
            || serde_json::from_str::<serde_json::Value>(ctx_json)
                .ok()
                .and_then(|v| Provider::parse(v.get("reviewer")?.as_str()?))
                .unwrap_or(setting)
                == p
    };
    let running = jobs.iter().filter(|j| j.running && mine(&j.ctx)).count() as i64;
    let queued = jobs.iter().filter(|j| !j.running && mine(&j.ctx)).count() as i64;
    let elsewhere = ctx
        .store
        .read(workers::running_providers)
        .unwrap_or_default()
        .into_iter()
        .filter(|w| *w != p)
        .count() as i64;
    OnProvider {
        reviews_running: running,
        reviews_queued: queued.min((max_reviewers - running_all).max(0)),
        workers_elsewhere: elsewhere,
    }
}

/// The CLI the workers start on, from the worker settings.
pub(super) fn worker_provider(ctx: &Ctx) -> Provider {
    ctx.store
        .read(crate::store::settings::worker_settings)
        .map_or(Default::default(), |w| w.provider)
}

/// A usage hold text (`held: 5-hour usage ...`) with the CLI named when it is not Claude, so
/// a board with several CLIs says whose usage holds the starts.
fn named(provider: Provider, hold: String) -> String {
    match (provider, hold.strip_prefix("held: ")) {
        (Provider::Claude, _) | (_, None) => hold,
        (p, Some(rest)) => format!("held: {} {rest}", p.cli_name()),
    }
}

/// The refusal text while super.engineering's refusal of the CLI `provider` holds its workers
/// ([`super::provider_hold`]): nothing is claimed and no worktree is made until it ends.
fn refused_on(ctx: &Ctx, provider: Provider, now: DateTime<Utc>) -> Option<String> {
    ctx.provider_holds
        .active(provider, now)
        .then(|| provider_refused_text(provider))
}

/// [`refused_on`] for the worker CLI, the one new workers start on.
pub(super) fn provider_hold(ctx: &Ctx, now: DateTime<Utc>) -> Option<String> {
    refused_on(ctx, worker_provider(ctx), now)
}

/// What holds a worker on the CLI `provider` now, if anything: the machine load (`load`, the
/// same for every CLI), else that CLI's usage, else super.engineering's refusal of it. New
/// starts ask it for the worker setting's CLI; a comment wake or a block recovery asks it for
/// the CLI of the worker row it brings back, so changing the setting holds no running worker.
pub(super) fn hold_on(
    ctx: &Ctx,
    settings: &Settings,
    load: Option<&str>,
    provider: Provider,
    now: DateTime<Utc>,
) -> Option<String> {
    load.map(str::to_string)
        .or_else(|| {
            ctx.usage
                .get(provider)
                .hold(settings)
                .map(|h| named(provider, h))
        })
        .or_else(|| refused_on(ctx, provider, now))
}

/// Why new starts wait, if they do (the machine overloaded, `load`: crate::load; the worker
/// CLI's usage: crate::usage; its refusal), and the usage forecast's lower worker total, which
/// `caps` takes. Only forced starts go while a hold lasts.
pub(super) fn hold_and_pace(
    ctx: &Ctx,
    settings: &Settings,
    load: Option<&str>,
    caps: &mut Caps,
    now: DateTime<Utc>,
) -> (Option<String>, Option<String>, ReviewShare) {
    // New workers wait on the gate of the CLI they will run on (T-611).
    let provider = worker_provider(ctx);
    let gate = ctx.usage.get(provider);
    let hold = hold_on(ctx, settings, load, provider, now);
    // A hold starts nothing, so a lower cap would only add noise to its line.
    let pace = gate
        .cap(settings, settings.agent_ceiling())
        .filter(|_| hold.is_none());
    // The cap counts workers and reviews: the running reviews take their share, and the
    // queued ones that can start now come first, since a review finishes a card and a
    // worker starts one (T-603).
    let mut share = ReviewShare::default();
    if let Some(p) = &pace {
        let on = on_provider(ctx, provider, settings.max_reviewers);
        // The cap is the agents of this CLI; the running workers of other CLIs are in the
        // run's total but take none of it, and the board's ceiling still bounds the total.
        let room = |reviews: i64| {
            (p.cap - reviews + on.workers_elsewhere).clamp(0, settings.agent_ceiling().max(0))
        };
        share = ReviewShare {
            queued: on.reviews_queued,
            total_without: room(on.reviews_running),
        };
        caps.total = room(on.reviews_running + on.reviews_queued);
    }
    (hold, pace.map(|p| p.text), share)
}
