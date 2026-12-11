//! The findings still open when the runner merges a PR, filed as one follow-up card
//! (T-561; docs/BEHAVIOR.md, A.2.3). Nits never block a merge, so without this they would
//! stay in a comment on a Done card.

use super::core::Finding;
use super::flow::Run;
use crate::domain::followup::{FollowUp, OpenFinding};

impl Run<'_> {
    /// Keep the open findings of a review round: a full review replaces them, a re-review
    /// (which reads only the fix) adds its own. Blocking ones go to a fix round instead.
    pub(super) fn keep_open_findings(&mut self, full: bool, findings: &[Finding]) {
        if full {
            self.open_findings.clear();
        }
        self.open_findings.extend(
            findings
                .iter()
                .filter(|f| f.severity != "important")
                .cloned(),
        );
    }

    /// After a merge: file the open findings as a follow-up card, at most one per PR. A
    /// failure is a comment; the merge stands. The count is that of the findings the board
    /// files (`FollowUp::filed`: a blank summary is left out); none of them, nothing to file.
    pub(super) fn file_open_findings(&self, number: i64) {
        let req = FollowUp {
            pr_url: self.url.clone(),
            findings: self
                .open_findings
                .iter()
                .map(|f| OpenFinding {
                    severity: f.severity.clone(),
                    file: f.file.clone(),
                    line: f.line,
                    summary: f.summary.clone(),
                })
                .collect(),
        };
        let n = req.filed().findings.len();
        if n == 0 {
            return;
        }
        match self.t.board.followup(&self.task_id, &req) {
            Ok((card, true)) => {
                let what = if n == 1 { "finding" } else { "findings" };
                self.log(&format!("open findings of PR #{number} filed as {card}"));
                self.say(&format!(
                    "📝 {n} open {what} of PR #{number} filed as {card}"
                ));
            }
            Ok((card, false)) => {
                self.log(&format!(
                    "open findings of PR #{number} already filed as {card}"
                ));
            }
            Err(e) => {
                self.log(&format!("could not file the open findings: {e}"));
                self.say(&format!(
                    "review: could not file the open findings of PR #{number} as a \
follow-up card: {e}"
                ));
            }
        }
    }
}

#[cfg(test)]
#[path = "followup_tests.rs"]
mod tests;
