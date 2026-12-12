//! Pure parsers of the Codex and Gemini usage answers (docs/BEHAVIOR.md, A.1.6). The
//! shapes come from each CLI's source and were not checked against a live answer, so the
//! parsers are lenient: unknown fields are ignored and a missing optional field is no error.

use chrono::DateTime;
use serde_json::Value;

use super::usage::{Reading, Window};

const UNEXPECTED: &str = "unexpected usage answer";
const NO_USAGE: &str = "no usage in the answer";
/// The model Gemini CLI uses when none is chosen.
const GEMINI_DEFAULT_MODEL: &str = "gemini-2.5-pro";
/// A Codex window of at most this many seconds is the 5-hour window.
const SHORT_SECS: i64 = 6 * 3600;
/// A Codex window of at least this many seconds is the weekly window.
const LONG_SECS: i64 = 6 * 86_400;

/// Which of the two windows a length in seconds is, if either.
fn slot(r: &mut Reading, secs: i64, w: Window) {
    let target = if secs <= SHORT_SECS {
        &mut r.five_hour
    } else if secs >= LONG_SECS {
        &mut r.week
    } else {
        return;
    };
    target.get_or_insert(w);
}

/// A usage-endpoint window: `used_percent`, `limit_window_seconds`, `reset_at` (unix s).
fn wham_window(r: &mut Reading, v: Option<&Value>) {
    let Some(v) = v.filter(|v| v.is_object()) else {
        return;
    };
    let (Some(pct), Some(secs), Some(at)) = (
        v.get("used_percent").and_then(Value::as_f64),
        v.get("limit_window_seconds").and_then(Value::as_i64),
        v.get("reset_at").and_then(Value::as_i64),
    ) else {
        return;
    };
    slot(r, secs, Window { pct, resets_at: at });
}

/// A rollout window: `used_percent`, `window_minutes`, `resets_at` (unix s).
fn rollout_window(r: &mut Reading, v: Option<&Value>) {
    let Some(v) = v.filter(|v| v.is_object()) else {
        return;
    };
    let (Some(pct), Some(mins), Some(at)) = (
        v.get("used_percent").and_then(Value::as_f64),
        v.get("window_minutes").and_then(Value::as_i64),
        v.get("resets_at").and_then(Value::as_i64),
    ) else {
        return;
    };
    slot(r, mins.saturating_mul(60), Window { pct, resets_at: at });
}

/// The non-null `rate_limits` of a rollout value; the wrapper is not verified, so look at
/// `/payload`, `/msg`, then the top level.
fn rate_limits(v: &Value) -> Option<&Value> {
    ["/payload/rate_limits", "/msg/rate_limits", "/rate_limits"]
        .iter()
        .filter_map(|p| v.pointer(p))
        .find(|r| r.is_object())
}

fn rollout_reading(v: &Value) -> Option<Reading> {
    let rl = rate_limits(v)?;
    let mut r = Reading::default();
    rollout_window(&mut r, rl.get("primary"));
    rollout_window(&mut r, rl.get("secondary"));
    (r.five_hour.is_some() || r.week.is_some()).then_some(r)
}

/// The Codex usage answer (`GET .../wham/usage`), or one rollout line: the offline fallback
/// hands `fetch`'s caller a rollout line as the body, so both shapes parse here.
pub fn parse_codex(body: &str) -> Result<Reading, String> {
    let v: Value = serde_json::from_str(body).map_err(|_| UNEXPECTED)?;
    if !v.is_object() {
        return Err(UNEXPECTED.into());
    }
    if let Some(r) = rollout_reading(&v) {
        return Ok(r);
    }
    let mut r = Reading::default();
    if let Some(rl) = v.get("rate_limit") {
        wham_window(&mut r, rl.get("primary_window"));
        wham_window(&mut r, rl.get("secondary_window"));
    }
    if r.five_hour.is_none() && r.week.is_none() {
        return Err(NO_USAGE.into());
    }
    Ok(r)
}

/// The windows of one rollout line's `token_count` rate limits; `None` when the line is not
/// JSON or has no usable `rate_limits`.
pub fn parse_codex_rollout(line: &str) -> Option<Reading> {
    rollout_reading(&serde_json::from_str(line.trim()).ok()?)
}

/// The Gemini quota answer: the day window of one model's bucket. The bucket is the one
/// whose `modelId` is `model`, else the default model's, else the one with the least left.
pub fn parse_gemini_quota(body: &str, model: Option<&str>) -> Result<Reading, String> {
    let v: Value = serde_json::from_str(body).map_err(|_| UNEXPECTED)?;
    if !v.is_object() {
        return Err(UNEXPECTED.into());
    }
    let buckets: Vec<(&str, f64, i64)> = v
        .get("buckets")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|b| {
            let id = b.get("modelId")?.as_str()?;
            let left = b.get("remainingFraction")?.as_f64()?;
            let at = DateTime::parse_from_rfc3339(b.get("resetTime")?.as_str()?.trim()).ok()?;
            Some((id, left, at.timestamp()))
        })
        .collect();
    let by_id = |id: &str| buckets.iter().find(|b| b.0 == id);
    let lowest = || {
        buckets
            .iter()
            .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
    };
    let (_, left, resets_at) = model
        .and_then(by_id)
        .or_else(|| by_id(GEMINI_DEFAULT_MODEL))
        .or_else(lowest)
        .ok_or(NO_USAGE)?;
    Ok(Reading {
        day: Some(Window {
            pct: (100.0 * (1.0 - left)).max(0.0),
            resets_at: *resets_at,
        }),
        ..Reading::default()
    })
}

#[cfg(test)]
#[path = "usage_parse_tests.rs"]
mod tests;
