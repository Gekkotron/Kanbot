//! Dependency install in the PR checkout, before every fix-round claude call and before a
//! push (docs/BEHAVIOR.md, A.2.5): the frozen install for the Node lockfile at the root.

use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use sha1::{Digest, Sha1};

use crate::ext::checkout::ReviewGit;

pub const DEPS_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const OUTPUT_CHARS: usize = 1500;

/// Lockfile to frozen install; the first lockfile present wins.
const LOCKFILES: [(&str, &[&str]); 6] = [
    ("pnpm-lock.yaml", &["pnpm", "install", "--frozen-lockfile"]),
    ("yarn.lock", &["yarn", "install", "--frozen-lockfile"]),
    ("bun.lock", &["bun", "install", "--frozen-lockfile"]),
    ("bun.lockb", &["bun", "install", "--frozen-lockfile"]),
    ("package-lock.json", &["npm", "ci"]),
    ("npm-shrinkwrap.json", &["npm", "ci"]),
];

/// The install to run in `wt`, or `None` without a `package.json` or a known lockfile.
pub fn install_command(wt: &Path) -> Option<Vec<String>> {
    if !wt.join("package.json").is_file() {
        return None;
    }
    for (name, cmd) in LOCKFILES {
        if wt.join(name).is_file() {
            if name == "yarn.lock" && wt.join(".yarnrc.yml").is_file() {
                return Some(
                    ["yarn", "install", "--immutable"]
                        .map(String::from)
                        .to_vec(),
                );
            }
            return Some(cmd.iter().map(|s| s.to_string()).collect());
        }
    }
    None
}

/// A digest over `package.json` and the lockfiles (name and bytes).
fn lock_digest(wt: &Path) -> String {
    let mut h = Sha1::new();
    let names = std::iter::once("package.json").chain(LOCKFILES.iter().map(|(n, _)| *n));
    for name in names {
        if let Ok(bytes) = std::fs::read(wt.join(name)) {
            h.update(name.as_bytes());
            h.update([0]);
            h.update(&bytes);
            h.update([0]);
        }
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn tail(s: &str, n: usize) -> String {
    let s = s.trim();
    let count = s.chars().count();
    s.chars().skip(count.saturating_sub(n)).collect()
}

/// Remembers the digest each checkout was last installed at, so an unchanged lockfile is
/// installed once (a failed install is not retried unchanged either).
#[derive(Default)]
pub struct Installer {
    installed: Mutex<HashMap<String, String>>,
}

impl Installer {
    /// Install when there is something to install and it changed since last time. `Err`
    /// carries the text for the card comment.
    pub fn ensure(&self, git: &ReviewGit, wt: &Path) -> Result<(), String> {
        let Some(cmd) = install_command(wt) else {
            return Ok(());
        };
        let digest = lock_digest(wt);
        {
            let mut seen = self.installed.lock().unwrap_or_else(|e| e.into_inner());
            let key = wt.to_string_lossy().into_owned();
            if seen.get(&key) == Some(&digest) {
                return Ok(());
            }
            seen.insert(key, digest);
        }
        let label = cmd.join(" ");
        match git.exec(&cmd[0], &cmd[1..], wt, DEPS_TIMEOUT) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                Err(format!("{label}: {} not found", cmd[0]))
            }
            Err(e) => Err(format!("{label}: {e}")),
            Ok(out) if out.timed_out => Err(format!(
                "{label}: timed out after {} min",
                DEPS_TIMEOUT.as_secs() / 60
            )),
            Ok(out) if !out.success() => Err(format!(
                "{label} (exit {}): {}",
                out.code.map_or("signal".to_string(), |c| c.to_string()),
                tail(&format!("{}{}", out.stdout, out.stderr), OUTPUT_CHARS)
            )),
            Ok(_) => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ext::FakeCmd;
    use crate::ext::cmd::CmdOutput;

    fn checkout(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (n, c) in files {
            std::fs::write(dir.path().join(n), c).unwrap();
        }
        dir
    }

    fn cmd_of(files: &[(&str, &str)]) -> Option<String> {
        install_command(checkout(files).path()).map(|c| c.join(" "))
    }

    #[test]
    fn lockfile_picks_the_frozen_install() {
        assert_eq!(
            cmd_of(&[("pnpm-lock.yaml", ""), ("package.json", "{}")]).as_deref(),
            Some("pnpm install --frozen-lockfile")
        );
        assert_eq!(
            cmd_of(&[("yarn.lock", ""), ("package.json", "{}")]).as_deref(),
            Some("yarn install --frozen-lockfile")
        );
        assert_eq!(
            cmd_of(&[
                ("yarn.lock", ""),
                (".yarnrc.yml", ""),
                ("package.json", "{}")
            ])
            .as_deref(),
            Some("yarn install --immutable")
        );
        assert_eq!(
            cmd_of(&[("bun.lockb", ""), ("package.json", "{}")]).as_deref(),
            Some("bun install --frozen-lockfile")
        );
        assert_eq!(
            cmd_of(&[("package-lock.json", ""), ("package.json", "{}")]).as_deref(),
            Some("npm ci")
        );
        // The first lockfile in the list wins.
        assert_eq!(
            cmd_of(&[
                ("package-lock.json", ""),
                ("pnpm-lock.yaml", ""),
                ("package.json", "{}")
            ])
            .as_deref(),
            Some("pnpm install --frozen-lockfile")
        );
    }

    #[test]
    fn nothing_to_install_without_package_json_or_lockfile() {
        assert_eq!(cmd_of(&[("pnpm-lock.yaml", "")]), None);
        assert_eq!(cmd_of(&[("package.json", "{}")]), None);
    }

    #[test]
    fn installs_once_per_digest_and_never_retries_a_failure_unchanged() {
        let dir = checkout(&[("package-lock.json", "a"), ("package.json", "{}")]);
        let fake = FakeCmd::new();
        fake.once("npm ci", CmdOutput::ok("added"));
        fake.once("npm ci", CmdOutput::fail(1, "boom"));
        let git = ReviewGit::new(&fake, dir.path(), vec![]);
        let inst = Installer::default();
        inst.ensure(&git, dir.path()).unwrap();
        inst.ensure(&git, dir.path()).unwrap();
        assert_eq!(fake.calls(), ["npm ci"]);
        std::fs::write(dir.path().join("package-lock.json"), "b").unwrap();
        let err = inst.ensure(&git, dir.path()).unwrap_err();
        assert_eq!(err, "npm ci (exit 1): boom");
        inst.ensure(&git, dir.path()).unwrap();
        assert_eq!(fake.calls().len(), 2);
    }

    #[test]
    fn a_missing_package_manager_and_a_timeout_are_reported() {
        let dir = checkout(&[("pnpm-lock.yaml", ""), ("package.json", "{}")]);
        let fake = FakeCmd::new();
        let git = ReviewGit::new(&fake, dir.path(), vec![]);
        let err = Installer::default().ensure(&git, dir.path()).unwrap_err();
        assert_eq!(err, "pnpm install --frozen-lockfile: pnpm not found");
        let fake = FakeCmd::new();
        fake.on(
            "pnpm",
            CmdOutput {
                timed_out: true,
                ..Default::default()
            },
        );
        let git = ReviewGit::new(&fake, dir.path(), vec![]);
        let err = Installer::default().ensure(&git, dir.path()).unwrap_err();
        assert_eq!(
            err,
            "pnpm install --frozen-lockfile: timed out after 15 min"
        );
    }
}
