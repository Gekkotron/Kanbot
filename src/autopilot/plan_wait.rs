//! The waiting worker's part of the plan (docs/BEHAVIOR.md, A.1.4): the question relay, the
//! human's comments and the resume of a worker that stopped on an error.

use super::plan::{Send, Snapshot};
use crate::domain::question::{
    MESSAGE_PREFIX, RELAY_PREFIX, asked_comment, question_key, relay_text,
};
use crate::domain::stopped::{RESUME_PROMPT, api_error, block_resume_prompt, transient_kind};
use crate::store::worker_sync::SyncMemo;

/// The column's name in the block resume prompt.
fn status_label(status: &str) -> &str {
    match status {
        "in_progress" => "In progress",
        "analyst" => "Analyst",
        other => other,
    }
}

/// A worker that waits: on a question, or idle (finished, or stopped on an error). One
/// episode per last message: a question is commented once, the human's comments since the
/// episode began are sent once, and a worker stopped by a transient error is resumed once
/// per kind of error in a row. Comments and resumes go only to a running worker.
pub(super) fn plan_waiting(
    snap: &Snapshot,
    question: Option<&str>,
    m: &mut SyncMemo,
    comments: &mut Vec<String>,
    now: &str,
) -> Option<Send> {
    let key = question_key(snap.last_text.as_deref(), question.unwrap_or(""));
    if m.q_key.as_deref() != Some(&key) {
        if let Some(q) = question {
            comments.push(asked_comment(q));
        }
        m.q_key = Some(key);
        m.q_at = Some(now.to_string());
        m.relayed = Vec::new();
        m.delivered = false;
    }
    let error = snap
        .last_text
        .as_deref()
        .and_then(api_error)
        .filter(|_| question.is_none());
    if question.is_some() || error.is_none() {
        // It finished a turn: a later transient error starts a new resume episode.
        m.resumed = None;
    }
    if question.is_none() && !snap.running {
        return None;
    }
    let mut message = None;
    if !m.delivered
        && let Some((text, ids)) = relay_text(&snap.history, m.q_at.as_deref(), &m.relayed)
    {
        m.relayed.extend(ids);
        m.delivered = true;
        message = Some(text);
    }
    let resume =
        error.filter(|e| transient_kind(e).is_some_and(|kind| m.resumed.as_deref() != Some(kind)));
    let block = snap
        .block_resume
        .as_deref()
        .filter(|_| question.is_none())
        .map(|line| block_resume_prompt(status_label(&snap.card_status), line));
    if block.is_none()
        && let Some(kind) = resume.and_then(transient_kind)
    {
        m.resumed = Some(kind.to_string());
    }
    if let Some(prompt) = &block {
        return Some(Send {
            text: match &message {
                Some(text) => format!("{prompt}\n\n{MESSAGE_PREFIX}{text}"),
                None => prompt.clone(),
            },
            message: message.is_some(),
            resumed: None,
            block_resume: true,
        });
    }
    let text = match (question, resume, &message) {
        (Some(_), _, Some(text)) => format!("{RELAY_PREFIX}{text}"),
        (Some(_), _, None) | (None, None, None) => return None,
        (None, None, Some(text)) => format!("{MESSAGE_PREFIX}{text}"),
        (None, Some(_), None) => RESUME_PROMPT.to_string(),
        (None, Some(_), Some(text)) => format!("{RESUME_PROMPT}\n\n{MESSAGE_PREFIX}{text}"),
    };
    Some(Send {
        text,
        message: message.is_some(),
        resumed: resume.map(str::to_string),
        block_resume: false,
    })
}
