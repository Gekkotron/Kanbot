//! Which agent CLI runs the workers: text rows of the `settings` table
//! (docs/BEHAVIOR.md, A.2.11).

use super::provider::Provider;

pub const KEY_WORKER: &str = "worker_provider";
pub const KEY_WORKER_MODEL: &str = "worker_model";

/// The worker settings with defaults filled in: Claude Code, and no model (the CLI's own).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WorkerSettings {
    pub provider: Provider,
    pub model: String,
}

impl WorkerSettings {
    /// Apply one stored row. Unknown keys, unknown providers and chat APIs are ignored.
    pub fn apply(&mut self, key: &str, value: &str) {
        let text = value.trim();
        match key {
            KEY_WORKER => {
                if let Some(p) = Provider::parse(text).filter(|p| p.is_agent()) {
                    self.provider = p;
                }
            }
            KEY_WORKER_MODEL => self.model = text.to_string(),
            _ => {}
        }
    }

    /// The model to pass to the CLI; `None` when empty.
    pub fn model(&self) -> Option<&str> {
        Some(self.model.as_str()).filter(|m| !m.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_claude_and_no_model() {
        let s = WorkerSettings::default();
        assert_eq!(s.provider, Provider::Claude);
        assert_eq!(s.model(), None);
    }

    #[test]
    fn rows_apply() {
        let mut s = WorkerSettings::default();
        s.apply("worker_provider", " Codex ");
        s.apply("worker_model", "gpt-6.2-sol");
        assert_eq!(s.provider, Provider::Codex);
        assert_eq!(s.model(), Some("gpt-6.2-sol"));
    }

    #[test]
    fn non_agent_and_unknown_are_ignored() {
        let mut s = WorkerSettings::default();
        s.apply("worker_provider", "groq");
        s.apply("worker_provider", "openai");
        assert_eq!(s.provider, Provider::Claude);
    }
}
