//! The resume of a worker whose card came back from a block (docs/BEHAVIOR.md, A.1.4).

use super::*;

const BLOCK_ERR: &str = "API Error: Connection error.";

#[test]
fn a_pending_block_resume_is_sent_with_the_column_and_the_error() {
    for (status, label) in [("in_progress", "In progress"), ("analyst", "Analyst")] {
        let mut s = stopped("Blocked: API Error: Connection error.");
        s.card_status = status.into();
        s.block_resume = Some(BLOCK_ERR.into());
        let send = plan_card(&s, &memo(), NOW).send.unwrap();
        assert_eq!(send.text, block_resume_prompt(label, BLOCK_ERR));
        assert!(send.block_resume && !send.message && send.resumed.is_none());
    }
}

#[test]
fn a_block_resume_carries_the_persons_comments() {
    let mut s = stopped("Blocked: API Error: Connection error.");
    s.block_resume = Some(BLOCK_ERR.into());
    s.pending = vec![user_comment(
        5,
        "2026-12-08T10:00:30+00:00",
        "check the proxy",
    )];
    let mut m = memo();
    m.q_key = Some(question_key(s.last_text.as_deref(), ""));
    m.q_at = Some("2026-12-08T09:00:00+00:00".into());
    m.waiting = vec![5];
    let send = plan_card(&s, &m, NOW).send.unwrap();
    assert_eq!(
        send.text,
        format!(
            "{}\n\n{MESSAGE_PREFIX}check the proxy",
            block_resume_prompt("In progress", BLOCK_ERR)
        )
    );
    assert!(send.message && send.block_resume);
}

#[test]
fn a_block_resume_waits_for_a_running_idle_worker_without_a_question() {
    let mut released = stopped("Blocked: API Error: Connection error.");
    released.block_resume = Some(BLOCK_ERR.into());
    released.running = false;
    assert!(plan_card(&released, &memo(), NOW).send.is_none());
    let mut working = snap("working");
    working.block_resume = Some(BLOCK_ERR.into());
    assert!(plan_card(&working, &memo(), NOW).send.is_none());
    let none = stopped("Blocked: API Error: Connection error.");
    assert!(plan_card(&none, &memo(), NOW).send.is_none());
}

#[test]
fn a_block_resume_leaves_the_resumed_kind_alone() {
    let mut s = stopped("API Error: Connection error.");
    s.block_resume = Some(BLOCK_ERR.into());
    let a = plan_card(&s, &memo(), NOW);
    assert!(a.send.unwrap().block_resume);
    assert_eq!(a.memo.resumed, None);
}
