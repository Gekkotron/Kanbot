use super::*;

#[test]
fn the_default_table_maps_small_to_haiku_and_large_to_opus() {
    let m = WorkerModels::from_env(None, None);
    assert_eq!(m.for_size("S"), Some("haiku"));
    assert_eq!(m.for_size("M"), Some("sonnet"));
    assert_eq!(m.for_size("L"), Some("opus"));
    assert_eq!(m.for_size("XL"), Some("opus"));
}

#[test]
fn sizes_are_read_trimmed_and_case_insensitive() {
    let m = WorkerModels::from_env(None, None);
    assert_eq!(m.for_size(" s "), Some("haiku"));
    assert_eq!(m.for_size("xl"), Some("opus"));
}

#[test]
fn an_unsized_card_gets_the_provider_default_unless_one_is_set() {
    assert_eq!(WorkerModels::from_env(None, None).for_size(""), None);
    assert_eq!(WorkerModels::from_env(None, None).for_size("  "), None);
    let m = WorkerModels::from_env(None, Some(" sonnet "));
    assert_eq!(m.for_size(""), Some("sonnet"));
    assert_eq!(WorkerModels::from_env(None, Some("  ")).for_size(""), None);
}

#[test]
fn an_unknown_size_gets_the_provider_default() {
    assert_eq!(WorkerModels::from_env(None, None).for_size("XXL"), None);
}

#[test]
fn the_table_overrides_only_the_sizes_it_names() {
    let m = WorkerModels::from_env(Some("S=sonnet, xl = claude-opus-5-5"), None);
    assert_eq!(m.for_size("S"), Some("sonnet"));
    assert_eq!(m.for_size("M"), Some("sonnet"));
    assert_eq!(m.for_size("L"), Some("opus"));
    assert_eq!(m.for_size("XL"), Some("claude-opus-5-5"));
}

#[test]
fn an_empty_model_leaves_that_size_to_the_provider() {
    let m = WorkerModels::from_env(Some("S=,M=sonnet"), None);
    assert_eq!(m.for_size("S"), None);
    assert_eq!(m.for_size("M"), Some("sonnet"));
}

#[test]
fn off_leaves_every_size_to_the_provider() {
    for raw in ["off", " OFF "] {
        let m = WorkerModels::from_env(Some(raw), Some("opus"));
        for size in ["S", "M", "L", "XL"] {
            assert_eq!(m.for_size(size), None, "{raw} {size}");
        }
        assert_eq!(m.for_size(""), Some("opus"));
    }
}

#[test]
fn junk_entries_are_ignored_and_reported() {
    let (table, bad) = parse_table("S=sonnet,XXL=opus,nonsense,M=bad model,L=-x,,");
    assert_eq!(table, [("S".to_string(), Some("sonnet".to_string()))]);
    assert_eq!(bad, ["XXL=opus", "nonsense", "M=bad model", "L=-x"]);
    let m = WorkerModels::from_env(Some("M=bad model"), None);
    assert_eq!(m.for_size("M"), Some("sonnet"));
}

#[test]
fn a_junk_unsized_model_is_ignored() {
    assert_eq!(WorkerModels::from_env(None, Some("-rf")).for_size(""), None);
}

#[test]
fn none_leaves_everything_to_the_provider() {
    let m = WorkerModels::none();
    for size in ["", "S", "M", "L", "XL"] {
        assert_eq!(m.for_size(size), None);
    }
}

#[test]
fn model_rules() {
    use crate::domain::provider::Provider::{Claude, Codex, Gemini};
    assert_eq!(
        worker_model(Claude, None, Some("haiku")).as_deref(),
        Some("haiku")
    );
    assert_eq!(
        worker_model(Claude, Some("opus"), Some("haiku")).as_deref(),
        Some("opus")
    );
    assert_eq!(worker_model(Claude, None, None), None);
    assert_eq!(worker_model(Codex, None, Some("haiku")), None);
    assert_eq!(
        worker_model(Codex, Some("gpt-6.2-sol"), Some("haiku")).as_deref(),
        Some("gpt-6.2-sol")
    );
    assert_eq!(
        worker_model(Gemini, Some("gemini-2.5-flash"), None).as_deref(),
        Some("gemini-2.5-flash")
    );
}
