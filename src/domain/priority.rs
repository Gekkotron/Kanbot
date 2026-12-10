//! Card priority and size, project priority, and the ranks the dispatcher sorts by
//! (docs/BEHAVIOR.md, B.1.4 and A.1.6).

use super::Invalid;
use super::pyrepr::{repr_list, repr_str};

pub const PRIORITIES: [&str; 4] = ["critical", "high", "normal", "low"];
pub const SIZES: [&str; 4] = ["S", "M", "L", "XL"];
pub const PROJECT_PRIORITIES: [&str; 3] = ["high", "normal", "low"];

/// Card priority: trimmed, lowercased; `"medium"` means `"normal"`.
pub fn parse_priority(value: &str) -> Result<&'static str, Invalid> {
    let key = value.trim().to_lowercase();
    if key == "medium" {
        return Ok("normal");
    }
    PRIORITIES
        .iter()
        .find(|p| **p == key)
        .copied()
        .ok_or_else(|| {
            Invalid(format!(
                "unknown priority: {}; valid: {}",
                repr_str(value),
                PRIORITIES.join(", ")
            ))
        })
}

/// Card size: trimmed, uppercased. Kanbot: a blank size is `""`, a card not sized yet (its
/// worker sizes it during analysis).
pub fn parse_size(value: &str) -> Result<&'static str, Invalid> {
    let key = value.trim().to_uppercase();
    if key.is_empty() {
        return Ok("");
    }
    SIZES.iter().find(|s| **s == key).copied().ok_or_else(|| {
        Invalid(format!(
            "unknown size: {}; valid: {}",
            repr_str(value),
            SIZES.join(", ")
        ))
    })
}

/// Project priority: exact match, no normalization.
pub fn parse_project_priority(value: &str) -> Result<&'static str, Invalid> {
    PROJECT_PRIORITIES
        .iter()
        .find(|p| **p == value)
        .copied()
        .ok_or_else(|| {
            Invalid(format!(
                "priority must be one of {}, got {}",
                repr_list(&PROJECT_PRIORITIES),
                repr_str(value)
            ))
        })
}

/// Pick-order rank of a card priority: critical 0, high 1, normal 2, low 3; unknown 2.
pub fn card_rank(priority: &str) -> u8 {
    match priority {
        "critical" => 0,
        "high" => 1,
        "low" => 3,
        _ => 2,
    }
}

/// Pick-order rank of a project priority: high 0, normal 1, low 2; anything else is
/// normal.
pub fn project_rank(priority: &str) -> u8 {
    match priority {
        "high" => 0,
        "low" => 2,
        _ => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn priorities_are_case_insensitive_and_medium_is_normal() {
        assert_eq!(parse_priority(" HIGH "), Ok("high"));
        assert_eq!(parse_priority("Medium"), Ok("normal"));
        assert_eq!(parse_priority("critical"), Ok("critical"));
    }

    #[test]
    fn unknown_priority_text() {
        assert_eq!(
            parse_priority("urgent").unwrap_err().0,
            "unknown priority: 'urgent'; valid: critical, high, normal, low"
        );
    }

    #[test]
    fn sizes_are_uppercased() {
        assert_eq!(parse_size("xl"), Ok("XL"));
        assert_eq!(parse_size(" s"), Ok("S"));
        assert_eq!(
            parse_size("XXL").unwrap_err().0,
            "unknown size: 'XXL'; valid: S, M, L, XL"
        );
    }

    #[test]
    fn a_blank_size_means_not_sized_yet() {
        assert_eq!(parse_size(""), Ok(""));
        assert_eq!(parse_size("  "), Ok(""));
    }

    #[test]
    fn project_priority_is_exact() {
        assert_eq!(parse_project_priority("high"), Ok("high"));
        assert_eq!(
            parse_project_priority("High").unwrap_err().0,
            "priority must be one of ['high', 'normal', 'low'], got 'High'"
        );
    }

    #[test]
    fn ranks() {
        assert_eq!(card_rank("critical"), 0);
        assert_eq!(card_rank("high"), 1);
        assert_eq!(card_rank("normal"), 2);
        assert_eq!(card_rank("weird"), 2);
        assert_eq!(card_rank("low"), 3);
        assert_eq!(project_rank("high"), 0);
        assert_eq!(project_rank("normal"), 1);
        assert_eq!(project_rank("other"), 1);
        assert_eq!(project_rank("low"), 2);
    }
}
