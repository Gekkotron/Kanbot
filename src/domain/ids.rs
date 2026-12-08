//! Card ids: `T-001` ... `T-999`, then `T-1000` (docs/BEHAVIOR.md, B.1.3).

use super::Invalid;

/// The id for counter value `n`: at least three digits.
pub fn format_task_id(n: u64) -> String {
    format!("T-{n:03}")
}

/// The counter stored in `meta.next_id` (TEXT int); a missing row means 1.
pub fn parse_counter(raw: Option<&str>) -> Result<u64, Invalid> {
    match raw {
        None => Ok(1),
        Some(s) => s
            .trim()
            .parse()
            .map_err(|_| Invalid(format!("meta.next_id is not a number: {s}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_zero_padded_to_three_digits_then_widen() {
        assert_eq!(format_task_id(1), "T-001");
        assert_eq!(format_task_id(42), "T-042");
        assert_eq!(format_task_id(999), "T-999");
        assert_eq!(format_task_id(1000), "T-1000");
    }

    #[test]
    fn counter_defaults_to_one() {
        assert_eq!(parse_counter(None), Ok(1));
        assert_eq!(parse_counter(Some("365")), Ok(365));
        assert!(parse_counter(Some("x")).is_err());
    }
}
