//! A Testing card of an Auto-merge project whose PR CI stays red (docs/BEHAVIOR.md, A.2.1).
//! The auto review waits for green and the CI fix round only runs inside a review, so such a
//! card would sit in Testing without a word. Once its PR head has read red for
//! [`RED_WAIT_SECS`], the GitHub sweep says why on the card, once per head
//! ([`super::waiting`] keeps the wait).

use serde_json::Value;

use crate::domain::ci::failing;

/// `rule_firings` key: when the sweep first saw the PR head (the anchor) red.
pub const RED_SEEN_KEY: &str = "builtin:review-ci-red";
/// `rule_firings` key: the PR heads (the anchor) the waiting comment was posted for.
pub const RED_SAID_KEY: &str = "builtin:review-ci-red-comment";
/// How long a head stays red before the card says so.
pub const RED_WAIT_SECS: i64 = 600;

/// The card comment for a PR whose CI stays red.
pub fn red_ci_comment(names: &[String]) -> String {
    format!(
        "review: waiting, CI is failing: {} (push a fix, or click Review & merge to let the \
review try one)",
        names.join(", ")
    )
}

/// The names of the failing checks, each once, in GitHub's order.
pub(super) fn failing_names(checks: &[Value]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for check in failing(checks) {
        let name = check.get("name").and_then(Value::as_str).unwrap_or("?");
        if !names.iter().any(|n| n == name) {
            names.push(name.to_string());
        }
    }
    names
}

#[cfg(test)]
#[path = "red_ci_tests.rs"]
mod tests;
