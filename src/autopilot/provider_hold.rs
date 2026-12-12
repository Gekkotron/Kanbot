//! The worker CLI that super.engineering refused (off for the workspace, or not installed):
//! no card starts on it for [`WINDOW`], so the dispatcher does not claim every Approved card
//! just to see the same refusal (docs/BEHAVIOR.md, A.1.8, step 4). In memory only: a restart
//! forgets it, and the next refusal sets it again.

use std::collections::HashMap;
use std::sync::Mutex;

use chrono::{DateTime, Duration, Utc};

use crate::domain::provider::Provider;

/// How long a refused CLI holds the starts.
pub const WINDOW: Duration = Duration::minutes(10);

#[derive(Debug, Default)]
pub struct ProviderHolds {
    until: Mutex<HashMap<Provider, DateTime<Utc>>>,
}

impl ProviderHolds {
    /// `provider` was refused at `now`.
    pub fn set(&self, provider: Provider, now: DateTime<Utc>) {
        self.until
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(provider, now + WINDOW);
    }

    /// Whether `provider` is still held at `now`.
    pub fn active(&self, provider: Provider, now: DateTime<Utc>) -> bool {
        self.until
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&provider)
            .is_some_and(|until| now < *until)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_holds_one_provider_for_ten_minutes() {
        let holds = ProviderHolds::default();
        let t = Utc::now();
        assert!(!holds.active(Provider::Gemini, t));
        holds.set(Provider::Gemini, t);
        assert!(holds.active(Provider::Gemini, t + Duration::minutes(9)));
        assert!(!holds.active(Provider::Gemini, t + Duration::minutes(10)));
        assert!(!holds.active(Provider::Codex, t));
    }
}
