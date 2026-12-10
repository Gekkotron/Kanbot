//! Board-wide settings: ints stored as text in the `settings` table (docs/BEHAVIOR.md,
//! B.1.4 and A.1.1).

/// Every key the board reads from `settings`. Rows with other keys are ignored.
pub const SETTINGS_KEYS: [&str; 6] = [
    "max_workers_total",
    "max_workers_per_project",
    "max_reviewers",
    "max_load",
    "autopilot_enabled",
    "automation_paused",
];

/// The settings with defaults filled in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    pub max_workers_total: i64,
    pub max_workers_per_project: i64,
    pub max_reviewers: i64,
    /// The 1-minute load average above which no new worker or review starts; 0 is off.
    /// `None` (no row) means the default, twice the CPU count (`crate::load`).
    pub max_load: Option<i64>,
    pub autopilot_enabled: bool,
    pub automation_paused: bool,
}

impl Settings {
    /// Defaults, given the raw `KANBAN_REVIEW_MAX_CONCURRENT` value.
    pub fn defaults(review_max_concurrent: Option<&str>) -> Self {
        Settings {
            max_workers_total: 4,
            max_workers_per_project: 2,
            max_reviewers: review_limit(review_max_concurrent),
            max_load: None,
            autopilot_enabled: false,
            automation_paused: false,
        }
    }

    /// Apply one stored row. Unknown keys and values that are not ints are ignored.
    pub fn apply(&mut self, key: &str, value: &str) {
        let Ok(n) = value.trim().parse::<i64>() else {
            return;
        };
        match key {
            "max_workers_total" => self.max_workers_total = n,
            "max_workers_per_project" => self.max_workers_per_project = n,
            "max_reviewers" => self.max_reviewers = n,
            "max_load" => self.max_load = Some(n),
            "autopilot_enabled" => self.autopilot_enabled = n != 0,
            "automation_paused" => self.automation_paused = n != 0,
            _ => {}
        }
    }
}

/// `KANBAN_REVIEW_MAX_CONCURRENT` read leniently: unset or junk -> 1, clamped to 1..=20.
pub fn review_limit(raw: Option<&str>) -> i64 {
    let n = match raw.map(str::trim) {
        None | Some("") => 1,
        Some(s) => s.parse::<i64>().unwrap_or(1),
    };
    n.clamp(1, 20)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults() {
        let s = Settings::defaults(None);
        assert_eq!(s.max_workers_total, 4);
        assert_eq!(s.max_workers_per_project, 2);
        assert_eq!(s.max_reviewers, 1);
        assert_eq!(s.max_load, None);
        assert!(!s.autopilot_enabled);
        assert!(!s.automation_paused);
    }

    #[test]
    fn max_load_row_overrides_the_default() {
        let mut s = Settings::defaults(None);
        s.apply("max_load", "0");
        assert_eq!(s.max_load, Some(0));
        s.apply("max_load", "24");
        assert_eq!(s.max_load, Some(24));
    }

    #[test]
    fn review_limit_is_lenient_and_clamped() {
        assert_eq!(review_limit(Some("3")), 3);
        assert_eq!(review_limit(Some("junk")), 1);
        assert_eq!(review_limit(Some("")), 1);
        assert_eq!(review_limit(Some("0")), 1);
        assert_eq!(review_limit(Some("99")), 20);
    }

    #[test]
    fn rows_override_defaults() {
        let mut s = Settings::defaults(None);
        s.apply("max_workers_total", "6");
        s.apply("autopilot_enabled", "1");
        s.apply("automation_paused", "1");
        s.apply("unknown", "5");
        s.apply("max_reviewers", "x");
        assert_eq!(s.max_workers_total, 6);
        assert!(s.autopilot_enabled);
        assert!(s.automation_paused);
        assert_eq!(s.max_reviewers, 1);
    }
}
