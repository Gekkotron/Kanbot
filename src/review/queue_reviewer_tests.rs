//! The reviewer a job runs with: the settings, the per-run choice, the environment of the
//! spawned `kanbot review` (docs/BEHAVIOR.md, A.2.11).

use std::sync::Arc;

use serde_json::Value;

use super::*;
use crate::domain::provider::Provider;
use crate::ext::FakeCmd;
use crate::review::fixture::Fx;
use crate::store::settings::set_text_settings;

fn env_of(fake: &FakeCmd, n: usize) -> Vec<(String, String)> {
    fake.specs()
        .iter()
        .filter(|s| s.program == "/opt/kanbot")
        .nth(n)
        .unwrap()
        .env
        .iter()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.to_string_lossy().into_owned(),
            )
        })
        .collect()
}

fn get<'a>(env: &'a [(String, String)], key: &str) -> Option<&'a str> {
    env.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

fn store_rows(fx: &Fx, rows: &[(&str, &str)]) {
    let rows: Vec<(&str, Option<&str>)> = rows.iter().map(|(k, v)| (*k, Some(*v))).collect();
    fx.store.write(|tx| set_text_settings(tx, &rows)).unwrap();
}

fn submit_as(fx: &Fx, id: &str, reviewer: Option<Provider>) {
    fx.svc
        .submit_with_reviewer(id, "default", "a card", Mode::Button, false, reviewer)
        .unwrap();
}

#[test]
fn the_defaults_pass_claude_and_no_model_or_key() {
    let fx = Fx::new();
    fx.card("T-1");
    fx.submit("T-1");
    let env = env_of(&fx.fake, 0);
    assert_eq!(get(&env, "KANBAN_REVIEWER"), Some("claude"));
    assert_eq!(get(&env, "KANBAN_FIXER"), Some("claude"));
    assert_eq!(get(&env, "KANBAN_REVIEW_FALLBACK"), Some("stop"));
    for k in [
        "KANBAN_REVIEWER_MODEL",
        "KANBAN_FIXER_MODEL",
        "GROQ_API_KEY",
        "NVIDIA_API_KEY",
    ] {
        assert_eq!(get(&env, k), None, "{k}");
    }
}

#[test]
fn the_settings_choose_the_reviewer_and_the_models_and_keys_follow() {
    let fx = Fx::new();
    fx.card("T-1");
    store_rows(
        &fx,
        &[
            ("review_provider", "groq"),
            ("review_model", "openai/gpt-oss-20b"),
            ("fix_provider", "codex"),
            ("fix_model", "o3"),
            ("review_fallback", "fixer"),
            ("groq_api_key", "gsk_x"),
            ("nvidia_api_key", "nv_y"),
        ],
    );
    fx.submit("T-1");
    let env = env_of(&fx.fake, 0);
    assert_eq!(get(&env, "KANBAN_REVIEWER"), Some("groq"));
    assert_eq!(
        get(&env, "KANBAN_REVIEWER_MODEL"),
        Some("openai/gpt-oss-20b")
    );
    assert_eq!(get(&env, "KANBAN_FIXER"), Some("codex"));
    assert_eq!(get(&env, "KANBAN_FIXER_MODEL"), Some("o3"));
    assert_eq!(get(&env, "KANBAN_REVIEW_FALLBACK"), Some("fixer"));
    assert_eq!(get(&env, "GROQ_API_KEY"), Some("gsk_x"));
    assert_eq!(get(&env, "NVIDIA_API_KEY"), Some("nv_y"));
}

#[test]
fn the_reviewer_of_the_run_wins_over_the_setting() {
    let fx = Fx::new();
    fx.card("T-1");
    store_rows(&fx, &[("review_provider", "groq")]);
    submit_as(&fx, "T-1", Some(Provider::Gemini));
    assert_eq!(get(&env_of(&fx.fake, 0), "KANBAN_REVIEWER"), Some("gemini"));
    let row = fx
        .store
        .read(|c| command_ops::get_job(c, REVIEW_KEY, "T-1"))
        .unwrap()
        .unwrap();
    let ctx: Value = serde_json::from_str(&row.ctx).unwrap();
    assert_eq!(ctx["reviewer"], "gemini");
}

#[test]
fn another_reviewer_of_the_run_gets_its_default_model_not_the_settings_one() {
    let fx = Fx::new();
    fx.card("T-1");
    store_rows(
        &fx,
        &[
            ("review_provider", "groq"),
            ("review_model", "openai/gpt-oss-20b"),
        ],
    );
    submit_as(&fx, "T-1", Some(Provider::Claude));
    let env = env_of(&fx.fake, 0);
    assert_eq!(get(&env, "KANBAN_REVIEWER"), Some("claude"));
    // Empty, not absent: it also hides a model set in the server's environment.
    assert_eq!(get(&env, "KANBAN_REVIEWER_MODEL"), Some(""));
}

#[test]
fn the_settings_reviewer_chosen_for_the_run_keeps_its_model() {
    let fx = Fx::new();
    fx.card("T-1");
    store_rows(
        &fx,
        &[
            ("review_provider", "groq"),
            ("review_model", "openai/gpt-oss-20b"),
        ],
    );
    submit_as(&fx, "T-1", Some(Provider::Groq));
    assert_eq!(
        get(&env_of(&fx.fake, 0), "KANBAN_REVIEWER_MODEL"),
        Some("openai/gpt-oss-20b")
    );
}

#[test]
fn a_queued_job_keeps_its_reviewer_until_it_starts() {
    let fx = Fx::new();
    for id in ["T-1", "T-2"] {
        fx.card(id);
    }
    fx.submit("T-1");
    submit_as(&fx, "T-2", Some(Provider::Nvidia));
    assert_eq!(fx.spawned().len(), 1);
    fx.svc.finish("T-1", Some(0), false);
    fx.svc.apply_limit();
    assert_eq!(fx.spawned().len(), 2);
    assert_eq!(get(&env_of(&fx.fake, 1), "KANBAN_REVIEWER"), Some("nvidia"));
}

#[test]
fn a_requeued_job_keeps_its_reviewer() {
    let fx = Fx::new();
    let id = fx.pr_card("testing");
    submit_as(&fx, &id, Some(Provider::Groq));
    let fake = Arc::new(FakeCmd::new());
    fake.hold_detached();
    fake.on("ps -o lstart=", crate::ext::cmd::CmdOutput::fail(1, ""));
    let svc = Fx::service(&fx.store, &fake, &fx.hub, fx.dir.path());
    svc.restore();
    let row = fx
        .store
        .read(|c| command_ops::get_job(c, REVIEW_KEY, &id))
        .unwrap()
        .unwrap();
    let ctx: Value = serde_json::from_str(&row.ctx).unwrap();
    assert_eq!(ctx["requeued"], true);
    assert_eq!(ctx["reviewer"], "groq");
    assert_eq!(get(&env_of(&fake, 0), "KANBAN_REVIEWER"), Some("groq"));
}
