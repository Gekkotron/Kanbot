//! The SSH command and password prompt a review's fetch and push pin (docs/BEHAVIOR.md,
//! A.2.3). The repo's own `core.sshCommand` / `core.askPass` are overridden, since the PR's
//! lifecycle scripts and the fixer can write the repo's `.git/config`; the user's own
//! choice is kept: their global or system config, else `GIT_SSH` / `SSH_ASKPASS` in the
//! runner's environment, which a pinned config value would otherwise shadow. So is the
//! command-line config already in the runner's environment ([`RunnerEnv`]), which also
//! beats both files for these two keys, as in git.

use std::path::Path;
use std::time::Duration;

use super::Cmd;
use super::cmd::CmdSpec;

const CONFIG_TIMEOUT: Duration = Duration::from_secs(30);

/// The values pinned as `core.sshCommand` and `core.askPass` on the calls that reach
/// `origin`. `GIT_SSH_COMMAND` / `GIT_ASKPASS` in the runner's environment still win over
/// both, as git reads them before any config.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteTools {
    pub ssh_command: String,
    pub ask_pass: String,
}

impl Default for RemoteTools {
    /// Plain `ssh` and no prompt program: what git uses when nothing is configured.
    fn default() -> Self {
        RemoteTools {
            ssh_command: "ssh".into(),
            ask_pass: String::new(),
        }
    }
}

impl RemoteTools {
    /// The user's own SSH command and password prompt for `repo`, read without the repo's
    /// config: `core.sshCommand` from the runner's own command-line config in `env` (its
    /// last entry, as git reads that config after every file), else the global then the
    /// system config file (their includes followed), else `GIT_SSH` from `env` (quoted for
    /// the shell git runs `core.sshCommand` with), else `ssh`; `core.askPass` the same
    /// way, else `SSH_ASKPASS`, else empty.
    pub fn resolve(cmd: &dyn Cmd, repo: &Path, env: &RunnerEnv) -> Self {
        let configured = |key| {
            env.command_line(key)
                .or_else(|| user_config(cmd, repo, key))
        };
        let ssh_command = configured("core.sshCommand")
            .or_else(|| env.git_ssh.as_deref().map(shell_quote))
            .unwrap_or_else(|| "ssh".into());
        let ask_pass = configured("core.askPass")
            .or_else(|| env.ssh_askpass.clone())
            .unwrap_or_default();
        RemoteTools {
            ssh_command,
            ask_pass,
        }
    }
}

/// What the runner's own environment says about git, read once when the run starts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunnerEnv {
    /// `GIT_SSH` and `SSH_ASKPASS`, when set and not empty: [`RemoteTools::resolve`]'s
    /// fallbacks.
    git_ssh: Option<String>,
    ssh_askpass: Option<String>,
    /// The command-line config already set (`GIT_CONFIG_COUNT`, `GIT_CONFIG_KEY_<n>`,
    /// `GIT_CONFIG_VALUE_<n>`), in order. It stops at the first entry missing its key or
    /// value; an unreadable count gives none (git itself refuses both).
    config: Vec<(String, String)>,
}

impl RunnerEnv {
    pub fn read(env: impl Fn(&str) -> Option<String>) -> Self {
        let set = |key: &str| env(key).filter(|v| !v.is_empty());
        let count: usize = env("GIT_CONFIG_COUNT")
            .and_then(|c| c.trim().parse().ok())
            .unwrap_or(0);
        let config = (0..count)
            .map_while(|i| {
                let key = env(&format!("GIT_CONFIG_KEY_{i}"))?;
                Some((key, env(&format!("GIT_CONFIG_VALUE_{i}"))?))
            })
            .collect();
        RunnerEnv {
            git_ssh: set("GIT_SSH"),
            ssh_askpass: set("SSH_ASKPASS"),
            config,
        }
    }

    /// The value of the last command-line entry for `key` (a key without subsection, so
    /// matched without case, as git does), `None` when none sets it or the last one is
    /// empty: an empty value counts as unset, as it does in the config files.
    fn command_line(&self, key: &str) -> Option<String> {
        let (_, value) = self
            .config
            .iter()
            .rfind(|(k, _)| k.eq_ignore_ascii_case(key))?;
        (!value.is_empty()).then(|| value.clone())
    }

    /// `pinned` as command-line config env vars, numbered after the runner's own entries,
    /// which are set again first: setting `GIT_CONFIG_COUNT` and keys from 0 would drop
    /// them, and git reads the entries in order, so each pinned one still wins.
    pub fn config_env(&self, pinned: &[(&str, &str)]) -> Vec<(String, String)> {
        let own = self.config.iter().map(|(k, v)| (k.as_str(), v.as_str()));
        let all: Vec<(&str, &str)> = own.chain(pinned.iter().copied()).collect();
        let mut env = vec![("GIT_CONFIG_COUNT".into(), all.len().to_string())];
        for (i, (k, v)) in all.into_iter().enumerate() {
            env.push((format!("GIT_CONFIG_KEY_{i}"), k.to_string()));
            env.push((format!("GIT_CONFIG_VALUE_{i}"), v.to_string()));
        }
        env
    }
}

/// `key` from the user's global config, else the system one; `None` when neither sets it
/// (or git cannot be run). The repo's config is never read, but git runs in `repo`, so a
/// conditional include of the user's (`includeIf "gitdir:..."`, a common way to pick a
/// per-account `core.sshCommand`) matches it as it does in the fetch and push.
fn user_config(cmd: &dyn Cmd, repo: &Path, key: &str) -> Option<String> {
    ["--global", "--system"].into_iter().find_map(|scope| {
        let spec = CmdSpec::new("git")
            .args(["config", scope, "--includes", "--get", key])
            .cwd(repo)
            .timeout(CONFIG_TIMEOUT);
        let out = cmd.run(&spec).ok().filter(|o| o.success())?;
        let value = out.stdout.strip_suffix('\n').unwrap_or(&out.stdout);
        (!value.is_empty()).then(|| value.to_string())
    })
}

/// `s` as one word for `sh`: single-quoted, with each `'` written as `'\''`.
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

#[cfg(test)]
#[path = "remote_tools_tests.rs"]
mod tests;
