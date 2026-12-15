//! Claude plan usage: the parsed answer of the usage endpoint, the hold rule, and (in
//! `usage_forecast.rs`) the forecast and the agent cap. Pure, no I/O (docs/BEHAVIOR.md, A.1.6).

use chrono::DateTime;
use serde_json::Value;

#[path = "usage_forecast.rs"]
mod forecast;
pub use forecast::*;

/// Length of the short usage window, in seconds.
pub const WINDOW_SECS: i64 = 5 * 3600;
/// A window younger than this has no usable average burn yet, in seconds.
pub const PACE_GRACE_SECS: i64 = 30 * 60;

/// One usage window: how much of it is used and when it resets.
#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    /// Percent used, 0 to 100 (may exceed 100).
    pub pct: f64,
    /// Reset time, unix seconds.
    pub resets_at: i64,
}

/// The usage windows of one answer; a window the answer lacks is `None`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Reading {
    /// The 5-hour window.
    pub five_hour: Option<Window>,
    /// The weekly (7-day) window.
    pub week: Option<Window>,
    /// The daily window (Gemini CLI's per-model quota).
    pub day: Option<Window>,
}

/// The usage settings: hold thresholds (`<= 0` is off) and the pace switch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Hold new work at this 5-hour percent.
    pub hold_5h: i64,
    /// Hold new work at this weekly percent.
    pub hold_week: i64,
    /// The forecast controller: cap the agents so the usage lands on the hold at the reset.
    pub pace: bool,
    /// Auto agents: the cap before the first estimate, and the cap may rise to the ceiling.
    /// `None` while auto agents are off.
    pub start: Option<i64>,
}

impl Limits {
    /// Whether any rule is on, so the usage is worth reading.
    pub fn any(&self) -> bool {
        self.hold_5h > 0 || self.hold_week > 0 || self.pace
    }
}

impl Window {
    /// The percent used at `now`: 0 once the window has reset.
    pub fn pct_at(&self, now: i64) -> f64 {
        if now >= self.resets_at { 0.0 } else { self.pct }
    }
}

fn window(v: &Value) -> Option<Window> {
    let o = v.as_object()?;
    let pct = o
        .get("utilization_precise")
        .and_then(Value::as_f64)
        .or_else(|| o.get("utilization").and_then(Value::as_f64))?;
    let at = o.get("resets_at")?.as_str()?;
    let resets_at = DateTime::parse_from_rfc3339(at.trim()).ok()?.timestamp();
    Some(Window { pct, resets_at })
}

/// Parse the body of a 200 answer of the usage endpoint.
pub fn parse(body: &str) -> Result<Reading, String> {
    let v: Value = serde_json::from_str(body).map_err(|_| "unexpected usage answer")?;
    let Some(o) = v.as_object() else {
        return Err("unexpected usage answer".into());
    };
    if o.get("type").and_then(Value::as_str) == Some("error") {
        let msg = o
            .get("error")
            .and_then(|e| e.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("usage request refused");
        return Err(msg.to_string());
    }
    let r = Reading {
        five_hour: o.get("five_hour").and_then(window),
        week: o.get("seven_day").and_then(window),
        day: None,
    };
    if r.five_hour.is_none() && r.week.is_none() {
        return Err("no usage in the answer".into());
    }
    Ok(r)
}

/// The reason new work waits, if a window is at or over its limit.
pub fn hold(r: &Reading, l: &Limits, now: i64) -> Option<String> {
    let over = |w: &Option<Window>, limit: i64, name: &str| {
        let pct = w.as_ref()?.pct_at(now);
        (limit > 0 && pct >= limit as f64)
            .then(|| format!("held: {name} usage {pct:.0}% >= {limit}%"))
    };
    over(&r.five_hour, l.hold_5h, "5-hour")
        .or_else(|| over(&r.week, l.hold_week, "weekly"))
        .or_else(|| over(&r.day, l.hold_5h, Kind::Day.label()))
}

/// The agent cap of the forecast: fewer agents than the ceiling fit in the budget left before
/// the reset, or (auto agents) the number the forecast sets, up to the ceiling.
#[derive(Debug, Clone, PartialEq)]
pub struct PaceCap {
    /// Agents allowed (workers and reviews), at least 1.
    pub cap: i64,
    /// The agent ceiling (`max_workers_total`, or `auto_agents_max` with auto agents).
    pub of: i64,
    /// The forecast percent at the reset of the window that sets the cap.
    pub projected: f64,
    /// Human text for the result line and the UI.
    pub text: String,
}

/// The cap of the forecast, when the pace rule is on and it is below the ceiling, or at any
/// value while auto agents are on (then also while no window has an outlook, once a per-agent
/// rate is known).
pub fn pace_cap(f: &Forecast) -> Option<PaceCap> {
    let cap = f.cap.filter(|c| *c < f.of || f.auto)?;
    let (name, o) = match (f.bound, &f.five_hour, &f.week, &f.day) {
        (Some(Kind::Week), _, Some(w), _) => ("weekly", w),
        (Some(Kind::Day), _, _, Some(d)) => (Kind::Day.label(), d),
        (_, Some(o), _, _) => ("5-hour", o),
        (_, None, Some(w), _) => ("weekly", w),
        (_, None, None, Some(d)) => (Kind::Day.label(), d),
        // Auto agents right after a reset, before any window has a burn: the cap still
        // holds (T-647), so the dispatcher does not fall back to the start value.
        (_, None, None, None) if f.auto && f.estimated => {
            return Some(PaceCap {
                cap,
                of: f.of,
                projected: 0.0,
                text: format!("usage reset, no burn yet: at most {cap} of {} agents", f.of),
            });
        }
        (_, None, None, None) => return None,
    };
    let text = format!(
        "{name} usage on course for {:.0}% at the reset (hold {}%, burn {:.1}%/h): at most {cap} of {} agents",
        o.at_reset, o.target, o.burn, f.of
    );
    Some(PaceCap {
        cap,
        of: f.of,
        projected: o.at_reset,
        text,
    })
}

#[cfg(test)]
#[path = "usage_tests.rs"]
mod tests;
