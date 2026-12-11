//! The pure core of the sync: a worker's state and the plan for one card (docs/BEHAVIOR.md,
//! A.1.3 and A.1.4). It decides what to push, say and send; `sync.rs` does it.

use serde_json::json;

use super::config::HEARTBEAT_SECS;
use crate::domain::agent::AGENT_DETAIL_MAX;
use crate::domain::question::{
    MESSAGE_PREFIX, RELAY_PREFIX, asked_comment, extract_question, question_key, relay_text,
    sha1_hex,
};
use crate::domain::stopped::transient_kind;
pub use crate::domain::stopped::{RESUME_PROMPT, api_error, block_resume_prompt};
use crate::domain::time::parse_iso;
use crate::ext::se::SeAgent;
use crate::store::history::HistoryRow;
use crate::store::worker_sync::SyncMemo;

/// The state of a card's worker as the board shows it: `working`, `question`, `approval`,
/// `idle`, `gone` or `unknown`.
pub fn worker_state(agent: Option<&SeAgent>, last_text: Option<&str>) -> &'static str {
    let Some(agent) = agent else { return "gone" };
    let mapped = match agent.state.as_str() {
        "working" => "working",
        "idle" | "review" => "idle",
        other => {
            let low = other.to_lowercase();
            return if low.contains("approv") || low.contains("permission") {
                "approval"
            } else {
                "unknown"
            };
        }
    };
    if mapped == "idle" && last_text.is_some_and(|t| extract_question(t).is_some()) {
        "question"
    } else {
        mapped
    }
}

/// What the sync knows about a card this pass.
#[derive(Debug, Clone)]
pub struct Snapshot {
    pub card_id: String,
    pub card_status: String,
    pub archived: bool,
    /// Absolute path of the worktree.
    pub worktree: String,
    pub state: &'static str,
    pub question: Option<String>,
    pub pr_url: Option<String>,
    pub pr_number: Option<i64>,
    pub ci: String,
    /// The card's newest history rows (read only while the worker waits).
    pub history: Vec<HistoryRow>,
    /// The worker's whole last message: it keys the waiting episode.
    pub last_text: Option<String>,
    /// The worker row is still `running` (not released): only then is it resumed or sent
    /// comments while idle.
    pub running: bool,
    /// The error line, when the card's worker-block recovery row is pending: Kanbot moved the
    /// card back from Blocked and the worker has not been told yet.
    pub block_resume: Option<String>,
}

/// The agent status to push to the board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusPut {
    pub state: String,
    pub detail: Option<String>,
    /// The worktree's directory name.
    pub worktree: String,
    pub pr_url: Option<String>,
    pub pr_number: Option<i64>,
    pub ci: String,
}

/// What to do for one card, in the order the sync does it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Actions {
    pub put: Option<StatusPut>,
    /// Delete the card's agent status (the card is closed).
    pub delete: bool,
    pub comments: Vec<String>,
    /// Text to send to the worker: the human's answer or comments, or a resume.
    pub send: Option<Send>,
    /// The status to push once `send` went out: the worker is working on it again, so the
    /// card leaves `question` now rather than on the next pass.
    pub sent: Option<StatusPut>,
    pub notify: Option<String>,
    pub memo: SyncMemo,
}

/// Text for a waiting worker, and what to say on the card once it is sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Send {
    pub text: String,
    /// It carries the human's comments: `↪ sent to the worker` once sent, `not delivered`
    /// when the worker moved on.
    pub message: bool,
    /// It resumes a worker stopped on this error line: `↻ resumed after: <line>` once sent.
    pub resumed: Option<String>,
    /// It resumes a worker after a block recovery: the sync clears `pending` once sent.
    pub block_resume: bool,
}

fn cap_detail(text: &str) -> String {
    if text.chars().count() <= AGENT_DETAIL_MAX {
        return text.to_string();
    }
    let mut cut: String = text.chars().take(AGENT_DETAIL_MAX - 1).collect();
    cut.push('…');
    cut
}

/// The digest of a status: sha1 of its JSON with sorted keys.
fn status_digest(s: &StatusPut) -> String {
    sha1_hex(
        &json!({
            "ci": s.ci, "detail": s.detail, "pr_number": s.pr_number,
            "pr_url": s.pr_url, "state": s.state, "worktree": s.worktree,
        })
        .to_string(),
    )
}

fn seconds_between(from: &str, to: &str) -> Option<i64> {
    Some((parse_iso(to)? - parse_iso(from)?).num_seconds())
}

/// Plan one card. `memo` is what the previous pass left; the returned memo is what to
/// store once the actions are done.
pub fn plan_card(snap: &Snapshot, memo: &SyncMemo, now: &str) -> Actions {
    let empty = SyncMemo {
        task_id: memo.task_id.clone(),
        ..Default::default()
    };
    if matches!(snap.card_status.as_str(), "done" | "cancelled") || snap.archived {
        return Actions {
            put: None,
            delete: memo.pushed.as_deref().is_some_and(|p| !p.is_empty()),
            comments: Vec::new(),
            send: None,
            sent: None,
            notify: None,
            memo: empty,
        };
    }
    let mut m = memo.clone();
    let mut acts = Actions {
        put: None,
        delete: false,
        comments: Vec::new(),
        send: None,
        sent: None,
        notify: None,
        memo: empty,
    };
    let status = StatusPut {
        state: snap.state.to_string(),
        detail: match snap.state {
            "question" => snap.question.as_deref().map(cap_detail),
            "idle" => snap
                .last_text
                .as_deref()
                .and_then(api_error)
                .map(cap_detail),
            _ => None,
        },
        worktree: super::basename(&snap.worktree),
        pr_url: snap.pr_url.clone(),
        pr_number: snap.pr_number,
        ci: snap.ci.clone(),
    };
    let age = m
        .pushed_at
        .as_deref()
        .and_then(|at| seconds_between(at, now));
    if m.pushed.as_deref() != Some(&status_digest(&status))
        || age.is_none_or(|a| a >= HEARTBEAT_SECS)
    {
        record_push(&mut m, &status, now);
        acts.put = Some(status.clone());
    }
    let question = snap
        .question
        .as_deref()
        .filter(|q| snap.state == "question" && !q.is_empty());
    if question.is_some() || snap.state == "idle" {
        acts.send = plan_waiting(snap, question, &mut m, &mut acts.comments, now);
        acts.sent = acts.send.as_ref().map(|_| StatusPut {
            state: "working".into(),
            detail: None,
            ..status
        });
    } else if snap.state != "gone" {
        // A gone worker keeps its episode: super.engineering may bring the same
        // conversation back (once its tab is opened), still waiting for the answer.
        m.q_key = None;
        m.q_at = None;
        m.delivered = false;
    }
    if m.last_state.as_deref() != Some(snap.state) {
        acts.notify = match snap.state {
            "question" => Some(format!("{}: worker asks a question", snap.card_id)),
            "approval" => Some(format!("{}: worker needs approval", snap.card_id)),
            _ => None,
        };
    }
    m.last_state = Some(snap.state.to_string());
    acts.memo = m;
    acts
}

/// Note in the memo that `put` was pushed at `now`, so an unchanged status is not pushed
/// again before the heartbeat.
pub fn record_push(m: &mut SyncMemo, put: &StatusPut, now: &str) {
    m.pushed = Some(status_digest(put));
    m.pushed_at = Some(now.to_string());
}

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
fn plan_waiting(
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

#[cfg(test)]
#[path = "plan_tests.rs"]
mod tests;
