use super::*;
use chrono::{TimeZone, Utc};

fn t0() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 11, 10, 0, 0).unwrap()
}

fn mins(d: TimeDelta) -> i64 {
    d.num_minutes()
}

#[test]
fn delays_double_from_five_minutes_up_to_an_hour() {
    let minutes: Vec<i64> = (1..=MAX_RETRIES + 2)
        .map(|n| retry_delay_secs(n) / 60)
        .collect();
    assert_eq!(minutes, [5, 10, 20, 40, 60, 60, 60]);
}

#[test]
fn attempt_zero_and_huge_attempts_stay_in_range() {
    assert_eq!(retry_delay_secs(0), 5 * 60);
    assert_eq!(retry_delay_secs(u32::MAX), 60 * 60);
}

#[test]
fn backoff_has_no_cap() {
    let waits: Vec<i64> = (1..=8)
        .map(|n| mins(next_try_at(Class::Network, n, t0(), None) - t0()))
        .collect();
    assert_eq!(waits, [5, 10, 20, 40, 60, 60, 60, 60]);
}

#[test]
fn usage_limit_waits_for_the_reset() {
    let class = Class::UsageLimit { resets_at: None };
    let reset = t0() + TimeDelta::hours(3);
    assert_eq!(
        next_try_at(class, 1, t0(), Some(UsageReset::five_hour(reset))),
        reset + TimeDelta::minutes(2)
    );
}

#[test]
fn a_reset_of_the_next_window_is_ignored() {
    let class = Class::UsageLimit { resets_at: None };
    let next_window = t0() + TimeDelta::hours(6);
    assert_eq!(
        next_try_at(class, 1, t0(), Some(UsageReset::five_hour(next_window))),
        t0() + TimeDelta::minutes(5)
    );
}

#[test]
fn a_day_window_reset_hours_away_is_waited_for() {
    // A Gemini daily quota spent in the morning lifts at the day's reset, 20 h later.
    let class = Class::UsageLimit { resets_at: None };
    let reset = t0() + TimeDelta::hours(20);
    assert_eq!(
        next_try_at(class, 1, t0(), Some(UsageReset::day(reset, true))),
        reset + TimeDelta::minutes(2)
    );
}

#[test]
fn a_reset_of_the_next_day_window_is_ignored() {
    let class = Class::UsageLimit { resets_at: None };
    let next_day = t0() + TimeDelta::hours(25);
    assert_eq!(
        next_try_at(class, 1, t0(), Some(UsageReset::day(next_day, true))),
        t0() + TimeDelta::minutes(5)
    );
}

const PER_MINUTE: &str =
    "RESOURCE_EXHAUSTED: Quota exceeded for quota metric 'requests per minute'";
const DAILY: &str = "You have exhausted your daily quota on this model.";

#[test]
fn a_day_reset_with_quota_left_is_kept_only_for_a_daily_quota_text() {
    // The day window resets in 20 h but the reading shows quota left: a per-minute limit or
    // an overload is not the day's quota, so it does not wait for the day reset.
    let left = UsageReset::day(t0() + TimeDelta::hours(20), false);
    for text in [PER_MINUTE, "429", "MODEL_CAPACITY_EXHAUSTED", ""] {
        assert_eq!(left.for_failure(text), None, "{text}");
    }
    // The failure itself names the day's quota: the reset holds, whatever the reading.
    assert_eq!(left.for_failure(DAILY), Some(left));
    assert_eq!(left.for_failure("reason: QUOTA_EXHAUSTED"), Some(left));
}

#[test]
fn a_spent_day_and_a_five_hour_reset_are_kept_for_any_failure() {
    let spent = UsageReset::day(t0() + TimeDelta::hours(20), true);
    assert_eq!(spent.for_failure(PER_MINUTE), Some(spent));
    // The 5-hour window keeps its behaviour from before T-736.
    let five = UsageReset::five_hour(t0() + TimeDelta::hours(3));
    assert_eq!(five.for_failure("429"), Some(five));
}

#[test]
fn a_gemini_per_minute_limit_with_quota_left_retries_on_the_back_off() {
    let class = Class::UsageLimit { resets_at: None };
    let left = UsageReset::day(t0() + TimeDelta::hours(20), false);
    assert_eq!(
        next_try_at(class, 1, t0(), left.for_failure(PER_MINUTE)),
        t0() + TimeDelta::minutes(5)
    );
}

#[test]
fn a_day_counts_as_spent_from_95_percent() {
    assert!(!day_spent(94.9));
    assert!(day_spent(95.0));
    assert!(day_spent(100.0));
}

#[test]
fn usage_limit_falls_back_in_order() {
    let text_reset = t0() + TimeDelta::hours(1);
    let class = Class::UsageLimit {
        resets_at: Some(text_reset.timestamp()),
    };
    // A stale reset from the board is ignored; the text's reset is used.
    let stale = t0() - TimeDelta::hours(1);
    assert_eq!(
        next_try_at(class, 1, t0(), Some(UsageReset::five_hour(stale))),
        text_reset + TimeDelta::minutes(2)
    );
    // Neither reset known: the plain backoff.
    let bare = Class::UsageLimit { resets_at: None };
    assert_eq!(
        next_try_at(bare, 1, t0(), None),
        t0() + TimeDelta::minutes(5)
    );
}

#[test]
fn still_failing_every_six_hours() {
    assert!(!note_due(
        t0(),
        t0() + TimeDelta::hours(5) + TimeDelta::minutes(59)
    ));
    assert!(note_due(t0(), t0() + TimeDelta::hours(6)));
}

#[test]
fn comment_texts() {
    let next = t0() + TimeDelta::minutes(5);
    assert_eq!(
        waiting_comment(Class::Network, "error connecting to api.github.com", next),
        "↻ waiting: network error — error connecting to api.github.com; next try 2026-12-11 10:05 UTC"
    );
    assert_eq!(
        try_comment(2, "API Error: 529 overloaded"),
        "↻ trying again (try 2) after: API Error: 529 overloaded"
    );
    assert_eq!(
        still_failing_comment(
            Class::ApiOutage,
            "API Error: 503",
            4,
            t0(),
            t0() + TimeDelta::minutes(60)
        ),
        "↻ still failing: API outage — API Error: 503; 4 tries since 2026-12-11 10:00 UTC; next try 2026-12-11 11:00 UTC"
    );
}

#[test]
fn error_line_in_comments_is_cut_to_200_chars() {
    let long = "é".repeat(250);
    let text = try_comment(1, &long);
    let line = text.strip_prefix("↻ trying again (try 1) after: ").unwrap();
    assert_eq!(line.chars().count(), 200);
}
