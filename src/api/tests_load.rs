//! The load limit in the settings and the hold on the board (T-517, docs/BEHAVIOR.md, B.2.3
//! and A.3.1).

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::testutil::Harness;
use crate::store::settings as store_settings;

async fn patch(h: &Harness, body: Value) -> (StatusCode, Value) {
    h.req("PATCH", "/api/settings", Some(body)).await
}

#[tokio::test]
async fn max_load_defaults_to_twice_the_cpus_and_can_be_set() {
    let h = Harness::new();
    let (_, s) = h.get("/api/settings").await;
    assert_eq!(s["max_load"], 16, "8 CPUs in the harness");
    let (code, s) = patch(&h, json!({"max_load": 30})).await;
    assert_eq!((code, s["max_load"].clone()), (StatusCode::OK, json!(30)));
    let (code, s) = patch(&h, json!({"max_load": 0})).await;
    assert_eq!((code, s["max_load"].clone()), (StatusCode::OK, json!(0)));
    let stored = h.state.store.read(store_settings::current).unwrap();
    assert_eq!(stored.max_load, Some(0));
}

#[tokio::test]
async fn max_load_is_a_whole_number_from_0_to_1000() {
    let h = Harness::new();
    for bad in [
        json!({"max_load": -1}),
        json!({"max_load": 1001}),
        json!({"max_load": 2.5}),
        json!({"max_load": "20"}),
    ] {
        let (code, _) = patch(&h, bad.clone()).await;
        assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
    }
    assert_eq!(patch(&h, json!({"max_load": 1000})).await.0, StatusCode::OK);
}

#[tokio::test]
async fn the_agents_say_why_work_waits() {
    let h = Harness::new();
    let (_, a) = h.get("/api/agents").await;
    assert_eq!(a["hold"], Value::Null, "nothing waits");
    patch(&h, json!({"max_load": 20})).await;
    h.load.set(Some(75.0));
    let s = h.state.store.read(store_settings::current).unwrap();
    assert!(h.state.load.check(&s).is_some());
    let (_, a) = h.get("/api/agents").await;
    assert_eq!(
        a["hold"],
        json!({"load": 75.0, "max_load": 20, "resume_below": 16.0,
               "text": "held: load 75.0 > 20"})
    );
}

#[tokio::test]
async fn changing_max_load_releases_a_hold_at_once() {
    let h = Harness::new();
    patch(&h, json!({"max_load": 20})).await;
    h.load.set(Some(75.0));
    let s = h.state.store.read(store_settings::current).unwrap();
    assert!(h.state.load.check(&s).is_some());
    patch(&h, json!({"max_load": 0})).await;
    assert_eq!(h.get("/api/agents").await.1["hold"], Value::Null);
}
