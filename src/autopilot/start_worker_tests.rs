//! A worker starts on the CLI of the worker settings (docs/BEHAVIOR.md, A.2 and A.1.8).

use super::tests::{Case, case, created, rows, start};
use super::*;
use crate::ext::cmd::CmdOutput;

fn launched(c: &Case) {
    c.f.fake.on(
        "/fake/bin/se layout run",
        CmdOutput::ok(r#"{"response":{"stable_target_id":"terminal:9"}}"#),
    );
}

fn set_worker(c: &Case, provider: &str, model: Option<&str>) {
    c.f.ctx
        .store
        .write(|tx| {
            crate::store::settings::set_text_settings(
                tx,
                &[("worker_provider", Some(provider)), ("worker_model", model)],
            )
        })
        .unwrap();
}

#[test]
fn start_uses_the_worker_setting() {
    let c = case("Add the thing");
    set_worker(&c, "codex", Some("gpt-6.2-sol"));
    c.f.fake.on("/fake/bin/se worktree create", created(&c.wt));
    launched(&c);
    c.f.fake.on("git -C", CmdOutput::ok("main\n"));
    assert!(matches!(start(&c), Start::Started(_)));
    let calls = c.f.fake.calls();
    let launch = calls.iter().find(|l| l.contains(" layout run ")).unwrap();
    assert!(launch.contains("--provider codex"), "{launch}");
    assert!(launch.contains("--model gpt-6.2-sol"), "{launch}");
    let row = &rows(&c)[0];
    assert_eq!(row.provider.as_deref(), Some("codex"));
    assert_eq!(row.model.as_deref(), Some("gpt-6.2-sol"));
    let last = c.f.comments(&c.cand.card_id).pop().unwrap().1;
    let want = format!("(label \"{}\", Codex, model gpt-6.2-sol)", row.label);
    assert!(last.ends_with(&want), "{last}");
}

#[test]
fn a_provider_the_card_size_would_not_pick_gets_no_size_model() {
    let c = case("Add the thing");
    set_worker(&c, "gemini", None);
    c.f.fake.on("/fake/bin/se worktree create", created(&c.wt));
    launched(&c);
    c.f.fake.on("git -C", CmdOutput::ok("main\n"));
    assert!(matches!(start(&c), Start::Started(_)));
    let calls = c.f.fake.calls();
    let launch = calls.iter().find(|l| l.contains(" layout run ")).unwrap();
    assert!(
        launch.contains("--provider gemini") && !launch.contains("--model"),
        "{launch}"
    );
}

#[test]
fn provider_refusal_returns_the_card() {
    let c = case("Add the thing");
    set_worker(&c, "gemini", None);
    c.f.fake.on("/fake/bin/se worktree create", created(&c.wt));
    c.f.fake.on(
        "/fake/bin/se layout run",
        CmdOutput::fail(
            3,
            "provider 'gemini' is not enabled for this workspace (validation_failed)",
        ),
    );
    let out = start(&c);
    assert!(
        matches!(&out, Start::SeRefused(m, _) if crate::ext::se::provider_refusal(m)),
        "{out:?}"
    );
    let id = &c.cand.card_id;
    assert_eq!(c.f.status(id), "approved");
    assert!(rows(&c).is_empty());
}

#[test]
fn a_half_started_row_keeps_the_chosen_cli_and_model() {
    let c = case("Add the thing");
    set_worker(&c, "codex", Some("gpt-6.2-sol"));
    c.f.fake.on("/fake/bin/se worktree create", created(&c.wt));
    c.f.fake.on(
        "/fake/bin/se layout run",
        CmdOutput::fail(1, "the agent did not start"),
    );
    let out = start(&c);
    assert!(matches!(out, Start::HalfStarted(_)), "{out:?}");
    let row = &rows(&c)[0];
    assert_eq!(row.provider.as_deref(), Some("codex"));
    assert_eq!(row.model.as_deref(), Some("gpt-6.2-sol"));
}
