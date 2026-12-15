//! Who did something: people versus software (docs/BEHAVIOR.md, B.1.4 and B.1.6).

/// Actor recorded when a caller gives none.
pub const DEFAULT_ACTOR: &str = "user";
/// The dispatcher's writes.
pub const AUTOPILOT_ACTOR: &str = "autopilot";
/// The sync pass's writes.
pub const SYNC_ACTOR: &str = "agent:kanban-sync";
/// The review runner's writes.
pub const REVIEW_ACTOR: &str = "agent:review";
/// `released_by` of a worker row the sync released.
pub const SYNC_RELEASER: &str = "kanban-sync";

/// Actors that are software, not a person.
pub const MACHINE_ACTORS: [&str; 8] = [
    "automation",
    "claude",
    "codex",
    "gemini",
    "plan-import",
    "maintenance",
    "inbox",
    "autopilot",
];

/// Whether `actor` is software. Stats count people and machines apart; see
/// [`resets_review_budget`] for who may reset the review's run budget.
pub fn is_machine_actor(actor: Option<&str>) -> bool {
    let a = actor.unwrap_or("").trim().to_lowercase();
    MACHINE_ACTORS.contains(&a.as_str())
        || a.starts_with("agent:")
        || a.starts_with("claude")
        || a.starts_with("codex")
        || a.starts_with("gemini")
}

/// An interactive agent session (the MCP default actor): it acts on a person's request.
pub const INTERACTIVE_ACTOR: &str = "claude";

/// Whether a move out of Blocked by `actor` gives the review a fresh run budget: a person's
/// move, or an interactive session's, which a person asked for. Workers (`claude:T-…`),
/// `agent:*` and the other machine actors never reset it, so no automatic loop can.
pub fn resets_review_budget(actor: Option<&str>) -> bool {
    let a = actor.unwrap_or("").trim();
    !is_machine_actor(actor) || a.eq_ignore_ascii_case(INTERACTIVE_ACTOR)
}

/// The actor written to history: the given one, or `"user"` when empty.
pub fn history_actor(actor: Option<&str>) -> &str {
    match actor {
        Some(a) if !a.is_empty() => a,
        _ => DEFAULT_ACTOR,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn machine_actors() {
        for a in MACHINE_ACTORS {
            assert!(is_machine_actor(Some(a)), "{a}");
        }
        assert!(is_machine_actor(Some(" Autopilot ")));
        assert!(is_machine_actor(Some("agent:review")));
        assert!(is_machine_actor(Some("claude:T-364")));
        assert!(is_machine_actor(Some("codex-1")));
    }

    #[test]
    fn gemini_is_a_machine_actor() {
        assert!(is_machine_actor(Some("gemini:T-1")));
        assert!(is_machine_actor(Some("gemini")));
        assert!(!resets_review_budget(Some("gemini:T-1")));
    }

    /// The board's Edit button keeps its own copy of this rule (static/js/comment-edit.js).
    #[test]
    fn the_front_end_knows_every_machine_actor() {
        let js = include_str!("../../static/js/comment-edit.js");
        for a in MACHINE_ACTORS {
            assert!(
                js.contains(&format!("\"{a}\"")),
                "{a} missing from MACHINES"
            );
        }
        for prefix in ["agent:", "claude", "codex", "gemini"] {
            assert!(
                js.contains(&format!("a.startsWith(\"{prefix}\")")),
                "{prefix} missing from isMachine"
            );
        }
    }

    #[test]
    fn people_are_not_machines() {
        assert!(!is_machine_actor(Some("user")));
        assert!(!is_machine_actor(Some("alice")));
        assert!(!is_machine_actor(Some("")));
        assert!(!is_machine_actor(None));
    }

    #[test]
    fn people_and_interactive_sessions_reset_the_review_budget() {
        for a in [
            Some("user"),
            Some("alice"),
            Some(""),
            None,
            Some("claude"),
            Some(" Claude "),
        ] {
            assert!(resets_review_budget(a), "{a:?}");
        }
    }

    #[test]
    fn workers_agents_and_automation_keep_the_review_budget() {
        for a in [
            "claude:T-215",
            "claude-1",
            "codex",
            "codex:T-3",
            "agent:review",
            "agent:mcp-http",
            "automation",
            "autopilot",
            "maintenance",
        ] {
            assert!(!resets_review_budget(Some(a)), "{a}");
        }
    }

    #[test]
    fn history_actor_defaults_to_user() {
        assert_eq!(history_actor(None), "user");
        assert_eq!(history_actor(Some("")), "user");
        assert_eq!(history_actor(Some("claude")), "claude");
    }
}
