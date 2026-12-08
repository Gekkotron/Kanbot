//! The schedule of automatic retries after a restart or a transient failure
//! (docs/BEHAVIOR.md, A.1.8 step 5 and A.2.7): at most [`MAX_RETRIES`] per episode, each one
//! waiting longer than the one before so a card that keeps failing does not flood the board.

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

#[cfg(test)]
mod tests {
    use super::*;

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
}
