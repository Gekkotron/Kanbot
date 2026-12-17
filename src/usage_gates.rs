//! One usage gate per CLI (docs/BEHAVIOR.md, A.1.6): the dispatcher waits on the gate of the
//! worker agent, the review queue on the gates of the reviewer and the fixer. A gate whose
//! CLI nothing uses is not read.

use std::sync::Arc;

use chrono::DateTime;
use rusqlite::Connection;
use serde_json::{Value, json};

use crate::domain::provider::Provider;
use crate::domain::retry::{UsageReset, day_spent};
use crate::domain::review_settings::ReviewSettings;
use crate::domain::settings::Settings;
use crate::domain::worker_settings::WorkerSettings;
use crate::review::REVIEW_KEY;
use crate::store::{Result, settings as store_settings, workers};
use crate::usage::UsageGate;

/// The Claude, Codex and Gemini gates.
pub struct UsageGates {
    pub claude: Arc<UsageGate>,
    pub codex: Arc<UsageGate>,
    pub gemini: Arc<UsageGate>,
}

impl UsageGates {
    /// Gates that never read and never hold: for `AppState::new` and tests that are not
    /// about the usage.
    pub fn off() -> Arc<Self> {
        Self::claude_only(UsageGate::off())
    }

    /// `claude` as the Claude gate; the other two read nothing.
    pub fn claude_only(g: Arc<UsageGate>) -> Arc<Self> {
        Arc::new(UsageGates {
            claude: g,
            codex: UsageGate::off(),
            gemini: UsageGate::off(),
        })
    }

    /// The gate of `p`. A provider without a CLI has none: it gets the Claude gate, and
    /// callers only pass CLIs.
    pub fn get(&self, p: Provider) -> &Arc<UsageGate> {
        match p {
            Provider::Codex => &self.codex,
            Provider::Gemini => &self.gemini,
            _ => &self.claude,
        }
    }

    /// When a usage limit of `p` lifts, from its last reading: the 5-hour window's reset,
    /// the day window's for Gemini (confirmed only when the reading shows the day spent; see
    /// [`UsageReset::for_failure`]). `None` when unknown.
    pub fn limit_reset(&self, p: Provider) -> Option<UsageReset> {
        let at = |t| DateTime::from_timestamp(t, 0);
        match p {
            Provider::Gemini => {
                let day = self.gemini.day_window()?;
                Some(UsageReset::day(at(day.resets_at)?, day_spent(day.pct)))
            }
            _ => Some(UsageReset::five_hour(at(self
                .get(p)
                .five_hour_resets_at()?)?)),
        }
    }

    /// The CLIs worth reading now: the worker agent first, then the reviewer and the fixer
    /// when they are CLIs, then the CLIs of the running workers; no duplicates.
    pub fn in_use(w: &WorkerSettings, r: &ReviewSettings, running: &[Provider]) -> Vec<Provider> {
        let mut out: Vec<Provider> = Vec::new();
        let all = [w.provider, r.reviewer, r.fixer]
            .into_iter()
            .chain(running.iter().copied());
        for p in all {
            if p.is_agent() && !out.contains(&p) {
                out.push(p);
            }
        }
        out
    }
}

/// What one look at the board needs from the store: the settings, the worker agent, and
/// each CLI in use with the agents running on it now.
pub struct Snapshot {
    pub settings: Settings,
    pub worker: Provider,
    /// The worker model when the worker agent is Gemini and sets one: its quota is per model.
    pub worker_model: Option<String>,
    pub in_use: Vec<(Provider, i64)>,
}

impl Snapshot {
    /// Read it from the store.
    pub fn read(conn: &Connection) -> Result<Snapshot> {
        let settings = store_settings::current(conn)?;
        let w = store_settings::worker_settings(conn)?;
        let r = store_settings::review_settings(conn)?;
        let running = workers::running_providers(conn)?;
        let mut in_use = Vec::new();
        for p in UsageGates::in_use(&w, &r, &running) {
            in_use.push((
                p,
                workers::running_agents_on(conn, REVIEW_KEY, p, r.reviewer, r.fixer)?,
            ));
        }
        Ok(Snapshot {
            settings,
            worker: w.provider,
            worker_model: Some(w.model.clone())
                .filter(|m| w.provider == Provider::Gemini && !m.is_empty()),
            in_use,
        })
    }
}

impl UsageGates {
    /// The board looked at the usage: keep every gate fresh for a while.
    pub fn asked(&self) {
        for g in [&self.claude, &self.codex, &self.gemini] {
            g.asked();
        }
    }

    /// Read the gate of every CLI in use when it is due. Blocks for the reads, so call it
    /// off the async threads.
    pub fn refresh(&self, snap: &Snapshot) {
        self.gemini.set_model(snap.worker_model.as_deref());
        for (p, agents) in &snap.in_use {
            self.get(*p).refresh(&snap.settings, *agents);
        }
    }

    /// The usage object of `GET /api/agents` and `GET /api/usage` (A.3.1): the worker
    /// gate's, with its `provider`, and `providers`: the same object for each other CLI in
    /// use.
    pub fn public(&self, snap: &Snapshot) -> Value {
        let one = |p: Provider| {
            let mut v = self.get(p).public(&snap.settings);
            v["provider"] = json!(p.as_str());
            v
        };
        let mut v = one(snap.worker);
        v["providers"] = snap
            .in_use
            .iter()
            .map(|(p, _)| *p)
            .filter(|p| *p != snap.worker)
            .map(one)
            .collect();
        v
    }
}

#[cfg(test)]
#[path = "usage_gates_tests.rs"]
mod tests;
