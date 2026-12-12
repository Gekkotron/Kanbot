//! Who reviews and who fixes a pull request (docs/BEHAVIOR.md, A.2.11): the agent CLIs
//! (claude, codex, gemini) can read code and edit it; the chat APIs (Groq, NVIDIA) only read
//! a diff, so they can review but never fix.

/// A review or fix provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Provider {
    #[default]
    Claude,
    Codex,
    Gemini,
    Groq,
    Nvidia,
}

/// What a non-Claude reviewer's failed review does (setting `review_fallback`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Fallback {
    /// Stop: the card says why; a person can pick another reviewer from the card.
    #[default]
    Stop,
    /// Review with the fixer agent instead, and say so on the card.
    Fixer,
}

/// Client-facing refusal of an unknown reviewer.
pub const REVIEWER_VALUES: &str = "reviewer must be claude, codex, gemini, groq or nvidia";
/// Client-facing refusal of an unknown fixer.
pub const FIXER_VALUES: &str = "fixer must be claude, codex or gemini";
/// Client-facing refusal of an unknown worker agent.
pub const WORKER_VALUES: &str = "worker must be claude, codex or gemini";
/// Client-facing refusal of an unknown fallback.
pub const FALLBACK_VALUES: &str = "fallback must be stop or fixer";

impl Provider {
    pub const ALL: [Provider; 5] = [
        Provider::Claude,
        Provider::Codex,
        Provider::Gemini,
        Provider::Groq,
        Provider::Nvidia,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Provider::Claude => "claude",
            Provider::Codex => "codex",
            Provider::Gemini => "gemini",
            Provider::Groq => "groq",
            Provider::Nvidia => "nvidia",
        }
    }

    pub fn parse(s: &str) -> Option<Provider> {
        Provider::ALL
            .into_iter()
            .find(|p| p.as_str().eq_ignore_ascii_case(s.trim()))
    }

    /// The name people read in comments and the UI.
    pub fn name(self) -> &'static str {
        match self {
            Provider::Claude => "Claude",
            Provider::Codex => "Codex",
            Provider::Gemini => "Gemini",
            Provider::Groq => "Groq",
            Provider::Nvidia => "NVIDIA",
        }
    }

    /// The name of the CLI itself, as the settings and the start errors say it.
    pub fn cli_name(self) -> &'static str {
        match self {
            Provider::Claude => "Claude Code",
            Provider::Gemini => "Gemini CLI",
            p => p.name(),
        }
    }

    /// An agent CLI that can edit and commit (a possible fixer); the others are chat APIs.
    pub fn is_agent(self) -> bool {
        matches!(self, Provider::Claude | Provider::Codex | Provider::Gemini)
    }

    /// The model used when none is set. The CLIs pick their own.
    pub fn default_model(self) -> Option<&'static str> {
        match self {
            Provider::Groq => Some("openai/gpt-oss-120b"),
            Provider::Nvidia => Some("meta/llama-3.3-70b-instruct"),
            _ => None,
        }
    }

    /// Model names the UI suggests; any other name is accepted.
    pub fn suggested_models(self) -> &'static [&'static str] {
        match self {
            Provider::Claude => &["opus", "sonnet", "haiku"],
            Provider::Codex => &["gpt-6.2-sol", "gpt-6.2-astra"],
            Provider::Gemini => &["gemini-2.5-pro", "gemini-3-pro-preview", "gemini-3.5-flash"],
            Provider::Groq => &[
                "openai/gpt-oss-120b",
                "openai/gpt-oss-20b",
                "qwen/qwen3.8-27b",
            ],
            Provider::Nvidia => &[
                "meta/llama-3.3-70b-instruct",
                "qwen/qwen2.5-coder-32b-instruct",
            ],
        }
    }

    /// The OpenAI-compatible chat completions URL of a chat API.
    pub fn api_url(self) -> Option<&'static str> {
        match self {
            Provider::Groq => Some("https://api.groq.com/openai/v1/chat/completions"),
            Provider::Nvidia => Some("https://integrate.api.nvidia.com/v1/chat/completions"),
            _ => None,
        }
    }

    /// The environment variable holding a chat API's key.
    pub fn key_env(self) -> Option<&'static str> {
        match self {
            Provider::Groq => Some("GROQ_API_KEY"),
            Provider::Nvidia => Some("NVIDIA_API_KEY"),
            _ => None,
        }
    }

    /// The `Co-Authored-By` value of the commits the runner makes for this fixer.
    pub fn coauthor(self) -> &'static str {
        match self {
            Provider::Claude => "Claude <noreply@anthropic.com>",
            Provider::Codex => "Codex <noreply@openai.com>",
            Provider::Gemini => "Gemini <noreply@google.com>",
            Provider::Groq => "Groq <noreply@groq.com>",
            Provider::Nvidia => "NVIDIA <noreply@nvidia.com>",
        }
    }
}

/// An API key: its `Debug` never shows the value, so a logged config cannot leak it.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Secret(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

/// An API key safe to write into a curl config file: no whitespace, no control characters,
/// no quote or backslash (a newline would add a curl option).
pub fn key_is_safe(key: &str) -> bool {
    !key.is_empty()
        && key
            .chars()
            .all(|c| !c.is_whitespace() && !c.is_control() && c != '"' && c != '\\')
}

impl Fallback {
    pub fn as_str(self) -> &'static str {
        match self {
            Fallback::Stop => "stop",
            Fallback::Fixer => "fixer",
        }
    }

    pub fn parse(s: &str) -> Option<Fallback> {
        match s.trim().to_ascii_lowercase().as_str() {
            "stop" => Some(Fallback::Stop),
            "fixer" => Some(Fallback::Fixer),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_provider_round_trips() {
        for p in Provider::ALL {
            assert_eq!(Provider::parse(p.as_str()), Some(p));
        }
        assert_eq!(Provider::parse(" groq "), Some(Provider::Groq));
        assert_eq!(Provider::parse("Groq"), Some(Provider::Groq));
        assert_eq!(Fallback::parse("Fixer"), Some(Fallback::Fixer));
        assert_eq!(Provider::parse("openai"), None);
        assert_eq!(Provider::parse(""), None);
    }

    #[test]
    fn only_the_clis_can_fix_and_only_the_apis_have_urls_and_keys() {
        let agents: Vec<_> = Provider::ALL.into_iter().filter(|p| p.is_agent()).collect();
        assert_eq!(
            agents,
            [Provider::Claude, Provider::Codex, Provider::Gemini]
        );
        for p in Provider::ALL {
            assert_eq!(p.api_url().is_some(), !p.is_agent(), "{p:?}");
            assert_eq!(p.key_env().is_some(), !p.is_agent(), "{p:?}");
            assert_eq!(p.default_model().is_some(), !p.is_agent(), "{p:?}");
        }
        assert_eq!(Provider::Groq.key_env(), Some("GROQ_API_KEY"));
        assert_eq!(Provider::Nvidia.name(), "NVIDIA");
        assert_eq!(Provider::Claude.cli_name(), "Claude Code");
        assert_eq!(Provider::Codex.cli_name(), "Codex");
        assert_eq!(Provider::Gemini.cli_name(), "Gemini CLI");
    }

    #[test]
    fn a_secret_never_shows_in_debug() {
        let s = Secret::new("gsk_live");
        assert_eq!(s.expose(), "gsk_live");
        assert!(!format!("{s:?}").contains("gsk_live"));
    }

    #[test]
    fn only_one_word_keys_are_safe() {
        assert!(key_is_safe("gsk_abc-123.XYZ"));
        for bad in ["", "a b", "a\nb", "a\tb", "a\"b", "a\\b", "a\u{7f}b"] {
            assert!(!key_is_safe(bad), "{bad:?}");
        }
    }

    #[test]
    fn fallback_round_trips_and_defaults_to_stop() {
        assert_eq!(Fallback::default(), Fallback::Stop);
        for f in [Fallback::Stop, Fallback::Fixer] {
            assert_eq!(Fallback::parse(f.as_str()), Some(f));
        }
        assert_eq!(Fallback::parse("claude"), None);
    }
}
