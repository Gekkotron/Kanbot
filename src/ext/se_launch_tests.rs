//! Launching an agent in a worktree and the provider refusal (docs/BEHAVIOR.md, A.1.8 and A.4).

use super::*;
use crate::domain::provider::Provider;
use crate::ext::FakeCmd;

#[test]
fn layout_run_tabs_launches_the_agent_in_an_existing_worktree() {
    let fake = FakeCmd::new();
    fake.on(
        "/bin/se layout run tabs --worktree /wt/a",
        CmdOutput::ok(r#"{"response":{"stable_target_id":"t:1"}}"#),
    );
    fake.on(
        "/bin/se layout run tabs --worktree /wt/b",
        CmdOutput::fail(2, "no such tab"),
    );
    let se = Se::new(&fake, Path::new("/bin/se"));
    let ok = se
        .layout_run_tabs("/wt/a", Provider::Claude, None, "T-1 Title", "Do the thing")
        .unwrap();
    assert_eq!(parse_created(&ok).1.as_deref(), Some("t:1"));
    assert_eq!(
        se.layout_run_tabs("/wt/b", Provider::Claude, None, "T-1 Title", "Do the thing")
            .unwrap_err(),
        "se layout run failed (2): no such tab"
    );
    assert_eq!(
        fake.calls()[0],
        "/bin/se layout run tabs --worktree /wt/a --provider claude --label T-1 Title \
         --prompt Do the thing --output json"
    );
}

#[test]
fn layout_run_tabs_passes_the_model_when_there_is_one() {
    let fake = FakeCmd::new();
    fake.on(
        "/bin/se layout run tabs",
        CmdOutput::ok(r#"{"response":{"stable_target_id":"t:1"}}"#),
    );
    let se = Se::new(&fake, Path::new("/bin/se"));
    se.layout_run_tabs(
        "/wt/a",
        Provider::Claude,
        Some("haiku"),
        "T-1 Title",
        "Do it",
    )
    .unwrap();
    assert_eq!(
        fake.calls(),
        [
            "/bin/se chat providers --json",
            "/bin/se layout run tabs --worktree /wt/a --provider claude --model haiku \
             --label T-1 Title --prompt Do it --output json"
        ],
        "a catalog that cannot be read passes the model through"
    );
}

const PROVIDERS: &str = r#"{"kind":"providers","providers":[{"provider_key":"claude",
    "models":[{"id":"claude-opus-5-5"},{"id":"claude-haiku-5-5"},{"id":"claude-haiku-4-5"}]}]}"#;

fn launch_on(model: &str) -> String {
    let fake = FakeCmd::new();
    fake.on("/bin/se chat providers", CmdOutput::ok(PROVIDERS));
    fake.on(
        "/bin/se layout run tabs",
        CmdOutput::ok(r#"{"response":{"stable_target_id":"t:1"}}"#),
    );
    let se = Se::new(&fake, Path::new("/bin/se"));
    se.layout_run_tabs("/wt/a", Provider::Claude, Some(model), "T-1 Title", "Do it")
        .unwrap();
    fake.calls().pop().unwrap()
}

#[test]
fn layout_run_tabs_maps_an_alias_to_the_newest_catalog_id() {
    assert_eq!(
        launch_on("haiku"),
        "/bin/se layout run tabs --worktree /wt/a --provider claude \
         --model claude-haiku-5-5 --label T-1 Title --prompt Do it --output json"
    );
    assert!(launch_on("claude-haiku-4-5").contains(" --model claude-haiku-4-5 "));
}

#[test]
fn layout_run_tabs_drops_a_model_the_catalog_does_not_list() {
    assert_eq!(
        launch_on("sonnet"),
        "/bin/se layout run tabs --worktree /wt/a --provider claude \
         --label T-1 Title --prompt Do it --output json"
    );
}

#[test]
fn layout_run_tabs_without_a_model_does_not_read_the_catalog() {
    let fake = FakeCmd::new();
    fake.on(
        "/bin/se layout run tabs",
        CmdOutput::ok(r#"{"response":{"stable_target_id":"t:1"}}"#),
    );
    let se = Se::new(&fake, Path::new("/bin/se"));
    se.layout_run_tabs("/wt/a", Provider::Claude, None, "T-1 Title", "Do it")
        .unwrap();
    assert_eq!(fake.calls().len(), 1);
}

fn launch_argv(provider: Provider, model: Option<&str>, catalog: &str) -> Vec<String> {
    let fake = FakeCmd::new();
    fake.on("/bin/se chat providers", CmdOutput::ok(catalog));
    fake.on(
        "/bin/se layout run tabs",
        CmdOutput::ok(r#"{"response":{"stable_target_id":"t:1"}}"#),
    );
    let se = Se::new(&fake, Path::new("/bin/se"));
    se.layout_run_tabs("/wt/a", provider, model, "T-1 x", "brief")
        .unwrap();
    fake.calls()
}

#[test]
fn launch_passes_the_provider() {
    let calls = launch_argv(Provider::Codex, None, PROVIDERS);
    let line = calls.last().unwrap();
    assert!(line.contains("--provider codex"), "{line}");
    assert!(!line.contains("--model"), "{line}");
}

#[test]
fn gemini_model_passes_through_without_catalog() {
    let calls = launch_argv(Provider::Gemini, Some("gemini-2.5-pro"), PROVIDERS);
    let line = calls.last().unwrap();
    assert!(line.contains("--provider gemini"), "{line}");
    assert!(line.contains("--model gemini-2.5-pro"), "{line}");
}

#[test]
fn provider_refusals_are_not_enabled_or_not_installed() {
    assert!(provider_refusal(
        "se layout run tabs failed (3): provider 'gemini' is not enabled for this workspace (validation_failed)"
    ));
    assert!(provider_refusal(
        "se layout run tabs failed (3): provider 'codex' is not installed"
    ));
    // Other tools' words are not a provider refusal.
    assert!(!provider_refusal("git: command is not installed"));
    assert!(!provider_refusal(
        "hook 'x' is not enabled for this workspace"
    ));
    assert!(!provider_refusal("codex is not installed"));
    assert!(!provider_refusal(
        "se layout run tabs failed (1): no capacity"
    ));
    assert!(!provider_refusal("forbidden"));
}
