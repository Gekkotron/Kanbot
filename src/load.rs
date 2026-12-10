//! The load hold (docs/BEHAVIOR.md, A.1.6): while the machine's 1-minute load average is
//! above the `max_load` setting, the dispatcher starts no new worker and the review queue
//! starts no queued review. Running ones are never stopped. One gate is shared by both, so
//! they hold and release together; it releases only once the load is back under
//! [`RELEASE_RATIO`] of the limit, so it does not flap around it.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::domain::settings::Settings;
use crate::ext::load::{LoadAvg, SystemLoad};
use crate::live::ws::Hub;

/// A hold ends once the load is below this share of `max_load`.
pub const RELEASE_RATIO: f64 = 0.8;
/// The default `max_load` is this many times the CPU count.
pub const DEFAULT_PER_CPU: i64 = 2;
/// The board shows a hold only when it was looked at this recently: nothing reads the load
/// while no work waits.
pub const SHOWN_FOR: Duration = Duration::from_secs(150);

/// Work is waiting for the load to drop.
#[derive(Debug, Clone, PartialEq)]
pub struct Hold {
    pub load: f64,
    pub max_load: i64,
}

impl Hold {
    /// The load under which work starts again.
    pub fn resume_below(&self) -> f64 {
        self.max_load as f64 * RELEASE_RATIO
    }

    /// Why work waits, as the board says it.
    pub fn text(&self) -> String {
        if self.load > self.max_load as f64 {
            format!("held: load {:.1} > {}", self.load, self.max_load)
        } else {
            format!(
                "held: load {:.1}, resumes below {:.1}",
                self.load,
                self.resume_below()
            )
        }
    }

    pub fn public(&self) -> Value {
        json!({
            "load": (self.load * 100.0).round() / 100.0,
            "max_load": self.max_load,
            "resume_below": self.resume_below(),
            "text": self.text(),
        })
    }
}

/// Pure: whether work must wait, given whether it waits now. `max_load` 0 (or less) is off.
pub fn holds(held: bool, load: f64, max_load: i64) -> bool {
    if max_load <= 0 {
        return false;
    }
    let max = max_load as f64;
    if held {
        load >= max * RELEASE_RATIO
    } else {
        load > max
    }
}

#[derive(Default)]
struct State {
    held: Option<Hold>,
    checked: Option<Instant>,
}

/// The gate the dispatcher and the review queue ask before starting work.
pub struct LoadGate {
    source: Arc<dyn LoadAvg>,
    hub: Hub,
    state: Mutex<State>,
}

impl LoadGate {
    pub fn new(source: Arc<dyn LoadAvg>, hub: Hub) -> Self {
        LoadGate {
            source,
            hub,
            state: Mutex::default(),
        }
    }

    /// The running system's load.
    pub fn system(hub: Hub) -> Self {
        Self::new(Arc::new(SystemLoad), hub)
    }

    /// A gate whose load is always 0, for tests that are not about the load.
    #[cfg(test)]
    pub fn idle() -> Arc<Self> {
        let fake = crate::ext::load::FakeLoad::new(Some(0.0), 8);
        Arc::new(Self::new(Arc::new(fake), Hub::new()))
    }

    /// `max_load` when no setting is stored: twice the CPU count.
    pub fn default_max(&self) -> i64 {
        DEFAULT_PER_CPU * self.source.cpus().max(1)
    }

    /// The limit in force: the stored setting, else the default.
    pub fn max_load(&self, s: &Settings) -> i64 {
        s.max_load.unwrap_or_else(|| self.default_max())
    }

    /// Read the load now: `Some` while new work must wait. A load that cannot be read, or
    /// a limit of 0, holds nothing. A change is logged and published as `autopilot`.
    pub fn check(&self, s: &Settings) -> Option<Hold> {
        let max = self.max_load(s);
        let load = if max > 0 {
            self.source.one_minute()
        } else {
            None
        };
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let was = st.held.is_some();
        st.held = load.filter(|l| holds(was, *l, max)).map(|load| Hold {
            load,
            max_load: max,
        });
        st.checked = Some(Instant::now());
        let now = st.held.clone();
        drop(st);
        if was != now.is_some() {
            match &now {
                Some(h) => tracing::info!("load: new workers and reviews wait ({})", h.text()),
                None => tracing::info!(
                    "load: new workers and reviews may start again (load {})",
                    load.map_or_else(|| "unknown".into(), |l| format!("{l:.1}"))
                ),
            }
            self.hub.publish(json!({"type": "autopilot"}));
        }
        now
    }

    /// The hold as last seen, when it was seen lately; for the board.
    pub fn shown(&self) -> Option<Hold> {
        self.shown_at(Instant::now())
    }

    fn shown_at(&self, now: Instant) -> Option<Hold> {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let fresh = st
            .checked
            .is_some_and(|t| now.saturating_duration_since(t) <= SHOWN_FOR);
        st.held.clone().filter(|_| fresh)
    }
}

#[cfg(test)]
#[path = "load_tests.rs"]
mod tests;
