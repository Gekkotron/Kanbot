//! A worker's question to the human and the answer relayed back (docs/BEHAVIOR.md,
//! A.1.4). Pure: the sync reads the board and `se`, these functions decide.

use sha1::{Digest, Sha1};

use crate::domain::actor::SYNC_ACTOR;
use crate::domain::time::parse_iso;
use crate::store::history::HistoryRow;

/// The line a worker starts its last message with when it needs a human.
pub const MARKER: &str = "QUESTION FOR HUMAN:";
/// Prefix of the text sent to the worker.
pub const RELAY_PREFIX: &str = "Answer from the human (via the board) to your question: ";
/// The sync's comment once the answer reached the worker.
pub const SENT: &str = "↪ sent to the worker";
/// The sync's comment when the worker had moved on before the answer could be sent.
pub const NOT_DELIVERED: &str = "not delivered: the worker is no longer waiting";
/// The autopilot's comment once the answer went in a resumed worker's prompt.
pub const SENT_ON_RESUME: &str = "↪ sent to the resumed worker (in its resume prompt)";

const ASKED_PREFIX: &str = "❓ Worker asks: ";
const ASKED_SUFFIX: &str = "\n\nReply in a comment to answer.";

/// The sync's comment that puts a worker's question on the card.
pub fn asked_comment(question: &str) -> String {
    format!("{ASKED_PREFIX}{question}{ASKED_SUFFIX}")
}

/// A question the worker asked on the card that never reached it, and the answer if any.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    pub question: String,
    pub answer: Option<String>,
    /// The history ids of the comments that make up `answer` (empty without one).
    pub answer_ids: Vec<i64>,
}

/// The card's last question since `since` (the worker row's start) that was neither handed
/// to the worker ([`SENT`]) nor dropped because it moved on ([`NOT_DELIVERED`]), with the
/// human's answer as [`relay_text`] finds it. `None` when there is no such question.
pub fn pending_question(history: &[HistoryRow], since: &str) -> Option<Pending> {
    let since = parse_iso(since)?;
    let mut rows: Vec<_> = history
        .iter()
        .filter(|r| r.action == "comment" && r.actor == SYNC_ACTOR)
        .filter_map(|r| Some((parse_iso(&r.ts)?, r)))
        .filter(|(ts, _)| *ts >= since)
        .collect();
    rows.sort_by_key(|(ts, r)| (*ts, r.id));
    let text = |r: &HistoryRow| r.comment.clone().unwrap_or_default();
    let at = rows
        .iter()
        .rposition(|(_, r)| text(r).starts_with(ASKED_PREFIX))?;
    if rows[at + 1..]
        .iter()
        .any(|(_, r)| matches!(text(r).as_str(), SENT | NOT_DELIVERED))
    {
        return None;
    }
    let asked = rows[at].1;
    let body = text(asked);
    let question = body[ASKED_PREFIX.len()..]
        .strip_suffix(ASKED_SUFFIX)
        .unwrap_or(&body[ASKED_PREFIX.len()..])
        .to_string();
    let (answer, answer_ids) = match relay_text(history, Some(&asked.ts), &[]) {
        Some((text, ids)) => (Some(text), ids),
        None => (None, Vec::new()),
    };
    Some(Pending {
        question,
        answer,
        answer_ids,
    })
}
/// Prefix of the human's comments sent to an idle or stopped worker.
pub const MESSAGE_PREFIX: &str = "Message from the human (via the board): ";

/// The question in a worker's last message: scanning from the last line backwards, the
/// first line that starts with [`MARKER`] (case-sensitive, at line start) with the marker
/// removed, joined with the lines after it and trimmed. `None` when there is no such line.
/// A marker with nothing after it gives `Some("")`.
pub fn extract_question(text: &str) -> Option<String> {
    let lines: Vec<&str> = text.split('\n').collect();
    let i = lines.iter().rposition(|l| l.starts_with(MARKER))?;
    let mut rest = vec![&lines[i][MARKER.len()..]];
    rest.extend(&lines[i + 1..]);
    Some(rest.join("\n").trim().to_string())
}

/// sha1 of a text, in lowercase hex.
pub fn sha1_hex(text: &str) -> String {
    Sha1::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The key of a question episode: the sha1 of the worker's whole last message, or of the
/// question when the message is empty.
pub fn question_key(last_text: Option<&str>, question: &str) -> String {
    sha1_hex(last_text.filter(|t| !t.is_empty()).unwrap_or(question))
}

/// The human's answer to a question asked at `q_at`: the comments of the actor `user`
/// (exactly; agent and automation comments never count) newer than `q_at` and not relayed
/// yet, oldest first, joined with a blank line. Returns the text and the history ids used.
pub fn relay_text(
    history: &[HistoryRow],
    q_at: Option<&str>,
    relayed: &[i64],
) -> Option<(String, Vec<i64>)> {
    let since = parse_iso(q_at?)?;
    let mut rows: Vec<_> = history
        .iter()
        .filter(|r| r.action == "comment" && r.actor == "user" && !relayed.contains(&r.id))
        .filter_map(|r| Some((parse_iso(&r.ts)?, r)))
        .filter(|(ts, _)| *ts > since)
        .collect();
    if rows.is_empty() {
        return None;
    }
    rows.sort_by_key(|(ts, r)| (*ts, r.id));
    let text = rows
        .iter()
        .map(|(_, r)| r.comment.clone().unwrap_or_default())
        .collect::<Vec<_>>()
        .join("\n\n");
    Some((text, rows.iter().map(|(_, r)| r.id).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comment(id: i64, ts: &str, actor: &str, text: &str) -> HistoryRow {
        HistoryRow {
            id,
            task_id: "T-001".into(),
            ts: ts.into(),
            actor: actor.into(),
            action: "comment".into(),
            from_status: None,
            to_status: None,
            comment: Some(text.into()),
        }
    }

    #[test]
    fn question_is_the_last_marker_line_to_the_end() {
        let text = "done thinking\nQUESTION FOR HUMAN: Which db?\n- sqlite\n- postgres\n";
        assert_eq!(
            extract_question(text).as_deref(),
            Some("Which db?\n- sqlite\n- postgres")
        );
        let two = "QUESTION FOR HUMAN: old\nmore\nQUESTION FOR HUMAN: new";
        assert_eq!(extract_question(two).as_deref(), Some("new"));
    }

    #[test]
    fn marker_must_start_the_line_and_match_case() {
        assert_eq!(extract_question(""), None);
        assert_eq!(extract_question("no question here"), None);
        assert_eq!(extract_question(" QUESTION FOR HUMAN: x"), None);
        assert_eq!(extract_question("question for human: x"), None);
        assert_eq!(extract_question("QUESTION FOR HUMAN:").as_deref(), Some(""));
    }

    #[test]
    fn question_key_is_the_sha1_of_the_last_message() {
        assert_eq!(sha1_hex("abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(question_key(Some("abc"), "q"), sha1_hex("abc"));
        assert_eq!(question_key(Some(""), "q"), sha1_hex("q"));
        assert_eq!(question_key(None, "q"), sha1_hex("q"));
    }

    #[test]
    fn relay_takes_only_new_user_comments_in_order() {
        let history = [
            comment(
                1,
                "2026-12-08T10:00:00+00:00",
                "user",
                "before the question",
            ),
            comment(4, "2026-12-08T10:06:00+00:00", "user", "second"),
            comment(3, "2026-12-08T10:05:00+00:00", "user", "first"),
            comment(5, "2026-12-08T10:07:00+00:00", "agent:kanban-sync", "noise"),
            comment(6, "2026-12-08T10:08:00+00:00", "autopilot", "noise"),
            comment(7, "2026-12-08T10:09:00+00:00", "user", "already sent"),
        ];
        let q_at = Some("2026-12-08T10:01:00+00:00");
        let (text, ids) = relay_text(&history, q_at, &[7]).unwrap();
        assert_eq!(text, "first\n\nsecond");
        assert_eq!(ids, [3, 4]);
    }

    #[test]
    fn relay_needs_an_episode_start_and_an_answer() {
        let history = [comment(1, "2026-12-08T10:05:00+00:00", "user", "x")];
        assert_eq!(relay_text(&history, None, &[]), None);
        assert_eq!(
            relay_text(&history, Some("2026-12-08T10:05:00+00:00"), &[]),
            None,
            "a comment at the very second of the question is not an answer"
        );
        assert_eq!(
            relay_text(&[], Some("2026-12-08T10:00:00+00:00"), &[]),
            None
        );
    }

    fn ask(id: i64, ts: &str, question: &str) -> HistoryRow {
        comment(id, ts, SYNC_ACTOR, &asked_comment(question))
    }

    const START: &str = "2026-12-08T09:00:00+00:00";

    #[test]
    fn the_ask_comment_round_trips() {
        assert_eq!(
            asked_comment("which db?"),
            "❓ Worker asks: which db?\n\nReply in a comment to answer."
        );
    }

    #[test]
    fn a_question_never_handed_over_is_pending_with_its_answer() {
        let history = [
            ask(1, "2026-12-08T10:00:00+00:00", "old one"),
            ask(2, "2026-12-08T10:10:00+00:00", "which db?\n- a\n- b"),
            comment(3, "2026-12-08T10:20:00+00:00", "user", "a"),
            comment(4, "2026-12-08T10:21:00+00:00", "user", "with wal"),
        ];
        let p = pending_question(&history, START).unwrap();
        assert_eq!(p.question, "which db?\n- a\n- b");
        assert_eq!(p.answer.as_deref(), Some("a\n\nwith wal"));
    }

    #[test]
    fn an_unanswered_question_is_pending_without_an_answer() {
        let history = [ask(1, "2026-12-08T10:00:00+00:00", "q")];
        let p = pending_question(&history, START).unwrap();
        assert_eq!((p.question.as_str(), p.answer), ("q", None));
    }

    #[test]
    fn a_question_handed_to_the_worker_or_dropped_is_not_pending() {
        for closing in [SENT, NOT_DELIVERED] {
            let history = [
                ask(1, "2026-12-08T10:00:00+00:00", "q"),
                comment(2, "2026-12-08T10:01:00+00:00", "user", "yes"),
                comment(3, "2026-12-08T10:02:00+00:00", SYNC_ACTOR, closing),
            ];
            assert_eq!(pending_question(&history, START), None, "{closing}");
        }
        // a resumed worker got it in its prompt: the next resumed one needs it too
        let history = [
            ask(1, "2026-12-08T10:00:00+00:00", "q"),
            comment(2, "2026-12-08T10:01:00+00:00", "user", "yes"),
            comment(3, "2026-12-08T10:02:00+00:00", "autopilot", SENT_ON_RESUME),
        ];
        assert!(pending_question(&history, START).is_some());
    }

    #[test]
    fn only_questions_of_this_start_count() {
        let history = [ask(1, "2026-12-08T08:00:00+00:00", "q")];
        assert_eq!(pending_question(&history, START), None);
        let not_sync = [comment(
            1,
            "2026-12-08T10:00:00+00:00",
            "user",
            &asked_comment("q"),
        )];
        assert_eq!(pending_question(&not_sync, START), None);
        assert_eq!(pending_question(&[], START), None);
    }
}
