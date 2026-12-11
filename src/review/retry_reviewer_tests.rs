//! A.2.8: a retry keeps the reviewer a person chose for the run that timed out.

use super::tests::{TIMEOUT, after_block, block, status};
use super::*;
use crate::review::fixture::Fx;

/// `KANBAN_REVIEWER` of the `n`th spawned `kanbot review`.
fn reviewer_env(fx: &Fx, n: usize) -> String {
    let spec = fx
        .fake
        .specs()
        .into_iter()
        .filter(|s| s.program == "/opt/kanbot")
        .nth(n)
        .expect("a spawned review");
    spec.env
        .iter()
        .find(|(k, _)| k == "KANBAN_REVIEWER")
        .map(|(_, v)| v.to_string_lossy().into_owned())
        .expect("KANBAN_REVIEWER")
}

/// A review of `id` with `reviewer` (or the settings') that ends, then the timeout block.
fn timed_out_run(fx: &Fx, id: &str, reviewer: Option<Provider>) {
    fx.svc
        .submit_with_reviewer(id, "default", "a card", Mode::Button, false, reviewer)
        .unwrap();
    fx.svc.finish(id, Some(1), false);
    block(fx, id, REVIEW_ACTOR, TIMEOUT);
}

fn groq_settings(fx: &Fx) {
    fx.store
        .write(|tx| settings::set_text_settings(tx, &[("review_provider", Some("groq"))]))
        .unwrap();
}

#[test]
fn the_retry_keeps_the_reviewer_a_person_chose() {
    let fx = Fx::new();
    groq_settings(&fx);
    let id = fx.pr_card("testing");
    timed_out_run(&fx, &id, Some(Provider::Claude));
    assert_eq!(reviewer_env(&fx, 0), "claude");
    fx.svc.retry_transient_blocks_at(after_block(&fx, &id, 5));
    assert_eq!(status(&fx, &id), "testing");
    assert_eq!(reviewer_env(&fx, 1), "claude", "not the settings' groq");
}

#[test]
fn the_retry_of_a_run_that_followed_the_settings_follows_them_again() {
    let fx = Fx::new();
    groq_settings(&fx);
    let id = fx.pr_card("testing");
    // An earlier run with a chosen reviewer must not leak into a later one.
    timed_out_run(&fx, &id, Some(Provider::Claude));
    fx.store
        .write(|tx| task_ops::move_to(tx, &id, "testing", REVIEW_ACTOR, None, None, None))
        .unwrap();
    timed_out_run(&fx, &id, None);
    fx.svc.retry_transient_blocks_at(after_block(&fx, &id, 5));
    assert_eq!(status(&fx, &id), "testing");
    assert_eq!(reviewer_env(&fx, 2), "groq");
}
