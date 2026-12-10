//! Dependency install in the PR checkout, before every fix-round claude call and before a
//! push (docs/BEHAVIOR.md, A.2.5): the frozen install for each Node lockfile, at the root and
//! in its direct subfolders.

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

/// The folders of `wt` to install in, relative to it: the root, then each direct subfolder
/// (name order; hidden ones and `node_modules` skipped) that has an install command. A
/// monorepo often has no root `package.json`, only one per package.
pub fn install_dirs(wt: &Path) -> Vec<String> {
    let mut subs: Vec<String> = std::fs::read_dir(wt)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| !n.starts_with('.') && n != "node_modules")
        .filter(|n| install_command(&wt.join(n)).is_some())
        .collect();
    subs.sort();
    let root = install_command(wt).map(|_| String::new());
    root.into_iter().chain(subs).collect()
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

/// Remembers the digest each folder was last installed at, so an unchanged lockfile is
/// installed once (a failed install is not retried unchanged either).
#[derive(Default)]
pub struct Installer {
    installed: Mutex<HashMap<String, String>>,
}

impl Installer {
    /// Install in every folder of [`install_dirs`] whose lockfile changed since last time.
    /// One failing folder does not stop the others; `Err` carries the text for the card
    /// comment, one line per failed folder, prefixed with the folder outside the root.
    pub fn ensure(&self, git: &ReviewGit, wt: &Path) -> Result<(), String> {
        let errors: Vec<String> = install_dirs(wt)
            .into_iter()
            .filter_map(|rel| {
                let dir = wt.join(&rel);
                let err = self.ensure_dir(git, &dir).err()?;
                Some(if rel.is_empty() {
                    err
                } else {
                    format!("{rel}: {err}")
                })
            })
            .collect();
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("\n"))
        }
    }

    /// The install for one folder, skipped when its digest is the one last installed.
    fn ensure_dir(&self, git: &ReviewGit, dir: &Path) -> Result<(), String> {
        let Some(cmd) = install_command(dir) else {
            return Ok(());
        };
        let digest = lock_digest(dir);
        {
            let mut seen = self.installed.lock().unwrap_or_else(|e| e.into_inner());
            let key = dir.to_string_lossy().into_owned();
            if seen.get(&key) == Some(&digest) {
                return Ok(());
            }
            seen.insert(key, digest);
        }
        let label = cmd.join(" ");
        match git.exec(&cmd[0], &cmd[1..], dir, DEPS_TIMEOUT) {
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
                crate::ext::plain::tail(&format!("{}{}", out.stdout, out.stderr), OUTPUT_CHARS)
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
            let path = dir.path().join(n);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, c).unwrap();
        }
        dir
    }

    /// The monorepo shape: no root `package.json`, one lockfile per subfolder.
    fn monorepo() -> tempfile::TempDir {
        checkout(&[
            ("backend/package.json", "{}"),
            ("backend/package-lock.json", "b"),
            ("frontend/package.json", "{}"),
            ("frontend/pnpm-lock.yaml", "f"),
            ("docs/package.json", "{}"),
            ("node_modules/x/package.json", "{}"),
            ("node_modules/x/package-lock.json", ""),
            (".hidden/package.json", "{}"),
            (".hidden/package-lock.json", ""),
            ("README.md", ""),
        ])
    }

    /// `(dir relative to the checkout, command)` for every call the fake saw.
    fn runs(fake: &FakeCmd, root: &Path) -> Vec<(String, String)> {
        let root = root.canonicalize().unwrap();
        fake.specs()
            .iter()
            .map(|s| {
                let cwd = s.cwd.clone().unwrap().canonicalize().unwrap();
                let rel = cwd
                    .strip_prefix(&root)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                let mut cmd = vec![s.program.to_string_lossy().into_owned()];
                cmd.extend(s.args.iter().map(|a| a.to_string_lossy().into_owned()));
                (rel, cmd.join(" "))
            })
            .collect()
    }

    #[test]
    fn install_dirs_are_the_root_then_subfolders_with_a_lockfile() {
        let dir = monorepo();
        assert_eq!(install_dirs(dir.path()), ["backend", "frontend"]);
        std::fs::write(dir.path().join("package.json"), "{}").unwrap();
        std::fs::write(dir.path().join("yarn.lock"), "").unwrap();
        assert_eq!(install_dirs(dir.path()), ["", "backend", "frontend"]);
    }

    #[test]
    fn a_monorepo_gets_one_install_per_subfolder() {
        let dir = monorepo();
        let fake = FakeCmd::new();
        fake.on("npm", CmdOutput::ok(""))
            .on("pnpm", CmdOutput::ok(""));
        let git = ReviewGit::new(&fake, dir.path(), vec![]);
        Installer::default().ensure(&git, dir.path()).unwrap();
        assert_eq!(
            runs(&fake, dir.path()),
            [
                ("backend".to_string(), "npm ci".to_string()),
                (
                    "frontend".to_string(),
                    "pnpm install --frozen-lockfile".to_string()
                ),
            ]
        );
    }

    #[test]
    fn each_folder_keeps_its_own_digest_and_a_failure_does_not_stop_the_others() {
        let dir = monorepo();
        let fake = FakeCmd::new();
        fake.on("pnpm", CmdOutput::ok(""));
        fake.once("npm ci", CmdOutput::fail(1, "boom"));
        let git = ReviewGit::new(&fake, dir.path(), vec![]);
        let inst = Installer::default();
        let err = inst.ensure(&git, dir.path()).unwrap_err();
        assert_eq!(err, "backend: npm ci (exit 1): boom");
        assert_eq!(fake.calls().len(), 2, "frontend still installed");
        // Nothing changed: no retry, no error.
        inst.ensure(&git, dir.path()).unwrap();
        assert_eq!(fake.calls().len(), 2);
        // Only the folder whose lockfile changed is installed again.
        std::fs::write(dir.path().join("frontend/pnpm-lock.yaml"), "f2").unwrap();
        inst.ensure(&git, dir.path()).unwrap();
        assert_eq!(
            runs(&fake, dir.path()).last().unwrap().0,
            "frontend",
            "{:?}",
            fake.calls()
        );
        assert_eq!(fake.calls().len(), 3);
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
    fn installs_run_with_colour_off_and_report_plain_text() {
        let dir = checkout(&[("package.json", "{}"), ("package-lock.json", "x")]);
        let fake = FakeCmd::new();
        fake.once(
            "npm ci",
            CmdOutput::fail(1, "\u{1b}[31mnpm error\u{1b}[39m code E404\n\n\n"),
        );
        let git = ReviewGit::new(&fake, dir.path(), vec![]);
        let err = Installer::default().ensure(&git, dir.path()).unwrap_err();
        assert_eq!(err, "npm ci (exit 1): npm error code E404");
        let env = &fake.specs()[0].env;
        for (k, v) in crate::ext::plain::NO_COLOR_ENV {
            assert!(env.iter().any(|(a, b)| a == k && b == v), "{k}={v}");
        }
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
