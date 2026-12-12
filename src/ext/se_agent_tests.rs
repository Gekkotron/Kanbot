use super::*;
use serde_json::json;

fn agent(state: &str, id: &str, provider: &str, label: Option<&str>) -> SeAgent {
    SeAgent {
        state: state.into(),
        stable_target_id: Some(id.into()),
        provider_key: Some(provider.into()),
        label: label.map(String::from),
    }
}

fn id(a: Option<SeAgent>) -> Option<String> {
    a.and_then(|a| a.stable_target_id)
}

#[test]
fn the_target_wins() {
    let both = [
        agent("idle", "t:a", "claude", None),
        agent("working", "t:b", "claude", Some("T-1 Thing")),
    ];
    assert_eq!(
        id(pick_agent(&both, Some("t:a"), Some("T-1 Thing"), "claude")).as_deref(),
        Some("t:a")
    );
}

#[test]
fn without_a_target_the_worker_is_found_by_its_label_not_a_leftover_tab() {
    // A leftover idle Claude Code tab listed first, then the worker the dispatcher started.
    let agents = [
        agent("idle", "t:leftover", "claude", None),
        agent(
            "working",
            "t:worker",
            "claude",
            Some("T-390 Reduce the quality of co"),
        ),
    ];
    let picked = pick_agent(
        &agents,
        None,
        Some("T-390 Reduce the quality of cover"),
        "claude",
    )
    .unwrap();
    assert_eq!(picked.stable_target_id.as_deref(), Some("t:worker"));
    assert_eq!(picked.state, "working");
}

#[test]
fn a_stale_target_is_recovered_by_label_among_several_agents() {
    let agents = [
        agent("idle", "t:other", "claude", Some("T-2 Other")),
        agent("idle", "t:new", "claude", Some("T-1 Thing")),
    ];
    assert_eq!(
        id(pick_agent(
            &agents,
            Some("t:old"),
            Some("T-1 Thing"),
            "claude"
        ))
        .as_deref(),
        Some("t:new")
    );
}

#[test]
fn without_a_label_match_the_old_rules_apply() {
    let both = [
        agent("idle", "t:a", "claude", None),
        agent("idle", "t:b", "claude", None),
    ];
    assert_eq!(
        id(pick_agent(&both, None, Some("T-9 X"), "claude")).as_deref(),
        Some("t:a")
    );
    assert_eq!(
        pick_agent(&both, Some("t:old"), None, "claude"),
        None,
        "two candidates: no guess"
    );
    let one = [
        agent("idle", "t:new", "claude", None),
        agent("idle", "t:x", "shell", None),
    ];
    assert_eq!(
        id(pick_agent(&one, Some("t:old"), None, "claude")).as_deref(),
        Some("t:new"),
        "restart: the sole claude agent is re-found"
    );
    assert_eq!(
        pick_agent(&[agent("idle", "t:x", "shell", None)], None, None, "claude"),
        None
    );
}

#[test]
fn two_agents_with_the_same_card_label_are_not_guessed_by_label() {
    let agents = [
        agent("idle", "t:a", "claude", Some("T-1 A")),
        agent("working", "t:b", "claude", Some("T-1 B")),
    ];
    assert_eq!(
        pick_agent(&agents, Some("t:old"), Some("T-1 A"), "claude"),
        None
    );
}

#[test]
fn parse_reads_state_id_provider_and_label() {
    let data = json!({"kind": "agents", "response": {"agents": [
        {"stable_target_id": "terminal:1", "label": "T-1 Thing", "provider_key": "claude",
         "state": "working"},
        {"stable_target_id": "terminal:2", "label": "", "provider_key": "claude", "state": "idle"}
    ]}});
    let agents = parse_agents(&data);
    assert_eq!(agents.len(), 2);
    assert_eq!(agents[0].label.as_deref(), Some("T-1 Thing"));
    assert_eq!(agents[1].label, None, "an empty label is no label");
    assert_eq!(agents[1].state, "idle");
}

#[test]
fn a_launched_worker_is_a_live_claude_agent_of_the_card() {
    for state in ["working", "idle", "review", "waiting_approval"] {
        let agents = [
            agent("idle", "t:tab", "claude", None),
            agent(state, "t:w", "claude", Some("T-1 Thing")),
        ];
        assert_eq!(
            id(pick_launched(&agents, "T-1 Thing", "claude")).as_deref(),
            Some("t:w"),
            "{state}"
        );
    }
}

#[test]
fn an_exited_agent_an_unlabeled_tab_or_another_card_is_never_launched_worker() {
    let agents = [
        agent("exited", "t:old", "claude", Some("T-1 Thing")),
        agent("idle", "t:tab", "claude", None),
        agent("working", "t:other", "claude", Some("T-2 Other")),
        agent("working", "t:codex", "codex", Some("T-1 Thing")),
        agent("", "t:blank", "claude", Some("T-1 Thing")),
    ];
    assert_eq!(pick_launched(&agents, "T-1 Thing", "claude"), None);
    assert_eq!(pick_launched(&[], "T-1 Thing", "claude"), None);
}

#[test]
fn two_live_agents_of_the_card_are_no_guess() {
    let agents = [
        agent("working", "t:a", "claude", Some("T-1 Thing")),
        agent("idle", "t:b", "claude", Some("T-1 Thing")),
    ];
    assert_eq!(pick_launched(&agents, "T-1 Thing", "claude"), None);
}

#[test]
fn pick_agent_filters_on_provider() {
    let agents = [
        agent("idle", "t:c", "claude", Some("T-1 a")),
        agent("idle", "t:x", "codex", Some("T-1 a")),
    ];
    let pick = |p| id(pick_agent(&agents, None, Some("T-1 a"), p));
    assert_eq!(pick("codex").as_deref(), Some("t:x"));
    assert_eq!(pick("claude").as_deref(), Some("t:c"));
    assert_eq!(
        id(pick_agent(&agents, None, None, "codex")).as_deref(),
        Some("t:x")
    );
}

#[test]
fn pick_launched_filters_on_provider() {
    let agents = [
        agent("working", "t:c", "claude", Some("T-1 a")),
        agent("working", "t:x", "codex", Some("T-1 a")),
    ];
    assert_eq!(
        id(pick_launched(&agents, "T-1 a", "codex")).as_deref(),
        Some("t:x")
    );
    assert_eq!(
        id(pick_launched(&agents, "T-1 a", "claude")).as_deref(),
        Some("t:c")
    );
}
