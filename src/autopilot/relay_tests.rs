use crate::autopilot::sync::{checkpoint, run_sync};
use crate::autopilot::sync_fixture::*;
use crate::ext::cmd::CmdOutput;
use crate::store::task_ops;
use crate::store::worker_sync::{self, SyncMemo};

#[test]
fn a_question_is_relayed_to_the_card_and_the_answer_goes_back_once() {
    let s = setup();
    let question = "done so far\nQUESTION FOR HUMAN: sqlite or postgres?";
    agent_rules(&s, "idle", question);
    s.f.fake.on("/fake/bin/se agent send", CmdOutput::ok("{}"));
    s.f.fake.missing("gh");
    run_sync(&s.f.ctx);
    let st = status(&s).unwrap();
    assert_eq!(st.state, "question");
    assert_eq!(st.detail.as_deref(), Some("sqlite or postgres?"));
    let comments = s.f.comments(&s.card);
    let asked = comments.last().unwrap();
    assert_eq!(asked.0, "agent:kanban-sync");
    assert_eq!(
        asked.1,
        "❓ Worker asks: sqlite or postgres?\n\nReply in a comment to answer."
    );
    assert!(!s.f.fake.calls().iter().any(|c| c.contains("agent send")));

    // the human answers after the question; agent comments never count
    checkpoint(&s.f.ctx, &s.card, |m| {
        m.q_at = Some("2026-12-01T00:00:00+00:00".into())
    })
    .unwrap();
    s.f.ctx
        .store
        .write(|tx| task_ops::comment(tx, &s.card, "sqlite", "user"))
        .unwrap();
    run_sync(&s.f.ctx);
    let sent: Vec<_> =
        s.f.fake
            .calls()
            .into_iter()
            .filter(|c| c.contains("agent send"))
            .collect();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].ends_with(
        "--prompt Answer from the human (via the board) to your question: sqlite --output json"
    ));
    assert_eq!(
        s.f.comments(&s.card).last().unwrap().1,
        "↪ sent to the worker"
    );
    assert!(memo(&s).unwrap().delivered);

    run_sync(&s.f.ctx);
    assert_eq!(
        s.f.fake
            .calls()
            .iter()
            .filter(|c| c.contains("agent send"))
            .count(),
        1,
        "sent once per episode"
    );
}

#[test]
fn an_answer_is_not_delivered_when_the_worker_moved_on() {
    let s = setup();
    let wt = &s.wt;
    // the first reads see the question, the re-check right before sending sees a worker at work
    s.f.fake.once(
        &format!("/fake/bin/se agents list --worktree {wt}"),
        agents("idle", "t:1"),
    );
    s.f.fake.once(
        &format!("/fake/bin/se agent read --worktree {wt}"),
        read("QUESTION FOR HUMAN: q?"),
    );
    s.f.fake.on(
        &format!("/fake/bin/se agents list --worktree {wt}"),
        agents("working", "t:1"),
    );
    s.f.fake.on(
        &format!("/fake/bin/se agent read --worktree {wt}"),
        read("typing"),
    );
    s.f.fake.on("/fake/bin/se agents list", CmdOutput::ok("{}"));
    s.f.fake.missing("gh");
    let asked = "QUESTION FOR HUMAN: q?";
    let key = crate::domain::question::sha1_hex(asked);
    s.f.ctx
        .store
        .write(|tx| {
            worker_sync::put(
                tx,
                &SyncMemo {
                    task_id: s.card.clone(),
                    q_key: Some(key),
                    q_at: Some("2026-12-01T00:00:00+00:00".into()),
                    ..Default::default()
                },
            )?;
            task_ops::comment(tx, &s.card, "go with sqlite", "user")
        })
        .unwrap();
    run_sync(&s.f.ctx);
    assert!(!s.f.fake.calls().iter().any(|c| c.contains("agent send")));
    assert_eq!(
        s.f.comments(&s.card).last().unwrap().1,
        "not delivered: the worker is no longer waiting"
    );
}
