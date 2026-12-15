//! A worker that runs on another CLI than Claude goes through the whole sync: the agent is
//! found by its provider, a question reaches the card, the answer goes back to its target
//! (docs/BEHAVIOR.md, A.1.6 and A.1.8).

use crate::autopilot::sync::{checkpoint, run_sync};
use crate::autopilot::sync_fixture::*;
use crate::ext::cmd::CmdOutput;
use crate::store::task_ops;

const QUESTION: &str = "done so far\nQUESTION FOR HUMAN: sqlite or postgres?";

fn codex_worker() -> Setup {
    let s = setup();
    set_provider(&s, "codex");
    agent_rules_of(&s, "codex", "idle", QUESTION);
    s.f.fake.on("/fake/bin/se agent send", CmdOutput::ok("{}"));
    s.f.fake.missing("gh");
    s
}

fn answer(s: &Setup) {
    checkpoint(&s.f.ctx, &s.card, |m| {
        m.q_at = Some("2026-12-01T00:00:00+00:00".into())
    })
    .unwrap();
    s.f.ctx
        .store
        .write(|tx| task_ops::comment(tx, &s.card, "sqlite", "user"))
        .unwrap();
}

#[test]
fn a_codex_worker_is_found_asks_and_gets_the_answer_at_its_target() {
    let s = codex_worker();
    run_sync(&s.f.ctx);
    assert!(
        s.f.worker_row(s.worker).gone_since.is_none(),
        "the codex agent was found, not marked gone"
    );
    assert_eq!(status(&s).unwrap().state, "question");
    assert_eq!(
        s.f.comments(&s.card).last().unwrap().1,
        "❓ Worker asks: sqlite or postgres?\n\nReply in a comment to answer."
    );
    answer(&s);
    run_sync(&s.f.ctx);
    let sent = sends(&s);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].contains("--to id:t:1"), "{}", sent[0]);
    assert!(sent[0].contains("Answer from the human"), "{}", sent[0]);
}

#[test]
fn the_worker_setting_changing_while_it_runs_does_not_move_the_worker() {
    let s = codex_worker();
    s.f.ctx
        .store
        .write(|tx| {
            crate::store::settings::set_text_settings(tx, &[("worker_provider", Some("gemini"))])
        })
        .unwrap();
    run_sync(&s.f.ctx);
    assert!(s.f.worker_row(s.worker).gone_since.is_none());
    assert_eq!(s.f.worker_row(s.worker).provider.as_deref(), Some("codex"));
    answer(&s);
    run_sync(&s.f.ctx);
    assert_eq!(
        sends(&s).len(),
        1,
        "the answer still reaches the codex agent"
    );
}
