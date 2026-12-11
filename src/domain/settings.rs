//! Board-wide settings: ints stored as text in the `settings` table (docs/BEHAVIOR.md,
//! B.1.4 and A.1.1).

/// Every key the board reads from `settings`. Rows with other keys are ignored.
pub const SETTINGS_KEYS: [&str; 10] = [
    "max_workers_total",
    "max_workers_per_project",
    "max_reviewers",
    "max_load",
    "usage_hold_5h",
    "usage_hold_week",
    "usage_pace",
    "autopilot_enabled",
    "automation_paused",
    "auto_update",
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
    /// Hold new work at this 5-hour usage percent; 0 is off (`crate::usage`).
    pub usage_hold_5h: i64,
    /// Hold new work at this weekly usage percent; 0 is off.
    pub usage_hold_week: i64,
    /// Cap the agents so the usage lands on the hold at the reset (the forecast controller).
    pub usage_pace: bool,
    pub autopilot_enabled: bool,
    pub automation_paused: bool,
    /// Update kanbot by itself when it runs behind `origin/main` and nothing runs
    /// (`crate::selfupdate::auto`).
    pub auto_update: bool,
}

impl Settings {
    /// Defaults, given the raw `KANBAN_REVIEW_MAX_CONCURRENT` value.
    pub fn defaults(review_max_concurrent: Option<&str>) -> Self {
        Settings {
            max_workers_total: 4,
            max_workers_per_project: 2,
            max_reviewers: review_limit(review_max_concurrent),
            max_load: None,
            usage_hold_5h: 90,
            usage_hold_week: 98,
            usage_pace: true,
            autopilot_enabled: false,
            automation_paused: false,
            auto_update: false,
        }
    }

    /// The usage rules these settings ask for.
    pub fn usage_limits(&self) -> super::usage::Limits {
        super::usage::Limits {
            hold_5h: self.usage_hold_5h,
            hold_week: self.usage_hold_week,
            pace: self.usage_pace,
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
            "usage_hold_5h" => self.usage_hold_5h = n,
            "usage_hold_week" => self.usage_hold_week = n,
            "usage_pace" => self.usage_pace = n != 0,
            "autopilot_enabled" => self.autopilot_enabled = n != 0,
            "automation_paused" => self.automation_paused = n != 0,
            "auto_update" => self.auto_update = n != 0,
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
        assert_eq!(
            (s.usage_hold_5h, s.usage_hold_week, s.usage_pace),
            (90, 98, true)
        );
        assert!(!s.autopilot_enabled);
        assert!(!s.automation_paused);
        assert!(!s.auto_update);
    }

    #[test]
    fn auto_update_row_turns_it_on() {
        let mut s = Settings::defaults(None);
        s.apply("auto_update", "1");
        assert!(s.auto_update);
        s.apply("auto_update", "0");
        assert!(!s.auto_update);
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
    fn usage_rows_override_the_defaults() {
        let mut s = Settings::defaults(None);
        s.apply("usage_hold_5h", "0");
        s.apply("usage_hold_week", "75");
        s.apply("usage_pace", "0");
        assert_eq!(
            s.usage_limits(),
            crate::domain::usage::Limits {
                hold_5h: 0,
                hold_week: 75,
                pace: false
            }
        );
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
