//! Review only and Fix now (docs/BEHAVIOR.md, A.2.10): a run a person asked for that does
//! one thing and stops. Review only runs one review and posts its findings; Fix runs one
//! fix round on the person's brief and pushes it. Neither waits for CI, merges or moves the
//! card: a reason that would block a Review & merge run is only commented.

use super::Mode;
use super::core::{self, Verdict};
use super::fix::Budget;
use super::flow::{Flow, Run, Stop};

impl Run<'_> {
    /// The brief of a `fix` run.
    pub fn with_brief(mut self, brief: Option<String>) -> Self {
        self.brief = brief;
        self
    }

    /// What runs after `start()`: the full loop, or the one step of an on-demand mode.
    pub(super) fn body(&mut self) -> Flow<()> {
        match self.mode {
            Mode::ReviewOnly => self.review_once(),
            Mode::Fix => {
                let brief = self.brief.clone().unwrap_or_default();
                self.fix_round(Budget::Code, &brief, &brief)
            }
            Mode::Button | Mode::Auto => self.loop_(),
        }
    }

    /// A Fix run with no brief has nothing to do.
    pub(super) fn needs_brief(&self) -> Flow<()> {
        let empty = self.brief.as_deref().is_none_or(|b| b.trim().is_empty());
        if self.mode == Mode::Fix && empty {
            self.say("review: no fix brief, nothing to do");
            return Err(Stop::Exit(0));
        }
        Ok(())
    }

    fn review_once(&mut self) -> Flow<()> {
        let pr = self.fresh_pr()?;
        self.reviews += 1;
        let prompt = self.review_prompt(pr.number, None, "");
        let out = Self::claude_result(self.t.claude.review(
            self.wt(),
            &prompt,
            &self.run_dir,
            self.reviews,
        ))?;
        self.record_usage("review", self.reviews, &out);
        self.usage_limit_check(&out)?;
        match core::parse_verdict(&out.value) {
            Verdict::Findings(f) => {
                self.say(&core::findings_comment(self.reviews, &f));
                Ok(())
            }
            Verdict::Unreadable(why) => Err(Stop::Block(format!(
                "review: could not read the review verdict: {why}"
            ))),
        }
    }
}

#[cfg(test)]
#[path = "ondemand_tests.rs"]
mod tests;
