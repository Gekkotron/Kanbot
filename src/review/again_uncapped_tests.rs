//! "Try again later" is retried with no cap (T-592, docs/BEHAVIOR.md, A.2.8): on the shared
//! back-off, after the Claude usage reset on a usage limit, with a still-failing note every
//! 6 h. A crash keeps the cap of 3, counted apart from the uncapped retries; a spawn failure
//! keeps the class of the stay.

use chrono::{DateTime, Duration, Utc};

use super::*;
use crate::domain::actor::REVIEW_ACTOR;
use crate::domain::time::format_iso;
use crate::review::fixture::{Fx, Github};
use crate::store::{command_ops, history, task_ops};

const PASS: &str = r#"[{"name":"ci","state":"SUCCESS","bucket":"pass"}]"#;
const LATER: &str = "the run asked to try again later (exit 75)";
const SPAWN: &str = "the review process could not be started";
const MIN: i64 = 60;

fn at(base: DateTime<Utc>, secs: i64) -> DateTime<Utc> {
    base + Duration::seconds(secs)
}

fn auto_running(fx: &Fx) -> (String, Github) {
    let (id, gh) = fx.swept_card(PASS, "aaa");
    fx.svc.submit(&id, "default", "a card", Mode::Auto).unwrap();
    (id, gh)
}

fn comments(fx: &Fx, id: &str) -> Vec<String> {
    fx.store
        .read(|c| history::for_task(c, id, None))
        .unwrap()
        .into_iter()
        .filter(|r| r.actor == REVIEW_ACTOR && r.action == "comment")
        .filter_map(|r| r.comment)
        .collect()
}

fn autos(fx: &Fx, id: &str) -> usize {
    let want = format!("/opt/kanbot review {id} auto");
    fx.spawned().iter().filter(|c| **c == want).count()
}

/// The running review (process `pid`) ends with `rc` at virtual time `base + secs`: the end
/// is written with that time, so the test clock can run for hours.
fn end_at(fx: &Fx, id: &str, pid: u32, rc: i32, base: DateTime<Utc>, secs: i64) {
    fx.fake.release(pid, Some(rc));
    fx.svc.tick();
    let due = fx
        .store
        .read(|c| command_ops::firings(c, AGAIN_DUE_KEY, Some(id)))
        .unwrap();
    let (_, anchor, _) = due.first().expect("the run is due again");
    fx.store
        .write(|tx| {
            command_ops::record_firing_at(
                tx,
                AGAIN_DUE_KEY,
                id,
                anchor,
                &format_iso(at(base, secs)),
            )
        })
        .unwrap();
}

#[test]
fn exit_75_is_retried_every_hour_for_three_hours() {
    let fx = Fx::new();
    let (id, _gh) = auto_running(&fx);
    let base = Utc::now();
    end_at(&fx, &id, 4000, 75, base, 0);
    // +5, +15, +35, +75, +135, +195 min, then +255, +315 and +375 (6 h 15), each retry
    // ending 75 again at the moment it started.
    let mut offsets: Vec<i64> = Vec::new();
    let mut t = 0;
    for k in 1..=9 {
        t += crate::domain::retry::retry_delay_secs(k);
        offsets.push(t);
    }
    assert_eq!(&offsets[..6], [300, 900, 2100, 4500, 8100, 11700]);
    for (i, off) in offsets.iter().enumerate() {
        let k = i as u32 + 1;
        assert!(
            fx.svc
                .try_again_ended_runs_at(at(base, off - 70))
                .is_empty(),
            "retry {k} too early"
        );
        assert_eq!(
            fx.svc.try_again_ended_runs_at(at(base, *off)),
            std::slice::from_ref(&id),
            "retry {k}"
        );
        end_at(&fx, &id, 4000 + k, 75, base, *off);
    }
    assert_eq!(autos(&fx, &id), 10);
    let said = comments(&fx, &id);
    assert!(
        !said.iter().any(|s| s.contains("tried again 3 times")),
        "{said:?}"
    );
    assert_eq!(said[0], format!("review: trying again (1) after: {LATER}"));
    assert_eq!(said[5], format!("review: trying again (6) after: {LATER}"));
    // One note, with the retry at 6 h 15 min; the retry at 7 h 15 min is too soon after it.
    let notes: Vec<&String> = said
        .iter()
        .filter(|s| s.starts_with("↻ still failing"))
        .collect();
    assert_eq!(notes.len(), 1, "{said:?}");
    // Counted as A.2.8 does: 8 retries had run before retry 9, which is due at the end of
    // run 8 (18 900 s) plus the 60 min back-off, 22 500 s.
    let due_9 = at(base, 22_500).format("%Y-%m-%d %H:%M UTC").to_string();
    assert!(notes[0].contains("; 8 tries since "), "{}", notes[0]);
    assert!(
        notes[0].ends_with(&format!("; next try {due_9}")),
        "{}",
        notes[0]
    );
    let before = said
        .iter()
        .position(|s| s.starts_with("↻ still failing"))
        .unwrap();
    assert_eq!(
        said[before + 1],
        format!("review: trying again (9) after: {LATER}"),
        "the note comes just before retry 9: {said:?}"
    );
}

#[test]
fn no_still_failing_note_before_the_first_retry() {
    let fx = Fx::new();
    let (id, _gh) = auto_running(&fx);
    let base = Utc::now();
    end_at(&fx, &id, 4000, 75, base, 0);
    // The sweep first reads the PR head, then finds retry 1 due only after 7 h: a stay
    // that old still gets no note, since no retry has run yet.
    assert!(fx.svc.try_again_ended_runs_at(at(base, 0)).is_empty());
    assert_eq!(
        fx.svc.try_again_ended_runs_at(at(base, 7 * 3600)),
        std::slice::from_ref(&id)
    );
    let said = comments(&fx, &id);
    assert_eq!(said, [format!("review: trying again (1) after: {LATER}")]);
}

#[test]
fn a_crash_still_gives_up_after_three() {
    let fx = Fx::new();
    let (id, _gh) = auto_running(&fx);
    let stay = fx.task(&id).moved_at;
    // Three retries of the stay were spent.
    fx.store
        .write(|tx| {
            for k in 1..=AGAIN_MAX {
                command_ops::record_firing(tx, AGAIN_KEY, &id, &format!("{stay}#{k}"))?;
            }
            Ok(())
        })
        .unwrap();
    let base = Utc::now();
    end_at(&fx, &id, 4000, 1, base, 0);
    assert!(fx.svc.try_again_ended_runs_at(at(base, 3600)).is_empty());
    assert_eq!(
        comments(&fx, &id),
        [
            "review: tried again 3 times, still not reviewed (last: the review run crashed \
(exit 1)): click Review & merge to try again"
        ]
    );
}

/// The card's stay already spent `n` uncapped retries.
fn spent_uncapped(fx: &Fx, id: &str, n: u32) {
    let stay = fx.task(id).moved_at;
    fx.store
        .write(|tx| {
            for k in 1..=n {
                command_ops::record_firing(tx, AGAIN_KEY, id, &format!("{stay}#u{k}"))?;
            }
            Ok(())
        })
        .unwrap();
}

#[test]
fn a_spawn_failure_after_three_uncapped_retries_is_retried_with_no_cap() {
    let fx = Fx::new();
    let (id, _gh) = auto_running(&fx);
    let stay = fx.task(&id).moved_at;
    spent_uncapped(&fx, &id, AGAIN_MAX);
    let base = Utc::now();
    end_at(&fx, &id, 4000, 75, base, 0);
    let retry_delay = crate::domain::retry::retry_delay_secs;
    fx.fake.missing_once("/opt/kanbot");
    let failed = retry_delay(4) + 5;
    assert!(fx.svc.try_again_ended_runs_at(at(base, failed)).is_empty());
    assert_eq!(autos(&fx, &id), 2, "retry 4 tried to start");
    assert!(comments(&fx, &id).is_empty(), "{:?}", comments(&fx, &id));
    // Retry 5 follows on the uncapped back-off, counted from the failure.
    assert!(
        fx.svc
            .try_again_ended_runs_at(at(base, failed + retry_delay(5) - 70))
            .is_empty()
    );
    assert_eq!(
        fx.svc
            .try_again_ended_runs_at(at(base, failed + retry_delay(5) + 5)),
        std::slice::from_ref(&id)
    );
    assert_eq!(autos(&fx, &id), 3);
    assert_eq!(
        comments(&fx, &id),
        [format!("review: trying again (5) after: {SPAWN}")]
    );
    let slots: Vec<String> = fx
        .store
        .read(|c| command_ops::firings(c, AGAIN_KEY, Some(&id)))
        .unwrap()
        .into_iter()
        .map(|(_, anchor, _)| anchor)
        .collect();
    assert!(slots.contains(&format!("{stay}#u4")), "{slots:?}");
    assert!(slots.contains(&format!("{stay}#u5")), "{slots:?}");
}

#[test]
fn a_crash_after_three_uncapped_retries_still_gets_its_three() {
    let fx = Fx::new();
    let (id, _gh) = auto_running(&fx);
    spent_uncapped(&fx, &id, AGAIN_MAX + 2);
    let base = Utc::now();
    end_at(&fx, &id, 4000, 1, base, 0);
    assert!(fx.svc.try_again_ended_runs_at(at(base, 0)).is_empty());
    assert_eq!(
        fx.svc
            .try_again_ended_runs_at(at(base, again_delay_secs(1) + 5)),
        std::slice::from_ref(&id)
    );
    assert_eq!(
        comments(&fx, &id),
        ["review: trying again (1 of 3) after: the review run crashed (exit 1)"]
    );
}

#[test]
fn a_usage_limit_run_waits_for_the_reset() {
    let fx = Fx::new();
    let (id, _gh) = auto_running(&fx);
    let base = Utc::now();
    let reset = |d: i64| format_iso(at(base, d));
    fx.usage_src.set(Ok(format!(
        r#"{{"five_hour":{{"utilization":10,"resets_at":"{}"}},
            "seven_day":{{"utilization":10,"resets_at":"{}"}}}}"#,
        reset(2 * 3600),
        reset(86_400)
    )));
    let (s, agents) = fx
        .store
        .read(|c| {
            Ok((
                crate::store::settings::current(c)?,
                crate::usage::running_agents(c)?,
            ))
        })
        .unwrap();
    fx.usage.refresh(&s, agents);
    fx.store
        .write(|tx| {
            task_ops::comment(
                tx,
                &id,
                "review: Claude usage limit reached, click Review & merge to retry",
                REVIEW_ACTOR,
            )
        })
        .unwrap();
    end_at(&fx, &id, 4000, 75, base, 0);
    assert!(
        fx.svc
            .try_again_ended_runs_at(at(base, 10 * MIN))
            .is_empty()
    );
    assert!(fx.svc.try_again_ended_runs_at(at(base, 3600)).is_empty());
    assert!(
        fx.svc
            .try_again_ended_runs_at(at(base, 2 * 3600 + 2 * MIN - 5))
            .is_empty(),
        "not before the reset and 2 min"
    );
    assert_eq!(autos(&fx, &id), 1);
    assert_eq!(
        fx.svc
            .try_again_ended_runs_at(at(base, 2 * 3600 + 2 * MIN + 5)),
        std::slice::from_ref(&id)
    );
    assert_eq!(autos(&fx, &id), 2);
}

#[test]
fn a_reset_of_the_next_window_does_not_delay_the_retry() {
    let fx = Fx::new();
    let (id, _gh) = auto_running(&fx);
    let base = Utc::now();
    let read = |reset_in: i64| {
        let t = |d: i64| format_iso(at(base, d));
        fx.usage_src.set(Ok(format!(
            r#"{{"five_hour":{{"utilization":10,"resets_at":"{}"}},
                "seven_day":{{"utilization":10,"resets_at":"{}"}}}}"#,
            t(reset_in),
            t(86_400)
        )));
        let (s, agents) = fx
            .store
            .read(|c| {
                Ok((
                    crate::store::settings::current(c)?,
                    crate::usage::running_agents(c)?,
                ))
            })
            .unwrap();
        fx.usage.refresh(&s, agents);
    };
    // The reading names the next window's reset: the first window (reset at +2 h) is over.
    read(7 * 3600);
    fx.store
        .write(|tx| {
            task_ops::comment(
                tx,
                &id,
                "review: Claude usage limit reached, click Review & merge to retry",
                REVIEW_ACTOR,
            )
        })
        .unwrap();
    end_at(&fx, &id, 4000, 75, base, 0);
    assert!(fx.svc.try_again_ended_runs_at(at(base, 4 * MIN)).is_empty());
    assert_eq!(
        fx.svc
            .try_again_ended_runs_at(at(base, 2 * 3600 + 2 * MIN + 5)),
        std::slice::from_ref(&id),
        "queued after the first window's reset, not at the end of the next one"
    );
}

#[test]
fn the_class_of_an_exit_75_run_follows_the_newest_review_comment_of_the_stay() {
    let fx = Fx::new();
    let (id, _gh) = auto_running(&fx);
    let stay = fx.task(&id).moved_at;
    let class = |tail: &str| fx.store.read(|c| again_class(c, &id, &stay, tail)).unwrap();
    assert_eq!(class("75"), Class::ApiOutage);
    assert_eq!(class("1"), Class::Permanent);
    assert_eq!(class("spawn"), Class::Permanent);
    fx.store
        .write(|tx| command_ops::record_firing(tx, AGAIN_KEY, &id, &format!("{stay}#u1")))
        .unwrap();
    assert_eq!(
        class("spawn"),
        Class::ApiOutage,
        "a spawn failure of a stay with an uncapped retry stays recoverable"
    );
    assert_eq!(class("1"), Class::Permanent);
    fx.store
        .write(|tx| {
            task_ops::comment(
                tx,
                &id,
                "review: Claude usage limit reached, click Review & merge to retry",
                REVIEW_ACTOR,
            )
        })
        .unwrap();
    assert!(matches!(class("75"), Class::UsageLimit { .. }));
    assert_eq!(class("1"), Class::Permanent);
    fx.store
        .write(|tx| task_ops::comment(tx, &id, "review: something else", REVIEW_ACTOR))
        .unwrap();
    assert_eq!(class("75"), Class::ApiOutage, "the newest comment decides");
}

#[test]
fn the_uncapped_comment_has_no_of_three() {
    assert_eq!(
        again_comment(7, false, LATER),
        format!("review: trying again (7) after: {LATER}")
    );
    assert_eq!(
        again_comment(2, true, "x"),
        "review: trying again (2 of 3) after: x"
    );
}
