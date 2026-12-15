//! Which usage gates a review waits on (T-611, docs/BEHAVIOR.md, A.1.6): the gate of the
//! CLI that reviews and the gate of the CLI that fixes. Groq and Nvidia have no gate.

use rusqlite::Connection;

use super::REVIEW_KEY;
use super::queue::ReviewService;
use crate::domain::provider::Provider;
use crate::domain::settings::Settings;
use crate::store::{Result, settings, workers};

impl ReviewService {
    /// Whether a review run by `run_reviewer` (the run's own choice, else the review
    /// setting) waits on the usage now: a gate of its reviewer or fixer holds, or the
    /// reviewer's gate caps the agents (the fixer's when the reviewer has no CLI) and they
    /// already fill it. No read happens here.
    pub(super) fn usage_waits(
        &self,
        conn: &Connection,
        s: &Settings,
        run_reviewer: Option<Provider>,
    ) -> Result<bool> {
        let chosen = settings::review_settings(conn)?;
        let reviewer = run_reviewer.unwrap_or(chosen.reviewer);
        if [reviewer, chosen.fixer]
            .into_iter()
            .any(|p| p.is_agent() && self.usage.get(p).hold(s).is_some())
        {
            return Ok(true);
        }
        let Some(p) = [reviewer, chosen.fixer].into_iter().find(|p| p.is_agent()) else {
            return Ok(false);
        };
        let agents =
            workers::running_agents_on(conn, REVIEW_KEY, p, chosen.reviewer, chosen.fixer)?;
        Ok(self.usage.get(p).full(s, agents))
    }
}
