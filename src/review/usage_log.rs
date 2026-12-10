//! The tokens of each claude call of a run (docs/BEHAVIOR.md, A.2.4): one `review.log` line
//! and one row on the board. A call whose answer carries no usage records nothing.

use super::flow::Run;
use crate::domain::review_usage::ReviewCall;
use crate::ext::claude::ClaudeOut;
use crate::ext::claude_usage;

impl Run<'_> {
    /// Record the call `kind` (review, fix or merge) number `round` from claude's answer.
    pub(super) fn record_usage(&self, kind: &str, round: u32, out: &ClaudeOut) {
        let Some(tokens) = claude_usage::parse(&out.value) else {
            return;
        };
        let call = ReviewCall::new(kind, round, tokens, self.t.claude.model());
        self.log(&call.log_line());
        self.t.board.review_usage(&self.task_id, &call);
    }
}

#[cfg(test)]
#[path = "usage_log_tests.rs"]
mod tests;
