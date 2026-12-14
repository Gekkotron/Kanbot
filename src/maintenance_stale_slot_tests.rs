//! `worker-slot-held` on a Testing card without a PR (T-670).

use super::*;

#[test]
fn an_idle_worker_on_a_testing_card_without_a_pr_holds_a_slot() {
    let (_d, _p, store) = new_db();
    let cases = [
        // (id, moved secs ago, agent state, pr link)
        ("T-001", 3600, Some("idle"), false),    // flagged
        ("T-002", 3600, None, false),            // flagged: no status row is gone
        ("T-003", 3600, Some("gone"), false),    // flagged
        ("T-004", 3600, Some("working"), false), // still working
        ("T-005", 300, Some("idle"), false),     // within the grace
        ("T-006", 3600, Some("idle"), true),     // has a PR: the sync releases it
    ];
    for (id, moved, agent, pr) in cases {
        card(&store, id, "testing", moved, false);
        worker(&store, id, "running", None, None);
        if let Some(state) = agent {
            exec(
                &store,
                &format!(
                    "INSERT INTO task_agent_status (task_id, state, source, updated_at) \
                     VALUES ('{id}', '{state}', 'agent:kanban-sync', '{}');",
                    ago(60)
                ),
            );
        }
        if pr {
            exec(
                &store,
                &format!("INSERT INTO task_links VALUES ('{id}', 'pr', 'https://x/pull/1');"),
            );
        }
    }
    let out = problems(&store, &FakeCmd::new(), now()).unwrap();
    assert_eq!(ids(&out), ["worker-slot-held"]);
    assert_eq!(
        out[0].what,
        "3 workers still running on finished cards, each holding a slot: \
         T-001 (testing, no PR), T-002 (testing, no PR), T-003 (testing, no PR)"
    );
}
