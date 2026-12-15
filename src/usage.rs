//! The usage gate (docs/BEHAVIOR.md, A.1.6): the Claude subscription usage, read now and
//! then and shared by the dispatcher and the review queue. While the 5-hour or the weekly
//! window is above its limit no new worker or review starts; while the forecast says fewer
//! agents fit in the budget left before the reset, fewer workers and reviews run. Running ones
//! are never stopped. The rules are in [`crate::domain::usage`], the read in
//! [`crate::ext::usage`]; this module keeps the readings and decides when to ask again.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::DateTime;
use serde_json::{Value, json};

use crate::domain::settings::Settings;
use crate::domain::time::format_iso;
use crate::domain::usage::Window;
use crate::domain::usage::{self, Forecast, Forecaster, Kind, Outlook, PaceCap, Reading, Sample};
use crate::ext::usage::UsageSource;
use crate::live::ws::Hub;
use crate::review::REVIEW_KEY;
use crate::store::workers;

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
    /// The good readings, the per-agent rates and the cap.
    forecaster: Forecaster,
}

impl State {
    /// The reading, unless it is missing or stale.
    fn fresh(&self, now: Instant) -> Option<&Reading> {
        let (at, _) = self.fetched?;
        (now.saturating_duration_since(at) <= STALE_AFTER).then_some(&self.reading)
    }

    /// The forecast, unless the reading is missing or stale.
    fn forecast(&self, s: &Settings, now: Instant, unix: i64) -> Option<Forecast> {
        self.fresh(now)?;
        self.forecaster
            .forecast(&s.usage_limits(), s.agent_ceiling(), unix)
    }

    fn cap(&self, s: &Settings, total: i64, now: Instant, unix: i64) -> Option<PaceCap> {
        let mut f = self.forecast(s, now, unix)?;
        f.of = total.max(1);
        f.cap = f.cap.map(|c| c.min(f.of));
        usage::pace_cap(&f)
    }
}

/// The agents the forecast counts: running workers and running reviews.
pub fn running_agents(conn: &rusqlite::Connection) -> crate::store::Result<i64> {
    workers::running_agents(conn, REVIEW_KEY)
}

/// What a change of is logged and published: the hold text, and the cap with its text
/// (compared on the number only).
#[derive(Debug)]
struct Sig(Option<String>, Option<(i64, String)>);

impl PartialEq for Sig {
    fn eq(&self, o: &Self) -> bool {
        self.0 == o.0 && self.1.as_ref().map(|c| c.0) == o.1.as_ref().map(|c| c.0)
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
    /// The CLI the log lines name; empty for Claude, whose lines stay as they were.
    cli: &'static str,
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

fn round(x: f64, places: i32) -> f64 {
    let m = 10f64.powi(places);
    (x * m).round() / m
}

fn window_json(w: &Window, now: i64) -> Value {
    json!({"pct": round(w.pct_at(now), 1), "resets_at": iso(w.resets_at)})
}

fn outlook_json(o: &Outlook) -> Value {
    json!({
        "pct": round(o.pct, 1),
        "burn": round(o.burn, 2),
        "at_reset": round(o.at_reset, 1),
        "resets_at": iso(o.resets_at),
        "hold": o.target,
        "hold_at": o.hold_at.map_or(Value::Null, iso),
    })
}

fn forecast_json(f: &Forecast) -> Value {
    let o = |o: &Option<Outlook>| o.as_ref().map_or(Value::Null, outlook_json);
    json!({
        "five_hour": o(&f.five_hour),
        "week": o(&f.week),
        "day": o(&f.day),
        "cap": f.cap,
        "of": f.of,
        "bound": f.bound.map(Kind::label),
        "target": f.target,
        "estimated": f.estimated,
        "auto": f.auto,
        "readings": f.readings.iter().map(|(at, pct)| json!({"at": iso(*at), "pct": round(*pct, 1)})).collect::<Vec<_>>(),
    })
}

/// The kanbot.log line for a change of the read error: a new or different failure, or a
/// good read after one. The same failure again says nothing, so a long outage is one line.
/// `tag` starts the line ([`UsageGate::tag`]).
fn read_error_change(tag: &str, before: Option<&str>, after: Option<&str>) -> Option<String> {
    match (before, after) {
        (b, Some(e)) if b != Some(e) => Some(format!("{tag}: read failed: {e}")),
        (Some(_), None) => Some(format!("{tag}: read again after a failure")),
        _ => None,
    }
}

impl UsageGate {
    pub fn new(source: Arc<dyn UsageSource>, hub: Hub) -> Self {
        UsageGate {
            source,
            hub,
            state: Mutex::default(),
            busy: AtomicBool::new(false),
            cli: "",
        }
    }

    /// Name the CLI of this gate in its log lines (not needed for Claude).
    pub fn for_cli(mut self, cli: &'static str) -> Self {
        self.cli = cli;
        self
    }

    /// The prefix of the log lines: `usage`, or `usage (Codex)`.
    fn tag(&self) -> String {
        if self.cli.is_empty() {
            "usage".into()
        } else {
            format!("usage ({})", self.cli)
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

    /// Tell the source which worker model to read, when its quota is per model.
    pub fn set_model(&self, model: Option<&str>) {
        self.source.set_model(model);
    }

    /// The board looked at the usage: keep it fresh for a while.
    pub fn asked(&self) {
        self.asked_at(Instant::now());
    }

    fn asked_at(&self, now: Instant) {
        self.lock().asked = Some(now);
    }

    /// Read the usage when it is due, with `agents` (workers and reviews) running now.
    /// Blocks for the read, so call it off the async threads. A change of the hold or of the
    /// cap number is logged and published.
    pub fn refresh(&self, s: &Settings, agents: i64) {
        self.refresh_at(s, agents, Instant::now(), unix_now());
    }

    fn refresh_at(&self, s: &Settings, agents: i64, now: Instant, unix: i64) {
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
        let answer = self
            .source
            .fetch()
            .and_then(|body| self.source.parse(&body));
        let mut st = self.lock();
        let error_before = st.error.clone();
        match answer {
            Ok(reading) => {
                let sample = Sample {
                    at: unix,
                    reading: reading.clone(),
                    agents,
                };
                st.forecaster.record(sample, &limits, s.agent_ceiling());
                st.reading = reading;
                st.fetched = Some((now, unix));
                st.error = None;
            }
            Err(e) => st.error = Some(e),
        }
        let after = Self::sig(&st, s, now, unix);
        let tag = self.tag();
        let error_note = read_error_change(&tag, error_before.as_deref(), st.error.as_deref());
        let failed = st.error.is_some();
        drop(st);
        match error_note {
            Some(n) if failed => tracing::warn!("{n}"),
            Some(n) => tracing::info!("{n}"),
            None => {}
        }
        if before.0 != after.0 {
            match &after.0 {
                Some(h) => tracing::info!("{}: new workers and reviews wait ({h})", self.tag()),
                None => tracing::info!("{}: new workers and reviews may start again", self.tag()),
            }
        }
        if before.1 != after.1 {
            match &after.1 {
                Some((_, text)) => tracing::info!("{}: {text}", self.tag()),
                None => {
                    let ceiling = s.agent_ceiling();
                    tracing::info!("{}: no agent cap, up to {ceiling} workers", self.tag());
                }
            }
        }
        if before != after {
            self.hub.publish(json!({"type": "autopilot"}));
        }
    }

    /// The hold text and the cap: a change of the hold or of the cap number is worth
    /// telling, not a change of the cap's wording.
    fn sig(st: &State, s: &Settings, now: Instant, unix: i64) -> Sig {
        let hold = st
            .fresh(now)
            .and_then(|r| usage::hold(r, &s.usage_limits(), unix));
        let cap = st
            .cap(s, s.agent_ceiling(), now, unix)
            .map(|c| (c.cap, c.text));
        Sig(hold, cap)
    }

    /// Why new work waits, from the last reading; no read happens here.
    pub fn hold(&self, s: &Settings) -> Option<String> {
        self.hold_at(s, Instant::now(), unix_now())
    }

    fn hold_at(&self, s: &Settings, now: Instant, unix: i64) -> Option<String> {
        let st = self.lock();
        usage::hold(st.fresh(now)?, &s.usage_limits(), unix)
    }

    /// When the 5-hour window resets (unix seconds), from the last fresh reading; no read
    /// happens here. `None` when there is no fresh reading or it lacks the window.
    pub fn five_hour_resets_at(&self) -> Option<i64> {
        self.five_hour_resets_at_at(Instant::now())
    }

    fn five_hour_resets_at_at(&self, now: Instant) -> Option<i64> {
        let st = self.lock();
        Some(st.fresh(now)?.five_hour.as_ref()?.resets_at)
    }

    /// When the day window resets (unix seconds), from the last fresh reading: the window
    /// Gemini limits on. `None` without a fresh reading or without the window.
    pub fn day_resets_at(&self) -> Option<i64> {
        let st = self.lock();
        Some(st.fresh(Instant::now())?.day.as_ref()?.resets_at)
    }

    /// The lowered worker total for `total`, from the last reading; no read happens here.
    pub fn cap(&self, s: &Settings, total: i64) -> Option<PaceCap> {
        self.cap_at(s, total, Instant::now(), unix_now())
    }

    fn cap_at(&self, s: &Settings, total: i64, now: Instant, unix: i64) -> Option<PaceCap> {
        self.lock().cap(s, total, now, unix)
    }

    /// Whether `agents` (workers and reviews running) already fill the cap, so a review
    /// waits; no read happens here.
    pub fn full(&self, s: &Settings, agents: i64) -> bool {
        self.cap(s, s.agent_ceiling())
            .is_some_and(|c| agents >= c.cap)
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
        let cap = st.cap(s, s.agent_ceiling(), now, unix);
        let forecast = st.forecast(s, now, unix);
        json!({
            "five_hour": win(r.and_then(|r| r.five_hour.as_ref())),
            "week": win(r.and_then(|r| r.week.as_ref())),
            "day": win(r.and_then(|r| r.day.as_ref())),
            "hold": r.and_then(|r| usage::hold(r, &l, unix)),
            "cap": cap.map(|c| json!({
                "cap": c.cap,
                "of": c.of,
                "projected": (c.projected * 10.0).round() / 10.0,
                "text": c.text,
            })),
            "forecast": forecast.as_ref().map_or(Value::Null, forecast_json),
            "error": st.error,
            "checked_at": st.fetched.map_or(Value::Null, |(_, u)| iso(u)),
            "limits": {
                "hold_5h": l.hold_5h,
                "hold_week": l.hold_week,
                "pace": l.pace,
                "auto": l.start.is_some(),
            },
        })
    }
}

#[cfg(test)]
#[path = "usage_tests.rs"]
mod tests;
