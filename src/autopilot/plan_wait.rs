//! The waiting worker's part of the plan (docs/BEHAVIOR.md, A.1.4): the question relay, the
//! human's comments and the resume of a worker that stopped on an error.

use chrono::{DateTime, TimeDelta, Utc};

use super::plan::{Actions, EpisodeChange, Send, Snapshot};
use crate::domain::question::{MESSAGE_PREFIX, RELAY_PREFIX, asked_comment, question_key};
use crate::domain::retry::{
    EPISODE_GAP_SECS, UsageReset, next_try_at, note_due, still_failing_comment, waiting_comment,
};
use crate::domain::stopped::{RESUME_PROMPT, block_resume_prompt, stop_error};
use crate::domain::time::{format_iso, parse_iso};
use crate::domain::transient::{Class, Failure, classify};
use crate::store::history::HistoryRow;
use crate::store::recovery::{Episode, PATH_WORKER_STOP};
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
/// episode per last message: a question is commented once and the human's queued comments
/// (whenever they were written, even while it worked) are sent once. A worker stopped on a
/// recoverable error (a network error, an API outage or a usage limit) is resumed on the
/// shared back-off, every time it stops again, and a usage limit waits for the reset and for
/// the usage hold; a permanent error is never resumed. Comments and resumes go only to a
/// running worker.
pub(super) fn plan_waiting(
    snap: &Snapshot,
    question: Option<&str>,
    m: &mut SyncMemo,
    acts: &mut Actions,
    now: &str,
) {
    let key = question_key(snap.last_text.as_deref(), question.unwrap_or(""));
    if m.q_key.as_deref() != Some(&key) {
        if let Some(q) = question {
            acts.comments.push(asked_comment(q));
        }
        m.q_key = Some(key);
        m.q_at = Some(now.to_string());
        m.relayed = Vec::new();
        m.delivered = false;
    }
    let error = snap
        .last_text
        .as_deref()
        .and_then(stop_error)
        .filter(|_| question.is_none());
    if question.is_some() || error.is_none() {
        // It finished a turn: a later error starts a new resume episode.
        m.resumed = None;
    }
    if question.is_none() && !snap.running {
        return;
    }
    // A queued comment that is no longer on the card (deleted) waits for nothing.
    m.waiting
        .retain(|id| snap.pending.iter().any(|r| r.id == *id));
    let mut message = None;
    let mut ids: Vec<i64> = Vec::new();
    if !m.delivered && !m.waiting.is_empty() {
        let rows: Vec<&HistoryRow> = snap
            .pending
            .iter()
            .filter(|r| m.waiting.contains(&r.id))
            .collect();
        ids = rows.iter().map(|r| r.id).collect();
        let text = rows
            .iter()
            .map(|r| r.comment.clone().unwrap_or_default())
            .collect::<Vec<_>>()
            .join("\n\n");
        m.relayed.extend(&ids);
        m.waiting.retain(|id| !ids.contains(id));
        m.delivered = true;
        message = Some(text);
    }
    let block = snap
        .block_resume
        .as_deref()
        .filter(|_| question.is_none())
        .map(|line| block_resume_prompt(status_label(&snap.card_status), line));
    if let Some(prompt) = &block {
        // The stop episode is left as it is: the block resume goes first.
        acts.send = Some(Send {
            text: match &message {
                Some(text) => format!("{prompt}\n\n{MESSAGE_PREFIX}{text}"),
                None => prompt.clone(),
            },
            message: message.is_some(),
            resumed: None,
            block_resume: true,
            nudge: None,
            ids,
        });
        return;
    }
    let mut resume = None;
    match error.map(|line| (line, classify(line))) {
        Some((line, f)) if f.class.is_recoverable() => {
            if plan_stop(snap, line, f, m.last_state.as_deref(), acts, now) {
                m.resumed = Some(f.kind.to_string());
                resume = Some(line);
            }
        }
        // Only a positive signal ends the episode: a question, or a finished turn. An idle
        // pass with no text (a glitch) leaves it as it is.
        // An empty or blank text is a glitch like no text.
        _ if snap.stop_episode.is_some()
            && (question.is_some()
                || snap
                    .last_text
                    .as_deref()
                    .is_some_and(|t| !t.trim().is_empty())) =>
        {
            acts.episode = EpisodeChange::End;
        }
        _ => {}
    }
    let text = match (question, resume, &message) {
        (Some(_), _, Some(text)) => format!("{RELAY_PREFIX}{text}"),
        (Some(_), _, None) | (None, None, None) => return,
        (None, None, Some(text)) => format!("{MESSAGE_PREFIX}{text}"),
        (None, Some(_), None) => RESUME_PROMPT.to_string(),
        (None, Some(_), Some(text)) => format!("{RESUME_PROMPT}\n\n{MESSAGE_PREFIX}{text}"),
    };
    acts.send = Some(Send {
        text,
        message: message.is_some(),
        resumed: resume.map(str::to_string),
        block_resume: false,
        nudge: None,
        ids,
    });
}

/// The waiting episode of a worker stopped on the recoverable `line`: sets `acts.episode` and
/// the autopilot's notes, and says whether to resume it now. A failure is fresh when the
/// card has no waiting episode, the episode is another one, or the worker ran since the last
/// pass (it was working, or asked for approval or an answer); the others only wait for the
/// stored `next_at`. A worker that ran and stops 2 h or more after its last resume (the
/// episode's start when it had none) starts a new episode, as a worker block does (A.1.8).
fn plan_stop(
    snap: &Snapshot,
    line: &str,
    f: Failure,
    last_state: Option<&str>,
    acts: &mut Actions,
    now: &str,
) -> bool {
    let Some(at) = parse_iso(now) else {
        return false;
    };
    let class = f.class;
    // Fresh only when the worker really ran since the last pass: a gone or unknown state in
    // between (an agent-state glitch) is not a run.
    let ran = matches!(last_state, Some("working" | "approval" | "question"));
    let same = snap
        .stop_episode
        .as_ref()
        .filter(|e| e.episode == snap.moved_at)
        .filter(|e| !ran || within_gap(snap.stop_tried_at.as_deref(), e, at));
    let fresh = ran || same.is_none_or(|e| e.next_at.is_none());
    // A 429 rate limit lifts within minutes: the plain back-off, not the board's 5-hour reset
    // (a reset named in the line still counts) nor the usage hold. A Gemini day reset with
    // quota left counts only for a line naming the daily quota.
    let rate = f.kind == "rate_limit";
    let reset = snap
        .usage
        .reset
        .filter(|_| !rate)
        .and_then(|r| r.for_failure(line));
    let mut ep = same.cloned().unwrap_or_else(|| new_episode(snap, now));
    let next = if fresh {
        let next = next_try(reset, same.is_some(), &mut ep, line, class, at, acts);
        ep.class = class.key().into();
        ep.error = line.into();
        ep.next_at = Some(format_iso(next));
        next
    } else {
        ep.next_at.as_deref().and_then(parse_iso).unwrap_or(at)
    };
    let held = matches!(class, Class::UsageLimit { .. }) && !rate && snap.usage.held;
    let due = next <= at && !held;
    if due {
        ep.tries += 1;
        ep.next_at = None;
    }
    if fresh || due {
        acts.episode = EpisodeChange::Put(ep);
    }
    due
}

/// Whether a stop at `at` is less than [`EPISODE_GAP_SECS`] after the episode's last resume
/// `tried_at`, or after its start when it had none.
fn within_gap(tried_at: Option<&str>, ep: &Episode, at: DateTime<Utc>) -> bool {
    let last = parse_iso(tried_at.unwrap_or(&ep.started_at));
    last.is_none_or(|t| at - t < TimeDelta::seconds(EPISODE_GAP_SECS))
}

fn new_episode(snap: &Snapshot, now: &str) -> Episode {
    Episode {
        task_id: snap.card_id.clone(),
        path: PATH_WORKER_STOP.into(),
        episode: snap.moved_at.clone(),
        started_at: now.into(),
        noted_at: now.into(),
        ..Episode::default()
    }
}

/// When a fresh failure is next tried; the waiting or still-failing note goes to `acts`. A
/// new episode tries at once, except after a usage limit; a continuing one waits the
/// back-off for its next try (try n waits `retry_delay_secs(n - 1)`). `reset` is the board's
/// usage reset a usage limit waits for.
fn next_try(
    reset: Option<UsageReset>,
    continuing: bool,
    ep: &mut Episode,
    line: &str,
    class: Class,
    at: DateTime<Utc>,
    acts: &mut Actions,
) -> DateTime<Utc> {
    if !continuing {
        let next = match class {
            Class::UsageLimit { .. } => next_try_at(class, 1, at, reset),
            _ => at,
        };
        acts.notes.push(waiting_comment(class, line, next));
        return next;
    }
    let next = next_try_at(class, ep.tries, at, reset);
    if note_due(parse_iso(&ep.noted_at).unwrap_or(at), at) {
        let since = parse_iso(&ep.started_at).unwrap_or(at);
        acts.notes
            .push(still_failing_comment(class, line, ep.tries, since, next));
        ep.noted_at = format_iso(at);
    }
    next
}
