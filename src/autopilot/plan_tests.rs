use super::*;

const NOW: &str = "2026-12-08T10:00:00+00:00";

fn agent(state: &str) -> SeAgent {
    SeAgent {
        state: state.into(),
        stable_target_id: Some("t:1".into()),
        provider_key: Some("claude".into()),
        label: None,
    }
}

fn snap(state: &'static str) -> Snapshot {
    Snapshot {
        card_id: "T-001".into(),
        card_status: "in_progress".into(),
        archived: false,
        worktree: "/wt/feat-a/".into(),
        state,
        question: None,
        pr_url: None,
        pr_number: None,
        ci: "none".into(),
        pending: Vec::new(),
        last_text: None,
        running: true,
    }
}

fn memo() -> SyncMemo {
    SyncMemo {
        task_id: "T-001".into(),
        ..Default::default()
    }
}

fn user_comment(id: i64, ts: &str, text: &str) -> HistoryRow {
    HistoryRow {
        id,
        task_id: "T-001".into(),
        ts: ts.into(),
        actor: "user".into(),
        action: "comment".into(),
        from_status: None,
        to_status: None,
        comment: Some(text.into()),
    }
}

#[test]
fn worker_state_mapping() {
    assert_eq!(worker_state(None, None), "gone");
    assert_eq!(worker_state(Some(&agent("working")), None), "working");
    assert_eq!(worker_state(Some(&agent("idle")), Some("all done")), "idle");
    assert_eq!(worker_state(Some(&agent("review")), None), "idle");
    assert_eq!(
        worker_state(Some(&agent("Waiting for Approval")), None),
        "approval"
    );
    assert_eq!(
        worker_state(Some(&agent("permission_needed")), None),
        "approval"
    );
    assert_eq!(worker_state(Some(&agent("sleeping")), None), "unknown");
    assert_eq!(worker_state(Some(&agent("")), None), "unknown");
}

#[test]
fn an_idle_worker_with_a_marker_is_asking() {
    let text = "thinking\nQUESTION FOR HUMAN: which db?";
    assert_eq!(worker_state(Some(&agent("idle")), Some(text)), "question");
    // only an idle worker asks: a working one is still typing
    assert_eq!(worker_state(Some(&agent("working")), Some(text)), "working");
}

#[test]
fn first_pass_pushes_the_status_with_the_worktree_basename() {
    let a = plan_card(&snap("working"), &memo(), NOW);
    let put = a.put.unwrap();
    assert_eq!(
        (
            put.state.as_str(),
            put.worktree.as_str(),
            put.detail,
            put.ci.as_str()
        ),
        ("working", "feat-a", None, "none")
    );
    assert!(a.memo.pushed.is_some());
    assert_eq!(a.memo.pushed_at.as_deref(), Some(NOW));
    assert_eq!(a.memo.last_state.as_deref(), Some("working"));
    assert!(!a.delete && a.comments.is_empty() && a.send.is_none() && a.notify.is_none());
}

#[test]
fn unchanged_status_waits_for_the_heartbeat() {
    let first = plan_card(&snap("working"), &memo(), NOW).memo;
    let soon = "2026-12-08T10:01:59+00:00";
    assert!(plan_card(&snap("working"), &first, soon).put.is_none());
    let later = "2026-12-08T10:02:00+00:00";
    let again = plan_card(&snap("working"), &first, later);
    assert!(again.put.is_some(), "the heartbeat re-pushes at 120 s");
    assert_eq!(again.memo.pushed_at.as_deref(), Some(later));
    let changed = plan_card(&snap("idle"), &first, soon);
    assert!(changed.put.is_some(), "a changed status is pushed at once");
}

#[test]
fn closed_or_archived_cards_drop_their_status_once() {
    let mut s = snap("gone");
    s.card_status = "done".into();
    let pushed = SyncMemo {
        pushed: Some("abc".into()),
        q_key: Some("k".into()),
        ..memo()
    };
    let a = plan_card(&s, &pushed, NOW);
    assert!(a.delete && a.put.is_none());
    assert_eq!(a.memo, memo(), "the memo is reset");
    assert!(!plan_card(&s, &memo(), NOW).delete);
    let mut archived = snap("working");
    archived.archived = true;
    assert!(plan_card(&archived, &pushed, NOW).delete);
}

#[test]
fn a_new_question_is_commented_once_and_detail_is_capped() {
    let mut s = snap("question");
    s.question = Some("x".repeat(2500));
    s.last_text = Some("QUESTION FOR HUMAN: long".into());
    let a = plan_card(&s, &memo(), NOW);
    let detail = a.put.unwrap().detail.unwrap();
    assert_eq!(detail.chars().count(), 2000);
    assert!(detail.ends_with('…'));
    assert_eq!(a.comments.len(), 1);
    assert!(a.comments[0].starts_with("❓ Worker asks: xxx"));
    assert!(a.comments[0].ends_with("\n\nReply in a comment to answer."));
    assert_eq!(a.memo.q_at.as_deref(), Some(NOW));
    assert_eq!(a.notify.as_deref(), Some("T-001: worker asks a question"));
    let again = plan_card(&s, &a.memo, "2026-12-08T10:00:30+00:00");
    assert!(again.comments.is_empty(), "same episode: no second comment");
    assert!(again.notify.is_none());
}

#[test]
fn an_answer_is_relayed_once_per_episode() {
    let mut s = snap("question");
    s.question = Some("which db?".into());
    s.last_text = Some("QUESTION FOR HUMAN: which db?".into());
    let mut asked = plan_card(&s, &memo(), NOW).memo;
    asked.waiting = vec![2, 3];
    s.pending = vec![
        user_comment(2, "2026-12-08T10:00:30+00:00", "sqlite"),
        user_comment(3, "2026-12-08T10:00:40+00:00", "and wal"),
    ];
    let a = plan_card(&s, &asked, "2026-12-08T10:01:00+00:00");
    let send = a.send.unwrap();
    assert_eq!(
        send.text,
        "Answer from the human (via the board) to your question: sqlite\n\nand wal"
    );
    assert!(send.message && send.resumed.is_none());
    assert_eq!(send.ids, [2, 3]);
    assert!(a.memo.delivered);
    assert_eq!(a.memo.relayed, [2, 3]);
    assert!(a.memo.waiting.is_empty(), "handed over");
    let after = plan_card(&s, &a.memo, "2026-12-08T10:02:00+00:00");
    assert!(after.send.is_none(), "the delivered latch holds");
}

#[test]
fn a_different_last_message_starts_a_new_episode() {
    let mut s = snap("question");
    s.question = Some("q".into());
    s.last_text = Some("QUESTION FOR HUMAN: q".into());
    let first = plan_card(&s, &memo(), NOW).memo;
    s.last_text = Some("more text\nQUESTION FOR HUMAN: q".into());
    let second = plan_card(&s, &first, "2026-12-08T10:05:00+00:00");
    assert_eq!(second.comments.len(), 1);
    assert_ne!(second.memo.q_key, first.q_key);
    assert!(!second.memo.delivered && second.memo.relayed.is_empty());
}

#[test]
fn leaving_the_question_state_resets_the_episode() {
    let mut s = snap("question");
    s.question = Some("q".into());
    s.last_text = Some("QUESTION FOR HUMAN: q".into());
    let asked = plan_card(&s, &memo(), NOW).memo;
    let back = plan_card(&snap("working"), &asked, "2026-12-08T10:05:00+00:00");
    assert_eq!(
        (back.memo.q_key, back.memo.q_at, back.memo.delivered),
        (None, None, false)
    );
}

#[test]
fn a_gone_worker_keeps_its_question_and_gets_the_answer_when_it_comes_back() {
    let mut s = snap("question");
    s.question = Some("which db?".into());
    s.last_text = Some("QUESTION FOR HUMAN: which db?".into());
    let asked = plan_card(&s, &memo(), NOW).memo;
    // super.engineering restarted: no agent until its tab is opened
    let gone = plan_card(&snap("gone"), &asked, "2026-12-08T10:01:00+00:00").memo;
    assert_eq!(
        (&gone.q_key, &gone.q_at, gone.delivered),
        (&asked.q_key, &asked.q_at, false)
    );
    // the human answers while it is gone, then the same conversation comes back
    s.pending = vec![user_comment(7, "2026-12-08T10:02:00+00:00", "sqlite")];
    let mut gone = gone;
    gone.waiting = vec![7];
    let back = plan_card(&s, &gone, "2026-12-08T10:30:00+00:00");
    assert!(
        back.comments.is_empty(),
        "the same question is not asked again"
    );
    assert_eq!(
        back.send.as_ref().map(|s| s.text.as_str()),
        Some("Answer from the human (via the board) to your question: sqlite")
    );
    assert_eq!(back.memo.relayed, [7]);
}

#[test]
fn notifications_fire_on_entering_question_or_approval_only() {
    let a = plan_card(&snap("approval"), &memo(), NOW);
    assert_eq!(a.notify.as_deref(), Some("T-001: worker needs approval"));
    assert!(plan_card(&snap("approval"), &a.memo, NOW).notify.is_none());
    assert!(plan_card(&snap("idle"), &a.memo, NOW).notify.is_none());
}

#[test]
fn an_idle_worker_stopped_on_an_api_error_says_so_in_the_detail() {
    let mut s = snap("idle");
    s.last_text = Some("\nAPI Error: Output blocked by content filtering policy\n".into());
    let acts = plan_card(&s, &memo(), NOW);
    let put = acts.put.unwrap();
    assert_eq!(put.state, "idle");
    assert_eq!(
        put.detail.as_deref(),
        Some("API Error: Output blocked by content filtering policy")
    );
    let mut done = snap("idle");
    done.last_text = Some("PR opened, card moved to testing.".into());
    assert_eq!(plan_card(&done, &memo(), NOW).put.unwrap().detail, None);
    assert_eq!(
        api_error("see the API Error below"),
        None,
        "only a leading error line"
    );
}

const SLEEP: &str = "API Error: Your computer went to sleep mid-response";

fn stopped(text: &str) -> Snapshot {
    let mut s = snap("idle");
    s.last_text = Some(text.into());
    s
}

#[test]
fn a_worker_stopped_by_a_transient_error_is_resumed_once() {
    let a = plan_card(&stopped(SLEEP), &memo(), NOW);
    let send = a.send.clone().unwrap();
    assert_eq!(send.text, RESUME_PROMPT);
    assert_eq!(send.resumed.as_deref(), Some(SLEEP));
    assert!(!send.message);
    assert_eq!(a.memo.resumed.as_deref(), Some("sleep"));
    assert_eq!(
        a.put.unwrap().detail.as_deref(),
        Some(SLEEP),
        "shown stopped"
    );
    let again = plan_card(&stopped(SLEEP), &a.memo, "2026-12-08T10:01:00+00:00");
    assert!(again.send.is_none(), "once per episode");
}

#[test]
fn the_same_error_again_in_a_row_is_not_resent() {
    let first = plan_card(&stopped(SLEEP), &memo(), NOW).memo;
    let working = plan_card(&snap("working"), &first, "2026-12-08T10:01:00+00:00").memo;
    assert_eq!(
        working.resumed.as_deref(),
        Some("sleep"),
        "kept while it works"
    );
    let again = plan_card(&stopped(SLEEP), &working, "2026-12-08T10:02:00+00:00");
    assert!(again.send.is_none(), "no resend loop");
    assert_eq!(again.put.unwrap().detail.as_deref(), Some(SLEEP));
    // another kind of transient error is a new episode
    let other = "API Error: Connection error.";
    let next = plan_card(&stopped(other), &again.memo, "2026-12-08T10:03:00+00:00");
    assert_eq!(next.send.unwrap().resumed.as_deref(), Some(other));
    assert_eq!(next.memo.resumed.as_deref(), Some("connection"));
}

#[test]
fn a_normal_finish_ends_the_resume_episode() {
    let first = plan_card(&stopped(SLEEP), &memo(), NOW).memo;
    let done = plan_card(
        &stopped("Done: PR opened."),
        &first,
        "2026-12-08T10:10:00+00:00",
    )
    .memo;
    assert_eq!(done.resumed, None);
    let later = plan_card(&stopped(SLEEP), &done, "2026-12-08T11:00:00+00:00");
    assert!(later.send.is_some(), "a later sleep is resumed again");
}

#[test]
fn a_non_transient_error_is_not_resent() {
    let filtered = "API Error: Output blocked by content filtering policy";
    let a = plan_card(&stopped(filtered), &memo(), NOW);
    assert!(a.send.is_none());
    assert_eq!(a.memo.resumed, None);
    assert_eq!(a.put.unwrap().detail.as_deref(), Some(filtered));
}

#[test]
fn a_released_worker_is_neither_resumed_nor_sent_comments() {
    let mut s = stopped(SLEEP);
    s.running = false;
    let first = plan_card(&s, &memo(), NOW);
    assert!(first.send.is_none());
    s.pending = vec![user_comment(1, "2026-12-08T10:00:30+00:00", "hello")];
    let mut m = first.memo;
    m.waiting = vec![1];
    let a = plan_card(&s, &m, "2026-12-08T10:01:00+00:00");
    assert!(a.send.is_none());
    assert_eq!(a.memo.waiting, [1], "left for a comment wake (A.1.8)");
}

#[test]
fn a_comment_reaches_an_idle_worker_once() {
    let mut s = stopped("All done, waiting for review.");
    let first = plan_card(&s, &memo(), NOW);
    assert!(first.comments.is_empty() && first.send.is_none());
    assert_eq!(
        first.memo.q_at.as_deref(),
        Some(NOW),
        "the waiting episode starts"
    );
    s.pending = vec![
        user_comment(1, "2026-12-08T09:59:00+00:00", "before it stopped"),
        user_comment(2, "2026-12-08T10:00:30+00:00", "B"),
    ];
    let mut m = first.memo;
    m.waiting = vec![1, 2];
    let a = plan_card(&s, &m, "2026-12-08T10:01:00+00:00");
    let send = a.send.unwrap();
    assert_eq!(
        send.text, "Message from the human (via the board): before it stopped\n\nB",
        "a comment written while it worked goes too"
    );
    assert!(send.message && send.resumed.is_none());
    assert_eq!(a.memo.relayed, [1, 2]);
    let after = plan_card(&s, &a.memo, "2026-12-08T10:02:00+00:00");
    assert!(after.send.is_none(), "the delivered latch holds");
}

#[test]
fn a_comment_and_a_resume_go_out_together() {
    let mut s = stopped(SLEEP);
    let mut m = memo();
    m.q_key = Some(crate::domain::question::sha1_hex(SLEEP));
    m.q_at = Some("2026-12-08T09:00:00+00:00".into());
    m.waiting = vec![4];
    s.pending = vec![user_comment(4, "2026-12-08T09:30:00+00:00", "B")];
    let send = plan_card(&s, &m, NOW).send.unwrap();
    assert_eq!(
        send.text,
        format!("{RESUME_PROMPT}\n\nMessage from the human (via the board): B")
    );
    assert!(send.message);
    assert_eq!(send.resumed.as_deref(), Some(SLEEP));
}

#[test]
fn a_comment_written_while_the_worker_works_waits_for_its_next_idle() {
    let mut m = memo();
    m.waiting = vec![9];
    let busy = plan_card(&snap("working"), &m, NOW);
    assert!(busy.send.is_none());
    assert_eq!(busy.memo.waiting, [9], "kept while it works");
    let mut s = stopped("Done for now.");
    s.pending = vec![user_comment(9, "2026-12-08T09:59:00+00:00", "also do X")];
    let idle = plan_card(&s, &busy.memo, "2026-12-08T10:05:00+00:00");
    assert_eq!(
        idle.send.unwrap().text,
        "Message from the human (via the board): also do X"
    );
    assert!(idle.memo.waiting.is_empty());
}

#[test]
fn a_queued_comment_no_longer_on_the_card_is_dropped() {
    let mut m = memo();
    m.waiting = vec![5];
    let a = plan_card(&stopped("Done."), &m, NOW);
    assert!(a.send.is_none());
    assert!(a.memo.waiting.is_empty());
}
