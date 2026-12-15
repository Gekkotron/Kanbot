//! The review step of the runner with any reviewer (docs/BEHAVIOR.md, A.2.11): Claude keeps
//! its behaviour; another reviewer that hits a limit or gets a diff that is too large either
//! stops with a pointer to the Review & merge menu or, with the `fixer` fallback, hands the
//! review to the fixer once.

use super::core;
use super::flow::{EXIT_RETRY_LATER, Flow, NETWORK_BLOCK, Run, Stop};
use crate::domain::provider::{Fallback, Provider};
use crate::ext::agent::{Agent, AgentError, AgentOut, Rescope, ReviewReq};
use crate::ext::plain::head;

const LIMIT_KEPT: usize = 200;

/// The stop for an agent error that is not a limit or a too large diff of a non-Claude
/// agent; Claude's texts are the ones the runner always had.
fn stop_for(p: Provider, e: AgentError) -> Stop {
    let id = p.as_str();
    match e {
        AgentError::Unavailable => Stop::Block(format!("review: {id} CLI not found")),
        AgentError::Timeout => Stop::Block(format!("review: {id} timed out")),
        AgentError::Spawn(e) => Stop::Crash(format!("{id} could not start: {e}")),
        AgentError::Limited(t) | AgentError::TooLarge(t) => Stop::Block(t),
        AgentError::Rejected(t) if p == Provider::Claude => Stop::Block(t),
        AgentError::Rejected(t) => {
            Stop::Block(format!("review: {} rejected the request: {t}", p.name()))
        }
        // Whatever the wording, a network failure is the transient block (A.2.8).
        AgentError::Network(t) => Stop::Block(format!("{NETWORK_BLOCK}: {t}")),
    }
}

impl Run<'_> {
    /// An exit 75 when the agent's failure says a usage or rate limit was hit.
    pub(super) fn usage_limit_check(&self, out: &AgentOut, p: Provider) -> Flow<()> {
        if out.failed() && core::is_usage_limit(&format!("{} {}", out.result(), out.stderr)) {
            if p == Provider::Claude {
                self.say("review: Claude usage limit reached, click Review & merge to retry");
            } else {
                self.say(&format!(
                    "review: {} usage limit reached, click Review & merge to retry",
                    p.name()
                ));
            }
            return Err(Stop::Exit(EXIT_RETRY_LATER));
        }
        Ok(())
    }

    /// The answer of a fix call, or the stop; a non-Claude fixer's limit is a retry later.
    pub(super) fn fix_result(
        &self,
        p: Provider,
        r: Result<AgentOut, AgentError>,
    ) -> Flow<AgentOut> {
        match r {
            Err(AgentError::Limited(_)) if p != Provider::Claude => {
                self.say(&format!(
                    "review: {} usage limit reached, click Review & merge to retry",
                    p.name()
                ));
                Err(Stop::Exit(EXIT_RETRY_LATER))
            }
            Err(e) => Err(stop_for(p, e)),
            Ok(out) => Ok(out),
        }
    }

    /// One review by `agent`; the diff is fetched only for an agent that wants it: the PR's,
    /// or in a re-review only the fix's. `fallback`: the fixer stands in for the reviewer.
    fn call_review(
        &self,
        agent: &dyn Agent,
        number: i64,
        base: &str,
        prompt: &str,
        rereview: Option<Rescope>,
        fallback: bool,
    ) -> Flow<Result<AgentOut, AgentError>> {
        let diff = match (agent.wants_diff(), rereview) {
            (false, _) => String::new(),
            (true, None) => self.t.git.review_diff(self.wt(), base)?,
            (true, Some(r)) => self.t.git.fix_diff(self.wt(), r.old, r.new)?,
        };
        Ok(agent.review(&ReviewReq {
            wt: self.wt(),
            pr_url: &self.url,
            number,
            run_dir: &self.run_dir,
            n: self.reviews,
            diff: &diff,
            prompt,
            rereview,
            fallback,
        }))
    }

    /// `Ok(Ok(out))`: an answer to read. `Ok(Err(why))`: a non-Claude agent could not review
    /// (limit or diff too large). `Err`: the run stops.
    fn settle(
        &self,
        agent: &dyn Agent,
        r: Result<AgentOut, AgentError>,
    ) -> Flow<Result<AgentOut, String>> {
        let p = agent.provider();
        if let Ok(out) = &r {
            self.record_usage("review", self.reviews, out, agent);
        }
        if p == Provider::Claude {
            let out = r.map_err(|e| stop_for(p, e))?;
            self.usage_limit_check(&out, p)?;
            return Ok(Ok(out));
        }
        match r {
            Err(AgentError::Limited(why) | AgentError::TooLarge(why)) => Ok(Err(why)),
            Err(e) => Err(stop_for(p, e)),
            Ok(out) => {
                let text = format!("{} {}", out.result(), out.stderr);
                if out.failed() && core::is_usage_limit(&text) {
                    return Ok(Err(head(text.trim(), LIMIT_KEPT)));
                }
                Ok(Ok(out))
            }
        }
    }

    /// The review and its findings. An answer that is no verdict (not a failed run) is asked
    /// for once more, then blocks the card with what it was (T-675). The first answer is
    /// kept in `runner.log`: the retry writes the same raw files.
    pub(super) fn review_findings(
        &mut self,
        number: i64,
        base: &str,
        prompt: &str,
        rereview: Option<Rescope>,
    ) -> Flow<Vec<core::Finding>> {
        let mut retried = false;
        loop {
            let out = self.review_step(number, base, prompt, rereview)?;
            let why = match core::parse_verdict(&out.value) {
                core::Verdict::Findings(f) => return Ok(f),
                core::Verdict::Unreadable(why) => why,
            };
            if retried || out.failed() {
                return Err(Stop::Block(format!(
                    "review: could not read the review verdict: {why}"
                )));
            }
            self.log(&format!("review: verdict unreadable, asking again: {why}"));
            retried = true;
        }
    }

    fn cannot_review(p: Provider, why: &str) -> Stop {
        Stop::Block(format!(
            "review: {} could not review: {why}. Pick another reviewer in the Review & merge menu to review it now.",
            p.name()
        ))
    }

    /// The review of the PR with the configured reviewer; `base` is the PR's base branch,
    /// `prompt` the review round's prompt (full review or re-review), `rereview` what a
    /// re-review checks, for the reviewers that build their own prompt.
    pub(super) fn review_step(
        &mut self,
        number: i64,
        base: &str,
        prompt: &str,
        rereview: Option<Rescope>,
    ) -> Flow<AgentOut> {
        let reviewer = self.t.reviewer;
        let r = self.call_review(reviewer, number, base, prompt, rereview, false)?;
        let why = match self.settle(reviewer, r)? {
            Ok(out) => return Ok(out),
            Err(why) => why,
        };
        let fixer = self.t.fixer;
        let (rp, fp) = (reviewer.provider(), fixer.provider());
        if self.cfg.fallback != Fallback::Fixer || fp == rp {
            return Err(Self::cannot_review(rp, &why));
        }
        self.say(&format!(
            "review: {} could not review ({why}); reviewing with {} instead",
            rp.name(),
            fp.name()
        ));
        let r = self.call_review(fixer, number, base, prompt, rereview, true)?;
        match self.settle(fixer, r)? {
            Ok(out) => Ok(out),
            Err(why) => Err(Self::cannot_review(fp, &why)),
        }
    }
}

#[cfg(test)]
#[path = "reviewer_tests.rs"]
mod tests;
