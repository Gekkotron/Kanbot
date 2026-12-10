//! The usage gate (docs/BEHAVIOR.md, A.1.6): the Claude subscription usage, read now and
//! then and shared by the dispatcher and the review queue. While the 5-hour or the weekly
//! window is above its limit no new worker or review starts; while the 5-hour window runs
//! ahead of pace the dispatcher starts fewer workers. Running ones are never stopped. The
//! rules are in [`crate::domain::usage`], the read in [`crate::ext::usage`]; this module
//! keeps the last answer and decides when to ask again.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::DateTime;
use serde_json::{Value, json};

use crate::domain::settings::Settings;
use crate::domain::time::format_iso;
use crate::domain::usage::{self, PaceCap, Reading, Window};
use crate::ext::usage::UsageSource;
use crate::live::ws::Hub;

/// A read, good or not, happens at most this often.
pub const REFRESH_EVERY: Duration = Duration::from_secs(5 * 60);
/// The board looked this recently: keep reading even when no rule is on.
pub const ASKED_FOR: Duration = Duration::from_secs(10 * 60);
/// A reading older than this counts as unknown.
pub const STALE_AFTER: Duration = Duration::from_secs(30 * 60);

#[derive(Default)]
struct State {
    reading: Reading,
    /// When the reading was taken (monotonic, and unix seconds for the board).
    fetched: Option<(Instant, i64)>,
    /// The last read, good or not.
    tried: Option<Instant>,
    asked: Option<Instant>,
    error: Option<String>,
}

impl State {
    /// The reading, unless it is missing or stale.
    fn fresh(&self, now: Instant) -> Option<&Reading> {
        let (at, _) = self.fetched?;
        (now.saturating_duration_since(at) <= STALE_AFTER).then_some(&self.reading)
    }
}

/// The source of a gate that reads nothing.
struct NoUsage;

impl UsageSource for NoUsage {
    fn fetch(&self) -> Result<String, String> {
        Err("usage is not read here".into())
    }
}

/// What the dispatcher and the review queue ask before starting work.
pub struct UsageGate {
    source: Arc<dyn UsageSource>,
    hub: Hub,
    state: Mutex<State>,
    /// A read is in flight.
    busy: AtomicBool,
}

/// Clears the busy flag when a read ends, however it ends.
struct Busy<'a>(&'a AtomicBool);

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

fn unix_now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn iso(t: i64) -> Value {
    DateTime::from_timestamp(t, 0).map_or(Value::Null, |d| json!(format_iso(d)))
}

fn window_json(w: &Window, now: i64) -> Value {
    json!({"pct": (w.pct_at(now) * 10.0).round() / 10.0, "resets_at": iso(w.resets_at)})
}

impl UsageGate {
    pub fn new(source: Arc<dyn UsageSource>, hub: Hub) -> Self {
        UsageGate {
            source,
            hub,
            state: Mutex::default(),
            busy: AtomicBool::new(false),
        }
    }

    /// A gate that never reads and never holds: for `AppState::new` and tests that are not
    /// about the usage.
    pub fn off() -> Arc<Self> {
        Arc::new(Self::new(Arc::new(NoUsage), Hub::new()))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The board looked at the usage: keep it fresh for a while.
    pub fn asked(&self) {
        self.asked_at(Instant::now());
    }

    fn asked_at(&self, now: Instant) {
        self.lock().asked = Some(now);
    }

    /// Read the usage when it is due. Blocks for the read, so call it off the async
    /// threads. A change of the hold or of the pace cap is logged and published.
    pub fn refresh(&self, s: &Settings) {
        self.refresh_at(s, Instant::now(), unix_now());
    }

    fn refresh_at(&self, s: &Settings, now: Instant, unix: i64) {
        let limits = s.usage_limits();
        let before = {
            let mut st = self.lock();
            let wanted = limits.any()
                || st
                    .asked
                    .is_some_and(|a| now.saturating_duration_since(a) <= ASKED_FOR);
            let due = st
                .tried
                .is_none_or(|t| now.saturating_duration_since(t) >= REFRESH_EVERY);
            if !wanted || !due {
                return;
            }
            if self
                .busy
                .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
            {
                return;
            }
            st.tried = Some(now);
            Self::sig(&st, s, now, unix)
        };
        let _busy = Busy(&self.busy);
        let answer = self.source.fetch().and_then(|body| usage::parse(&body));
        let mut st = self.lock();
        match answer {
            Ok(reading) => {
                st.reading = reading;
                st.fetched = Some((now, unix));
                st.error = None;
            }
            Err(e) => st.error = Some(e),
        }
        let after = Self::sig(&st, s, now, unix);
        drop(st);
        if before != after {
            match &after.0 {
                Some(h) => tracing::info!("usage: new workers and reviews wait ({h})"),
                None => tracing::info!("usage: new workers and reviews may start again"),
            }
            if let Some(c) = &after.1 {
                tracing::info!("usage: {c}");
            }
            self.hub.publish(json!({"type": "autopilot"}));
        }
    }

    /// The hold text and the pace cap text: what a change of is worth telling.
    fn sig(st: &State, s: &Settings, now: Instant, unix: i64) -> (Option<String>, Option<String>) {
        let Some(r) = st.fresh(now) else {
            return (None, None);
        };
        let l = s.usage_limits();
        (
            usage::hold(r, &l, unix),
            usage::pace_cap(s.max_workers_total, r, &l, unix).map(|c| c.text),
        )
    }

    /// Why new work waits, from the last reading; no read happens here.
    pub fn hold(&self, s: &Settings) -> Option<String> {
        self.hold_at(s, Instant::now(), unix_now())
    }

    fn hold_at(&self, s: &Settings, now: Instant, unix: i64) -> Option<String> {
        let st = self.lock();
        usage::hold(st.fresh(now)?, &s.usage_limits(), unix)
    }

    /// The lowered worker total for `total`, from the last reading; no read happens here.
    pub fn cap(&self, s: &Settings, total: i64) -> Option<PaceCap> {
        self.cap_at(s, total, Instant::now(), unix_now())
    }

    fn cap_at(&self, s: &Settings, total: i64, now: Instant, unix: i64) -> Option<PaceCap> {
        let st = self.lock();
        usage::pace_cap(total, st.fresh(now)?, &s.usage_limits(), unix)
    }

    /// The gate as the board shows it (docs/BEHAVIOR.md, A.3.1).
    pub fn public(&self, s: &Settings) -> Value {
        self.public_at(s, Instant::now(), unix_now())
    }

    fn public_at(&self, s: &Settings, now: Instant, unix: i64) -> Value {
        let l = s.usage_limits();
        let st = self.lock();
        let r = st.fresh(now);
        let win = |w: Option<&Window>| w.map_or(Value::Null, |w| window_json(w, unix));
        let cap = r.and_then(|r| usage::pace_cap(s.max_workers_total, r, &l, unix));
        json!({
            "five_hour": win(r.and_then(|r| r.five_hour.as_ref())),
            "week": win(r.and_then(|r| r.week.as_ref())),
            "hold": r.and_then(|r| usage::hold(r, &l, unix)),
            "cap": cap.map(|c| json!({
                "cap": c.cap,
                "of": c.of,
                "projected": (c.projected * 10.0).round() / 10.0,
                "text": c.text,
            })),
            "error": st.error,
            "checked_at": st.fetched.map_or(Value::Null, |(_, u)| iso(u)),
            "limits": {"hold_5h": l.hold_5h, "hold_week": l.hold_week, "pace": l.pace},
        })
    }
}

#[cfg(test)]
#[path = "usage_tests.rs"]
mod tests;
