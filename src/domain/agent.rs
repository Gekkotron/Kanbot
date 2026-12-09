//! Worker agent status constants (docs/BEHAVIOR.md, B.1.4).

pub const AGENT_STATES: [&str; 6] = ["working", "question", "approval", "idle", "gone", "unknown"];
pub const AGENT_CI: [&str; 4] = ["none", "pending", "success", "failure"];
/// Longest `detail` kept on an agent status.
pub const AGENT_DETAIL_MAX: usize = 2000;
/// Whether an agent status asks for a person: a question, a permission, or a worker that
/// stopped on an error (`idle` with a `detail`, which the sync sets only for an `API Error`).
pub fn needs_person(state: &str, detail: Option<&str>) -> bool {
    matches!(state, "question" | "approval")
        || (state == "idle" && detail.is_some_and(|d| !d.trim().is_empty()))
}

/// A question or approval older than this no longer counts in a project's `needs_me`.
pub const NEEDS_ME_STALE_SECONDS: i64 = 300;

#[cfg(test)]
mod tests {
    use super::needs_person;

    #[test]
    fn a_question_a_permission_or_a_stopped_worker_needs_a_person() {
        assert!(needs_person("question", None));
        assert!(needs_person("approval", None));
        assert!(needs_person("idle", Some("API Error: Overloaded")));
        assert!(!needs_person("idle", Some("  ")));
        assert!(!needs_person("idle", None));
        assert!(!needs_person("working", Some("x")));
        assert!(!needs_person("gone", None));
    }
}
