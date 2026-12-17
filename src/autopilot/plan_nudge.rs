//! The idle nudge (docs/BEHAVIOR.md, A.1.4): a running worker idle for
//! [`IDLE_NUDGE_SECS`] while its card is still in Analyst or In Progress gets one text and
//! one card comment per stay in that column.

use super::plan::{Actions, EpisodeChange, Send, Snapshot};
use crate::domain::idle_nudge::{IDLE_NUDGE_SECS, is_active_status, nudge_comment, nudge_prompt};
use crate::domain::stopped::stop_error;
use crate::domain::time::parse_iso;
use crate::store::recovery::{Episode, PATH_IDLE_NUDGE};
use crate::store::worker_sync::SyncMemo;

/// Plan the nudge when it is due. `m` is the memo after the waiting plan: its `q_at` is when
/// the worker went idle on its last message. Nothing else is planned for the worker (no
/// send, no episode change): a comment, a resume or a block resume goes first.
pub(super) fn plan_nudge(
    snap: &Snapshot,
    question: bool,
    m: &SyncMemo,
    acts: &mut Actions,
    now: &str,
) {
    let stopped_on_error = snap.last_text.as_deref().and_then(stop_error).is_some();
    if question
        || snap.state != "idle"
        || !snap.running
        || !is_active_status(&snap.card_status)
        || stopped_on_error
        || acts.send.is_some()
        || !matches!(acts.episode, EpisodeChange::Keep)
        || !m.waiting.is_empty()
        || snap.nudged_stay.as_deref() == Some(snap.moved_at.as_str())
    {
        return;
    }
    let idle_for = match (m.q_at.as_deref().and_then(parse_iso), parse_iso(now)) {
        (Some(since), Some(at)) => (at - since).num_seconds(),
        _ => return,
    };
    if idle_for < IDLE_NUDGE_SECS {
        return;
    }
    let ci_passed = snap.pr_url.is_some() && snap.ci == "success";
    acts.send = Some(Send {
        text: nudge_prompt(&snap.card_status, ci_passed),
        message: false,
        resumed: None,
        block_resume: false,
        nudge: Some(nudge_comment(&snap.card_status, ci_passed)),
        ids: Vec::new(),
    });
    acts.episode = EpisodeChange::Put(Episode {
        task_id: snap.card_id.clone(),
        path: PATH_IDLE_NUDGE.into(),
        episode: snap.moved_at.clone(),
        started_at: now.into(),
        noted_at: now.into(),
        ..Episode::default()
    });
}

#[cfg(test)]
#[path = "plan_nudge_tests.rs"]
mod tests;
