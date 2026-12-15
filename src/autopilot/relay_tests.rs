use crate::autopilot::sync::{checkpoint, run_sync};
use crate::autopilot::sync_fixture::*;
use crate::ext::cmd::CmdOutput;
use crate::store::task_ops;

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
const FILTERED: &str = "API Error: Output blocked by content filtering policy";

#[test]
fn a_worker_stopped_by_a_sleep_error_is_resumed_then_backs_off() {
    let s = setup();
    let worker = live_worker(&s, "idle", SLEEP);
    run_sync(&s.f.ctx);
    let sent = sends(&s);
    assert_eq!(sent.len(), 1, "resumed within one pass");
    assert!(sent[0].contains(&format!(
        "--prompt {}",
        crate::domain::stopped::RESUME_PROMPT
    )));
    let comments = s.f.comments(&s.card);
    assert!(comments.contains(&(
        "agent:kanban-sync".to_string(),
        format!("↻ resumed after: {SLEEP}")
    )));
    assert!(
        comments
            .iter()
            .any(|(a, t)| a == "autopilot" && t.starts_with("↻ waiting: ")),
        "the episode is noted by the autopilot"
    );
    assert_eq!(memo(&s).unwrap().resumed.as_deref(), Some("sleep"));

    run_sync(&s.f.ctx);
    assert_eq!(sends(&s).len(), 1, "one resume per back-off step");

    // it resumed, then hit the same error again: it waits the back-off, the card shows it stopped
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
    // the stay was nudged already: the idle nudge (T-716) is not what this test is about
    let moved_at =
        s.f.ctx
            .store
            .read(|c| crate::store::tasks::get(c, &s.f.ctx.att_dir, &s.card, Some(0)))
            .unwrap()
            .unwrap()
            .moved_at;
    s.f.ctx
        .store
        .write(|tx| {
            crate::store::recovery::put(
                tx,
                &crate::store::recovery::Episode {
                    task_id: s.card.clone(),
                    path: crate::store::recovery::PATH_IDLE_NUDGE.into(),
                    episode: moved_at,
                    ..Default::default()
                },
            )
        })
        .unwrap();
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

    // stopped on an error that is never resumed: the next comment still gets through
    *worker.lock().unwrap() = ("idle".into(), FILTERED.into());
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
    assert_eq!(sends(&s).len(), 1, "a permanent error: no resume");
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

#[test]
fn a_running_worker_keeps_its_cli_when_the_setting_changes() {
    let s = setup();
    // no stored target: the worker is found by its provider, and a Gemini tab comes first
    s.f.ctx
        .store
        .write(|tx| {
            tx.execute("UPDATE workers SET target=NULL WHERE id=?1", [s.worker])?;
            Ok(())
        })
        .unwrap();
    s.f.ctx
        .store
        .write(|tx| {
            crate::store::settings::set_text_settings(tx, &[("worker_provider", Some("gemini"))])
        })
        .unwrap();
    let wt = &s.wt;
    s.f.fake.on(
        &format!("/fake/bin/se agents list --worktree {wt}"),
        CmdOutput::ok(
            r#"{"response":{"agents":[
                {"state":"idle","provider_key":"gemini","stable_target_id":"g:1"},
                {"state":"idle","provider_key":"claude","stable_target_id":"c:1"}]}}"#,
        ),
    );
    s.f.fake.on(
        &format!("/fake/bin/se agent read --worktree {wt}"),
        read("QUESTION FOR HUMAN: sqlite or postgres?"),
    );
    s.f.fake.on("/fake/bin/se agents list", CmdOutput::ok("{}"));
    s.f.fake.on("/fake/bin/se agent send", CmdOutput::ok("{}"));
    s.f.fake.missing("gh");
    run_sync(&s.f.ctx);
    checkpoint(&s.f.ctx, &s.card, |m| {
        m.q_at = Some("2026-12-01T00:00:00+00:00".into())
    })
    .unwrap();
    s.f.ctx
        .store
        .write(|tx| task_ops::comment(tx, &s.card, "sqlite", "user"))
        .unwrap();
    run_sync(&s.f.ctx);
    let calls = s.f.fake.calls();
    assert!(
        calls
            .iter()
            .filter(|c| c.contains("agent read") || c.contains("agent send"))
            .all(|c| c.contains("--to id:c:1")),
        "{calls:?}"
    );
    assert_eq!(sends(&s).len(), 1);
}
