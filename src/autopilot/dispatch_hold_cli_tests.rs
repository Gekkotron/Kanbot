//! A worker brought back for a comment waits on the holds of its own CLI, not on the worker
//! setting's (T-611, docs/BEHAVIOR.md, A.1.8 step 3): changing the setting holds no running
//! worker.

use chrono::Utc;

use super::usage_tests::answer;
use super::wake_tests::{autopilot_comments, board, calls, say};
use super::*;
use crate::autopilot::testutil::Fixture;
use crate::domain::provider::Provider;
use crate::ext::cmd::CmdOutput;

fn set_worker(f: &Fixture, provider: &str) {
    f.ctx
        .store
        .write(|tx| {
            crate::store::settings::set_text_settings(tx, &[("worker_provider", Some(provider))])
        })
        .unwrap();
}

/// The released Claude worker of `b` answers as idle, and sends go through.
fn idle(b: &super::wake_tests::Board) {
    b.f.fake.on(
        &format!("/fake/bin/se agents list --worktree {}", b.wt),
        crate::autopilot::sync_fixture::agents("idle", "t:9"),
    );
    b.f.fake.on("/fake/bin/se agent send", CmdOutput::ok("{}"));
}

#[test]
fn a_refused_worker_cli_does_not_hold_a_claude_worker_wake() {
    let b = board("testing");
    idle(&b);
    set_worker(&b.f, "codex");
    let now = Utc::now();
    b.f.ctx.provider_holds.set(Provider::Codex, now);
    say(&b, "please look again");

    let r = run_dispatch_at(&b.f.ctx, now);

    assert!(r.result.contains(&format!("woke {}", b.card)), "{r:?}");
    assert_eq!(calls(&b, "agent send").len(), 1);
    assert_eq!(b.f.status(&b.card), "in_progress");
}

#[test]
fn the_claude_usage_holds_a_claude_worker_wake_under_another_setting() {
    let b = board("testing");
    idle(&b);
    set_worker(&b.f, "codex");
    b.f.usage.set(answer(95.0, 3600, 10.0));
    let s = b.f.ctx.store.read(store_settings::current).unwrap();
    b.f.ctx.usage.claude.refresh(&s, 0);
    say(&b, "please look again");

    run_dispatch(&b.f.ctx);

    assert!(calls(&b, "agent send").is_empty(), "the wake waits");
    let notes = autopilot_comments(&b);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].contains("5-hour usage 95%"), "{notes:?}");
    assert_eq!(b.f.status(&b.card), "testing");
}
