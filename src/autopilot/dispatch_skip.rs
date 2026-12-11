//! The cards a dispatcher run passes over before it asks the caps: a back-off after a
//! failed start, or a wait after a recoverable start failure (docs/BEHAVIOR.md, A.1.8).

use std::collections::HashMap;

use chrono::{DateTime, Utc};

use super::Ctx;
use super::caps::Candidate;
use crate::domain::time::parse_iso;
use crate::store::recovery::{self, Episode, PATH_START};

/// The cards waiting after a recoverable start failure, by card id.
pub(super) fn start_waits(ctx: &Ctx) -> HashMap<String, Episode> {
    ctx.store
        .read(|c| recovery::list(c, PATH_START))
        .unwrap_or_default()
        .into_iter()
        .map(|e| (e.task_id.clone(), e))
        .collect()
}

/// Why the run passes over a card it may not start yet: a back-off after a failed start, or
/// a wait after a recoverable start failure. A forced card is never passed over.
pub(super) fn passed_over(
    ctx: &Ctx,
    waits: &HashMap<String, Episode>,
    cand: &Candidate,
    forced: bool,
    now: DateTime<Utc>,
) -> Option<&'static str> {
    if forced {
        return None;
    }
    if ctx.backoff.skip(&cand.card_id) {
        return Some("in back-off after a failed start");
    }
    waits
        .get(&cand.card_id)
        .filter(|row| waiting(ctx, &cand.card_id, row, now))
        .map(|_| "waiting after a recoverable start failure")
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
