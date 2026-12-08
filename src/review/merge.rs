//! The merge step of the review runner (docs/BEHAVIOR.md, A.2.3 `_merge` and A.2.6).

use super::Mode;
use super::flow::{Flow, Run, Stop};
use crate::domain::glob::sensitive;
use crate::ext::gh_pr::{MergeOutcome, Pr};

impl Run<'_> {
    /// The PR head moved under the review: refresh and go round again once, then give up.
    pub(super) fn head_moved(&mut self, why: &str) -> Flow<()> {
        self.head_moves += 1;
        if self.head_moves > 1 {
            return Err(Stop::Block(format!("review: {why}, not merging")));
        }
        self.refresh()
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
        let checks = self.t.gh.checks(&self.url)?;
        let state = crate::domain::ci::ci_state_buckets(&checks);
        let none_ok = self.mode != Mode::Auto && !self.had_checks;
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
            MergeOutcome::Refused(text) => {
                let short: String = text.chars().take(400).collect();
                Err(Stop::Block(format!("review: merge refused: {short}")))
            }
            MergeOutcome::Merged => {
                let short: String = reviewed.chars().take(7).collect();
                self.move_done(&format!("✅ merged #{} at {short}", pr.number));
                Ok(true)
            }
        }
    }
}
