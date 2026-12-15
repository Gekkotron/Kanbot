//! A.2.8: recoverable blocks are retried with no cap, and a card still failing says so.

use chrono::Duration;

use super::tests::{after_block, block, rows, status};
use super::*;
use crate::domain::time::format_iso;
use crate::review::fixture::Fx;

const NETWORK: &str = "review: network error: error connecting to api.github.com";
const CHECKOUT_AUTH: &str = "review: could not check out the PR branch: HTTP 401: Bad credentials";

fn t0() -> DateTime<Utc> {
    parse_iso("2026-12-10T08:00:00+00:00").unwrap()
}

fn row(id: i64, at: DateTime<Utc>, action: &str, to: Option<&str>, c: &str) -> HistoryRow {
    HistoryRow {
        id,
        task_id: "T-1".into(),
        ts: format_iso(at),
        actor: REVIEW_ACTOR.into(),
        action: action.into(),
        from_status: (to == Some("testing")).then(|| "blocked".to_string()),
        to_status: to.map(str::to_string),
        comment: Some(c.into()),
    }
}

/// An episode with `retries` earlier retries, the first block at `t0` and the latest block
/// (with `comment`) at `last_block`.
fn episode(retries: i64, comment: &str, last_block: DateTime<Utc>) -> Vec<HistoryRow> {
    let mut v = vec![row(1, t0(), "move", Some("blocked"), comment)];
    for i in 0..retries {
        let at = t0() + Duration::minutes(i + 1);
        let retry = retry_comment("x", 1, false);
        v.push(row(2 + 2 * i, at, "move", Some("testing"), &retry));
        v.push(row(3 + 2 * i, at, "move", Some("blocked"), comment));
    }
    if let Some(last) = v.last_mut() {
        last.ts = format_iso(last_block);
    }
    v
}

#[test]
fn a_network_block_retries_past_five() {
    let rows = episode(7, NETWORK, t0() + Duration::minutes(8));
    let Plan::Retry {
        attempt,
        capped,
        block_ts,
        ..
    } = plan(&rows, t0() + Duration::minutes(9))
    else {
        panic!("expected a retry");
    };
    assert_eq!((attempt, capped), (8, false));
    assert_eq!(retry_delay_secs(attempt), 3600);
    assert_eq!(block_ts, format_iso(t0() + Duration::minutes(8)));
}

#[test]
fn a_runner_outage_retries_past_five() {
    let rows = episode(7, NO_RUNNER_BLOCK, t0() + Duration::minutes(8));
    assert!(matches!(
        plan(&rows, t0() + Duration::minutes(9)),
        Plan::Retry {
            attempt: 8,
            capped: false,
            ..
        }
    ));
}

#[test]
fn a_timeout_block_still_gives_up_after_five() {
    let rows = episode(5, "review: claude timed out", t0() + Duration::minutes(8));
    assert!(matches!(
        plan(&rows, t0() + Duration::minutes(9)),
        Plan::GiveUp { .. }
    ));
}

#[test]
fn a_permanent_checkout_block_still_gives_up() {
    let rows = episode(5, CHECKOUT_AUTH, t0() + Duration::minutes(8));
    assert!(matches!(
        plan(&rows, t0() + Duration::minutes(9)),
        Plan::GiveUp { .. }
    ));
}

#[test]
fn a_capped_retry_is_flagged_capped_and_never_noted() {
    let now = t0() + Duration::hours(7);
    let rows = episode(1, "review: claude timed out", now - Duration::minutes(70));
    assert!(matches!(
        plan(&rows, now),
        Plan::Retry {
            attempt: 2,
            capped: true,
            note: None,
            ..
        }
    ));
}

#[test]
fn uncapped_retry_comment_has_no_total() {
    assert_eq!(
        retry_comment("network error: x", 8, false),
        "review: retrying after a transient failure (network error: x), attempt 8"
    );
    assert_eq!(
        retry_comment("claude timed out", 2, true),
        "review: retrying after a transient failure (claude timed out), attempt 2 of 5"
    );
}

#[test]
fn still_failing_is_noted_every_six_hours() {
    let now = t0() + Duration::minutes(6 * 60 + 5);
    // The retries of the episode are all older than six hours: nothing was said lately.
    let mut rows = episode(2, NETWORK, now - Duration::minutes(70));
    let Plan::Retry { note, .. } = plan(&rows, now) else {
        panic!("expected a retry");
    };
    let note = note.expect("a note");
    assert!(note.starts_with("↻ still failing: network error"), "{note}");
    assert!(
        note.contains("2 tries since 2026-12-10 08:00 UTC"),
        "{note}"
    );
    // A still-failing comment an hour old: no note.
    rows.push(row(
        99,
        now - Duration::hours(1),
        "comment",
        None,
        "↻ still failing: network error",
    ));
    assert!(matches!(plan(&rows, now), Plan::Retry { note: None, .. }));
}

#[test]
fn no_note_before_the_first_block_is_six_hours_old() {
    let now = t0() + Duration::hours(5);
    let rows = episode(2, NETWORK, now - Duration::minutes(70));
    assert!(matches!(plan(&rows, now), Plan::Retry { note: None, .. }));
}

#[test]
fn a_network_block_is_moved_back_to_testing_a_seventh_time() {
    let fx = Fx::new();
    let id = fx.pr_card("testing");
    block(&fx, &id, REVIEW_ACTOR, NETWORK);
    for _ in 0..6 {
        assert_eq!(
            fx.svc.retry_transient_blocks_at(after_block(&fx, &id, 61)),
            std::slice::from_ref(&id)
        );
        fx.store
            .write(|tx| command_ops::delete_job(tx, REVIEW_KEY, &id))
            .unwrap();
        block(&fx, &id, REVIEW_ACTOR, NETWORK);
    }
    assert_eq!(status(&fx, &id), "blocked");
    assert_eq!(
        fx.svc.retry_transient_blocks_at(after_block(&fx, &id, 61)),
        std::slice::from_ref(&id)
    );
    assert_eq!(status(&fx, &id), "testing");
    let last = rows(&fx, &id)
        .into_iter()
        .rfind(|r| is_move(r, "testing"))
        .unwrap();
    assert_eq!(
        last.comment.as_deref(),
        Some(
            "review: retrying after a transient failure (network error: error connecting to api.github.com), attempt 7"
        )
    );
}

#[test]
fn a_network_block_is_classified_by_its_text() {
    let http_503 = "review: network error: gh pr view failed: HTTP 503: service unavailable";
    assert_eq!(block_class(http_503), Class::ApiOutage);
    let unknown = "review: network error: error connecting to api.github.com";
    assert_eq!(block_class(unknown), Class::Network);
    let json = "review: network error: Groq: no valid JSON from the model after 3 tries (json_validate_failed)";
    assert_eq!(block_class(json), Class::Permanent);
    let auth = "review: network error: HTTP 401: Bad credentials";
    assert_eq!(block_class(auth), Class::Permanent);
    let rows = episode(5, auth, t0() + Duration::minutes(8));
    assert!(matches!(
        plan(&rows, t0() + Duration::minutes(9)),
        Plan::GiveUp { .. }
    ));
}

/// Hourly retries (each a `review: retrying` comment) never hide the six-hourly note.
#[test]
fn hourly_retries_do_not_suppress_the_note() {
    let hourly = |hours: i64, notes: &[i64]| {
        let mut v = vec![row(1, t0(), "move", Some("blocked"), NETWORK)];
        let mut id = 2;
        for h in 1..=hours {
            let at = t0() + Duration::hours(h);
            v.push(row(
                id,
                at,
                "move",
                Some("testing"),
                &retry_comment("x", 1, false),
            ));
            v.push(row(id + 1, at, "move", Some("blocked"), NETWORK));
            id += 2;
        }
        for m in notes {
            let at = t0() + Duration::minutes(*m);
            v.push(row(
                id,
                at,
                "comment",
                None,
                "↻ still failing: network error",
            ));
            id += 1;
        }
        v
    };
    let noted = |rows: &[HistoryRow], mins: i64| {
        matches!(
            plan(rows, t0() + Duration::minutes(mins)),
            Plan::Retry { note: Some(_), .. }
        )
    };
    // Sweep at 5h05: too early. At 6h05: the note. With it posted, nothing at 7h05.
    assert!(!noted(&hourly(5, &[]), 5 * 60 + 5));
    assert!(noted(&hourly(6, &[]), 6 * 60 + 5));
    assert!(!noted(&hourly(7, &[6 * 60 + 5]), 7 * 60 + 5));
    // Six hours after that note, the next one.
    assert!(!noted(&hourly(12, &[6 * 60 + 5]), 12 * 60 + 4));
    assert!(noted(&hourly(12, &[6 * 60 + 5]), 12 * 60 + 6));
}

#[test]
fn a_json_validate_failed_block_keeps_the_cap() {
    // A diff the model cannot answer in JSON would fail every time: 3 paid calls per retry (T-681).
    let json = "review: network error: Groq: no valid JSON from the model after 3 tries (json_validate_failed)";
    let rows = episode(5, json, t0() + Duration::minutes(8));
    assert!(matches!(
        plan(&rows, t0() + Duration::minutes(9)),
        Plan::GiveUp { .. }
    ));
}

#[test]
fn network_retries_do_not_use_up_the_cap_of_a_later_capped_block() {
    // Seven network retries, then a block of a capped kind: the cap counts only the retries
    // of capped blocks, so the capped failure still gets its first try (T-698).
    let json = "review: network error: Groq: no valid JSON from the model after 3 tries (json_validate_failed)";
    for capped_block in [json, CHECKOUT_AUTH] {
        let mut rows = episode(7, NETWORK, t0() + Duration::minutes(8));
        let at = t0() + Duration::minutes(9);
        rows.push(row(
            16,
            at,
            "move",
            Some("testing"),
            &retry_comment("x", 8, false),
        ));
        rows.push(row(17, at, "move", Some("blocked"), capped_block));
        let Plan::Retry {
            attempt, capped, ..
        } = plan(&rows, at + Duration::minutes(1))
        else {
            panic!("expected a retry after {capped_block}");
        };
        assert_eq!((attempt, capped), (1, true));
    }
}

#[test]
fn only_retries_of_capped_blocks_count_toward_the_cap() {
    // Capped and network blocks interleaved: the 5 capped retries are spent, the network
    // ones between them do not count, and the next capped block gives up.
    let json = "review: network error: Groq: no valid JSON from the model after 3 tries (json_validate_failed)";
    let mut rows = vec![row(1, t0(), "move", Some("blocked"), json)];
    let mut id = 1;
    for i in 0..10 {
        let at = t0() + Duration::minutes(i + 1);
        let next = if i % 2 == 0 { NETWORK } else { json };
        id += 1;
        rows.push(row(
            id,
            at,
            "move",
            Some("testing"),
            &retry_comment("x", 1, false),
        ));
        id += 1;
        rows.push(row(id, at, "move", Some("blocked"), next));
    }
    // Retries 1, 3, 5, 7, 9 followed json blocks; the last block is json.
    assert!(matches!(
        plan(&rows, t0() + Duration::minutes(12)),
        Plan::GiveUp { .. }
    ));
    rows.truncate(rows.len() - 2);
    let Plan::Retry {
        attempt, capped, ..
    } = plan(&rows, t0() + Duration::minutes(12))
    else {
        panic!("expected a retry");
    };
    // The last block is a network one: uncapped, numbered over every retry of the episode.
    assert_eq!((attempt, capped), (10, false));
}
