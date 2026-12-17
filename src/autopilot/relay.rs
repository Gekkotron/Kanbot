//! Handing the human's answer or comments, or a resume, to a waiting worker
//! (docs/BEHAVIOR.md, A.1.3 step 9 and A.1.4). The worker is checked again just before
//! sending: it may have moved on.

use super::plan::{Send, worker_state};
use super::sync::{checkpoint, post_comment};
use super::{Ctx, es};
use crate::domain::provider::Provider;
use crate::domain::question::{extract_question, question_key};
use crate::domain::stopped::resumed_comment;
use crate::ext::launcher::Launcher;
use crate::store::worker_sync::SyncMemo;

pub use crate::domain::question::SENT;

/// One answer to deliver.
pub struct Answer<'a> {
    pub task_id: &'a str,
    pub worktree: &'a str,
    /// The target stored on the worker row, used to find the agent again.
    pub stored_target: Option<&'a str>,
    /// The worker's label, to tell it from other tabs in the worktree.
    pub label: Option<&'a str>,
    /// The worker's CLI: only its agents are looked at.
    pub provider: Provider,
    /// The agent id to send to.
    pub target_id: &'a str,
    /// The question the worker asked when the plan was made; `None` for an idle worker,
    /// which must then still be idle on the same last message (the memo's `q_key`).
    pub question: Option<&'a str>,
    /// What to send.
    pub send: &'a Send,
    /// The memo after the relay, saved once the text is sent.
    pub memo: &'a SyncMemo,
}

/// Send the text if the worker still waits on the same question or last message, then say
/// so on the card. Returns whether it was sent. Text that is not sent leaves no comment:
/// its comments wait for the worker's next idle (the caller queues them again).
pub fn deliver(ctx: &Ctx, se: &dyn Launcher, a: &Answer) -> Result<bool, String> {
    let again = se.agent(a.worktree, a.stored_target, a.label, a.provider)?;
    let again_text = match &again {
        Some(agent) => se.last_text(
            a.worktree,
            agent.stable_target_id.as_deref().unwrap_or(a.target_id),
        )?,
        None => None,
    };
    let state = worker_state(again.as_ref(), again_text.as_deref());
    let still_waiting = match a.question {
        Some(q) => {
            state == "question"
                && again_text.as_deref().and_then(extract_question).as_deref() == Some(q)
        }
        None => {
            state == "idle"
                && a.memo.q_key.as_deref() == Some(&question_key(again_text.as_deref(), ""))
        }
    };
    if still_waiting && se.send(a.worktree, a.target_id, &a.send.text)? {
        let memo = a.memo.clone();
        checkpoint(ctx, a.task_id, move |m| {
            m.q_key = memo.q_key;
            m.q_at = memo.q_at;
            m.relayed = memo.relayed;
            m.delivered = memo.delivered;
            m.resumed = memo.resumed;
            m.waiting = memo.waiting;
        })
        .map_err(es)?;
        if let Some(error) = &a.send.resumed {
            post_comment(ctx, a.task_id, &resumed_comment(error))?;
        }
        if let Some(note) = &a.send.nudge {
            post_comment(ctx, a.task_id, note)?;
        }
        if a.send.message {
            post_comment(ctx, a.task_id, SENT)?;
        }
        return Ok(true);
    }
    Ok(false)
}

#[cfg(test)]
#[path = "relay_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "relay_queue_tests.rs"]
mod queue_tests;
