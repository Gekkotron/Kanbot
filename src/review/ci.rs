//! Waiting for CI in the review runner (docs/BEHAVIOR.md, A.2.3, `_wait_ci`).

use serde_json::Value;

use super::flow::{CI_DEADLINE_SEC, EXIT_RETRY_LATER, Flow, POLL_SEC, RERUN_GRACE_SEC, Run, Stop};
use crate::domain::ci::ci_state_buckets;

const FAILURE_TEXT_CHARS: usize = 3000;

impl Run<'_> {
    /// Poll until CI is `success`, `none` or a `failure` that survived one rerun. A head
    /// that moved is fetched and the wait goes on. Pending past 30 minutes ends the run
    /// with exit 75.
    pub(super) fn wait_ci(&mut self) -> Flow<(&'static str, Vec<Value>)> {
        let deadline = self.t.clock.now() + CI_DEADLINE_SEC;
        let mut grace_until: Option<f64> = None;
        loop {
            self.check_deadline()?;
            let pr = self.fresh_pr()?;
            let sha = self.head_sha()?;
            let (mut state, checks) = if pr.head_ref_oid != sha {
                self.refresh()?;
                ("pending", Vec::new())
            } else {
                let checks = self.t.gh.checks(&self.url)?;
                (ci_state_buckets(&checks), checks)
            };
            if pr.head_ref_oid == sha {
                if !checks.is_empty() {
                    self.had_checks = true;
                } else if self.had_checks {
                    // Checks not registered yet after a push.
                    state = "pending";
                }
            }
            if state == "failure" {
                if self.reran.insert(sha) {
                    self.t.gh.rerun_failed(&self.url)?;
                    grace_until = Some(self.t.clock.now() + RERUN_GRACE_SEC);
                    self.t.clock.sleep(POLL_SEC);
                    continue;
                }
                if grace_until.is_some_and(|g| self.t.clock.now() < g) {
                    self.t.clock.sleep(POLL_SEC);
                    continue;
                }
                return Ok(("failure", checks));
            }
            if state == "success" || state == "none" {
                return Ok((state, checks));
            }
            if self.t.clock.now() >= deadline {
                self.say("review: CI still pending after 30 min, click Review & merge to retry");
                return Err(Stop::Exit(EXIT_RETRY_LATER));
            }
            self.t.clock.sleep(POLL_SEC);
        }
    }

    /// The brief of a CI fix round: the failing checks and the end of their logs.
    pub(super) fn ci_failure_text(&self, checks: &[Value]) -> String {
        let names: Vec<&str> = checks
            .iter()
            .filter(|c| {
                matches!(
                    c.get("bucket").and_then(Value::as_str),
                    Some("fail" | "cancel")
                )
            })
            .map(|c| c.get("name").and_then(Value::as_str).unwrap_or("?"))
            .collect();
        let logs = self.t.gh.failed_logs(&self.url).unwrap_or_else(|e| {
            self.log(&format!("could not fetch failed logs: {e}"));
            String::new()
        });
        format!("Failing checks: {}\n{logs}", names.join(", "))
            .chars()
            .take(FAILURE_TEXT_CHARS)
            .collect()
    }
}
