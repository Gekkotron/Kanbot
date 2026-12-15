//! A worker stopped on an error or a usage limit (docs/BEHAVIOR.md, A.1.4): the waiting
//! episode, its back-off, the usage reset and hold.

use super::*;
use crate::domain::retry::UsageReset;
use crate::domain::time::format_iso;

const CONN: &str = "API Error: Connection error.";
const T0: &str = "2026-12-08T10:00:00+00:00";

fn at(secs: i64) -> String {
    format_iso(parse_iso(T0).unwrap() + chrono::TimeDelta::seconds(secs))
}

/// One pass of the plan; the memo, the stored episode and its last resume carry over to the
/// next one.
fn pass(s: &mut Snapshot, m: &mut SyncMemo, now: &str) -> Actions {
    let a = plan_card(s, m, now);
    match &a.episode {
        EpisodeChange::Put(e) => s.stop_episode = Some(e.clone()),
        EpisodeChange::End => s.stop_episode = None,
        EpisodeChange::Keep => {}
    }
    // The resume of an earlier episode is not this one's (the sync reads it since started_at).
    let started = s.stop_episode.as_ref().map(|e| e.started_at.clone());
    if s.stop_tried_at
        .as_ref()
        .is_some_and(|t| started.is_none_or(|b| *t < b))
    {
        s.stop_tried_at = None;
    }
    if a.send.as_ref().is_some_and(|x| x.resumed.is_some()) {
        s.stop_tried_at = Some(now.to_string());
    }
    *m = a.memo.clone();
    a
}

/// The worker runs (a working pass), then stops on the same text again at `now`.
fn runs_then_stops(s: &mut Snapshot, m: &mut SyncMemo, working_at: &str, now: &str) -> Actions {
    let mut working = snap("working");
    working.moved_at = s.moved_at.clone();
    working.stop_episode = s.stop_episode.clone();
    working.stop_tried_at = s.stop_tried_at.clone();
    pass(&mut working, m, working_at);
    s.stop_episode = working.stop_episode;
    pass(s, m, now)
}

fn limit_text(reset_in: i64) -> String {
    format!(
        "Claude AI usage limit reached|{}",
        parse_iso(T0).unwrap().timestamp() + reset_in
    )
}

fn limited(reset_in: i64) -> Snapshot {
    let mut s = stopped(&limit_text(reset_in));
    s.usage.reset = Some(UsageReset::five_hour(
        parse_iso(T0).unwrap() + chrono::TimeDelta::seconds(reset_in),
    ));
    s
}

#[test]
fn the_same_error_twice_is_resumed_twice() {
    let (mut s, mut m) = (stopped(CONN), memo());
    let first = pass(&mut s, &mut m, T0);
    assert_eq!(first.send.unwrap().resumed.as_deref(), Some(CONN));
    assert!(first.notes[0].starts_with("↻ waiting: network error"));
    assert_eq!(s.stop_episode.as_ref().map(|e| e.tries), Some(1));
    // it works, then stops on the same error again
    let mut working = snap("working");
    working.stop_episode = s.stop_episode.clone();
    working.moved_at = s.moved_at.clone();
    pass(&mut working, &mut m, &at(10));
    s.stop_episode = working.stop_episode;
    let again = pass(&mut s, &mut m, &at(60));
    assert!(again.send.is_none(), "the back-off holds");
    assert!(again.notes.is_empty());
    assert!(pass(&mut s, &mut m, &at(60 + 299)).send.is_none());
    let second = pass(&mut s, &mut m, &at(60 + 300));
    assert_eq!(second.send.unwrap().resumed.as_deref(), Some(CONN));
    assert_eq!(s.stop_episode.as_ref().map(|e| e.tries), Some(2));
    assert_eq!(s.stop_episode.unwrap().next_at, None);
}

#[test]
fn a_usage_limit_waits_for_the_reset() {
    let reset = 3 * 3600;
    let (mut s, mut m) = (limited(reset), memo());
    let first = pass(&mut s, &mut m, T0);
    assert!(first.send.is_none());
    assert!(first.notes[0].starts_with("↻ waiting: usage limit"));
    assert_eq!(
        s.stop_episode.as_ref().unwrap().next_at.as_deref(),
        Some(at(reset + 120).as_str())
    );
    assert!(
        pass(&mut s, &mut m, &at(reset + 60)).send.is_none(),
        "3h01m"
    );
    let send = pass(&mut s, &mut m, &at(reset + 120)).send.unwrap();
    assert_eq!(send.text, RESUME_PROMPT);
    assert_eq!(send.resumed.as_deref(), Some(limit_text(reset).as_str()));
    assert_eq!(s.stop_episode.unwrap().tries, 1);
}

#[test]
fn a_usage_limit_waits_for_the_hold() {
    let reset = 3 * 3600;
    let (mut s, mut m) = (limited(reset), memo());
    pass(&mut s, &mut m, T0);
    s.usage.held = true;
    let held = pass(&mut s, &mut m, &at(reset + 180));
    assert!(held.send.is_none() && held.episode == EpisodeChange::Keep);
    s.usage.held = false;
    assert!(pass(&mut s, &mut m, &at(reset + 240)).send.is_some());
}

#[test]
fn a_permanent_stop_is_never_resumed() {
    let mut s = stopped("API Error: 401 authentication_error");
    let mut m = memo();
    let none = pass(&mut s, &mut m, T0);
    assert!(none.send.is_none() && none.episode == EpisodeChange::Keep && none.notes.is_empty());
    s.stop_episode = Some(Episode {
        episode: s.moved_at.clone(),
        ..Episode::default()
    });
    let a = pass(&mut s, &mut m, &at(60));
    assert!(a.send.is_none());
    assert_eq!(a.episode, EpisodeChange::End);
}

#[test]
fn a_finished_turn_ends_the_episode() {
    let (mut s, mut m) = (stopped(CONN), memo());
    pass(&mut s, &mut m, T0);
    assert!(s.stop_episode.is_some());
    s.last_text = Some("Done: PR opened.".into());
    let a = pass(&mut s, &mut m, &at(60));
    assert_eq!(a.episode, EpisodeChange::End);
    assert!(a.send.is_none() && s.stop_episode.is_none());
}

#[test]
fn an_empty_or_blank_read_keeps_the_episode() {
    for glitch in ["", "  \n\t "] {
        let (mut s, mut m) = (stopped(CONN), memo());
        pass(&mut s, &mut m, T0);
        s.last_text = Some(glitch.into());
        let a = pass(&mut s, &mut m, &at(60));
        assert_eq!(a.episode, EpisodeChange::Keep, "{glitch:?}");
        assert!(s.stop_episode.is_some());
    }
}

#[test]
fn a_continuing_episode_says_it_is_still_failing_every_six_hours() {
    let (mut s, mut m) = (stopped(CONN), memo());
    pass(&mut s, &mut m, T0);
    // each resume fails again a minute later, so the episode goes on past 6 hours
    let mut t = 0;
    let note = loop {
        let a = runs_then_stops(&mut s, &mut m, &at(t + 10), &at(t + 60));
        assert!(a.send.is_none(), "the back-off holds");
        if let Some(n) = a.notes.first() {
            break (t + 60, n.clone());
        }
        t = parse_iso(s.stop_episode.as_ref().unwrap().next_at.as_deref().unwrap())
            .unwrap()
            .signed_duration_since(parse_iso(T0).unwrap())
            .num_seconds();
        assert!(pass(&mut s, &mut m, &at(t)).send.is_some());
    };
    assert!(note.1.starts_with("↻ still failing: network error"));
    assert!(note.0 >= 6 * 3600);
    assert_eq!(s.stop_episode.unwrap().noted_at, at(note.0));
}

#[test]
fn a_stop_long_after_the_last_resume_starts_a_new_episode() {
    let (mut s, mut m) = (stopped(CONN), memo());
    pass(&mut s, &mut m, T0);
    runs_then_stops(&mut s, &mut m, &at(10), &at(60));
    let resumed = pass(&mut s, &mut m, &at(360));
    assert!(resumed.send.is_some());
    assert_eq!(s.stop_episode.as_ref().unwrap().tries, 2);
    // the gap counts from the last resume, not from the episode's start
    let gap = 2 * 3600;
    let (mut s2, mut m2) = (s.clone(), m.clone());
    let near = runs_then_stops(&mut s2, &mut m2, &at(400), &at(360 + gap - 1));
    assert!(near.send.is_none() && near.notes.is_empty(), "continues");
    assert_eq!(s2.stop_episode.unwrap().started_at, T0);
    // one long turn after the resume, then an unrelated error: a new episode, tried at once
    let late = at(360 + gap);
    let far = runs_then_stops(&mut s, &mut m, &at(400), &late);
    assert_eq!(far.send.unwrap().resumed.as_deref(), Some(CONN));
    assert!(far.notes[0].starts_with("↻ waiting: network error"));
    let ep = s.stop_episode.unwrap();
    assert_eq!(
        (ep.tries, ep.started_at, ep.noted_at),
        (1, late.clone(), late)
    );
}

const RATE: &str = r#"API Error: 429 {"type":"error","error":{"type":"rate_limit_error","message":"Number of request tokens has exceeded your per-minute rate limit"}}"#;

#[test]
fn a_rate_limit_stop_uses_the_plain_back_off() {
    let (mut s, mut m) = (stopped(RATE), memo());
    // the board's 5-hour reset and the usage hold are about usage, not a per-minute limit
    s.usage.reset = Some(UsageReset::five_hour(
        parse_iso(T0).unwrap() + chrono::TimeDelta::seconds(3 * 3600),
    ));
    s.usage.held = true;
    let first = pass(&mut s, &mut m, T0);
    assert!(first.send.is_none());
    assert!(first.notes[0].starts_with("↻ waiting: usage limit"));
    let ep = s.stop_episode.as_ref().unwrap();
    assert_eq!(ep.next_at.as_deref(), Some(at(300).as_str()));
    assert!(pass(&mut s, &mut m, &at(299)).send.is_none());
    let send = pass(&mut s, &mut m, &at(300)).send.unwrap();
    assert_eq!(send.resumed.as_deref(), Some(RATE));
    // it stops on it again: the back-off, not the reset
    let again = runs_then_stops(&mut s, &mut m, &at(310), &at(360));
    assert!(again.send.is_none());
    assert_eq!(
        s.stop_episode.unwrap().next_at.as_deref(),
        Some(at(360 + 300).as_str())
    );
}

const GEMINI_PER_MINUTE: &str =
    "Quota exceeded for quota metric 'Gemini 2.5 Pro Requests' and limit 'per minute'";
const GEMINI_DAILY: &str = "You have exhausted your daily quota on this model.";

/// A Gemini worker stopped on `line` while its day window resets in 20 h, with quota left.
fn gemini_stop(line: &str) -> Snapshot {
    let mut s = stopped(line);
    let reset = parse_iso(T0).unwrap() + chrono::TimeDelta::hours(20);
    s.usage.reset = Some(UsageReset::day(reset, false));
    s
}

#[test]
fn a_gemini_per_minute_stop_with_quota_left_uses_the_back_off() {
    // No 429 to bind, so it is kind usage_limit; the day has quota left, so not the day reset.
    let (mut s, mut m) = (gemini_stop(GEMINI_PER_MINUTE), memo());
    assert!(pass(&mut s, &mut m, T0).send.is_none());
    let ep = s.stop_episode.as_ref().unwrap();
    assert_eq!(ep.next_at.as_deref(), Some(at(300).as_str()));
}

#[test]
fn a_gemini_daily_quota_stop_waits_for_the_day_reset() {
    let (mut s, mut m) = (gemini_stop(GEMINI_DAILY), memo());
    assert!(pass(&mut s, &mut m, T0).send.is_none());
    let ep = s.stop_episode.as_ref().unwrap();
    assert_eq!(ep.next_at.as_deref(), Some(at(20 * 3600 + 120).as_str()));
}

#[test]
fn a_block_resume_goes_first_and_leaves_the_episode_alone() {
    let mut s = stopped(CONN);
    s.block_resume = Some(CONN.into());
    let a = plan_card(&s, &memo(), T0);
    assert!(a.send.unwrap().block_resume);
    assert!(a.episode == EpisodeChange::Keep && a.notes.is_empty());
}

#[test]
fn a_comment_goes_alone_while_the_usage_limit_holds_the_resume() {
    let mut s = limited(3 * 3600);
    let mut m = memo();
    m.q_key = Some(question_key(s.last_text.as_deref(), ""));
    m.q_at = Some(at(-3600));
    s.pending = vec![user_comment(3, &at(-60), "B")];
    m.waiting = vec![3];
    let send = pass(&mut s, &mut m, T0).send.unwrap();
    assert_eq!(send.text, format!("{MESSAGE_PREFIX}B"));
    assert!(send.message && send.resumed.is_none());
}

/// A worker that ran once and stopped again on the same error, so the back-off is stored.
fn backed_off() -> (Snapshot, SyncMemo) {
    let (mut s, mut m) = (stopped(CONN), memo());
    pass(&mut s, &mut m, T0);
    let mut working = snap("working");
    working.moved_at = s.moved_at.clone();
    working.stop_episode = s.stop_episode.clone();
    pass(&mut working, &mut m, &at(10));
    let again = pass(&mut s, &mut m, &at(60));
    assert!(again.send.is_none());
    (s, m)
}

#[test]
fn a_gone_flicker_does_not_put_the_resume_off() {
    let (mut s, mut m) = backed_off();
    let next_at = s.stop_episode.as_ref().unwrap().next_at.clone();
    assert_eq!(next_at.as_deref(), Some(at(60 + 300).as_str()));
    let mut gone = snap("gone");
    gone.moved_at = s.moved_at.clone();
    gone.stop_episode = s.stop_episode.clone();
    pass(&mut gone, &mut m, &at(120));
    let a = pass(&mut s, &mut m, &at(180));
    assert!(a.send.is_none() && a.notes.is_empty());
    assert_eq!(s.stop_episode.as_ref().unwrap().next_at, next_at);
    let due = pass(&mut s, &mut m, &at(60 + 300));
    assert_eq!(due.send.unwrap().resumed.as_deref(), Some(CONN));
}

#[test]
fn an_idle_pass_without_text_keeps_the_episode() {
    let (mut s, mut m) = backed_off();
    let mut blank = snap("idle");
    blank.moved_at = s.moved_at.clone();
    blank.stop_episode = s.stop_episode.clone();
    let a = pass(&mut blank, &mut m, &at(120));
    assert_eq!(a.episode, EpisodeChange::Keep);
    s.stop_episode = blank.stop_episode;
    let a = pass(&mut s, &mut m, &at(180));
    assert!(a.notes.is_empty(), "no second waiting note");
    assert_eq!(
        s.stop_episode.as_ref().unwrap().next_at.as_deref(),
        Some(at(60 + 300).as_str())
    );
}
