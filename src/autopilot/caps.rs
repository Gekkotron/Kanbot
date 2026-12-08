//! Worker caps, pick order and the hold rule (docs/BEHAVIOR.md, A.1.6). Pure: the
//! dispatcher gathers the numbers, these functions decide.

use std::collections::HashMap;

use crate::domain::priority::{card_rank, project_rank};

/// The built-in caps, used when the settings cannot be read.
pub const FALLBACK_TOTAL: i64 = 4;
pub const FALLBACK_PER_PROJECT: i64 = 2;

/// Board-wide caps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Caps {
    pub total: i64,
    /// The per-project cap of a project with no override.
    pub per_project: i64,
}

impl Default for Caps {
    fn default() -> Self {
        Caps {
            total: FALLBACK_TOTAL,
            per_project: FALLBACK_PER_PROJECT,
        }
    }
}

impl Caps {
    /// A project's cap: its own `max_workers` when set, else the board default.
    pub fn for_project(&self, max_workers: Option<i64>) -> i64 {
        max_workers.unwrap_or(self.per_project)
    }
}

/// An Approved card waiting for a worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub project_id: String,
    /// The project's priority: `high`, `normal` or `low`.
    pub project_priority: String,
    pub card_id: String,
    pub title: String,
    pub priority: String,
    pub moved_at: String,
}

/// Pick order: project priority, then card priority, then oldest `moved_at` (an empty one
/// first). The sort is stable, so equal cards keep their column order.
pub fn sort_queue(queue: &mut [Candidate]) {
    queue.sort_by(|a, b| {
        (
            project_rank(&a.project_priority),
            card_rank(&a.priority),
            &a.moved_at,
        )
            .cmp(&(
                project_rank(&b.project_priority),
                card_rank(&b.priority),
                &b.moved_at,
            ))
    });
}

/// The high-priority projects a claim on `project` must leave a slot for: the `candidates`
/// (high-priority projects with Approved cards and a usable repo) that run no worker.
/// Empty when `project` is itself one of them: they compete on pick order.
pub fn held_slots(
    project: &str,
    running_by_project: &HashMap<String, i64>,
    candidates: &[String],
) -> Vec<String> {
    let waiting: Vec<String> = candidates
        .iter()
        .filter(|p| running_by_project.get(*p).copied().unwrap_or(0) == 0)
        .cloned()
        .collect();
    if waiting.iter().any(|p| p == project) {
        Vec::new()
    } else {
        waiting
    }
}

/// Why a claim is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The board-wide cap is reached: nothing more can start anywhere.
    Total(String),
    /// The project's cap is reached, or its slot is held for a high-priority project.
    Project(String),
}

impl Refusal {
    pub fn text(&self) -> &str {
        match self {
            Refusal::Total(t) | Refusal::Project(t) => t,
        }
    }
}

/// The claim algorithm without its I/O: refuse when the board is full, the project is
/// full, or the free slots are held for waiting high-priority projects. Never stops a
/// running worker.
pub fn check_claim(
    caps: &Caps,
    project: &str,
    project_cap: i64,
    running_total: i64,
    running_in_project: i64,
    held: &[String],
) -> Result<(), Refusal> {
    if running_total >= caps.total {
        return Err(Refusal::Total(format!(
            "no slot: {running_total}/{} workers running across all projects",
            caps.total
        )));
    }
    if running_in_project >= project_cap {
        return Err(Refusal::Project(format!(
            "no slot: {running_in_project}/{project_cap} workers running on {project}"
        )));
    }
    if running_total + held.len() as i64 >= caps.total {
        return Err(Refusal::Project(format!(
            "no slot: {running_total}/{} workers running, the rest held for high-priority \
             project(s) {}",
            caps.total,
            held.join(", ")
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cand(project: &str, pp: &str, card: &str, prio: &str, moved: &str) -> Candidate {
        Candidate {
            project_id: project.into(),
            project_priority: pp.into(),
            card_id: card.into(),
            title: card.into(),
            priority: prio.into(),
            moved_at: moved.into(),
        }
    }

    #[test]
    fn pick_order_is_project_then_card_priority_then_oldest() {
        let mut q = vec![
            cand("n", "normal", "N-low", "low", "1"),
            cand("n", "normal", "N-crit", "critical", "9"),
            cand("l", "low", "L-crit", "critical", "1"),
            cand("h", "high", "H-new", "normal", "5"),
            cand("h", "high", "H-old", "normal", "2"),
            cand("h", "high", "H-unset", "normal", ""),
            cand("n", "weird", "N-weird-project", "bogus", "3"),
        ];
        sort_queue(&mut q);
        let ids: Vec<_> = q.iter().map(|c| c.card_id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "H-unset",
                "H-old",
                "H-new",
                "N-crit",
                "N-weird-project",
                "N-low",
                "L-crit"
            ]
        );
    }

    #[test]
    fn project_cap_falls_back_to_the_default() {
        let caps = Caps {
            total: 6,
            per_project: 3,
        };
        assert_eq!(caps.for_project(None), 3);
        assert_eq!(caps.for_project(Some(1)), 1);
        assert_eq!(
            Caps::default(),
            Caps {
                total: 4,
                per_project: 2
            }
        );
    }

    fn running(pairs: &[(&str, i64)]) -> HashMap<String, i64> {
        pairs.iter().map(|(p, n)| (p.to_string(), *n)).collect()
    }

    #[test]
    fn held_slots_are_high_projects_with_no_worker() {
        let cands = ["h1".to_string(), "h2".to_string()];
        let run = running(&[("h2", 1)]);
        assert_eq!(held_slots("other", &run, &cands), ["h1"]);
        // h1 is itself waiting: it competes on pick order, nothing is held
        assert!(held_slots("h1", &run, &cands).is_empty());
        // h2 has a worker: it holds nothing and is not waiting
        assert_eq!(held_slots("h2", &run, &cands), ["h1"]);
        assert!(held_slots("other", &running(&[("h1", 1), ("h2", 2)]), &cands).is_empty());
    }

    #[test]
    fn claim_checks_total_project_and_hold_in_order() {
        let caps = Caps {
            total: 3,
            per_project: 2,
        };
        assert_eq!(check_claim(&caps, "p", 2, 0, 0, &[]), Ok(()));
        let full = check_claim(&caps, "p", 2, 3, 0, &[]).unwrap_err();
        assert!(matches!(full, Refusal::Total(_)));
        assert_eq!(
            full.text(),
            "no slot: 3/3 workers running across all projects"
        );
        let proj = check_claim(&caps, "p", 2, 2, 2, &[]).unwrap_err();
        assert_eq!(
            proj,
            Refusal::Project("no slot: 2/2 workers running on p".into())
        );
        let held = ["h".to_string()];
        assert_eq!(check_claim(&caps, "p", 2, 1, 0, &held), Ok(()));
        let blocked = check_claim(&caps, "p", 2, 2, 0, &held).unwrap_err();
        assert!(
            blocked
                .text()
                .contains("held for high-priority project(s) h")
        );
        assert!(matches!(blocked, Refusal::Project(_)));
        // a per-project override above the default is honoured
        assert_eq!(check_claim(&caps, "p", 3, 2, 2, &[]), Ok(()));
    }
}
