//! Handing the human's answer to a waiting worker (docs/BEHAVIOR.md, A.1.3 step 9 and
//! A.1.4). The question is checked again just before sending: the worker may have moved on.

use super::plan::worker_state;
use super::sync::{checkpoint, post_comment};
use super::{Ctx, es};
use crate::domain::question::extract_question;
use crate::ext::se::Se;
use crate::store::worker_sync::SyncMemo;

pub const SENT: &str = "↪ sent to the worker";
pub const NOT_DELIVERED: &str = "not delivered: the worker is no longer waiting";

/// One answer to deliver.
pub struct Answer<'a> {
    pub task_id: &'a str,
    pub worktree: &'a str,
    /// The target stored on the worker row, used to find the agent again.
    pub stored_target: Option<&'a str>,
    /// The worker's label, to tell it from other tabs in the worktree.
    pub label: Option<&'a str>,
    /// The agent id to send to.
    pub target_id: &'a str,
    /// The question the worker asked when the plan was made.
    pub question: &'a str,
    /// The full text to send (with its prefix).
    pub text: &'a str,
    /// The memo after the relay, saved once the text is sent.
    pub memo: &'a SyncMemo,
}

/// Send the answer if the worker still waits on the same question, then say so on the
/// card. Returns whether it was sent.
pub fn deliver(ctx: &Ctx, se: &Se, a: &Answer) -> Result<bool, String> {
    let again = se.agent(a.worktree, a.stored_target, a.label)?;
    let again_text = match &again {
        Some(agent) => se.last_text(
            a.worktree,
            agent.stable_target_id.as_deref().unwrap_or(a.target_id),
        )?,
        None => None,
    };
    let still_waiting = worker_state(again.as_ref(), again_text.as_deref()) == "question"
        && again_text.as_deref().and_then(extract_question).as_deref() == Some(a.question);
    if still_waiting && se.send(a.worktree, a.target_id, a.text)? {
        let memo = a.memo.clone();
        checkpoint(ctx, a.task_id, move |m| {
            m.q_key = memo.q_key;
            m.q_at = memo.q_at;
            m.relayed = memo.relayed;
            m.delivered = memo.delivered;
        })
        .map_err(es)?;
        post_comment(ctx, a.task_id, SENT)?;
        return Ok(true);
    }
    post_comment(ctx, a.task_id, NOT_DELIVERED)?;
    Ok(false)
}

#[cfg(test)]
#[path = "relay_tests.rs"]
mod tests;
