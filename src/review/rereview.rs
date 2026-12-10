//! Which review a round runs (docs/BEHAVIOR.md, A.2.3 step 5, T-529): a full review of the
//! PR, or, right after a code fix round for review findings, a re-review of only the change
//! that fix made. A merge round in between (conflicts with the base branch) brings back the
//! full review: the merge result was never reviewed.

use super::core;
use super::flow::Run;

/// What a re-review checks: the blocking findings a review asked to fix, and the sha it
/// reviewed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rereview {
    pub sha: String,
    /// The finding lines, as the fix brief lists them.
    pub findings: String,
    pub count: usize,
}

fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

impl Run<'_> {
    /// The prompt of review round `self.reviews`, logged with its kind: the re-review of
    /// `rereview` up to `head`, or a full review when there is none.
    pub(super) fn review_prompt(
        &self,
        number: i64,
        rereview: Option<&Rereview>,
        head: &str,
    ) -> String {
        let n = self.reviews;
        match rereview {
            Some(r) => {
                let s = if r.count == 1 { "" } else { "s" };
                self.log(&format!(
                    "review round {n}: re-review of the fix, {}..{}, {} finding{s} to confirm",
                    short(&r.sha),
                    short(head),
                    r.count
                ));
                core::rereview_prompt(&self.url, number, &r.sha, head, &r.findings)
            }
            None => {
                self.log(&format!("review round {n}: full review of PR #{number}"));
                core::review_prompt(&self.url, number)
            }
        }
    }
}

#[cfg(test)]
#[path = "rereview_tests.rs"]
mod tests;
