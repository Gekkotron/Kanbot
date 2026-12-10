//! Claude plan usage: the parsed answer of the usage endpoint, the hold rule and the pace
//! cap. Pure, no I/O (docs/BEHAVIOR.md, A.1.6).

use chrono::DateTime;
use serde_json::Value;

/// Length of the short usage window, in seconds.
pub const WINDOW_SECS: i64 = 5 * 3600;
/// A window younger than this has no usable pace yet, in seconds.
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
}

/// The usage settings: hold thresholds (`<= 0` is off) and the pace switch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Hold new work at this 5-hour percent.
    pub hold_5h: i64,
    /// Hold new work at this weekly percent.
    pub hold_week: i64,
    /// Slow down when the 5-hour window runs ahead of pace.
    pub pace: bool,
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
    over(&r.five_hour, l.hold_5h, "5-hour").or_else(|| over(&r.week, l.hold_week, "weekly"))
}

/// The percent the window would reach at its reset at the current rate. `None` in the grace
/// period, before the window started or after it reset.
pub fn projected(w: &Window, now: i64) -> Option<f64> {
    if now >= w.resets_at {
        return None;
    }
    let elapsed = WINDOW_SECS - (w.resets_at - now);
    if !(PACE_GRACE_SECS..=WINDOW_SECS).contains(&elapsed) {
        return None;
    }
    Some(w.pct * WINDOW_SECS as f64 / elapsed as f64)
}

/// A lowered worker total because the 5-hour window runs ahead of pace.
#[derive(Debug, Clone, PartialEq)]
pub struct PaceCap {
    /// The lowered total, at least 1.
    pub cap: i64,
    /// The total before the cap.
    pub of: i64,
    /// The projected percent at the reset.
    pub projected: f64,
    /// Human text for the result line and the UI.
    pub text: String,
}

/// The worker cap implied by the pace, if the pace rule is on and the window is ahead of it.
pub fn pace_cap(total: i64, r: &Reading, l: &Limits, now: i64) -> Option<PaceCap> {
    if !l.pace {
        return None;
    }
    let w = r.five_hour.as_ref()?;
    let projected = projected(w, now).filter(|p| *p > 100.0)?;
    let cap = ((total as f64 * 100.0 / projected).floor() as i64).max(1);
    if cap >= total {
        return None;
    }
    let elapsed = WINDOW_SECS - (w.resets_at - now);
    let text = format!(
        "5-hour usage on pace for {projected:.0}% ({:.0}% used, {}h{:02} into the window): at most {cap} of {total} workers",
        w.pct,
        elapsed / 3600,
        elapsed % 3600 / 60
    );
    Some(PaceCap {
        cap,
        of: total,
        projected,
        text,
    })
}

#[cfg(test)]
#[path = "usage_tests.rs"]
mod tests;
