use std::sync::Mutex;

use super::*;
use crate::domain::provider::Provider::{Claude, Codex, Gemini, Groq};
use crate::store::command_ops;
use crate::store::testutil::{add_task, temp_store};
use crate::store::worker_ops;
use crate::store::workers::{self, NewWorker};

fn settings(w: Provider, r: Provider, f: Provider) -> (WorkerSettings, ReviewSettings) {
    let w = WorkerSettings {
        provider: w,
        ..WorkerSettings::default()
    };
    let r = ReviewSettings {
        reviewer: r,
        fixer: f,
        ..ReviewSettings::default()
    };
    (w, r)
}

#[test]
fn in_use_orders_and_dedupes() {
    let (w, r) = settings(Codex, Claude, Codex);
    assert_eq!(UsageGates::in_use(&w, &r, &[]), [Codex, Claude]);
    assert_eq!(
        UsageGates::in_use(&w, &r, &[Gemini, Claude, Gemini]),
        [Codex, Claude, Gemini]
    );
}

#[test]
fn in_use_skips_providers_without_a_cli() {
    let (w, r) = settings(Claude, Groq, Provider::Nvidia);
    assert_eq!(UsageGates::in_use(&w, &r, &[]), [Claude]);
}

#[test]
fn get_returns_the_gate_of_the_cli() {
    let g = UsageGates::off();
    assert!(Arc::ptr_eq(g.get(Codex), &g.codex));
    assert!(Arc::ptr_eq(g.get(Gemini), &g.gemini));
    assert!(Arc::ptr_eq(g.get(Claude), &g.claude));
}

fn worker(store: &crate::store::Store, task: &str, provider: Option<Provider>) {
    add_task(store, task);
    let id = store
        .write(|tx| workers::insert(tx, &NewWorker::claim(task, "default", "a")))
        .unwrap();
    if let Some(p) = provider {
        store
            .write(|tx| worker_ops::set_agent(tx, id, p, None))
            .unwrap();
    }
}

#[test]
fn running_agents_on_counts_by_provider() {
    let (_d, store) = temp_store();
    worker(&store, "T-001", None);
    worker(&store, "T-002", Some(Claude));
    worker(&store, "T-003", Some(Codex));
    add_task(&store, "T-004");
    add_task(&store, "T-005");
    store
        .write(|tx| {
            command_ops::insert_running(tx, "review", "T-004", "r", "{\"reviewer\":\"codex\"}")?;
            // No reviewer in its ctx: the setting's (claude here).
            command_ops::insert_running(tx, "review", "T-005", "r", "{}")?;
            Ok(())
        })
        .unwrap();
    let n = |p, setting, fixer| {
        store
            .read(|c| workers::running_agents_on(c, "review", p, setting, fixer))
            .unwrap()
    };
    // With the fixer on Gemini, the reviewer alone splits the reviews between Claude and Codex.
    // Codex: 1 worker + the review whose own reviewer is codex.
    assert_eq!(n(Codex, Claude, Gemini), 2);
    // Claude: 2 workers + the review that follows the setting.
    assert_eq!(n(Claude, Claude, Gemini), 3);
    // With the setting on codex the review without a reviewer counts for codex.
    assert_eq!(n(Codex, Codex, Gemini), 3);
    assert_eq!(n(Gemini, Claude, Claude), 0);
    // A review job runs its fixer too: with the fixer on Claude both running reviews count
    // for Claude, whatever their reviewer, and each counts once.
    assert_eq!(n(Claude, Codex, Claude), 4);
    assert_eq!(n(Claude, Claude, Claude), 4);
    // With the fixer on Gemini both reviews count for Gemini as well.
    assert_eq!(n(Gemini, Claude, Gemini), 2);
    assert_eq!(
        store.read(workers::running_providers).unwrap(),
        [Claude, Claude, Codex]
    );
}

/// A source whose answer is not Claude's shape: only its own `parse` can read it.
struct DayOnly;

impl crate::ext::usage::UsageSource for DayOnly {
    fn fetch(&self) -> Result<String, String> {
        Ok("day 40".into())
    }

    fn parse(&self, body: &str) -> Result<crate::domain::usage::Reading, String> {
        assert_eq!(body, "day 40");
        Ok(crate::domain::usage::Reading {
            day: Some(crate::domain::usage::Window {
                pct: 40.0,
                resets_at: chrono::Utc::now().timestamp() + 3600,
            }),
            ..Default::default()
        })
    }
}

#[test]
fn a_gate_parses_through_its_source() {
    let g = UsageGate::new(Arc::new(DayOnly), crate::live::ws::Hub::new());
    let s = Settings::defaults(None);
    g.asked();
    g.refresh(&s, 0);
    let v = g.public(&s);
    assert_eq!(v["error"], Value::Null);
    assert_eq!(v["day"]["pct"], 40.0);
    assert_eq!(v["five_hour"], Value::Null);
}

/// A source that remembers the model it was last told.
struct Models(Mutex<Option<Option<String>>>);

impl crate::ext::usage::UsageSource for Models {
    fn fetch(&self) -> Result<String, String> {
        Err("not read".into())
    }

    fn set_model(&self, model: Option<&str>) {
        *self.0.lock().unwrap() = Some(model.map(String::from));
    }
}

#[test]
fn refresh_hands_the_current_worker_model_to_the_gemini_source() {
    let source = Arc::new(Models(Mutex::new(None)));
    let gates = UsageGates {
        claude: UsageGate::off(),
        codex: UsageGate::off(),
        gemini: Arc::new(UsageGate::new(source.clone(), crate::live::Hub::new())),
    };
    let snap = |model: Option<&str>| Snapshot {
        settings: Settings::defaults(None),
        worker: Gemini,
        worker_model: model.map(String::from),
        in_use: vec![(Gemini, 0)],
    };
    gates.refresh(&snap(Some("gemini-2.5-flash")));
    assert_eq!(
        source.0.lock().unwrap().clone(),
        Some(Some("gemini-2.5-flash".into()))
    );
    // The setting emptied: the source goes back to the default model, without a restart.
    gates.refresh(&snap(None));
    assert_eq!(source.0.lock().unwrap().clone(), Some(None));
}

#[test]
fn limit_reset_is_the_five_hour_reset_but_the_day_reset_for_gemini() {
    let g = Arc::new(UsageGates {
        claude: UsageGate::off(),
        codex: UsageGate::off(),
        gemini: Arc::new(UsageGate::new(
            Arc::new(DayOnly),
            crate::live::ws::Hub::new(),
        )),
    });
    let s = Settings::defaults(None);
    g.gemini.asked();
    g.gemini.refresh(&s, 0);
    let r = g.limit_reset(Gemini).expect("the day window resets");
    assert!(r.at > chrono::Utc::now());
    // The day window: a failure up to 24 h before its reset is still in it.
    assert_eq!(r.window_secs, 24 * 3600);
    // 40% of the day used: not spent, so only a daily-quota failure waits for this reset.
    assert!(!r.confirmed);
    assert_eq!(g.gemini.five_hour_resets_at(), None);
    assert_eq!(g.limit_reset(Codex), None);
    assert_eq!(g.limit_reset(Claude), None);
}
