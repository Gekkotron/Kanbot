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
    let m = memo(&s).unwrap();
    assert!(m.delivered);
    // the worker now works on the answer: the badge leaves `question` in the same pass
    let st = status(&s).unwrap();
    assert_eq!((st.state.as_str(), st.detail.as_deref()), ("working", None));
    assert_eq!(m.last_state.as_deref(), Some("working"));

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
    assert_eq!(
        status(&s).unwrap().state,
        "question",
        "nothing sent: the status read this pass stays until the next one"
    );
}

/// A fake `se` whose worker state and last message the test can change between passes.
fn live_worker(
    s: &Setup,
    state: &str,
    text: &str,
) -> std::sync::Arc<std::sync::Mutex<(String, String)>> {
    let now = std::sync::Arc::new(std::sync::Mutex::new((state.to_string(), text.to_string())));
    let wt = &s.wt;
    let seen = now.clone();
    s.f.fake.on_fn(
        &format!("/fake/bin/se agents list --worktree {wt}"),
        move |_| agents(&seen.lock().unwrap().0, "t:1"),
    );
    let seen = now.clone();
    s.f.fake.on_fn(
        &format!("/fake/bin/se agent read --worktree {wt}"),
        move |_| read(&seen.lock().unwrap().1),
    );
    s.f.fake.on("/fake/bin/se agents list", CmdOutput::ok("{}"));
    s.f.fake.on("/fake/bin/se agent send", CmdOutput::ok("{}"));
    s.f.fake.missing("gh");
    now
}

fn sends(s: &Setup) -> Vec<String> {
    s.f.fake
        .calls()
        .into_iter()
        .filter(|c| c.contains("agent send"))
        .collect()
}

const SLEEP: &str = "API Error: Your computer went to sleep mid-response";

#[test]
fn a_worker_stopped_by_a_sleep_error_is_resumed_once_without_a_loop() {
    let s = setup();
    let worker = live_worker(&s, "idle", SLEEP);
    run_sync(&s.f.ctx);
    let sent = sends(&s);
    assert_eq!(sent.len(), 1, "resumed within one pass");
    assert!(sent[0].contains(&format!(
        "--prompt {}",
        crate::domain::stopped::RESUME_PROMPT
    )));
    assert_eq!(
        s.f.comments(&s.card).last().unwrap(),
        &(
            "agent:kanban-sync".to_string(),
            format!("↻ resumed after: {SLEEP}")
        )
    );
    assert_eq!(memo(&s).unwrap().resumed.as_deref(), Some("sleep"));

    run_sync(&s.f.ctx);
    assert_eq!(sends(&s).len(), 1, "once per episode");

    // it resumed, then hit the same error again: no resend, the card shows it stopped
    *worker.lock().unwrap() = ("working".into(), "on it".into());
    run_sync(&s.f.ctx);
    *worker.lock().unwrap() = ("idle".into(), SLEEP.into());
    run_sync(&s.f.ctx);
    run_sync(&s.f.ctx);
    assert_eq!(sends(&s).len(), 1, "no resend loop");
    let st = status(&s).unwrap();
    assert_eq!(
        (st.state.as_str(), st.detail.as_deref()),
        ("idle", Some(SLEEP))
    );
}

const LOST: &str = "API Error: Connection lost mid-response. The response above may be incomplete.";

#[test]
fn a_worker_stopped_on_a_lost_connection_is_resumed_once() {
    let s = setup();
    let worker = live_worker(&s, "idle", LOST);
    run_sync(&s.f.ctx);
    let sent = sends(&s);
    assert_eq!(sent.len(), 1, "resumed within one pass");
    assert!(sent[0].contains(&format!(
        "--prompt {}",
        crate::domain::stopped::RESUME_PROMPT
    )));
    assert_eq!(memo(&s).unwrap().resumed.as_deref(), Some("connection"));
    run_sync(&s.f.ctx);
    assert_eq!(sends(&s).len(), 1, "once per episode");

    // the same kind again after it worked: no resend, the card shows it stopped
    *worker.lock().unwrap() = ("working".into(), "on it".into());
    run_sync(&s.f.ctx);
    *worker.lock().unwrap() = ("idle".into(), "API Error: Connection error.".into());
    run_sync(&s.f.ctx);
    assert_eq!(sends(&s).len(), 1, "same kind, no resend loop");
}

#[test]
fn a_non_transient_error_is_not_resent() {
    let s = setup();
    live_worker(
        &s,
        "idle",
        "API Error: Output blocked by content filtering policy",
    );
    run_sync(&s.f.ctx);
    run_sync(&s.f.ctx);
    assert!(sends(&s).is_empty());
    assert!(s.f.comments(&s.card).is_empty());
    assert_eq!(memo(&s).unwrap().resumed, None);
}

#[test]
fn a_human_comment_reaches_an_idle_or_stopped_worker() {
    let s = setup();
    let worker = live_worker(&s, "idle", "PR opened, waiting.");
    run_sync(&s.f.ctx);
    assert!(sends(&s).is_empty(), "nothing to say yet");
    checkpoint(&s.f.ctx, &s.card, |m| {
        m.q_at = Some("2026-12-01T00:00:00+00:00".into())
    })
    .unwrap();
    s.f.ctx
        .store
        .write(|tx| task_ops::comment(tx, &s.card, "B", "user"))
        .unwrap();
    run_sync(&s.f.ctx);
    let sent = sends(&s);
    assert_eq!(sent.len(), 1);
    assert!(sent[0].ends_with("--prompt Message from the human (via the board): B --output json"));
    assert_eq!(
        s.f.comments(&s.card).last().unwrap().1,
        "↪ sent to the worker"
    );
    run_sync(&s.f.ctx);
    assert_eq!(sends(&s).len(), 1, "sent once");

    // stopped on a sleep it was already resumed after: the next comment still gets through
    *worker.lock().unwrap() = ("idle".into(), SLEEP.into());
    checkpoint(&s.f.ctx, &s.card, |m| m.resumed = Some("sleep".into())).unwrap();
    s.f.ctx
        .store
        .write(|tx| {
            tx.execute(
                "UPDATE task_history SET ts='2026-11-30T00:00:00+00:00' WHERE comment='B'",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    run_sync(&s.f.ctx);
    assert_eq!(
        sends(&s).len(),
        1,
        "already resumed after a sleep: no resume"
    );
    checkpoint(&s.f.ctx, &s.card, |m| {
        m.q_at = Some("2026-12-01T00:00:00+00:00".into())
    })
    .unwrap();
    s.f.ctx
        .store
        .write(|tx| task_ops::comment(tx, &s.card, "go on", "user"))
        .unwrap();
    run_sync(&s.f.ctx);
    let sent = sends(&s);
    assert_eq!(sent.len(), 2);
    assert!(
        sent[1].ends_with("--prompt Message from the human (via the board): go on --output json")
    );
}
