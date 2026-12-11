//! What the dispatcher reads before it starts anything: why starts wait (the machine load,
//! the Claude usage) and the paced worker total (docs/BEHAVIOR.md, A.1.8).

use super::Ctx;
use super::caps::Caps;
use crate::domain::settings::Settings;
use crate::store::command_ops;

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

/// Why starts wait, if they do (the machine overloaded: crate::load; the Claude usage:
/// crate::usage), and the usage forecast's lower worker total, which `caps` takes. Only forced
/// starts go while a hold lasts.
pub(super) fn hold_and_pace(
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
        .cap(settings, settings.agent_ceiling())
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
