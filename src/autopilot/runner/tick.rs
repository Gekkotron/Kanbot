//! The steps of a tick: one sync pass, one dispatcher run, `POST /api/autopilot/run` and
//! the tick that runs what is due.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::Ordering;
use std::time::Instant;

use serde_json::json;

use super::{Pass, RunError, Runner, lock};
use crate::autopilot::PassResult;
use crate::domain::time::now_iso;

/// Run a pass, turning a panic into an error result so the loop keeps going.
fn guarded(pass: &Pass) -> PassResult {
    catch_unwind(AssertUnwindSafe(|| pass()))
        .unwrap_or_else(|_| PassResult::classify("error: the pass panicked".into()))
}

impl Runner {
    fn record(&self, dispatch: bool, r: &PassResult) {
        {
            let mut st = lock(&self.state);
            let kind = if dispatch {
                &mut st.dispatch
            } else {
                &mut st.sync
            };
            kind.last_at = Some(now_iso());
            kind.last_result = Some(r.result.clone());
            kind.last_error = r.error.clone();
        }
        if let Some(e) = &r.error {
            tracing::warn!(
                "autopilot {}: {e}",
                if dispatch { "dispatch" } else { "sync" }
            );
        } else {
            tracing::info!(
                "autopilot {}: {}",
                if dispatch { "dispatch" } else { "sync" },
                r.result
            );
        }
        self.hub.publish(json!({"type": "autopilot"}));
    }

    /// One sync pass unless one is running.
    fn sync_once(&self) -> Option<String> {
        {
            let mut st = lock(&self.state);
            if st.sync.running {
                return None;
            }
            st.sync.running = true;
        }
        let r = guarded(&self.sync_pass);
        self.record(false, &r);
        lock(&self.state).sync.running = false;
        Some(r.result)
    }

    /// A dispatcher run, now. When one is already active this only asks it to run once more
    /// after it finishes and returns `None`; otherwise it returns the result of the last
    /// run it made.
    pub fn dispatch(&self) -> Option<String> {
        {
            let mut st = lock(&self.state);
            if st.dispatch.running {
                st.again = true;
                return None;
            }
            st.dispatch.running = true;
        }
        loop {
            let r = guarded(&self.dispatch_pass);
            self.record(true, &r);
            let mut st = lock(&self.state);
            if st.again {
                st.again = false;
                continue;
            }
            st.dispatch.running = false;
            return Some(r.result);
        }
    }

    /// `POST /api/autopilot/run`: one sync pass and one dispatcher run.
    pub fn run_now(&self) -> Result<String, RunError> {
        let s = self.settings();
        if !s.autopilot_enabled {
            return Err(RunError::Off);
        }
        if s.automation_paused {
            return Err(RunError::Paused);
        }
        {
            let st = lock(&self.state);
            if st.sync.running || st.dispatch.running {
                return Err(RunError::Busy);
            }
        }
        let synced = self.sync_once().ok_or(RunError::Busy)?;
        lock(&self.state).next_sync = Some(Instant::now() + self.sync_every);
        let dispatched = self
            .dispatch()
            .unwrap_or_else(|| "queued behind the running pass".into());
        Ok(format!("sync: {synced}; dispatch: {dispatched}"))
    }

    /// One look at the settings and the clock: run what is due.
    pub fn tick(&self) {
        let s = self.settings();
        if !s.autopilot_enabled || s.automation_paused {
            lock(&self.state).next_sync = None;
            self.wanted.store(false, Ordering::SeqCst);
            self.sync_wanted.store(false, Ordering::SeqCst);
            return;
        }
        let due = lock(&self.state)
            .next_sync
            .is_none_or(|at| Instant::now() >= at);
        let mut synced = false;
        if self.sync_wanted.swap(false, Ordering::SeqCst) || due {
            synced = self.sync_once().is_some();
            lock(&self.state).next_sync = Some(Instant::now() + self.sync_every);
        }
        if self.wanted.swap(false, Ordering::SeqCst) || synced {
            self.dispatch();
        }
    }
}
