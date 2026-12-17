use super::*;
use crate::autopilot::plan::{UsageView, plan_card};

const NOW: &str = "2026-12-08T10:00:00+00:00";
const IDLE_SINCE: &str = "2026-12-08T09:30:00+00:00";

fn snap(status: &str) -> Snapshot {
    Snapshot {
        card_id: "T-001".into(),
        card_status: status.into(),
        worktree: "/wt/a/".into(),
        state: "idle",
        ci: "none".into(),
        running: true,
        usage: UsageView::default(),
        last_text: Some("All done.".into()),
        moved_at: "2026-12-08T08:00:00+00:00".into(),
        ..Snapshot::default()
    }
}

fn memo_idle_since(at: &str) -> SyncMemo {
    let last = "All done.";
    SyncMemo {
        task_id: "T-001".into(),
        q_key: Some(crate::domain::question::question_key(Some(last), "")),
        q_at: Some(at.into()),
        ..Default::default()
    }
}

#[test]
fn an_idle_worker_in_progress_past_the_threshold_is_nudged_once() {
    let acts = plan_card(&snap("in_progress"), &memo_idle_since(IDLE_SINCE), NOW);
    let send = acts.send.expect("a nudge");
    assert!(send.text.contains("still in In progress"));
    assert!(send.text.contains("kanban_move"));
    assert!(send.nudge.as_deref().unwrap().starts_with("⏰"));
    let EpisodeChange::Put(e) = acts.episode else {
        panic!("the stay is recorded")
    };
    // the row docs/BEHAVIOR.md B.1.2 describes for the `idle_nudge` path
    assert_eq!(
        e,
        Episode {
            task_id: "T-001".into(),
            path: "idle_nudge".into(),
            episode: "2026-12-08T08:00:00+00:00".into(),
            class: String::new(),
            tries: 0,
            error: String::new(),
            started_at: NOW.into(),
            next_at: None,
            noted_at: NOW.into(),
            pending: false,
        }
    );

    // the same stay is not nudged again
    let mut again = snap("in_progress");
    again.nudged_stay = Some(again.moved_at.clone());
    assert!(
        plan_card(&again, &memo_idle_since(IDLE_SINCE), NOW)
            .send
            .is_none()
    );
    // a new stay is
    again.moved_at = "2026-12-08T09:45:00+00:00".into();
    assert!(
        plan_card(&again, &memo_idle_since(IDLE_SINCE), NOW)
            .send
            .is_some()
    );
}

#[test]
fn a_green_pr_is_named_in_the_nudge() {
    let mut s = snap("analyst");
    s.pr_url = Some("https://github.com/o/r/pull/7".into());
    s.ci = "success".into();
    let send = plan_card(&s, &memo_idle_since(IDLE_SINCE), NOW)
        .send
        .unwrap();
    assert!(send.text.contains("CI passed"));
    assert!(send.nudge.unwrap().contains("CI passed"));
}

#[test]
fn no_nudge_before_the_threshold_outside_the_columns_or_when_not_idle() {
    let soon = "2026-12-08T09:50:00+00:00";
    assert!(
        plan_card(&snap("in_progress"), &memo_idle_since(soon), NOW)
            .send
            .is_none()
    );
    assert!(
        plan_card(&snap("testing"), &memo_idle_since(IDLE_SINCE), NOW)
            .send
            .is_none()
    );
    let mut working = snap("in_progress");
    working.state = "working";
    assert!(
        plan_card(&working, &memo_idle_since(IDLE_SINCE), NOW)
            .send
            .is_none()
    );
    let mut released = snap("in_progress");
    released.running = false;
    assert!(
        plan_card(&released, &memo_idle_since(IDLE_SINCE), NOW)
            .send
            .is_none()
    );
}

#[test]
fn a_worker_stopped_on_an_error_is_left_to_the_resume() {
    let mut s = snap("in_progress");
    s.last_text = Some("API Error: Connection error.".into());
    let mut m = memo_idle_since(IDLE_SINCE);
    m.q_key = Some(crate::domain::question::question_key(
        s.last_text.as_deref(),
        "",
    ));
    let acts = plan_card(&s, &m, NOW);
    assert!(acts.send.as_ref().is_none_or(|s| s.nudge.is_none()));
}
