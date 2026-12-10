//! Which provider reviews and which fixes a pull request: text rows of the `settings` table
//! (docs/BEHAVIOR.md, A.2.11).

use super::provider::{Fallback, Provider};

pub const KEY_REVIEWER: &str = "review_provider";
pub const KEY_REVIEWER_MODEL: &str = "review_model";
pub const KEY_FIXER: &str = "fix_provider";
pub const KEY_FIXER_MODEL: &str = "fix_model";
pub const KEY_FALLBACK: &str = "review_fallback";
pub const KEY_GROQ: &str = "groq_api_key";
pub const KEY_NVIDIA: &str = "nvidia_api_key";

/// Every key of [`ReviewSettings`] in the `settings` table.
pub const REVIEW_SETTINGS_KEYS: [&str; 7] = [
    KEY_REVIEWER,
    KEY_REVIEWER_MODEL,
    KEY_FIXER,
    KEY_FIXER_MODEL,
    KEY_FALLBACK,
    KEY_GROQ,
    KEY_NVIDIA,
];

/// The review provider settings with defaults filled in. An empty model means the
/// provider's own default.
#[derive(Clone, PartialEq, Eq)]
pub struct ReviewSettings {
    pub reviewer: Provider,
    pub reviewer_model: String,
    pub fixer: Provider,
    pub fixer_model: String,
    pub fallback: Fallback,
    pub groq_key: Option<String>,
    pub nvidia_key: Option<String>,
}

/// Like a derived `Debug`, but the keys only say whether they are set.
impl std::fmt::Debug for ReviewSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReviewSettings")
            .field("reviewer", &self.reviewer)
            .field("reviewer_model", &self.reviewer_model)
            .field("fixer", &self.fixer)
            .field("fixer_model", &self.fixer_model)
            .field("fallback", &self.fallback)
            .field("groq_key_set", &self.groq_key.is_some())
            .field("nvidia_key_set", &self.nvidia_key.is_some())
            .finish()
    }
}

impl Default for ReviewSettings {
    fn default() -> Self {
        ReviewSettings {
            reviewer: Provider::Claude,
            reviewer_model: String::new(),
            fixer: Provider::Claude,
            fixer_model: String::new(),
            fallback: Fallback::Stop,
            groq_key: None,
            nvidia_key: None,
        }
    }
}

impl ReviewSettings {
    /// Apply one stored row. Unknown keys and bad values are ignored; a fixer that is not
    /// an agent CLI is ignored.
    pub fn apply(&mut self, key: &str, value: &str) {
        let text = value.trim();
        match key {
            KEY_REVIEWER => {
                if let Some(p) = Provider::parse(text) {
                    self.reviewer = p;
                }
            }
            KEY_REVIEWER_MODEL => self.reviewer_model = text.to_string(),
            KEY_FIXER => {
                if let Some(p) = Provider::parse(text).filter(|p| p.is_agent()) {
                    self.fixer = p;
                }
            }
            KEY_FIXER_MODEL => self.fixer_model = text.to_string(),
            KEY_FALLBACK => {
                if let Some(f) = Fallback::parse(text) {
                    self.fallback = f;
                }
            }
            KEY_GROQ => self.groq_key = Some(text.to_string()).filter(|k| !k.is_empty()),
            KEY_NVIDIA => self.nvidia_key = Some(text.to_string()).filter(|k| !k.is_empty()),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_keep_todays_behavior() {
        let s = ReviewSettings::default();
        assert_eq!(s.reviewer, Provider::Claude);
        assert_eq!(s.fixer, Provider::Claude);
        assert_eq!(s.fallback, Fallback::Stop);
        assert_eq!(
            (s.reviewer_model.as_str(), s.fixer_model.as_str()),
            ("", "")
        );
        assert_eq!((s.groq_key, s.nvidia_key), (None, None));
    }

    #[test]
    fn rows_override_defaults() {
        let mut s = ReviewSettings::default();
        s.apply("review_provider", "groq");
        s.apply("review_model", " openai/gpt-oss-20b ");
        s.apply("fix_provider", "codex");
        s.apply("fix_model", "o3");
        s.apply("review_fallback", "fixer");
        s.apply("groq_api_key", "gsk_x");
        s.apply("nvidia_api_key", "nv_y");
        assert_eq!(s.reviewer, Provider::Groq);
        assert_eq!(s.reviewer_model, "openai/gpt-oss-20b");
        assert_eq!(s.fixer, Provider::Codex);
        assert_eq!(s.fixer_model, "o3");
        assert_eq!(s.fallback, Fallback::Fixer);
        assert_eq!(s.groq_key.as_deref(), Some("gsk_x"));
        assert_eq!(s.nvidia_key.as_deref(), Some("nv_y"));
        let shown = format!("{s:?}");
        assert!(
            !shown.contains("gsk_x") && !shown.contains("nv_y"),
            "{shown}"
        );
    }

    #[test]
    fn bad_values_and_unknown_keys_are_ignored() {
        let mut s = ReviewSettings::default();
        s.apply("review_provider", "openai");
        s.apply("fix_provider", "groq");
        s.apply("review_fallback", "retry");
        s.apply("groq_api_key", "  ");
        s.apply("colour", "red");
        assert_eq!(s, ReviewSettings::default());
    }
}
