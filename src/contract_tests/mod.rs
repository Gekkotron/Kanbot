//! Contract tests: Kanbot answers the same questions as the Python board, on the same
//! fixture database, field by field. The recorded answers live in
//! `tests/contract/fixtures/`; `scripts/record_contract.py` re-records them.
//!
//! Known intentional differences are listed in [`ALLOW`]. One more is not a field
//! difference and is kept out of the recorded calls: a tool called with an unknown or
//! mistyped argument fails in the Python board as a pydantic `isError` result, and in
//! Kanbot as a `{"ok":false,"error":...}` envelope with the same text.

mod coverage;
mod diff;
mod mcp;
mod rest;
mod routes;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::store::Store;
use diff::{Allow, Ctx};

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

pub(crate) fn contract_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/contract")
}

pub(crate) fn read_json(path: &Path) -> Value {
    let text = fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

pub(crate) fn seed_sql() -> String {
    fs::read_to_string(contract_dir().join("seed.sql")).expect("tests/contract/seed.sql")
}

/// Load the fixture board's seed into a freshly created store.
pub(crate) fn seed(store: &Store) {
    let sql = seed_sql();
    store
        .write(|tx| {
            tx.execute_batch(&sql)?;
            Ok(())
        })
        .expect("seed the fixture board");
}

pub(crate) fn ctx() -> Ctx {
    Ctx::new(&seed_sql())
}

/// Fail with every mismatch not on the allow list; the allow list must be fully used by
/// the fixtures in `names` (those it names).
pub(crate) fn assert_matches(
    fixture: &str,
    expected: &Value,
    actual: &Value,
    used: &mut BTreeSet<usize>,
    failures: &mut Vec<String>,
) {
    let found = diff::diff(&ctx(), expected, actual);
    for line in diff::unexpected(fixture, found, ALLOW, used) {
        failures.push(format!("{fixture} {line}"));
    }
}

/// Entries of [`ALLOW`] for `prefix` fixtures that nothing used.
pub(crate) fn stale_allowances(prefix: &str, used: &BTreeSet<usize>) -> Vec<String> {
    ALLOW
        .iter()
        .enumerate()
        .filter(|(i, a)| a.fixture.starts_with(prefix) && !used.contains(i))
        .map(|(_, a)| format!("{} {} ({})", a.fixture, a.path, a.reason))
        .collect()
}

/// Replace the temp dir of the board under test by the placeholders of the recording.
pub(crate) fn localize(actual: &Value, tmp: &Path) -> Value {
    let tmp = tmp.to_string_lossy();
    let text = actual
        .to_string()
        .replace(
            &format!("{tmp}/attachments"),
            "/srv/example/scratch/data/attachments",
        )
        .replace(
            &format!("{tmp}/tasks.db"),
            "/srv/example/scratch/fixture.db",
        );
    serde_json::from_str(&text).expect("still JSON")
}
