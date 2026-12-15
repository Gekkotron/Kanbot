//! Autopilot settings read from the environment (docs/BEHAVIOR.md, A.1.1). Identity has no
//! default: `KANBAN_GH_USER`, `KANBAN_GIT_NAME` and `KANBAN_GIT_EMAIL` stay `None` when
//! unset.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::model::WorkerModels;
use crate::config::{env_var, expand_home};
use crate::ext::se::tool_path;

/// Time between two sync passes.
pub const SYNC_EVERY: Duration = Duration::from_secs(60);
/// How long a running worker may have no agent before its card is blocked.
pub const GONE_AFTER_SECS: i64 = 15 * 60;
/// An unchanged agent status is pushed again this often, so the board can tell the sync is
/// alive.
pub const HEARTBEAT_SECS: i64 = 120;
/// The Co-Authored-By value when `KANBAN_COAUTHOR` is unset.
pub const DEFAULT_COAUTHOR: &str = "Claude <noreply@anthropic.com>";

/// The Orca command a bare install has on the tool `PATH`: `orca`, but `orca-ide` on Linux,
/// where `orca` is another program.
pub fn default_orca_bin() -> &'static str {
    orca_bin_for(std::env::consts::OS)
}

fn orca_bin_for(os: &str) -> &'static str {
    if os == "linux" { "orca-ide" } else { "orca" }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutopilotConfig {
    pub data_dir: PathBuf,
    /// `KANBAN_AUTOPILOT_ROOT`, default the data dir: the `--worktree` of the preflight.
    pub root: PathBuf,
    /// `KANBAN_SE_BIN`, default `~/.super.engineering/bin/se`.
    pub se_bin: PathBuf,
    /// `KANBAN_ORCA_BIN`, default `orca` (`orca-ide` on Linux), found on the tool `PATH`.
    /// Runs the workers of the projects set to Orca.
    pub orca_bin: PathBuf,
    pub gh_user: Option<String>,
    pub git_name: Option<String>,
    pub git_email: Option<String>,
    /// `KANBAN_COAUTHOR`; unset leaves Claude on [`DEFAULT_COAUTHOR`] and the other CLIs
    /// without a trailer.
    pub coauthor: Option<String>,
    /// `KANBAN_AUTOPILOT_EXCLUDE`: board project ids to skip.
    pub exclude: Vec<String>,
    pub board_url: String,
    /// `KANBAN_WORKER_MODELS` and `KANBAN_WORKER_MODEL`: the worker's model per card size.
    pub worker_models: WorkerModels,
}

impl AutopilotConfig {
    pub fn from_env(data_dir: &Path) -> Self {
        let home = directories::BaseDirs::new().map(|b| b.home_dir().to_path_buf());
        Self::from_lookup(data_dir, env_var, home.as_deref())
    }

    pub fn from_lookup(
        data_dir: &Path,
        env: impl Fn(&str) -> Option<String>,
        home: Option<&Path>,
    ) -> Self {
        let set = |k: &str| {
            env(k)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        let root = set("KANBAN_AUTOPILOT_ROOT")
            .map_or_else(|| data_dir.to_path_buf(), |r| expand_home(&r, home));
        let se_bin = expand_home(
            &set("KANBAN_SE_BIN").unwrap_or_else(|| "~/.super.engineering/bin/se".into()),
            home,
        );
        let orca_bin = expand_home(
            &set("KANBAN_ORCA_BIN").unwrap_or_else(|| default_orca_bin().into()),
            home,
        );
        let board_url = set("KANBAN_URL").unwrap_or_else(|| {
            format!(
                "http://{}:{}",
                set("KANBAN_HOST").unwrap_or_else(|| "127.0.0.1".into()),
                set("KANBAN_PORT").unwrap_or_else(|| "7777".into())
            )
        });
        AutopilotConfig {
            data_dir: data_dir.to_path_buf(),
            root,
            se_bin,
            orca_bin,
            gh_user: set("KANBAN_GH_USER"),
            git_name: set("KANBAN_GIT_NAME"),
            git_email: set("KANBAN_GIT_EMAIL"),
            coauthor: set("KANBAN_COAUTHOR"),
            exclude: set("KANBAN_AUTOPILOT_EXCLUDE")
                .map(|raw| crate::api::split_list(&raw))
                .unwrap_or_default(),
            board_url,
            worker_models: WorkerModels::from_env(
                set("KANBAN_WORKER_MODELS").as_deref(),
                set("KANBAN_WORKER_MODEL").as_deref(),
            ),
        }
    }

    /// Settings for tests: a fake `se` path, a fixed identity, nothing excluded, every
    /// worker on the provider's default model.
    pub fn for_tests(data_dir: &Path) -> Self {
        AutopilotConfig {
            data_dir: data_dir.to_path_buf(),
            root: data_dir.to_path_buf(),
            se_bin: PathBuf::from("/fake/bin/se"),
            orca_bin: PathBuf::from("/fake/bin/orca"),
            gh_user: Some("bot".into()),
            git_name: Some("Bot Name".into()),
            git_email: Some("bot@example.test".into()),
            coauthor: None,
            exclude: Vec::new(),
            board_url: "http://127.0.0.1:7777".into(),
            worker_models: WorkerModels::none(),
        }
    }

    /// The GitHub account of a project whose own is `project` (docs/BEHAVIOR.md, B.1.9):
    /// that one, else `KANBAN_GH_USER`.
    pub fn gh_user_for(&self, project: Option<&str>) -> Option<String> {
        crate::domain::gh_account::effective(project, self.gh_user.as_deref())
    }

    /// `PATH` for the tools the autopilot starts.
    pub fn tool_path(&self) -> String {
        tool_path(&self.se_bin)
    }

    pub fn excluded(&self, project_id: &str) -> bool {
        self.exclude.iter().any(|p| p == project_id)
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
    fn identity_has_no_default_and_coauthor_does() {
        let c = AutopilotConfig::from_lookup(Path::new("/d"), env(&[]), Some(Path::new("/h")));
        assert_eq!((c.gh_user, c.git_name, c.git_email), (None, None, None));
        assert_eq!(c.coauthor, None);
        assert_eq!(c.se_bin, Path::new("/h/.super.engineering/bin/se"));
        assert_eq!(c.orca_bin, Path::new(default_orca_bin()));
        assert_eq!(c.root, Path::new("/d"));
        assert_eq!(c.board_url, "http://127.0.0.1:7777");
        assert!(c.exclude.is_empty());
        assert_eq!(c.worker_models, WorkerModels::from_env(None, None));
        assert_eq!(c.worker_models.for_size("S"), Some("haiku"));
    }

    #[test]
    fn orca_is_orca_ide_on_linux_only() {
        assert_eq!(orca_bin_for("linux"), "orca-ide");
        assert_eq!(orca_bin_for("macos"), "orca");
        assert_eq!(orca_bin_for("windows"), "orca");
    }

    #[test]
    fn everything_is_read_from_the_environment() {
        let c = AutopilotConfig::from_lookup(
            Path::new("/d"),
            env(&[
                ("KANBAN_GH_USER", "bot"),
                ("KANBAN_GIT_NAME", "Bot"),
                ("KANBAN_GIT_EMAIL", "b@x.test"),
                ("KANBAN_COAUTHOR", "Co <c@x.test>"),
                ("KANBAN_AUTOPILOT_EXCLUDE", "a, b,,c"),
                ("KANBAN_AUTOPILOT_ROOT", "~/root"),
                ("KANBAN_SE_BIN", "/opt/se/bin/se"),
                ("KANBAN_ORCA_BIN", "~/bin/orca-x"),
                ("KANBAN_HOST", "10.0.0.2"),
                ("KANBAN_PORT", "9000"),
                ("KANBAN_WORKER_MODELS", "S=sonnet"),
                ("KANBAN_WORKER_MODEL", "opus"),
            ]),
            Some(Path::new("/h")),
        );
        assert_eq!(c.gh_user.as_deref(), Some("bot"));
        assert_eq!(c.coauthor.as_deref(), Some("Co <c@x.test>"));
        assert_eq!(c.exclude, ["a", "b", "c"]);
        assert!(c.excluded("b") && !c.excluded("d"));
        assert_eq!(c.root, Path::new("/h/root"));
        assert_eq!(c.tool_path(), "/opt/se/bin:/opt/homebrew/bin:/usr/bin:/bin");
        assert_eq!(c.orca_bin, Path::new("/h/bin/orca-x"));
        assert_eq!(c.board_url, "http://10.0.0.2:9000");
        assert_eq!(c.worker_models.for_size("S"), Some("sonnet"));
        assert_eq!(c.worker_models.for_size(""), Some("opus"));
    }
}
