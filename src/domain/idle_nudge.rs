//! A worker that goes idle while its card is still in Analyst or In Progress
//! (docs/BEHAVIOR.md, A.1.4, "Idle nudge"). Pure: the texts and the rule, the sync does the rest.

/// How long a worker must have been idle before it is nudged.
pub const IDLE_NUDGE_SECS: i64 = 15 * 60;

/// The card statuses a worker is expected to leave when it finishes.
pub fn is_active_status(status: &str) -> bool {
    matches!(status, "analyst" | "in_progress")
}

/// A card status as a label.
fn label(status: &str) -> &str {
    match status {
        "in_progress" => "In progress",
        "analyst" => "Analyst",
        other => other,
    }
}

/// The text sent to the idle worker. `ci_passed`: the card has a PR link and its CI is green.
pub fn nudge_prompt(status: &str, ci_passed: bool) -> String {
    let status = label(status);
    let pr = if ci_passed {
        " Its PR is linked and its CI passed, so it looks finished: move the card to Testing."
    } else {
        ""
    };
    format!(
        "Your card is still in {status} on the board, but you have been idle for a while.{pr} \
Move it with the `kanban_move` MCP tool, or say what blocks it. If you used the HTTP API, \
check the response and read the card again: a move that failed (an HTTP 400, say) leaves it \
where it was."
    )
}

/// The card comment left once the nudge was sent.
pub fn nudge_comment(status: &str, ci_passed: bool) -> String {
    let status = label(status);
    let pr = if ci_passed {
        " Its PR is linked and CI passed."
    } else {
        ""
    };
    format!(
        "⏰ The worker has been idle for {} min and the card is still in {status}.{pr} \
Nudged it to move the card or say what blocks it.",
        IDLE_NUDGE_SECS / 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_analyst_and_in_progress_are_active() {
        assert!(is_active_status("analyst"));
        assert!(is_active_status("in_progress"));
        assert!(!is_active_status("testing"));
        assert!(!is_active_status("blocked"));
    }

    #[test]
    fn the_prompt_names_the_status_and_the_move_tool() {
        let p = nudge_prompt("analyst", false);
        assert!(p.contains("still in Analyst"));
        assert!(p.contains("kanban_move"));
        assert!(!p.contains("CI passed"));
    }

    #[test]
    fn the_prompt_says_so_when_the_pr_is_green() {
        let p = nudge_prompt("in_progress", true);
        assert!(p.contains("still in In progress"));
        assert!(p.contains("CI passed"));
        assert!(p.contains("Testing"));
    }

    #[test]
    fn the_comment_names_the_wait_and_the_status() {
        let c = nudge_comment("in_progress", true);
        assert!(c.contains("15 min"));
        assert!(c.contains("In progress"));
        assert!(c.contains("CI passed"));
    }
}
