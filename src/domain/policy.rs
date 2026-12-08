//! Guard rails for AI agents, whichever transport they use (docs/BEHAVIOR.md, B.3.3).

/// The statuses agents may not move or create cards into: `KANBAN_MCP_HUMAN_ONLY`
/// (`raw`), default `done`; a comma list, an empty string allows everything.
pub fn human_only(raw: Option<&str>) -> Vec<String> {
    raw.unwrap_or("done")
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

/// The refusal text when agents may not put cards into `status`, else `None`.
pub fn check_agent_may_use(status: &str, raw: Option<&str>) -> Option<String> {
    let mut reserved = human_only(raw);
    if !reserved.iter().any(|s| s == status) {
        return None;
    }
    reserved.sort();
    reserved.dedup();
    Some(format!(
        "'{status}' is reserved for a human (KANBAN_MCP_HUMAN_ONLY={}). Move the card to \
         'testing' with a comment describing what was done and how it was verified; the \
         human closes it after review.",
        reserved.join(",")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn done_is_reserved_by_default() {
        let msg = check_agent_may_use("done", None).unwrap();
        assert!(msg.starts_with("'done' is reserved for a human (KANBAN_MCP_HUMAN_ONLY=done). "));
        assert!(check_agent_may_use("testing", None).is_none());
    }

    #[test]
    fn list_is_sorted_in_the_message_and_empty_allows_all() {
        let msg = check_agent_may_use("uat", Some("uat, done")).unwrap();
        assert!(msg.contains("KANBAN_MCP_HUMAN_ONLY=done,uat)"), "{msg}");
        assert!(check_agent_may_use("done", Some("")).is_none());
    }
}
