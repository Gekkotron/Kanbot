//! Where the data lives: environment, defaults and the data dir (docs/ARCHITECTURE.md,
//! "Data and configuration").

use std::path::{Path, PathBuf};

/// Paths resolved from the environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// `KANBAN_DATA_DIR`, else the OS data dir + `kanbot`.
    pub data_dir: PathBuf,
    /// `KANBAN_DB` (home expanded), else `<data dir>/tasks.db`.
    pub db_path: PathBuf,
    /// `KANBAN_ATTACHMENTS_DIR` (home expanded), else `<data dir>/attachments`.
    pub attachments_dir: PathBuf,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ConfigError {
    #[error("cannot find a data directory for this user; set KANBAN_DATA_DIR")]
    NoDataDir,
}

impl Config {
    /// Read the process environment.
    pub fn from_env() -> Result<Self, ConfigError> {
        let base = directories::BaseDirs::new();
        Self::resolve(
            env_var,
            base.as_ref().map(|b| b.home_dir()),
            base.as_ref().map(|b| b.data_dir()),
        )
    }

    /// Resolve from an environment lookup, the home dir and the OS data dir
    /// (`~/Library/Application Support` on macOS, `$XDG_DATA_HOME` on Linux).
    pub fn resolve(
        env: impl Fn(&str) -> Option<String>,
        home: Option<&Path>,
        os_data_dir: Option<&Path>,
    ) -> Result<Self, ConfigError> {
        let set = |k: &str| env(k).filter(|v| !v.trim().is_empty());
        let data_dir = match set("KANBAN_DATA_DIR") {
            Some(d) => expand_home(&d, home),
            None => os_data_dir.ok_or(ConfigError::NoDataDir)?.join("kanbot"),
        };
        let db_path = match set("KANBAN_DB") {
            Some(p) => expand_home(&p, home),
            None => data_dir.join("tasks.db"),
        };
        let attachments_dir = match set("KANBAN_ATTACHMENTS_DIR") {
            Some(p) => expand_home(&p, home),
            None => data_dir.join("attachments"),
        };
        Ok(Config {
            data_dir,
            db_path,
            attachments_dir,
        })
    }
}

/// An environment variable, trimmed; `None` when unset or blank.
pub fn env_var(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// `~` and `~/...` expanded against `home`; anything else unchanged.
pub fn expand_home(raw: &str, home: Option<&Path>) -> PathBuf {
    let raw = raw.trim();
    match (raw, home) {
        ("~", Some(h)) => h.to_path_buf(),
        (r, Some(h)) if r.starts_with("~/") => h.join(&r[2..]),
        (r, _) => PathBuf::from(r),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |k| map.get(k).cloned()
    }

    #[test]
    fn defaults_live_under_the_os_data_dir() {
        let c =
            Config::resolve(env(&[]), Some(Path::new("/h")), Some(Path::new("/h/data"))).unwrap();
        assert_eq!(c.data_dir, Path::new("/h/data/kanbot"));
        assert_eq!(c.db_path, Path::new("/h/data/kanbot/tasks.db"));
        assert_eq!(c.attachments_dir, Path::new("/h/data/kanbot/attachments"));
    }

    #[test]
    fn env_overrides_and_expands_home() {
        let c = Config::resolve(
            env(&[
                ("KANBAN_DATA_DIR", "~/kb"),
                ("KANBAN_DB", "~/old/tasks.db"),
                ("KANBAN_ATTACHMENTS_DIR", "/srv/att"),
            ]),
            Some(Path::new("/h")),
            None,
        )
        .unwrap();
        assert_eq!(c.data_dir, Path::new("/h/kb"));
        assert_eq!(c.db_path, Path::new("/h/old/tasks.db"));
        assert_eq!(c.attachments_dir, Path::new("/srv/att"));
    }

    #[test]
    fn blank_values_count_as_unset() {
        let c = Config::resolve(
            env(&[("KANBAN_DATA_DIR", "/d"), ("KANBAN_DB", "  ")]),
            None,
            None,
        )
        .unwrap();
        assert_eq!(c.db_path, Path::new("/d/tasks.db"));
    }

    #[test]
    fn no_data_dir_at_all() {
        assert_eq!(
            Config::resolve(env(&[]), None, None),
            Err(ConfigError::NoDataDir)
        );
    }

    #[test]
    fn expand_home_cases() {
        let h = Some(Path::new("/h"));
        assert_eq!(expand_home("~", h), Path::new("/h"));
        assert_eq!(expand_home("~/x", h), Path::new("/h/x"));
        assert_eq!(expand_home("/abs", h), Path::new("/abs"));
        assert_eq!(expand_home("~/x", None), Path::new("~/x"));
    }
}
