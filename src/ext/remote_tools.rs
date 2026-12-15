//! The SSH command and password prompt a review's fetch and push pin (docs/BEHAVIOR.md,
//! A.2.3). The repo's own `core.sshCommand` / `core.askPass` are overridden, since the PR's
//! lifecycle scripts and the fixer can write the repo's `.git/config`; the user's own
//! choice is kept: their global or system config, else `GIT_SSH` / `SSH_ASKPASS` in the
//! runner's environment, which a pinned config value would otherwise shadow.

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
    /// The user's own SSH command and password prompt, read without the repo's config:
    /// `core.sshCommand` from the global then the system config file (their includes
    /// followed), else `GIT_SSH` from `env` (quoted for the shell git runs
    /// `core.sshCommand` with), else `ssh`; `core.askPass` the same way, else `SSH_ASKPASS`,
    /// else empty.
    pub fn resolve(cmd: &dyn Cmd, env: impl Fn(&str) -> Option<String>) -> Self {
        let env = |key: &str| env(key).filter(|v| !v.is_empty());
        let ssh_command = user_config(cmd, "core.sshCommand")
            .or_else(|| env("GIT_SSH").map(|p| shell_quote(&p)))
            .unwrap_or_else(|| "ssh".into());
        let ask_pass = user_config(cmd, "core.askPass")
            .or_else(|| env("SSH_ASKPASS"))
            .unwrap_or_default();
        RemoteTools {
            ssh_command,
            ask_pass,
        }
    }
}

/// `key` from the user's global config, else the system one; `None` when neither sets it
/// (or git cannot be run). The repo's config is never read.
fn user_config(cmd: &dyn Cmd, key: &str) -> Option<String> {
    ["--global", "--system"].into_iter().find_map(|scope| {
        let spec = CmdSpec::new("git")
            .args(["config", scope, "--includes", "--get", key])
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
