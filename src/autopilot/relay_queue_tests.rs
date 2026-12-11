//! The relay of queued comments (T-589, docs/BEHAVIOR.md, A.1.4): a comment reaches the
//! running worker at its next idle whenever it was written, and one that misses the worker
//! waits instead of being dropped.

use std::sync::{Arc, Mutex};

use crate::autopilot::intake::run_intake;
use crate::autopilot::sync::run_sync;
use crate::autopilot::sync_fixture::*;
use crate::domain::comment_route::Autopilot;
use crate::ext::cmd::CmdOutput;
use crate::store::task_ops;
use crate::store::worker_sync::{self, SyncMemo};

type Live = Arc<Mutex<(String, String)>>;

/// A fake `se` whose worker state and last message the test changes between passes.
fn live(s: &Setup, state: &str, text: &str) -> Live {
    let now: Live = Arc::new(Mutex::new((state.into(), text.into())));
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

fn say(s: &Setup, text: &str) {
    s.f.ctx
        .store
        .write(|tx| task_ops::comment(tx, &s.card, text, "user"))
        .unwrap();
}

fn machine(s: &Setup) -> Vec<String> {
    s.f.comments(&s.card)
        .into_iter()
        .filter(|(a, _)| a == "agent:kanban-sync")
        .map(|(_, t)| t)
        .collect()
}

#[test]
fn a_comment_written_while_the_worker_works_reaches_it_at_its_next_idle() {
    let s = setup();
    let worker = live(&s, "working", "typing");
    run_sync(&s.f.ctx);
    say(&s, "new test results: 3 fail");
    run_sync(&s.f.ctx);
    run_sync(&s.f.ctx);
    assert!(sends(&s).is_empty(), "not while it works");
    assert_eq!(memo(&s).unwrap().waiting.len(), 1);
    // it goes idle much later: the idle episode starts after the comment
    *worker.lock().unwrap() = ("idle".into(), "Finished.".into());
    run_sync(&s.f.ctx);
    let sent = sends(&s);
    assert_eq!(sent.len(), 1);
    assert!(
        sent[0]
            .contains("--prompt Message from the human (via the board): new test results: 3 fail")
    );
    assert_eq!(machine(&s), ["↪ sent to the worker"], "one machine comment");
    run_sync(&s.f.ctx);
    assert_eq!(sends(&s).len(), 1, "never relayed twice");
}

#[test]
fn an_answer_that_misses_the_worker_waits_for_its_next_idle() {
    let s = setup();
    let wt = &s.wt;
    // the first reads see the question, the re-check right before sending sees it at work
    s.f.fake.once(
        &format!("/fake/bin/se agents list --worktree {wt}"),
        agents("idle", "t:1"),
    );
    s.f.fake.once(
        &format!("/fake/bin/se agent read --worktree {wt}"),
        read("QUESTION FOR HUMAN: q?"),
    );
    let worker = live(&s, "working", "typing");
    run_intake(&s.f.ctx, Autopilot::On).unwrap();
    let key = crate::domain::question::sha1_hex("QUESTION FOR HUMAN: q?");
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
    assert!(sends(&s).is_empty());
    assert!(machine(&s).is_empty(), "nothing happened yet: no comment");
    let m = memo(&s).unwrap();
    assert_eq!(m.waiting.len(), 1, "the answer waits, never dropped");
    assert!(!m.delivered && m.relayed.is_empty());
    assert_eq!(
        status(&s).unwrap().state,
        "question",
        "nothing sent: the status read this pass stays until the next one"
    );

    *worker.lock().unwrap() = ("idle".into(), "All done.".into());
    run_sync(&s.f.ctx);
    let sent = sends(&s);
    assert_eq!(sent.len(), 1);
    assert!(sent[0].contains("--prompt Message from the human (via the board): go with sqlite"));
    assert_eq!(machine(&s), ["↪ sent to the worker"]);
    assert!(memo(&s).unwrap().waiting.is_empty());
}
