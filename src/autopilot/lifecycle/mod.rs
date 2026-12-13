//! One card through the whole autopilot loop, on a temp database with the real runner,
//! dispatcher, sync, relay, release, re-open, review runner and cleanup, and a fake
//! super.engineering, GitHub, git and claude ([`world`]). Each step guards a fix that only
//! had unit tests before:
//!
//! | step | guards |
//! |------|--------|
//! | [`steps::question_across_a_restart`] | a gone worker keeps its question episode (T-353); an answered question leaves `question` in the same pass (T-411) |
//! | [`steps::pr_then_back_to_work`] | a card moved back to work gets its released worker again (a9ccd52); a transient API error is resumed (T-398) |
//! | [`steps::cleanup`] | a worktree pushed without upstream is force-deleted once HEAD is the PR head (T-401) |

mod orca;
mod orca_world;
mod review;
mod scene;
mod steps;
mod world;

use scene::Scene;

#[test]
fn a_card_goes_from_approved_to_a_cleaned_up_worktree_across_a_restart() {
    let mut s = Scene::new("Add the export button", "approved");
    steps::start(&s);
    steps::question_across_a_restart(&mut s);
    steps::pr_then_back_to_work(&s);
    steps::green_ci_and_review_merge(&s);
    steps::cleanup(&s);
    // Nothing is left to do: no new worker, no second cleanup.
    let calls = s.f.fake.calls().len();
    s.pass();
    assert_eq!(s.world().creates.len(), 1, "one worktree in the whole run");
    assert_eq!(s.world().launches.len(), 1, "one agent in the whole run");
    assert!(
        !s.f.fake.calls()[calls..]
            .iter()
            .any(|c| c.contains("worktree delete") || c.contains("worktree create")),
        "a pass after the cleanup changes nothing"
    );
}
