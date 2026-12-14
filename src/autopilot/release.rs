//! Releasing the workers whose card is finished (docs/BEHAVIOR.md, A.1.6, "Auto-release").

use super::{Ctx, es};
use crate::domain::actor::SYNC_RELEASER;
use crate::domain::time::now_iso;
use crate::domain::time::parse_iso;
use crate::domain::worker::WorkerState;
use crate::store::tasks::{self, Task};
use crate::store::{agent_status, worker_ops, workers};
use chrono::{DateTime, Utc};

/// A worker whose card sits in `testing` without a PR keeps its slot this long after the
/// move, then goes if its agent is idle or gone.
pub const IDLE_TESTING_GRACE_SECS: i64 = 600;

/// The card has a `pr` link with a value.
pub fn has_pr_link(card: &Task) -> bool {
    card.links
        .iter()
        .any(|l| l.type_ == "pr" && !l.value.is_empty())
}

/// A worker that no longer works: its agent is idle or gone (no status row counts as gone).
pub fn agent_is_waiting(agent_state: Option<&str>) -> bool {
    matches!(agent_state.unwrap_or("gone"), "idle" | "gone")
}

/// The release state of a card's worker, `None` while it may still be working: `testing`
/// counts as done with a PR link, or without one once the agent (`agent_state`, its
/// status) has been idle or gone for the grace period after the move; `blocked` stays
/// blocked; `uat`, `done` and `cancelled` are done.
pub fn finished_state(
    card: &Task,
    agent_state: Option<&str>,
    now: DateTime<Utc>,
) -> Option<WorkerState> {
    match card.status.as_str() {
        "testing" => (has_pr_link(card) || waited_in_testing(card, agent_state, now))
            .then_some(WorkerState::Done),
        "blocked" => Some(WorkerState::Blocked),
        "uat" | "done" | "cancelled" => Some(WorkerState::Done),
        _ => None,
    }
}

fn waited_in_testing(card: &Task, agent_state: Option<&str>, now: DateTime<Utc>) -> bool {
    agent_is_waiting(agent_state)
        && parse_iso(&card.moved_at)
            .is_some_and(|t| (now - t).num_seconds() >= IDLE_TESTING_GRACE_SECS)
}

/// Release every running worker whose card is finished, `released_by` `kanban-sync`. A
/// card that cannot be read keeps its worker. Each row is read and released in one
/// transaction. Returns `(card id, state)` for the rows released.
pub fn release_finished(ctx: &Ctx) -> Result<Vec<(String, WorkerState)>, String> {
    let running = ctx.store.read(workers::running).map_err(es)?;
    let mut released = Vec::new();
    for w in running {
        let done = ctx.store.write(|tx| {
            let Some(card) = tasks::get(tx, &ctx.att_dir, &w.task_id, Some(0))? else {
                return Ok(None);
            };
            let agent = agent_status::get(tx, &w.task_id)?;
            let agent = agent.as_ref().map(|a| a.state.as_str());
            let Some(state) = finished_state(&card, agent, Utc::now()) else {
                return Ok(None);
            };
            let ok = worker_ops::release(tx, w.id, state, SYNC_RELEASER, &now_iso())?;
            Ok(ok.then_some(state))
        });
        match done {
            Ok(Some(state)) => released.push((w.task_id.clone(), state)),
            Ok(None) => {}
            Err(e) => tracing::warn!(
                "sync: {}: cannot read the card, worker kept: {e}",
                w.task_id
            ),
        }
    }
    Ok(released)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::autopilot::testutil::Fixture;
    use crate::store::task_ops;
    use chrono::Utc;

    #[test]
    fn release_rules_by_card_status() {
        let f = Fixture::new();
        let cases = [
            ("blocked", WorkerState::Blocked),
            ("uat", WorkerState::Done),
            ("done", WorkerState::Done),
            ("cancelled", WorkerState::Done),
        ];
        for (status, want) in cases {
            let id = f.card(status, status);
            let w = f.worker(&id, "default", WorkerState::Running, Some("/wt"));
            let out = release_finished(&f.ctx).unwrap();
            assert_eq!(out, [(id.clone(), want)], "{status}");
            let row = f.worker_row(w);
            assert_eq!(row.state, want);
            assert_eq!(row.released_by.as_deref(), Some("kanban-sync"));
            assert!(row.ended.is_some());
        }
    }

    #[test]
    fn testing_needs_a_pr_link_and_working_cards_keep_their_worker() {
        let f = Fixture::new();
        let testing = f.card("t", "testing");
        let working = f.card("w", "in_progress");
        let w1 = f.worker(&testing, "default", WorkerState::Running, None);
        let w2 = f.worker(&working, "default", WorkerState::Running, None);
        assert!(release_finished(&f.ctx).unwrap().is_empty());
        f.ctx
            .store
            .write(|tx| task_ops::add_link(tx, &testing, "pr", "https://github.com/o/r/pull/1"))
            .unwrap();
        let out = release_finished(&f.ctx).unwrap();
        assert_eq!(out, [(testing, WorkerState::Done)]);
        assert_eq!(f.worker_row(w1).state, WorkerState::Done);
        assert_eq!(f.worker_row(w2).state, WorkerState::Running);
    }

    /// Card `id` moved to its column `mins` minutes ago, its agent in `agent` (None: no row).
    fn aged(f: &Fixture, id: &str, mins: i64, agent: Option<&str>) {
        let at = crate::domain::time::format_iso(Utc::now() - chrono::Duration::minutes(mins));
        f.ctx
            .store
            .write(|tx| {
                tx.execute("UPDATE tasks SET moved_at=?1 WHERE id=?2", [&at, id])?;
                if let Some(state) = agent {
                    let new = agent_status::NewAgentStatus {
                        state: state.into(),
                        ci: "none".into(),
                        ..Default::default()
                    };
                    agent_status::set(tx, id, &new, "agent:kanban-sync")?;
                }
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn testing_without_a_pr_frees_the_slot_of_an_idle_or_gone_agent_after_the_grace() {
        for agent in [Some("idle"), Some("gone"), None] {
            let f = Fixture::new();
            let id = f.card("t", "testing");
            let w = f.worker(&id, "default", WorkerState::Running, Some("/wt"));
            aged(&f, &id, 11, agent);
            let out = release_finished(&f.ctx).unwrap();
            assert_eq!(out, [(id.clone(), WorkerState::Done)], "{agent:?}");
            let row = f.worker_row(w);
            assert_eq!(row.released_by.as_deref(), Some("kanban-sync"));
            assert_eq!(f.status(&id), "testing", "the card stays in Testing");
        }
    }

    #[test]
    fn testing_without_a_pr_keeps_a_working_or_recent_worker() {
        for (mins, agent) in [
            (60, Some("working")),
            (60, Some("question")),
            (60, Some("approval")),
            (60, Some("unknown")),
            (5, Some("idle")),
            (5, Some("gone")),
            (5, None),
        ] {
            let f = Fixture::new();
            let id = f.card("t", "testing");
            let w = f.worker(&id, "default", WorkerState::Running, Some("/wt"));
            aged(&f, &id, mins, agent);
            assert!(
                release_finished(&f.ctx).unwrap().is_empty(),
                "{mins} {agent:?}"
            );
            assert_eq!(f.worker_row(w).state, WorkerState::Running);
        }
    }

    #[test]
    fn testing_with_a_pr_is_released_at_once_whatever_the_agent() {
        let f = Fixture::new();
        let id = f.card("t", "testing");
        let w = f.worker(&id, "default", WorkerState::Running, Some("/wt"));
        aged(&f, &id, 1, Some("working"));
        f.ctx
            .store
            .write(|tx| task_ops::add_link(tx, &id, "pr", "https://github.com/o/r/pull/1"))
            .unwrap();
        assert_eq!(release_finished(&f.ctx).unwrap().len(), 1);
        assert_eq!(f.worker_row(w).state, WorkerState::Done);
    }

    #[test]
    fn a_released_testing_card_moved_back_to_work_reopens_its_worker() {
        let f = Fixture::new();
        let id = f.card("t", "testing");
        let w = f.worker(&id, "default", WorkerState::Running, Some("/wt"));
        aged(&f, &id, 30, Some("idle"));
        release_finished(&f.ctx).unwrap();
        assert_eq!(f.worker_row(w).state, WorkerState::Done);
        f.ctx
            .store
            .write(|tx| task_ops::move_to(tx, &id, "in_progress", "tester", None, None, None))
            .unwrap();
        let back = crate::autopilot::reopen::reopen_returned(&f.ctx).unwrap();
        assert_eq!(back, [id]);
        assert_eq!(f.worker_row(w).state, WorkerState::Running);
    }

    #[test]
    fn approved_and_backlog_are_left_to_the_dispatcher() {
        let f = Fixture::new();
        for s in ["approved", "backlog", "analyst"] {
            let id = f.card(s, s);
            f.worker(&id, "default", WorkerState::Running, None);
        }
        assert!(release_finished(&f.ctx).unwrap().is_empty());
    }
}
