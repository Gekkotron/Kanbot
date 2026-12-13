//! The steps of a tick: one sync pass, one dispatcher run, `POST /api/autopilot/run` and
//! the tick that runs what is due.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::Ordering;
use std::time::Instant;

use serde_json::json;

use super::{Pass, RunError, Runner, lock};
use crate::autopilot::PassResult;
use crate::autopilot::pass_log::log_pass;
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
            let name = if dispatch { "dispatch" } else { "sync" };
            log_pass(
                name,
                (kind.last_result.as_deref(), kind.last_error.as_deref()),
                r,
            );
            kind.last_at = Some(now_iso());
            kind.last_result = Some(r.result.clone());
            kind.last_error = r.error.clone();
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

    /// The off pass, on the sync's schedule or when `asked`. `enabled`: the autopilot is on
    /// but paused.
    fn off_once(&self, enabled: bool, asked: bool) {
        {
            let mut st = lock(&self.state);
            if !asked && st.next_off.is_some_and(|at| Instant::now() < at) {
                return;
            }
            st.next_off = Some(Instant::now() + self.sync_every);
        }
        let pass = &self.off_pass;
        if catch_unwind(AssertUnwindSafe(|| pass(enabled))).is_err() {
            tracing::warn!("autopilot: the off pass panicked");
        }
    }

    /// One look at the settings and the clock: run what is due.
    pub fn tick(&self) {
        let s = self.settings();
        if !s.autopilot_enabled || s.automation_paused {
            lock(&self.state).next_sync = None;
            self.wanted.store(false, Ordering::SeqCst);
            // A comment asks for a sync: while off, the off pass notes it at once.
            let asked = self.sync_wanted.swap(false, Ordering::SeqCst);
            self.off_once(s.autopilot_enabled, asked);
            return;
        }
        lock(&self.state).next_off = None;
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
