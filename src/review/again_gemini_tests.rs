//! A Gemini reviewer that spent its daily quota is tried again after the day window's
//! reset, even when that reset is many hours away (T-736, docs/BEHAVIOR.md, A.2.8).

use chrono::{DateTime, Duration, Utc};

use super::*;
use crate::domain::actor::REVIEW_ACTOR;
use crate::domain::time::format_iso;
use crate::review::fixture::Fx;
use crate::store::{command_ops, settings, task_ops};

const PASS: &str = r#"[{"name":"ci","state":"SUCCESS","bucket":"pass"}]"#;
const MIN: i64 = 60;
const HOUR: i64 = 3600;

fn at(base: DateTime<Utc>, secs: i64) -> DateTime<Utc> {
    base + Duration::seconds(secs)
}

fn autos(fx: &Fx, id: &str) -> usize {
    let want = format!("/opt/kanbot review {id} auto");
    fx.spawned().iter().filter(|c| **c == want).count()
}

/// The Gemini gate reads a day window that resets at `reset`, with most of the quota left
/// so the queue does not hold the retry.
fn gemini_day_resets_at(fx: &Fx, reset: DateTime<Utc>) {
    fx.gemini_src.parse_as_gemini();
    fx.gemini_src.set(Ok(format!(
        r#"{{"buckets":[{{"modelId":"gemini-2.5-pro","remainingFraction":0.9,"resetTime":"{}"}}]}}"#,
        format_iso(reset)
    )));
    let s = fx.store.read(settings::current).unwrap();
    fx.svc.usage.gemini.asked();
    fx.svc.usage.gemini.refresh(&s, 0);
}

#[test]
fn a_gemini_daily_limit_waits_for_the_day_reset() {
    let fx = Fx::new();
    fx.store
        .write(|tx| settings::set_text_settings(tx, &[("review_provider", Some("gemini"))]))
        .unwrap();
    let (id, _gh) = fx.swept_card(PASS, "aaa");
    fx.svc.submit(&id, "default", "a card", Mode::Auto).unwrap();
    let base = Utc::now();
    // The daily quota resets 20 h after the run ends: far past a 5-hour window.
    gemini_day_resets_at(&fx, at(base, 20 * HOUR));
    fx.store
        .write(|tx| {
            task_ops::comment(
                tx,
                &id,
                "review: Gemini usage limit reached, click Review & merge to retry",
                REVIEW_ACTOR,
            )
        })
        .unwrap();
    fx.fake.release(4000, Some(75));
    fx.svc.tick();
    let due = fx
        .store
        .read(|c| command_ops::firings(c, AGAIN_DUE_KEY, Some(&id)))
        .unwrap();
    let (_, anchor, _) = due.first().expect("the run is due again");
    fx.store
        .write(|tx| {
            command_ops::record_firing_at(tx, AGAIN_DUE_KEY, &id, anchor, &format_iso(base))
        })
        .unwrap();
    for secs in [10 * MIN, 5 * HOUR + MIN, 19 * HOUR, 20 * HOUR + 2 * MIN - 5] {
        assert!(
            fx.svc.try_again_ended_runs_at(at(base, secs)).is_empty(),
            "no retry {secs} s after the run, before the day reset and 2 min"
        );
    }
    assert_eq!(autos(&fx, &id), 1);
    assert_eq!(
        fx.svc
            .try_again_ended_runs_at(at(base, 20 * HOUR + 2 * MIN + 5)),
        std::slice::from_ref(&id)
    );
    assert_eq!(autos(&fx, &id), 2);
}
