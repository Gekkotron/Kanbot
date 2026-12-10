//! The hooks the runner answers.

use std::sync::Arc;

use super::Runner;
use crate::hooks::Hooks;

/// The hooks this phase makes live: a card became Approved, a setting changed or the
/// autopilot was turned on, so the dispatcher runs soon; a person answered a waiting worker,
/// so the sync runs soon.
pub struct AutopilotHooks {
    runner: Arc<Runner>,
}

impl AutopilotHooks {
    pub fn new(runner: Arc<Runner>) -> Self {
        AutopilotHooks { runner }
    }
}

impl Hooks for AutopilotHooks {
    fn wake_dispatcher(&self) {
        self.runner.wake();
    }

    fn wake_sync(&self) {
        self.runner.wake_sync();
    }
}
