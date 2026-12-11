use super::*;
use serde_json::json;

fn catalog() -> Vec<String> {
    [
        "claude-opus-5-5",
        "claude-fable-5-2",
        "claude-sonnet-5-5",
        "claude-haiku-5-5",
        "claude-opus-5",
        "claude-sonnet-5",
        "claude-haiku-4-5",
        "claude-sonnet-4-6",
        "claude-opus-4-8",
        "claude-opus-4-6[1m]",
        "claude-opus-4-6",
    ]
    .map(String::from)
    .to_vec()
}

#[test]
fn a_catalog_id_is_used_as_is() {
    assert_eq!(
        resolve("claude-opus-4-8", &catalog()).as_deref(),
        Some("claude-opus-4-8")
    );
    assert_eq!(
        resolve("claude-opus-4-6[1m]", &catalog()).as_deref(),
        Some("claude-opus-4-6[1m]")
    );
}

#[test]
fn an_alias_is_the_newest_id_of_its_family() {
    assert_eq!(
        resolve("haiku", &catalog()).as_deref(),
        Some("claude-haiku-5-5")
    );
    assert_eq!(
        resolve("sonnet", &catalog()).as_deref(),
        Some("claude-sonnet-5-5")
    );
    assert_eq!(
        resolve(" Opus ", &catalog()).as_deref(),
        Some("claude-opus-5-5")
    );
}

#[test]
fn the_newest_is_read_from_the_version_not_the_catalog_order() {
    let reversed: Vec<String> = catalog().into_iter().rev().collect();
    assert_eq!(
        resolve("opus", &reversed).as_deref(),
        Some("claude-opus-5-5")
    );
    let tens = ["claude-opus-5-9", "claude-opus-5-10"].map(String::from);
    assert_eq!(resolve("opus", &tens).as_deref(), Some("claude-opus-5-10"));
}

#[test]
fn a_bracketed_variant_is_never_picked_for_an_alias() {
    let only_variant = ["claude-opus-4-6[1m]".to_string()];
    assert_eq!(resolve("opus", &only_variant), None);
}

#[test]
fn a_model_the_catalog_does_not_know_is_dropped() {
    assert_eq!(resolve("default", &catalog()), None);
    assert_eq!(resolve("opus[1m]", &catalog()), None);
    assert_eq!(resolve("claude-opus-9", &catalog()), None);
    assert_eq!(resolve("gpt-6-sol", &catalog()), None);
}

#[test]
fn without_a_catalog_the_model_is_passed_through() {
    assert_eq!(resolve("opus", &[]).as_deref(), Some("opus"));
}

#[test]
fn the_providers_answer_gives_the_claude_ids() {
    let answer = json!({"kind": "providers", "providers": [
        {"provider_key": "codex", "models": [{"id": "gpt-6-sol"}]},
        {"provider_key": "claude", "models": [
            {"id": "claude-opus-5-5", "label": "Opus 5.5"},
            {"id": ""},
            {"label": "no id"},
            {"id": "claude-haiku-5-5"}
        ]}
    ]});
    assert_eq!(
        provider_models(&answer, "claude"),
        ["claude-opus-5-5", "claude-haiku-5-5"]
    );
    assert!(provider_models(&answer, "gemini").is_empty());
    assert!(provider_models(&json!({"ok": true}), "claude").is_empty());
}
