//! The two loops `kanbot serve` runs for the review: following the jobs (ended ones,
//! re-attached ones, the queue) every 2 s, and every 60 s the sweep of the checkouts of
//! runners that died (T-750), the retry of reviews blocked by a transient failure, the
//! retry of auto reviews that ended "try again later" or crashed, the `pr` link of cards
//! whose PR is named only in their description, the merged-PR sweep, then the GitHub CI
//! sweep. The start also sweeps the checkouts.

use std::sync::Arc;
use std::time::Duration;

use super::queue::ReviewService;

/// How often the jobs are looked at.
pub const TICK_EVERY: Duration = Duration::from_secs(2);
/// How often GitHub's CI is read for Testing cards of Auto-merge projects.
pub const SWEEP_EVERY: Duration = Duration::from_secs(60);

async fn blocking(svc: &Arc<ReviewService>, f: impl FnOnce(&ReviewService) + Send + 'static) {
    let me = Arc::clone(svc);
    if let Err(e) = tokio::task::spawn_blocking(move || f(&me)).await {
        tracing::warn!("review loop: {e}");
    }
}

/// One 60 s sweep (docs/BEHAVIOR.md, A.1.2 Review sweep). The checkout sweep goes first: a
/// review the retry restarts makes its card live, which would keep the card's dead checkout
/// until a later sweep.
pub fn sweep(s: &ReviewService) {
    s.sweep_orphaned_checkouts();
    s.retry_transient_blocks();
    s.try_again_ended_runs();
    s.link_described_prs();
    s.sweep_merged_prs();
    s.sweep_github_ci(None);
}

/// Restore the queue of a previous process, then follow it and sweep until aborted.
pub async fn run(svc: Arc<ReviewService>) {
    blocking(&svc, ReviewService::restore).await;
    // A runner that died with the last process left its checkout behind (T-750).
    blocking(&svc, |s| {
        s.sweep_orphaned_checkouts();
    })
    .await;
    let sweeper = Arc::clone(&svc);
    let sweep = async move {
        loop {
            tokio::time::sleep(SWEEP_EVERY).await;
            blocking(&sweeper, sweep).await;
        }
    };
    let follow = async {
        loop {
            tokio::time::sleep(TICK_EVERY).await;
            blocking(&svc, ReviewService::tick).await;
        }
    };
    tokio::join!(follow, sweep);
}
