//! The merge step of the review runner (docs/BEHAVIOR.md, A.2.3 `_merge` and A.2.6), and the
//! way back to the conflict step when the base moved between the review and the merge.

use super::Mode;
use super::flow::{Flow, NETWORK_BLOCK, POLL_SEC, Run, STALE_POLLS, Stop};
use crate::domain::glob::sensitive;
use crate::ext::gh_net::is_network_error;
use crate::ext::gh_pr::{MergeOutcome, Pr};

/// `gh pr merge` refused because the base moved and the PR no longer merges cleanly.
fn conflict_refusal(text: &str) -> bool {
    text.to_lowercase()
        .contains("merge commit cannot be cleanly created")
}

impl Run<'_> {
    /// The PR head moved under the review: refresh and go round again once, then give up.
    pub(super) fn head_moved(&mut self, why: &str) -> Flow<()> {
        self.head_moves += 1;
        if self.head_moves > 1 {
            return Err(Stop::Block(format!("review: {why}, not merging")));
        }
        self.refresh()
    }

    /// Mergeability of a PR whose head differs from ours is stale: poll, bounded. The
    /// refreshed PR once its head matches ours; `None` after re-syncing our checkout to a
    /// head that moved under us.
    pub(super) fn settle_pr(&self) -> Flow<Option<Pr>> {
        let sha = self.head_sha()?;
        for _ in 0..STALE_POLLS {
            self.t.clock.sleep(POLL_SEC);
            let pr = self.fresh_pr()?;
            if pr.head_ref_oid == sha {
                return Ok(Some(pr));
            }
        }
        self.refresh()?;
        Ok(None)
    }

    /// The PR conflicts with its base since the review (another PR merged first): keep the
    /// diff that was reviewed and go back through the conflict step. `false`: loop again.
    fn conflict_detour(&mut self, pr: &Pr) -> bool {
        let base = &pr.base_ref_name;
        // Unreadable: always review again.
        self.reviewed_diff = self.t.git.pr_diff(self.wt(), base).ok();
        self.merge_conflict = true;
        self.say(&format!(
            "review: PR #{} conflicts with {base} since the review (another PR merged first); \
merging {base} again",
            pr.number
        ));
        false
    }

    /// After a conflict detour, `true` when the PR's own changes are still the ones reviewed
    /// clean: merging the base changed nothing to review.
    pub(super) fn unchanged_since_review(&mut self, base: &str) -> bool {
        let Some(before) = self.reviewed_diff.take() else {
            return false;
        };
        if self.t.git.pr_diff(self.wt(), base).ok() != Some(before) {
            return false;
        }
        self.say(&format!(
            "review: merging {base} left the PR's changes as reviewed, not reviewing again"
        ));
        true
    }

    /// Why an auto-merge needs a human, or `None` when the gate lets it through.
    fn gate(pr: &Pr) -> Option<String> {
        let hits = sensitive(&pr.files);
        let extra = pr.changed_files - pr.files.len() as i64;
        if hits.is_empty() && extra <= 0 {
            return None;
        }
        let mut what = if hits.is_empty() {
            format!("{}+ files", pr.files.len())
        } else {
            hits.join(", ")
        };
        if !hits.is_empty() && extra > 0 {
            what.push_str(&format!(" and {extra} more files not listed"));
        } else if extra > 0 {
            what = format!(
                "more files than GitHub lists ({} changed)",
                pr.changed_files
            );
        }
        Some(what)
    }

    /// `true` when the run is finished, `false` to go round the loop again.
    pub(super) fn merge(&mut self, reviewed: &str) -> Flow<bool> {
        self.check_deadline()?;
        let pr = self.fresh_pr()?;
        if pr.head_ref_oid != reviewed {
            self.head_moved("PR head kept moving while merging")?;
            return Ok(false);
        }
        if pr.mergeable == "CONFLICTING" {
            return Ok(self.conflict_detour(&pr));
        }
        let checks = self.t.gh.checks(&self.url)?;
        let state = crate::domain::ci::ci_state_buckets(&checks);
        // No checks ever seen in this run: a repo without CI. The auto review of such a
        // PR only starts once it has reported none for a while (T-518).
        let none_ok = !self.had_checks;
        if state != "success" && !(state == "none" && none_ok) {
            self.head_moved(&format!("CI is no longer green ({state}) after the review"))?;
            return Ok(false);
        }
        if self.mode == Mode::Auto {
            if let Some(what) = Self::gate(&pr) {
                self.say(&format!(
                    "🛡 reviewed and green, but it touches {what}: needs your merge (click Review & merge)"
                ));
                return Ok(true);
            }
            if !self.auto_enabled()? {
                self.say("review: auto-merge was turned off, not merging");
                return Ok(true);
            }
        }
        let card = self.t.board.task(&self.task_id)?;
        let left = card.get("status").and_then(|s| s.as_str()) != Some("testing")
            || !card["archived_at"].is_null();
        if left {
            self.say("review: card left Testing, not merging");
            return Ok(true);
        }
        match self.t.gh.merge(&self.url, &self.method, reviewed)? {
            MergeOutcome::HeadMoved(_) => {
                self.head_moved("PR head kept moving while merging")?;
                Ok(false)
            }
            MergeOutcome::Refused(text) if conflict_refusal(&text) => Ok(self.conflict_detour(&pr)),
            // The merge may have gone through: the retry (A.2.8) reads the PR again.
            MergeOutcome::Refused(text) if is_network_error(&text) => {
                let short: String = text.chars().take(300).collect();
                Err(Stop::Block(format!(
                    "{NETWORK_BLOCK}: gh pr merge failed: {short}"
                )))
            }
            MergeOutcome::Refused(text) => {
                let short = crate::ext::plain::head(&text, 400);
                Err(Stop::Block(format!("review: merge refused: {short}")))
            }
            MergeOutcome::Merged => {
                let short: String = reviewed.chars().take(7).collect();
                self.move_done(&format!("✅ merged #{} at {short}", pr.number));
                self.file_open_findings(pr.number);
                Ok(true)
            }
        }
    }
}

#[cfg(test)]
#[path = "merge_tests.rs"]
mod tests;
