//! Which of a worktree's agents is the worker (docs/BEHAVIOR.md, A.2, step 2).

use serde_json::Value;

/// One agent of `se agents list`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SeAgent {
    pub state: String,
    pub stable_target_id: Option<String>,
    pub provider_key: Option<String>,
    /// The tab label, e.g. `T-12 Add the thing`.
    pub label: Option<String>,
}

/// The agents of a `se agents list --output json` answer.
pub fn parse_agents(data: &Value) -> Vec<SeAgent> {
    data.pointer("/response/agents")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .map(|a| {
                    let text = |k: &str| {
                        a.get(k)
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .map(String::from)
                    };
                    SeAgent {
                        state: text("state").unwrap_or_default(),
                        stable_target_id: text("stable_target_id"),
                        provider_key: text("provider_key"),
                        label: text("label"),
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The first word of a label: the card id the dispatcher puts first (`T-12 Add the thing`).
fn card_word(label: &str) -> Option<&str> {
    label.split_whitespace().next()
}

/// The worker among a worktree's agents:
/// 1. the one whose id is `target`;
/// 2. else the agent of the worker's `provider` (its `se` provider key) whose label starts
///    with the same card id as `label` (the worker's label): a worktree can also hold other
///    tabs, such as an idle Claude Code tab;
/// 3. else, with no target, the first agent of that provider; with a target that matches
///    nothing (super.engineering ids expire when the app restarts) the sole agent of that
///    provider, never a guess among several.
pub fn pick_agent(
    agents: &[SeAgent],
    target: Option<&str>,
    label: Option<&str>,
    provider: &str,
) -> Option<SeAgent> {
    let same_provider: Vec<&SeAgent> = agents
        .iter()
        .filter(|a| a.provider_key.as_deref() == Some(provider))
        .collect();
    let target = target.filter(|t| !t.is_empty());
    if let Some(t) = target
        && let Some(a) = agents
            .iter()
            .find(|a| a.stable_target_id.as_deref() == Some(t))
    {
        return Some(a.clone());
    }
    if let Some(word) = label.and_then(card_word) {
        let named: Vec<&&SeAgent> = same_provider
            .iter()
            .filter(|a| a.label.as_deref().and_then(card_word) == Some(word))
            .collect();
        if named.len() == 1 {
            return Some((*named[0]).clone());
        }
    }
    match target {
        None => same_provider.first().map(|a| (*a).clone()),
        Some(_) => (same_provider.len() == 1).then(|| same_provider[0].clone()),
    }
}

/// Whether an agent's `state` says it still runs: `working`, `idle`, `review`, or waiting
/// for an approval or a permission (the states [`pick_agent`]'s callers map, A.2). An
/// exited, stopped or unknown agent does not.
fn is_live(agent: &SeAgent) -> bool {
    let low = agent.state.to_lowercase();
    matches!(low.as_str(), "working" | "idle" | "review")
        || low.contains("approv")
        || low.contains("permission")
}

/// The worker a launch that timed out may have started: the one live agent of `provider` whose
/// label starts with the same card id as `label`. Never an exited agent of an earlier
/// attempt, a tab without that label, or a guess among several.
pub fn pick_launched(agents: &[SeAgent], label: &str, provider: &str) -> Option<SeAgent> {
    let word = card_word(label)?;
    let mut found = agents.iter().filter(|a| {
        a.provider_key.as_deref() == Some(provider)
            && a.label.as_deref().and_then(card_word) == Some(word)
            && is_live(a)
    });
    match (found.next(), found.next()) {
        (Some(one), None) => Some(one.clone()),
        _ => None,
    }
}

#[cfg(test)]
#[path = "se_agent_tests.rs"]
mod tests;
