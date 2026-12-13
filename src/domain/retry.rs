//! The schedule of automatic retries after a restart or a transient failure
//! (docs/BEHAVIOR.md, A.1.8 steps 4 and 5, A.1.4 and A.2.8): each try waits longer than the one
//! before (5, 10, 20, 40, then 60 minutes), so a card that keeps failing does not flood the
//! board. [`MAX_RETRIES`] caps the resumes of a gone worker and the review retries after a
//! timeout; a recoverable failure (a network error, an API outage, a usage limit) of a start,
//! a worker block, a stopped worker or a review keeps waiting on the back-off with no cap, and
//! says every 6 hours that it is still failing.

use chrono::{DateTime, TimeDelta, Utc};

use super::transient::Class;

/// Automatic retries of one episode (resumes of a gone worker, or reviews after a
/// transient block).
pub const MAX_RETRIES: u32 = 5;

/// The first delay; each next one doubles it.
const FIRST_DELAY_SECS: i64 = 5 * 60;

/// The longest delay.
const MAX_DELAY_SECS: i64 = 60 * 60;

/// How long retry number `attempt` (1-based) waits: 5, 10, 20, 40, then 60 minutes.
pub fn retry_delay_secs(attempt: u32) -> i64 {
    let doublings = attempt.saturating_sub(1).min(16);
    (FIRST_DELAY_SECS << doublings).min(MAX_DELAY_SECS)
}

/// Seconds a usage-limit retry waits after the reset, so the first try lands after it.
pub const USAGE_RESET_GRACE_SECS: i64 = 120;

/// The length of the Claude 5-hour usage window: a reset further away than this after a
/// failure belongs to the next window, not to the one that failed.
pub const USAGE_WINDOW_SECS: i64 = 5 * 3600;

/// A card still failing this long after its last noted try gets a "still failing" comment.
pub const STILL_FAILING_SECS: i64 = 6 * 3600;

/// Failures closer together than this belong to one episode.
pub const EPISODE_GAP_SECS: i64 = 2 * 3600;

/// When try `attempt` (1-based) is due after a failure at `failed_at`.
///
/// A usage limit waits for the reset (the board's `usage_reset` when its window holds the
/// failure, that is it is after it and within 5 hours, else the reset named in the text) plus
/// [`USAGE_RESET_GRACE_SECS`], but never less than the backoff. Other classes have only the
/// backoff.
pub fn next_try_at(
    class: Class,
    attempt: u32,
    failed_at: DateTime<Utc>,
    usage_reset: Option<DateTime<Utc>>,
) -> DateTime<Utc> {
    let base = failed_at + TimeDelta::seconds(retry_delay_secs(attempt));
    let Class::UsageLimit { resets_at } = class else {
        return base;
    };
    let reset = usage_reset
        .filter(|r| *r > failed_at && *r <= failed_at + TimeDelta::seconds(USAGE_WINDOW_SECS))
        .or_else(|| resets_at.and_then(|s| DateTime::from_timestamp(s, 0)));
    match reset {
        Some(r) => base.max(r + TimeDelta::seconds(USAGE_RESET_GRACE_SECS)),
        None => base,
    }
}

/// Whether a card's last noted try is old enough for a "still failing" comment.
pub fn note_due(noted_at: DateTime<Utc>, now: DateTime<Utc>) -> bool {
    now - noted_at >= TimeDelta::seconds(STILL_FAILING_SECS)
}

/// The comment left when a failing card is queued for a later try.
pub fn waiting_comment(class: Class, error_line: &str, next_at: DateTime<Utc>) -> String {
    format!(
        "↻ waiting: {} — {}; next try {}",
        class.name(),
        clip(error_line),
        clock(next_at)
    )
}

/// The comment left when try `attempt` starts after a failure.
pub fn try_comment(attempt: u32, error_line: &str) -> String {
    format!("↻ trying again (try {attempt}) after: {}", clip(error_line))
}

/// The comment left while a card keeps failing across tries.
pub fn still_failing_comment(
    class: Class,
    error_line: &str,
    tries: u32,
    since: DateTime<Utc>,
    next_at: DateTime<Utc>,
) -> String {
    format!(
        "↻ still failing: {} — {}; {tries} tries since {}; next try {}",
        class.name(),
        clip(error_line),
        clock(since),
        clock(next_at)
    )
}

fn clip(error_line: &str) -> String {
    error_line.chars().take(200).collect()
}

fn clock(at: DateTime<Utc>) -> String {
    at.format("%Y-%m-%d %H:%M UTC").to_string()
}

#[cfg(test)]
#[path = "retry_tests.rs"]
mod tests;
