//! What the review reads from the environment (docs/BEHAVIOR.md, A.1.1, A.2.1 and A.2.3):
//! identity, paths, the merge method and the tool directories. Identity has no default.

use std::path::{Path, PathBuf};

use crate::autopilot::config::DEFAULT_COAUTHOR;
use crate::config::{env_var, expand_home};
use crate::domain::provider::{Fallback, Provider, Secret};

/// Where node, package managers and claude live when the board runs without a login shell,
/// relative to the home dir for the first one.
const TOOL_DIRS: [&str; 2] = ["/opt/homebrew/bin", "/usr/local/bin"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewConfig {
    pub data_dir: PathBuf,
    /// `KANBAN_RUNS_DIR`, else `<data dir>/runs`.
    pub runs_dir: PathBuf,
    /// `KANBAN_LOG_DIR`, else `<data dir>/logs`.
    pub log_dir: PathBuf,
    pub board_url: String,
    pub gh_user: Option<String>,
    pub git_name: Option<String>,
    pub git_email: Option<String>,
    pub coauthor: String,
    /// Raw `KANBAN_MERGE_METHOD` (`merge` or `squash`; checked by the runner).
    pub merge_method: Option<String>,
    /// `KANBAN_REVIEW_MODEL`.
    pub review_model: Option<String>,
    /// `CLAUDE_BIN`.
    pub claude_bin: Option<String>,
    /// `KANBAN_REVIEWER`; unset or unknown is Claude.
    pub reviewer: Provider,
    /// `KANBAN_REVIEWER_MODEL`.
    pub reviewer_model_env: Option<String>,
    /// `KANBAN_FIXER`; unset, unknown or not an agent is Claude.
    pub fixer: Provider,
    /// `KANBAN_FIXER_MODEL`.
    pub fixer_model_env: Option<String>,
    /// `KANBAN_REVIEW_FALLBACK`; unset or unknown is `stop`.
    pub fallback: Fallback,
    /// `GROQ_API_KEY`.
    pub groq_key: Option<Secret>,
    /// `NVIDIA_API_KEY`.
    pub nvidia_key: Option<Secret>,
    /// `CODEX_BIN`.
    pub codex_bin: Option<String>,
    /// `GEMINI_BIN`.
    pub gemini_bin: Option<String>,
    /// The process `PATH`.
    pub path: String,
    pub home: Option<PathBuf>,
    /// Neither `LANG` nor `LC_ALL` is set: jobs get `LANG=en_US.UTF-8`.
    pub lang_fallback: bool,
    /// The binary the queue starts as `kanbot review <card> <mode>`.
    pub exe: PathBuf,
}

impl ReviewConfig {
    pub fn from_env(data_dir: &Path) -> Self {
        let home = directories::BaseDirs::new().map(|b| b.home_dir().to_path_buf());
        let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("kanbot"));
        Self::from_lookup(data_dir, env_var, home.as_deref(), exe)
    }

    pub fn from_lookup(
        data_dir: &Path,
        env: impl Fn(&str) -> Option<String>,
        home: Option<&Path>,
        exe: PathBuf,
    ) -> Self {
        let set = |k: &str| {
            env(k)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        let dir = |k: &str, leaf: &str| {
            set(k).map_or_else(|| data_dir.join(leaf), |d| expand_home(&d, home))
        };
        let board_url = set("KANBAN_URL").unwrap_or_else(|| {
            format!(
                "http://{}:{}",
                set("KANBAN_HOST").unwrap_or_else(|| "127.0.0.1".into()),
                set("KANBAN_PORT").unwrap_or_else(|| "7777".into())
            )
        });
        ReviewConfig {
            data_dir: data_dir.to_path_buf(),
            runs_dir: dir("KANBAN_RUNS_DIR", "runs"),
            log_dir: dir("KANBAN_LOG_DIR", "logs"),
            board_url,
            gh_user: set("KANBAN_GH_USER"),
            git_name: set("KANBAN_GIT_NAME"),
            git_email: set("KANBAN_GIT_EMAIL"),
            coauthor: set("KANBAN_COAUTHOR").unwrap_or_else(|| DEFAULT_COAUTHOR.into()),
            merge_method: set("KANBAN_MERGE_METHOD"),
            review_model: set("KANBAN_REVIEW_MODEL"),
            claude_bin: set("CLAUDE_BIN"),
            reviewer: set("KANBAN_REVIEWER")
                .and_then(|v| Provider::parse(&v))
                .unwrap_or(Provider::Claude),
            reviewer_model_env: set("KANBAN_REVIEWER_MODEL"),
            fixer: set("KANBAN_FIXER")
                .and_then(|v| Provider::parse(&v))
                .filter(|p| p.is_agent())
                .unwrap_or(Provider::Claude),
            fixer_model_env: set("KANBAN_FIXER_MODEL"),
            fallback: set("KANBAN_REVIEW_FALLBACK")
                .and_then(|v| Fallback::parse(&v))
                .unwrap_or_default(),
            groq_key: set("GROQ_API_KEY").map(Secret::new),
            nvidia_key: set("NVIDIA_API_KEY").map(Secret::new),
            codex_bin: set("CODEX_BIN"),
            gemini_bin: set("GEMINI_BIN"),
            path: env("PATH").unwrap_or_default(),
            home: home.map(Path::to_path_buf),
            lang_fallback: env("LANG").is_none_or(|v| v.is_empty())
                && env("LC_ALL").is_none_or(|v| v.is_empty()),
            exe,
        }
    }

    /// The GitHub account of a project whose own is `project` (docs/BEHAVIOR.md, B.1.9):
    /// that one, else `KANBAN_GH_USER`.
    pub fn gh_user_for(&self, project: Option<&str>) -> Option<String> {
        crate::domain::gh_account::effective(project, self.gh_user.as_deref())
    }

    /// Settings for tests: a fixed identity, everything under `dir`.
    pub fn for_tests(dir: &Path) -> Self {
        let mut c = Self::from_lookup(dir, |_| None, Some(&dir.join("home")), "kanbot".into());
        c.gh_user = Some("bot".into());
        c.git_name = Some("Bot Name".into());
        c.git_email = Some("bot@example.test".into());
        c.path = "/usr/bin:/bin".into();
        c
    }

    fn tool_dirs(&self) -> Vec<String> {
        let mut dirs = Vec::new();
        if let Some(h) = &self.home {
            dirs.push(h.join(".local/bin").to_string_lossy().into_owned());
        }
        dirs.extend(TOOL_DIRS.map(String::from));
        dirs
    }

    /// `PATH` with the tool dirs appended: the caller's `PATH` wins, they only fill in a
    /// bare one.
    pub fn path_appended(&self) -> String {
        let mut parts = vec![self.path.clone()];
        parts.extend(self.tool_dirs());
        parts.join(":")
    }

    /// `PATH` with the tool dirs first, for claude.
    pub fn path_prefixed(&self) -> String {
        let mut parts = self.tool_dirs();
        parts.push(self.path.clone());
        parts.join(":")
    }

    /// The author and committer identity; empty unless both name and email are set.
    pub fn git_identity(&self) -> Vec<(String, String)> {
        match (&self.git_name, &self.git_email) {
            (Some(n), Some(e)) => vec![
                ("GIT_AUTHOR_NAME".into(), n.clone()),
                ("GIT_COMMITTER_NAME".into(), n.clone()),
                ("GIT_AUTHOR_EMAIL".into(), e.clone()),
                ("GIT_COMMITTER_EMAIL".into(), e.clone()),
            ],
            _ => Vec::new(),
        }
    }

    /// The environment of git and the dependency installs: identity and `PATH`, never the
    /// GitHub token (lifecycle scripts of the PR run there). Fetch and push add it
    /// themselves (`ReviewGit::with_token`).
    pub fn git_env(&self) -> Vec<(String, String)> {
        let mut env = self.git_identity();
        env.push(("PATH".into(), self.path_appended()));
        env
    }

    /// The environment of claude: the GitHub token (for the review's `gh pr diff`; a fix
    /// call drops it), tool dirs first, the git identity.
    pub fn claude_env(&self, gh_token: &str) -> Vec<(String, String)> {
        let mut env = vec![
            ("GH_TOKEN".to_string(), gh_token.to_string()),
            ("PATH".to_string(), self.path_prefixed()),
        ];
        env.extend(self.git_identity());
        env
    }
}

impl ReviewConfig {
    /// The model of `p`: `set` when given, else `KANBAN_REVIEW_MODEL` for Claude, else the
    /// provider's default (`None` for the CLIs, which pick their own).
    pub fn model_for(&self, p: Provider, set: Option<&str>) -> Option<String> {
        if let Some(m) = set.map(str::trim).filter(|m| !m.is_empty()) {
            return Some(m.to_string());
        }
        if p == Provider::Claude {
            return self.review_model.clone();
        }
        p.default_model().map(String::from)
    }

    /// The environment of codex and gemini: tool dirs first and the git identity, no token.
    pub fn agent_env(&self) -> Vec<(String, String)> {
        let mut env = vec![("PATH".to_string(), self.path_prefixed())];
        env.extend(self.git_identity());
        env
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |k| {
            pairs
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| v.to_string())
        }
    }

    #[test]
    fn identity_has_no_default() {
        let c =
            ReviewConfig::from_lookup(Path::new("/d"), env(&[]), Some(Path::new("/h")), "k".into());
        assert_eq!(
            (&c.gh_user, &c.git_name, &c.git_email),
            (&None, &None, &None)
        );
        assert_eq!(c.coauthor, "Claude <noreply@anthropic.com>");
        assert_eq!(c.runs_dir, Path::new("/d/runs"));
        assert_eq!(c.log_dir, Path::new("/d/logs"));
        assert_eq!(c.board_url, "http://127.0.0.1:7777");
        assert!(c.lang_fallback);
        assert!(c.git_identity().is_empty());
    }

    #[test]
    fn everything_is_read_from_the_environment() {
        let c = ReviewConfig::from_lookup(
            Path::new("/d"),
            env(&[
                ("KANBAN_RUNS_DIR", "~/r"),
                ("KANBAN_LOG_DIR", "/var/l"),
                ("KANBAN_GH_USER", "bot"),
                ("KANBAN_GIT_NAME", "Bot"),
                ("KANBAN_GIT_EMAIL", "b@x.test"),
                ("KANBAN_MERGE_METHOD", "squash"),
                ("KANBAN_REVIEW_MODEL", "opus"),
                ("CLAUDE_BIN", "/x/claude"),
                ("KANBAN_URL", "http://board.test"),
                ("PATH", "/usr/bin"),
                ("LANG", "C"),
            ]),
            Some(Path::new("/h")),
            "k".into(),
        );
        assert_eq!(c.runs_dir, Path::new("/h/r"));
        assert_eq!(c.log_dir, Path::new("/var/l"));
        assert_eq!(c.merge_method.as_deref(), Some("squash"));
        assert_eq!(c.board_url, "http://board.test");
        assert!(!c.lang_fallback);
        assert_eq!(
            c.path_appended(),
            "/usr/bin:/h/.local/bin:/opt/homebrew/bin:/usr/local/bin"
        );
        assert_eq!(
            c.path_prefixed(),
            "/h/.local/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin"
        );
        assert_eq!(c.git_identity().len(), 4);
        let env = c.claude_env("tok");
        assert_eq!(env[0], ("GH_TOKEN".into(), "tok".into()));
    }

    #[test]
    fn provider_settings_default_to_claude_and_stop() {
        let c =
            ReviewConfig::from_lookup(Path::new("/d"), env(&[]), Some(Path::new("/h")), "k".into());
        assert_eq!((c.reviewer, c.fixer), (Provider::Claude, Provider::Claude));
        assert_eq!(c.fallback, Fallback::Stop);
        assert_eq!(
            (&c.reviewer_model_env, &c.fixer_model_env, &c.groq_key),
            (&None, &None, &None)
        );
    }

    #[test]
    fn provider_settings_are_read_from_the_environment() {
        let c = ReviewConfig::from_lookup(
            Path::new("/d"),
            env(&[
                ("KANBAN_REVIEWER", "groq"),
                ("KANBAN_REVIEWER_MODEL", "openai/gpt-oss-20b"),
                ("KANBAN_FIXER", "codex"),
                ("KANBAN_FIXER_MODEL", "gpt-x"),
                ("KANBAN_REVIEW_FALLBACK", "fixer"),
                ("GROQ_API_KEY", "gk"),
                ("NVIDIA_API_KEY", "nk"),
                ("CODEX_BIN", "/x/codex"),
                ("GEMINI_BIN", "/x/gemini"),
            ]),
            Some(Path::new("/h")),
            "k".into(),
        );
        assert_eq!((c.reviewer, c.fixer), (Provider::Groq, Provider::Codex));
        assert_eq!(c.reviewer_model_env.as_deref(), Some("openai/gpt-oss-20b"));
        assert_eq!(c.fixer_model_env.as_deref(), Some("gpt-x"));
        assert_eq!(c.fallback, Fallback::Fixer);
        assert_eq!(c.groq_key.as_ref().map(Secret::expose), Some("gk"));
        assert_eq!(c.nvidia_key.as_ref().map(Secret::expose), Some("nk"));
        let shown = format!("{c:?}");
        assert!(
            !shown.contains("\"gk\"") && !shown.contains("\"nk\""),
            "{shown}"
        );
        assert_eq!(c.codex_bin.as_deref(), Some("/x/codex"));
        assert_eq!(c.gemini_bin.as_deref(), Some("/x/gemini"));
    }

    #[test]
    fn a_bad_reviewer_or_a_fixer_that_is_not_an_agent_is_claude() {
        let c = ReviewConfig::from_lookup(
            Path::new("/d"),
            env(&[
                ("KANBAN_REVIEWER", "openai"),
                ("KANBAN_FIXER", "groq"),
                ("KANBAN_REVIEW_FALLBACK", "claude"),
            ]),
            Some(Path::new("/h")),
            "k".into(),
        );
        assert_eq!((c.reviewer, c.fixer), (Provider::Claude, Provider::Claude));
        assert_eq!(c.fallback, Fallback::Stop);
    }

    #[test]
    fn model_for_prefers_the_setting_then_claudes_env_then_the_default() {
        let c = ReviewConfig::from_lookup(
            Path::new("/d"),
            env(&[("KANBAN_REVIEW_MODEL", "opus")]),
            Some(Path::new("/h")),
            "k".into(),
        );
        assert_eq!(
            c.model_for(Provider::Claude, Some("haiku")).as_deref(),
            Some("haiku")
        );
        assert_eq!(c.model_for(Provider::Claude, None).as_deref(), Some("opus"));
        assert_eq!(c.model_for(Provider::Codex, None), None);
        assert_eq!(
            c.model_for(Provider::Groq, None).as_deref(),
            Some("openai/gpt-oss-120b")
        );
        assert_eq!(
            c.model_for(Provider::Groq, Some(" ")).as_deref(),
            c.model_for(Provider::Groq, None).as_deref()
        );
    }

    #[test]
    fn agent_env_has_the_tool_dirs_and_identity_but_no_token() {
        let mut c = ReviewConfig::from_lookup(
            Path::new("/d"),
            env(&[("PATH", "/usr/bin")]),
            Some(Path::new("/h")),
            "k".into(),
        );
        c.git_name = Some("Bot".into());
        c.git_email = Some("b@x.test".into());
        let e = c.agent_env();
        assert_eq!(e[0].0, "PATH");
        assert!(e[0].1.starts_with("/h/.local/bin:"));
        assert!(e.iter().any(|(k, _)| k == "GIT_AUTHOR_NAME"));
        assert!(e.iter().all(|(k, _)| k != "GH_TOKEN"));
    }

    #[test]
    fn git_env_is_identity_and_path_without_a_token() {
        let mut c = ReviewConfig::from_lookup(
            Path::new("/d"),
            env(&[("PATH", "/usr/bin")]),
            Some(Path::new("/h")),
            "k".into(),
        );
        c.git_name = Some("Bot".into());
        c.git_email = Some("b@x.test".into());
        let e = c.git_env();
        let names: Vec<&str> = e.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            names,
            [
                "GIT_AUTHOR_NAME",
                "GIT_COMMITTER_NAME",
                "GIT_AUTHOR_EMAIL",
                "GIT_COMMITTER_EMAIL",
                "PATH"
            ]
        );
    }
}
