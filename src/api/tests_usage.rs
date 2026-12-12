//! The usage gate on the API (T-523, docs/BEHAVIOR.md, A.1.6, A.3.1 and B.2.3): the three
//! settings, `GET /api/usage` and the `usage` of `GET /api/agents`.

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::testutil::Harness;
use crate::domain::time::format_iso;

async fn patch(h: &Harness, body: Value) -> (StatusCode, Value) {
    h.req("PATCH", "/api/settings", Some(body)).await
}

/// Let the fake source answer: the 5-hour window at `p5` %, the week at 10 %.
fn answer(h: &Harness, p5: f64) {
    let t = |d: i64| format_iso(chrono::Utc::now() + chrono::Duration::seconds(d));
    h.usage.set(Ok(format!(
        r#"{{"five_hour":{{"utilization":{p5},"resets_at":"{}"}},
            "seven_day":{{"utilization":10,"resets_at":"{}"}}}}"#,
        t(3600),
        t(86_400)
    )));
}

#[tokio::test]
async fn the_usage_settings_have_defaults_and_can_be_set() {
    let h = Harness::new();
    let (_, s) = h.get("/api/settings").await;
    assert_eq!(
        (&s["usage_hold_5h"], &s["usage_hold_week"], &s["usage_pace"]),
        (&json!(90), &json!(98), &json!(true))
    );
    let (code, s) = patch(
        &h,
        json!({"usage_hold_5h": 0, "usage_hold_week": 100, "usage_pace": false}),
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(
        (&s["usage_hold_5h"], &s["usage_hold_week"], &s["usage_pace"]),
        (&json!(0), &json!(100), &json!(false))
    );
    assert_eq!(h.get("/api/settings").await.1["usage_hold_week"], 100);
}

#[tokio::test]
async fn the_usage_settings_are_strict() {
    let h = Harness::new();
    for bad in [
        json!({"usage_hold_5h": -1}),
        json!({"usage_hold_5h": 101}),
        json!({"usage_hold_week": 2.5}),
        json!({"usage_hold_week": "90"}),
        json!({"usage_pace": 1}),
        json!({"usage_pace": "true"}),
    ] {
        let (code, _) = patch(&h, bad.clone()).await;
        assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
    }
    assert_eq!(
        patch(&h, json!({"usage_hold_5h": 100})).await.0,
        StatusCode::OK
    );
}

#[tokio::test]
async fn changing_a_usage_setting_publishes_autopilot_and_only_a_change() {
    let h = Harness::new();
    let mut rx = h.state.hub.subscribe();
    patch(&h, json!({"usage_hold_5h": 50})).await;
    assert_eq!(rx.try_recv().unwrap(), json!({"type": "autopilot"}));
    patch(&h, json!({"usage_hold_5h": 50})).await;
    assert!(rx.try_recv().is_err(), "the same value is no change");
}

#[tokio::test]
async fn get_usage_reads_and_shows_the_gate() {
    let h = Harness::new();
    answer(&h, 95.0);
    let (code, u) = h.get("/api/usage").await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(h.usage.calls(), 1);
    assert_eq!(u["five_hour"]["pct"], 95.0);
    assert_eq!(u["hold"], "held: 5-hour usage 95% >= 90%");
    assert_eq!(u["error"], Value::Null);
    assert_eq!(
        u["limits"],
        json!({"hold_5h": 90, "hold_week": 98, "pace": true, "auto": false})
    );
    h.get("/api/usage").await;
    assert_eq!(h.usage.calls(), 1, "the next read is 5 minutes away");
}

#[tokio::test]
async fn get_usage_shows_a_read_error() {
    let h = Harness::new();
    let (_, u) = h.get("/api/usage").await;
    assert_eq!(u["error"], "usage is not read here");
    assert_eq!((&u["five_hour"], &u["hold"]), (&Value::Null, &Value::Null));
}

#[tokio::test]
async fn the_agents_show_the_usage_without_reading_it() {
    let h = Harness::new();
    answer(&h, 95.0);
    patch(
        &h,
        json!({"usage_hold_5h": 0, "usage_hold_week": 0, "usage_pace": false}),
    )
    .await;
    let (_, a) = h.get("/api/agents").await;
    assert_eq!(h.usage.calls(), 0, "the agents never read");
    assert_eq!(a["usage"]["five_hour"], Value::Null, "nothing read yet");
    assert_eq!(a["usage"]["limits"]["hold_5h"], 0);
    // The agents marked the board as looking, so the background tick reads even with no rule.
    let s = h.state.store.read(crate::store::settings::current).unwrap();
    h.state.usage.claude.refresh(&s, 0);
    assert_eq!(h.usage.calls(), 1);
    let (_, a) = h.get("/api/agents").await;
    assert_eq!(a["usage"]["five_hour"]["pct"], 95.0);
    assert_eq!(a["usage"]["hold"], Value::Null, "the limit is off");
    // The forecast shows even with the pace rule off; the cap does not.
    assert_eq!(a["usage"]["forecast"]["five_hour"]["pct"], 95.0);
    assert_eq!(a["usage"]["forecast"]["cap"], Value::Null);
    assert_eq!(
        a["usage"]["forecast"]["readings"].as_array().unwrap().len(),
        1
    );
}

#[tokio::test]
async fn settings_auto_agents_roundtrip() {
    let h = Harness::new();
    let (_, s) = h.get("/api/settings").await;
    assert_eq!(
        (&s["auto_agents"], &s["auto_agents_max"]),
        (&json!(false), &json!(8))
    );
    let mut rx = h.state.hub.subscribe();
    let (code, s) = patch(&h, json!({"auto_agents": true, "auto_agents_max": 12})).await;
    assert_eq!(code, StatusCode::OK, "{s}");
    assert_eq!(
        (&s["auto_agents"], &s["auto_agents_max"]),
        (&json!(true), &json!(12))
    );
    assert_eq!(rx.try_recv().unwrap(), json!({"type": "autopilot"}));
    let (_, got) = h.get("/api/settings").await;
    assert_eq!(got, s);
    patch(&h, json!({"auto_agents_max": 12})).await;
    assert!(rx.try_recv().is_err(), "the same value is no change");
    patch(&h, json!({"auto_agents_max": 6})).await;
    assert_eq!(rx.try_recv().unwrap(), json!({"type": "autopilot"}));
}

#[tokio::test]
async fn settings_auto_agents_max_range() {
    let h = Harness::new();
    for bad in [
        json!({"auto_agents_max": 0}),
        json!({"auto_agents_max": 51}),
        json!({"auto_agents_max": "8"}),
        json!({"auto_agents": 1}),
    ] {
        let (code, _) = patch(&h, bad.clone()).await;
        assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
    }
    let (code, s) = patch(&h, json!({"auto_agents_max": 50})).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(s["auto_agents_max"], 50);
}
