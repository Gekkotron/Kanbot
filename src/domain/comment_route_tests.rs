use super::*;

fn facts(status: &str) -> CardFacts<'_> {
    CardFacts {
        status,
        archived: false,
        excluded: false,
        autopilot: Autopilot::On,
        running_worker: false,
        worked_by_autopilot: true,
        for_a_person: false,
    }
}

#[test]
fn open_cards_queue_for_a_worker() {
    for s in ["analyst", "in_progress", "testing", "uat", "blocked"] {
        assert_eq!(route(facts(s)), Route::Queue, "{s}");
    }
}

#[test]
fn closed_backlog_and_archived_cards_only_note() {
    assert_eq!(
        route(facts("backlog")),
        Route::Note("the card is in Backlog".into())
    );
    assert_eq!(
        route(facts("done")),
        Route::Note("the card is in Done".into())
    );
    assert_eq!(
        route(facts("cancelled")),
        Route::Note("the card is in Cancelled".into())
    );
    let mut archived = facts("testing");
    archived.archived = true;
    archived.running_worker = true;
    assert_eq!(route(archived), Route::Note("the card is archived".into()));
}

#[test]
fn excluded_projects_note() {
    let mut f = facts("testing");
    f.excluded = true;
    assert_eq!(
        route(f),
        Route::Note("its project is not run by the autopilot".into())
    );
}

#[test]
fn approved_cards_leave_it_to_the_brief() {
    assert_eq!(route(facts("approved")), Route::Brief);
}

#[test]
fn autopilot_off_or_paused_wakes_nothing_but_still_relays() {
    let mut f = facts("testing");
    f.autopilot = Autopilot::Off;
    assert_eq!(route(f), Route::Note("the autopilot is off".into()));
    f.autopilot = Autopilot::Paused;
    assert_eq!(route(f), Route::Note("automation is paused".into()));
    f.running_worker = true;
    assert_eq!(route(f), Route::Queue, "a running worker gets it later");
}

#[test]
fn cards_the_autopilot_never_worked_on_only_note() {
    for s in ["analyst", "in_progress", "testing", "uat", "blocked"] {
        let mut f = facts(s);
        f.worked_by_autopilot = false;
        assert_eq!(route(f), Route::Note(NOT_WORKED.into()), "{s}");
    }
    let mut approved = facts("approved");
    approved.worked_by_autopilot = false;
    assert_eq!(
        route(approved),
        Route::Brief,
        "the queue starts its first worker"
    );
}

#[test]
fn only_testing_uat_and_blocked_move_back() {
    for s in ["testing", "uat", "blocked"] {
        assert!(moves_back(s), "{s}");
    }
    for s in ["analyst", "in_progress", "approved", "done"] {
        assert!(!moves_back(s), "{s}");
    }
}

#[test]
fn the_brief_keeps_the_newest_comments_in_full() {
    let c: Vec<String> = ["aaaa", "bbbb", "cccc"].map(String::from).to_vec();
    assert_eq!(brief_comments(&c, 100), (c.clone(), 0));
    assert_eq!(
        brief_comments(&c, 9),
        (vec!["bbbb".to_string(), "cccc".to_string()], 1)
    );
    let (kept, left) = brief_comments(&["x".repeat(20)], 5);
    assert_eq!(
        (kept, left),
        (vec!["xxxx…".to_string()], 0),
        "the newest one always"
    );
    assert_eq!(brief_comments(&[], 5), (Vec::new(), 0));
}

#[test]
fn the_machine_comments_say_what_happened() {
    assert_eq!(
        noted("the card is in Done"),
        "💬 noted, no worker woken: the card is in Done"
    );
    assert!(queued("worker caps full").starts_with("⏳ queued: worker caps full"));
    assert!(woken_sent("kb-t-1").starts_with("↺ worker woken in kb-t-1"));
    assert!(woken_launched("kb-t-1").contains("same worktree and branch"));
    assert!(woken_busy("kb-t-1").contains("once it is idle"));
    assert_eq!(STARTED, "▶ new worker started for your comment");
}

#[test]
fn a_card_assigned_to_a_person_starts_no_worker_but_still_relays() {
    let mut f = facts("in_progress");
    f.for_a_person = true;
    assert_eq!(
        route(f),
        Route::Note("the card is assigned to a person".into())
    );
    f.running_worker = true;
    assert_eq!(route(f), Route::Queue);
    assert!(for_a_person(Some("User")) && for_a_person(Some(" user ")));
    assert!(!for_a_person(Some("claude")) && !for_a_person(None));
}
