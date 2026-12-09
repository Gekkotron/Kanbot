//! Keep the machine awake while workers run (docs/BEHAVIOR.md, A.1.2): after every sync
//! and dispatcher pass the board holds a sleep assertion when at least one `workers` row is
//! `running`, and drops it when none is. A worker mid-reply when the machine idle-sleeps
//! ends its turn on an API error.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use super::Ctx;
use crate::ext::awake::{assertion, release};
use crate::ext::{Cmd, Detached};
use crate::store::workers;

/// The sleep assertion, held while workers run.
#[derive(Debug)]
pub struct Awake {
    os: String,
    /// The board's pid: the assertion ends with it.
    pid: u32,
    held: Mutex<Held>,
}

#[derive(Debug, Default)]
struct Held {
    process: Option<Detached>,
    /// The last start failed (warned once until one works).
    failing: bool,
}

impl Default for Awake {
    fn default() -> Self {
        Awake::new(std::env::consts::OS, std::process::id())
    }
}

impl Awake {
    pub fn new(os: &str, pid: u32) -> Self {
        Awake {
            os: os.to_string(),
            pid,
            held: Mutex::default(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The pid of the live assertion, if one is held.
    pub fn held_pid(&self) -> Option<u32> {
        let held = self.lock();
        held.process
            .as_ref()
            .filter(|p| p.poll().is_none())
            .map(|p| p.pid)
    }

    /// Hold the assertion while `running > 0`, starting it again if it died; drop it at 0.
    pub fn update(&self, cmd: &dyn Cmd, log: &Path, running: usize) {
        let Some(spec) = assertion(&self.os, self.pid) else {
            return;
        };
        let mut held = self.lock();
        let live = held.process.as_ref().is_some_and(|p| p.poll().is_none());
        if running == 0 {
            if let Some(p) = held.process.take()
                && live
            {
                if let Err(e) = release(cmd, p.pid) {
                    tracing::warn!("autopilot: could not end the sleep assertion: {e}");
                }
                tracing::info!("autopilot: no worker running, the machine may sleep");
            }
            return;
        }
        if live {
            return;
        }
        match cmd.spawn_detached(&spec, log) {
            Ok(p) => {
                tracing::info!(
                    "autopilot: keeping the machine awake ({running} worker(s) running)"
                );
                held.process = Some(p);
                held.failing = false;
            }
            Err(e) => {
                held.process = None;
                if !held.failing {
                    tracing::warn!("autopilot: could not start `{}`: {e}", spec.line());
                }
                held.failing = true;
            }
        }
    }
}

impl Ctx {
    /// Update the sleep assertion from the number of running workers.
    pub fn keep_awake(&self) {
        let running = match self.store.read(workers::running) {
            Ok(rows) => rows.len(),
            Err(e) => {
                tracing::warn!("autopilot: cannot count running workers: {e}");
                return;
            }
        };
        self.awake.update(&*self.cmd, &self.awake_log(), running);
    }

    /// [`Ctx::keep_awake`], then `result`: what every pass ends with.
    pub fn awake_after<T>(&self, result: T) -> T {
        self.keep_awake();
        result
    }

    fn awake_log(&self) -> PathBuf {
        self.cfg.data_dir.join("logs").join("awake.log")
    }
}

#[cfg(test)]
#[path = "awake_tests.rs"]
mod tests;
