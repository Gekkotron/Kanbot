//! Board-wide settings: ints stored as text in the `settings` table (docs/BEHAVIOR.md,
//! B.1.4 and A.1.1).

/// Every key the board reads from `settings`. Rows with other keys are ignored.
pub const SETTINGS_KEYS: [&str; 12] = [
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
    "auto_agents",
    "auto_agents_max",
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
    /// Let the usage forecast set the number of agents, between 1 and `auto_agents_max`
    /// (implies the pace rule; `max_workers_total` and the per-project default no longer apply).
    pub auto_agents: bool,
    /// The ceiling of the agent cap while `auto_agents` is on.
    pub auto_agents_max: i64,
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
            auto_agents: false,
            auto_agents_max: 8,
        }
    }

    /// The most agents (workers and reviews) that may run: `auto_agents_max` while auto
    /// agents are on, else `max_workers_total`.
    pub fn agent_ceiling(&self) -> i64 {
        if self.auto_agents {
            self.auto_agents_max
        } else {
            self.max_workers_total
        }
    }

    /// The agent cap before the forecast has an estimate: the manual total, kept under the
    /// auto ceiling while auto agents are on.
    pub fn agent_start(&self) -> i64 {
        if self.auto_agents {
            self.max_workers_total.min(self.auto_agents_max)
        } else {
            self.max_workers_total
        }
    }

    /// The per-project cap of a project without its own `max_workers`.
    pub fn project_default_cap(&self) -> i64 {
        if self.auto_agents {
            self.auto_agents_max
        } else {
            self.max_workers_per_project
        }
    }

    /// The usage rules these settings ask for.
    pub fn usage_limits(&self) -> super::usage::Limits {
        super::usage::Limits {
            hold_5h: self.usage_hold_5h,
            hold_week: self.usage_hold_week,
            pace: self.usage_pace || self.auto_agents,
            start: self.auto_agents.then(|| self.agent_start()),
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
            "auto_agents" => self.auto_agents = n != 0,
            "auto_agents_max" => self.auto_agents_max = n,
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
                pace: false,
                start: None,
            }
        );
    }

    #[test]
    fn auto_agents_defaults_off() {
        let s = Settings::defaults(None);
        assert!(!s.auto_agents);
        assert_eq!(s.auto_agents_max, 8);
        assert_eq!(s.agent_ceiling(), 4);
        assert_eq!(s.agent_start(), 4);
        assert_eq!(s.project_default_cap(), 2);
        assert_eq!(s.usage_limits().start, None);
    }

    #[test]
    fn auto_agents_on_sets_ceiling_start_and_pace() {
        let mut s = Settings::defaults(None);
        s.apply("auto_agents", "1");
        s.apply("auto_agents_max", "8");
        s.apply("usage_pace", "0");
        assert_eq!(s.agent_ceiling(), 8);
        assert_eq!(s.agent_start(), 4);
        assert_eq!(s.project_default_cap(), 8);
        let l = s.usage_limits();
        assert!(l.pace);
        assert_eq!(l.start, Some(4));
    }

    #[test]
    fn auto_agents_max_below_total_caps_the_start() {
        let mut s = Settings::defaults(None);
        s.apply("auto_agents", "1");
        s.apply("auto_agents_max", "3");
        assert_eq!(s.agent_ceiling(), 3);
        assert_eq!(s.agent_start(), 3);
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
