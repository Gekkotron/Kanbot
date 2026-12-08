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
pub const MACHINE_ACTORS: [&str; 7] = [
    "automation",
    "claude",
    "codex",
    "plan-import",
    "maintenance",
    "inbox",
    "autopilot",
];

/// Whether `actor` is software. Moving a card out of Blocked resets the review's run
/// budget only when a person does it, and stats count people and machines apart.
pub fn is_machine_actor(actor: Option<&str>) -> bool {
    let a = actor.unwrap_or("").trim().to_lowercase();
    MACHINE_ACTORS.contains(&a.as_str())
        || a.starts_with("agent:")
        || a.starts_with("claude")
        || a.starts_with("codex")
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
    fn people_are_not_machines() {
        assert!(!is_machine_actor(Some("user")));
        assert!(!is_machine_actor(Some("alice")));
        assert!(!is_machine_actor(Some("")));
        assert!(!is_machine_actor(None));
    }

    #[test]
    fn history_actor_defaults_to_user() {
        assert_eq!(history_actor(None), "user");
        assert_eq!(history_actor(Some("")), "user");
        assert_eq!(history_actor(Some("claude")), "claude");
    }
}
