use std::sync::Arc;
use std::time::{Duration, Instant};

use super::*;
use crate::ext::load::FakeLoad;

fn gate(load: Option<f64>) -> (Arc<FakeLoad>, LoadGate, Hub) {
    let fake = Arc::new(FakeLoad::new(load, 10));
    let hub = Hub::new();
    let gate = LoadGate::new(Arc::clone(&fake) as Arc<dyn LoadAvg>, hub.clone());
    (fake, gate, hub)
}

fn limit(n: Option<i64>) -> Settings {
    let mut s = Settings::defaults(None);
    s.max_load = n;
    s
}

#[test]
fn holds_above_the_limit_and_releases_under_eighty_percent() {
    assert!(!holds(false, 20.0, 20));
    assert!(holds(false, 20.1, 20));
    // Held: stays held until the load is under 16.
    assert!(holds(true, 19.0, 20));
    assert!(holds(true, 16.0, 20));
    assert!(!holds(true, 15.9, 20));
}

#[test]
fn a_limit_of_zero_is_off() {
    assert!(!holds(false, 500.0, 0));
    assert!(!holds(true, 500.0, 0));
}

#[test]
fn the_default_limit_is_twice_the_cpu_count() {
    let (_f, g, _h) = gate(Some(1.0));
    assert_eq!(g.default_max(), 20);
    assert_eq!(g.max_load(&limit(None)), 20);
    assert_eq!(g.max_load(&limit(Some(7))), 7);
}

#[test]
fn hold_then_hysteresis_then_release() {
    let (fake, g, _h) = gate(Some(75.0));
    let s = limit(Some(20));
    let hold = g.check(&s).expect("held at 75 > 20");
    assert_eq!(hold.text(), "held: load 75.0 > 20");
    fake.set(Some(18.0));
    let hold = g.check(&s).expect("still held between 16 and 20");
    assert_eq!(hold.text(), "held: load 18.0, resumes below 16.0");
    fake.set(Some(15.0));
    assert_eq!(g.check(&s), None);
    // Released: 18 is under the limit, so it does not hold again.
    fake.set(Some(18.0));
    assert_eq!(g.check(&s), None);
}

#[test]
fn an_unreadable_load_holds_nothing() {
    let (fake, g, _h) = gate(Some(99.0));
    let s = limit(Some(20));
    assert!(g.check(&s).is_some());
    fake.set(None);
    assert_eq!(g.check(&s), None);
}

#[test]
fn turning_it_off_releases_at_once() {
    let (_f, g, _h) = gate(Some(99.0));
    assert!(g.check(&limit(Some(20))).is_some());
    assert_eq!(g.check(&limit(Some(0))), None);
}

#[test]
fn a_change_is_published_once() {
    let (fake, g, hub) = gate(Some(30.0));
    let mut rx = hub.subscribe();
    let s = limit(Some(20));
    g.check(&s);
    g.check(&s);
    assert_eq!(rx.try_recv().unwrap(), json!({"type": "autopilot"}));
    assert!(rx.try_recv().is_err(), "no message while it stays held");
    fake.set(Some(1.0));
    g.check(&s);
    assert_eq!(rx.try_recv().unwrap(), json!({"type": "autopilot"}));
}

#[test]
fn the_board_sees_a_recent_hold_only() {
    let (_f, g, _h) = gate(Some(30.0));
    assert_eq!(g.shown(), None, "never looked at");
    g.check(&limit(Some(20)));
    assert_eq!(g.shown().map(|h| h.max_load), Some(20));
    let later = Instant::now() + SHOWN_FOR + Duration::from_secs(1);
    assert_eq!(g.shown_at(later), None);
}

#[test]
fn public_shape() {
    let h = Hold {
        load: 75.256,
        max_load: 20,
    };
    assert_eq!(
        h.public(),
        json!({"load": 75.26, "max_load": 20, "resume_below": 16.0, "text": "held: load 75.3 > 20"})
    );
}
