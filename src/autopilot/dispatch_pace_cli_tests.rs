//! The paced cap counts per CLI: the agents of other CLIs do not fill the worker CLI's cap
//! (docs/BEHAVIOR.md, A.1.6).

use super::tests::creates;
use super::usage_tests::{answer, board};
use super::*;
use crate::autopilot::testutil::Fixture;
use crate::domain::worker::WorkerState;

/// Workers start on Codex, whose gate says at most 2 agents (one burnt 20 % in 2 h).
fn codex_board() -> Fixture {
    let f = board();
    f.ctx
        .store
        .write(|tx| {
            crate::store::settings::set_text_settings(tx, &[("worker_provider", Some("codex"))])
        })
        .unwrap();
    f.codex_usage.set(answer(20.0, 3 * 3600, 10.0));
    let s = f.ctx.store.read(store_settings::current).unwrap();
    f.ctx.usage.codex.refresh(&s, 1);
    f
}

#[test]
fn a_claude_worker_does_not_take_the_codex_cap() {
    let f = codex_board();
    let busy = f.card_in("demo", "busy", "in_progress", "normal");
    f.worker(&busy, "demo", WorkerState::Running, Some("/wt/busy"));
    for i in 0..3 {
        f.card_in("demo", &format!("c{i}"), "approved", "normal");
    }
    run_dispatch(&f.ctx);
    assert_eq!(
        creates(&f).len(),
        2,
        "the Codex cap of 2 is whole: the Claude worker only counts toward the board total"
    );
}

#[test]
fn a_claude_review_does_not_reduce_the_codex_cap() {
    let f = codex_board();
    let reviewed = f.card_in("demo", "rev", "testing", "normal");
    for i in 0..3 {
        f.card_in("demo", &format!("c{i}"), "approved", "normal");
    }
    f.ctx
        .store
        .write(|tx| {
            crate::store::command_ops::insert_running(
                tx,
                crate::review::REVIEW_KEY,
                &reviewed,
                "review",
                "{}",
            )
        })
        .unwrap();
    run_dispatch(&f.ctx);
    assert_eq!(creates(&f).len(), 2);
}

#[test]
fn a_codex_review_takes_its_share_of_the_codex_cap() {
    let f = codex_board();
    let reviewed = f.card_in("demo", "rev", "testing", "normal");
    for i in 0..3 {
        f.card_in("demo", &format!("c{i}"), "approved", "normal");
    }
    f.ctx
        .store
        .write(|tx| {
            crate::store::command_ops::insert_running(
                tx,
                crate::review::REVIEW_KEY,
                &reviewed,
                "review",
                r#"{"reviewer":"codex"}"#,
            )
        })
        .unwrap();
    run_dispatch(&f.ctx);
    assert_eq!(creates(&f).len(), 1);
}

#[test]
fn a_review_whose_fixer_is_codex_takes_its_share_of_the_codex_cap() {
    let f = codex_board();
    f.ctx
        .store
        .write(|tx| {
            crate::store::settings::set_text_settings(
                tx,
                &[
                    ("review_provider", Some("groq")),
                    ("fix_provider", Some("codex")),
                ],
            )
        })
        .unwrap();
    let reviewed = f.card_in("demo", "rev", "testing", "normal");
    for i in 0..3 {
        f.card_in("demo", &format!("c{i}"), "approved", "normal");
    }
    f.ctx
        .store
        .write(|tx| {
            crate::store::command_ops::insert_running(
                tx,
                crate::review::REVIEW_KEY,
                &reviewed,
                "review",
                "{}",
            )
        })
        .unwrap();
    run_dispatch(&f.ctx);
    assert_eq!(
        creates(&f).len(),
        1,
        "the Groq review fixes on Codex, so it fills one slot of the Codex cap"
    );
}
