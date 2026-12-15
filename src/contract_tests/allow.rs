//! The allow list of the contract tests: every field where Kanbot intentionally answers
//! differently from the Python board (docs/BEHAVIOR.md), with the reason.

use super::diff::Allow;

/// Intentional differences from the Python board (docs/BEHAVIOR.md): every mismatch
/// below is expected, and a test fails when an entry stops being needed.
const AP: &str = "Kanbot reports `sync` and `dispatch` loops instead of `tick`, `check` and `main`";
const PROBLEM: &str = "Kanbot reports a project's autopilot problem (such as a missing KANBAN_GH_USER); the Python board had a built-in GitHub user";
const REDUCED: &str = "Kanbot's automation status is the pause flag and the version: no inbox, rule engine, event feed or webhooks";

/// T-517: new work waits while the machine is overloaded.
const LOAD: &str = "Kanbot holds new workers and reviews above a load limit and says so";

/// T-523: new work waits while the Claude usage is over a limit.
const USAGE: &str = "Kanbot reads the Claude usage, shows it and holds or slows new work on it";

/// T-623: the usage forecast may set the number of agents, up to a ceiling of its own.
const AUTO_AGENTS: &str = "Kanbot can let the usage forecast set the number of agents";

/// T-546: a project can top its Approved column up from agent-ready Backlog cards.
const REFILL: &str = "Kanbot projects carry the auto-refill switch and its minimum (A.1.8)";
const LAUNCHER: &str = "Kanbot projects carry the launcher that starts their workers (B.1.9)";
/// T-699: a project may push and review as its own GitHub account.
const GH_USER: &str =
    "Kanbot projects carry their own GitHub account, null for the default (B.1.9)";

/// The Python note named its LLM main agent; Kanbot's workers come from the autopilot.
const STATS_NOTE: &str = "the worker note names the autopilot instead of kanban-main";

pub(crate) const ALLOW: &[Allow] = &[
    Allow {
        fixture: "rest/stats.json",
        path: "$.body.totals.today.workers_started.note",
        reason: STATS_NOTE,
    },
    Allow {
        fixture: "rest/stats.json",
        path: "$.body.totals.7d.workers_started.note",
        reason: STATS_NOTE,
    },
    Allow {
        fixture: "rest/stats.json",
        path: "$.body.totals.30d.workers_started.note",
        reason: STATS_NOTE,
    },
    Allow {
        fixture: "rest/stats.json",
        path: "$.body.totals.all.workers_started.note",
        reason: STATS_NOTE,
    },
    Allow {
        fixture: "rest/stats.json",
        path: "$.body.projects[*].totals.today.workers_started.note",
        reason: STATS_NOTE,
    },
    Allow {
        fixture: "rest/stats.json",
        path: "$.body.projects[*].totals.7d.workers_started.note",
        reason: STATS_NOTE,
    },
    Allow {
        fixture: "rest/stats.json",
        path: "$.body.projects[*].totals.30d.workers_started.note",
        reason: STATS_NOTE,
    },
    Allow {
        fixture: "rest/stats.json",
        path: "$.body.projects[*].totals.all.workers_started.note",
        reason: STATS_NOTE,
    },
    Allow {
        fixture: "rest/stats.json",
        path: "$.body.review_tokens",
        reason: "Kanbot's stats list the cards whose reviews spent the most tokens in the last 24 h",
    },
    Allow {
        fixture: "rest/board-alpha.json",
        path: "$.body.tasks.blocked[*].blocked_reason",
        reason: "Kanbot's blocked cards carry why they are blocked (their latest move into Blocked)",
    },
    Allow {
        fixture: "rest/board-alpha.json",
        path: "$.body.tasks.testing[*].pr_url",
        reason: "Kanbot's cards with a PR link carry its URL, for the card's next-step line",
    },
    Allow {
        fixture: "rest/board.json",
        path: "$.body.project.auto_refill",
        reason: REFILL,
    },
    Allow {
        fixture: "rest/board.json",
        path: "$.body.project.refill_min",
        reason: REFILL,
    },
    Allow {
        fixture: "rest/board-alpha.json",
        path: "$.body.project.auto_refill",
        reason: REFILL,
    },
    Allow {
        fixture: "rest/board-alpha.json",
        path: "$.body.project.refill_min",
        reason: REFILL,
    },
    Allow {
        fixture: "rest/projects.json",
        path: "$.body.projects[*].auto_refill",
        reason: REFILL,
    },
    Allow {
        fixture: "rest/projects.json",
        path: "$.body.projects[*].refill_min",
        reason: REFILL,
    },
    Allow {
        fixture: "rest/projects-archived.json",
        path: "$.body.projects[*].auto_refill",
        reason: REFILL,
    },
    Allow {
        fixture: "rest/projects-archived.json",
        path: "$.body.projects[*].refill_min",
        reason: REFILL,
    },
    Allow {
        fixture: "mcp/01-projects.json",
        path: "$.response.data.projects[*].auto_refill",
        reason: REFILL,
    },
    Allow {
        fixture: "mcp/01-projects.json",
        path: "$.response.data.projects[*].refill_min",
        reason: REFILL,
    },
    Allow {
        fixture: "rest/board.json",
        path: "$.body.project.launcher",
        reason: LAUNCHER,
    },
    Allow {
        fixture: "rest/board-alpha.json",
        path: "$.body.project.launcher",
        reason: LAUNCHER,
    },
    Allow {
        fixture: "rest/projects.json",
        path: "$.body.projects[*].launcher",
        reason: LAUNCHER,
    },
    Allow {
        fixture: "rest/projects-archived.json",
        path: "$.body.projects[*].launcher",
        reason: LAUNCHER,
    },
    Allow {
        fixture: "mcp/01-projects.json",
        path: "$.response.data.projects[*].launcher",
        reason: LAUNCHER,
    },
    Allow {
        fixture: "rest/board.json",
        path: "$.body.project.gh_user",
        reason: GH_USER,
    },
    Allow {
        fixture: "rest/board-alpha.json",
        path: "$.body.project.gh_user",
        reason: GH_USER,
    },
    Allow {
        fixture: "rest/projects.json",
        path: "$.body.projects[*].gh_user",
        reason: GH_USER,
    },
    Allow {
        fixture: "rest/projects-archived.json",
        path: "$.body.projects[*].gh_user",
        reason: GH_USER,
    },
    Allow {
        fixture: "mcp/01-projects.json",
        path: "$.response.data.projects[*].gh_user",
        reason: GH_USER,
    },
    Allow {
        fixture: "rest/projects.json",
        path: "$.body.projects[*].problem",
        reason: PROBLEM,
    },
    Allow {
        fixture: "rest/projects-archived.json",
        path: "$.body.projects[*].problem",
        reason: PROBLEM,
    },
    Allow {
        fixture: "rest/autopilot-status.json",
        path: "$.body.dispatch",
        reason: AP,
    },
    Allow {
        fixture: "rest/autopilot-status.json",
        path: "$.body.paused",
        reason: "Kanbot also reports the automation pause flag here",
    },
    Allow {
        fixture: "rest/settings.json",
        path: "$.body.max_load",
        reason: LOAD,
    },
    Allow {
        fixture: "rest/agents.json",
        path: "$.body.hold",
        reason: LOAD,
    },
    Allow {
        fixture: "rest/agents.json",
        path: "$.body.usage",
        reason: USAGE,
    },
    Allow {
        fixture: "rest/settings.json",
        path: "$.body.usage_hold_5h",
        reason: USAGE,
    },
    Allow {
        fixture: "rest/settings.json",
        path: "$.body.usage_hold_week",
        reason: USAGE,
    },
    Allow {
        fixture: "rest/settings.json",
        path: "$.body.usage_pace",
        reason: USAGE,
    },
    Allow {
        fixture: "rest/settings.json",
        path: "$.body.auto_agents",
        reason: AUTO_AGENTS,
    },
    Allow {
        fixture: "rest/settings.json",
        path: "$.body.auto_agents_max",
        reason: AUTO_AGENTS,
    },
    Allow {
        fixture: "rest/settings.json",
        path: "$.body.auto_update",
        reason: "Kanbot can update itself when idle and behind main",
    },
    Allow {
        fixture: "rest/agents.json",
        path: "$.body.main",
        reason: "Kanbot has no main agent: it dispatches workers directly",
    },
    Allow {
        fixture: "rest/autopilot-status.json",
        path: "$.body.tick",
        reason: AP,
    },
    Allow {
        fixture: "rest/autopilot-status.json",
        path: "$.body.check",
        reason: AP,
    },
    Allow {
        fixture: "rest/autopilot-status.json",
        path: "$.body.main",
        reason: AP,
    },
    Allow {
        fixture: "rest/automation-status.json",
        path: "$.body.version",
        reason: "the two boards have their own version numbers",
    },
    Allow {
        fixture: "rest/automation-status.json",
        path: "$.body.inbox",
        reason: REDUCED,
    },
    Allow {
        fixture: "rest/automation-status.json",
        path: "$.body.events",
        reason: REDUCED,
    },
    Allow {
        fixture: "rest/automation-status.json",
        path: "$.body.webhooks",
        reason: REDUCED,
    },
    Allow {
        fixture: "rest/automation-status.json",
        path: "$.body.paused",
        reason: REDUCED,
    },
    Allow {
        fixture: "rest/automation-status.json",
        path: "$.body.rules.running",
        reason: REDUCED,
    },
    Allow {
        fixture: "rest/automation-status.json",
        path: "$.body.rules.interval_sec",
        reason: REDUCED,
    },
    Allow {
        fixture: "rest/automation-status.json",
        path: "$.body.rules.rules_file",
        reason: REDUCED,
    },
    Allow {
        fixture: "rest/automation-status.json",
        path: "$.body.rules.rules_loaded",
        reason: REDUCED,
    },
    Allow {
        fixture: "rest/automation-status.json",
        path: "$.body.rules.last_run_at",
        reason: REDUCED,
    },
    Allow {
        fixture: "rest/automation-status.json",
        path: "$.body.rules.last_run_actions",
        reason: REDUCED,
    },
    Allow {
        fixture: "rest/automation-status.json",
        path: "$.body.rules.last_reactive",
        reason: REDUCED,
    },
    Allow {
        fixture: "rest/automation-status.json",
        path: "$.body.rules.last_errors",
        reason: REDUCED,
    },
    Allow {
        fixture: "rest/automation-status.json",
        path: "$.body.rules.config_mtime",
        reason: REDUCED,
    },
    Allow {
        fixture: "rest/automation-status.json",
        path: "$.body.rules.commands",
        reason: REDUCED,
    },
];
