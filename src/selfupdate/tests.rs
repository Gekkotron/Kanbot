use std::io::Write;
use std::path::{Path, PathBuf};

use super::*;
use crate::ext::FakeCmd;

/// A kanbot checkout under `dir`: a `.git` and `scripts/update.sh`.
fn checkout(dir: &Path) -> PathBuf {
    let root = dir.join("kanbot");
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::create_dir_all(root.join("scripts")).unwrap();
    std::fs::write(root.join("scripts/update.sh"), "#!/bin/sh\n").unwrap();
    root
}

fn env(dir: &Path) -> UpdateEnv {
    UpdateEnv {
        source_dir: None,
        build_dir: None,
        exe: Some(dir.join("bin/kanbot")),
        home: Some(dir.join("home")),
        path: "/usr/bin:/bin".into(),
        commit: None,
    }
}

fn env_of(spec: &CmdSpec, key: &str) -> Option<String> {
    spec.env
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.to_string_lossy().into_owned())
}

#[test]
fn source_dir_wins() {
    let dir = tempfile::tempdir().unwrap();
    let root = checkout(dir.path());
    let mut e = env(dir.path());
    e.source_dir = Some(root.clone());
    e.build_dir = Some(dir.path().join("elsewhere"));
    assert_eq!(e.source(), Source::Checkout(root));
}

#[test]
fn source_dir_is_kept_even_without_the_script() {
    // A wrong KANBOT_SOURCE_DIR is reported when the update starts, not silently replaced.
    let dir = tempfile::tempdir().unwrap();
    let mut e = env(dir.path());
    e.source_dir = Some(dir.path().join("nothing"));
    assert_eq!(e.source(), Source::Checkout(dir.path().join("nothing")));
    let err = plan(&e).unwrap_err();
    assert!(err.contains("has no scripts/update.sh"), "{err}");
}

#[test]
fn build_checkout_when_it_still_exists() {
    let dir = tempfile::tempdir().unwrap();
    let root = checkout(dir.path());
    let mut e = env(dir.path());
    e.build_dir = Some(root.clone());
    assert_eq!(e.source(), Source::Checkout(root));
}

#[test]
fn release_when_the_build_dir_is_not_a_checkout() {
    let dir = tempfile::tempdir().unwrap();
    let root = checkout(dir.path());
    std::fs::remove_dir(root.join(".git")).unwrap();
    let mut e = env(dir.path());
    e.build_dir = Some(root);
    assert_eq!(e.source(), Source::Release);
    e.build_dir = Some(dir.path().join("gone"));
    assert_eq!(e.source(), Source::Release);
    e.build_dir = None;
    assert_eq!(e.source(), Source::Release);
}

#[test]
fn checkout_plan_runs_the_update_script() {
    let dir = tempfile::tempdir().unwrap();
    let root = checkout(dir.path());
    let mut e = env(dir.path());
    e.source_dir = Some(root.clone());
    let p = plan(&e).unwrap();
    assert_eq!(p.method, "checkout");
    assert_eq!(p.source, root.to_string_lossy());
    let script = root.join("scripts/update.sh");
    assert_eq!(p.spec.line(), format!("/bin/sh {}", script.display()));
    assert_eq!(p.spec.cwd.as_deref(), Some(root.as_path()));
    let install = dir.path().join("bin");
    assert_eq!(
        env_of(&p.spec, "KANBOT_INSTALL_DIR").as_deref(),
        install.to_str()
    );
    let path = env_of(&p.spec, "PATH").unwrap();
    let cargo = dir.path().join("home/.cargo/bin");
    assert!(path.starts_with("/usr/bin:/bin:"), "{path}");
    assert!(path.contains(cargo.to_str().unwrap()), "{path}");
}

#[test]
fn release_plan_runs_the_installer_then_restarts() {
    let dir = tempfile::tempdir().unwrap();
    let p = plan(&env(dir.path())).unwrap();
    assert_eq!(p.method, "release");
    assert_eq!(p.source, "GitHub Releases");
    assert_eq!(p.spec.program, "/bin/sh");
    assert_eq!(p.spec.args[0], "-c");
    let script = p.spec.args[1].to_string_lossy();
    assert!(script.contains("installer=$(curl -fsSL \"$KANBOT_INSTALL_URL\")"));
    assert!(script.contains("launchctl kickstart -k"));
    assert!(script.contains("systemctl --user restart"));
    assert_eq!(
        env_of(&p.spec, "KANBOT_INSTALL_URL").as_deref(),
        Some(INSTALL_URL)
    );
    assert_eq!(
        env_of(&p.spec, "KANBOT_INSTALL_DIR").as_deref(),
        dir.path().join("bin").to_str()
    );
}

/// Runs the release script with a fake `curl` (its body is `curl`) and an empty home,
/// so no service file exists and nothing real is downloaded or restarted.
fn run_release_script(curl: &str) -> crate::ext::CmdOutput {
    use crate::ext::{Cmd, SystemCmd};
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let fake = bin.join("curl");
    std::fs::write(&fake, format!("#!/bin/sh\n{curl}\n")).unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let spec = CmdSpec::new("/bin/sh")
        .args(["-c", RELEASE_SCRIPT])
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .env("HOME", dir.path())
        .env("KANBOT_INSTALL_DIR", dir.path().join("install"))
        .env("KANBOT_INSTALL_URL", "https://example.invalid/install.sh");
    SystemCmd.run(&spec).unwrap()
}

#[test]
fn release_script_stops_when_the_download_fails() {
    let out = run_release_script("exit 22");
    assert!(!out.success(), "{out:?}");
    assert!(out.stderr.contains("cannot download"), "{out:?}");
    assert!(!out.stdout.contains("service"), "{out:?}");
}

#[test]
fn release_script_stops_on_an_empty_download() {
    let out = run_release_script("exit 0");
    assert!(!out.success(), "{out:?}");
    assert!(!out.stdout.contains("service"), "{out:?}");
}

#[test]
fn release_script_stops_when_the_installer_fails() {
    let out = run_release_script("echo 'echo installer-ran; exit 3'");
    assert!(!out.success(), "{out:?}");
    assert!(out.stdout.contains("installer-ran"), "{out:?}");
    assert!(!out.stdout.contains("service"), "{out:?}");
}

#[test]
fn release_script_runs_the_installer_then_reaches_the_restart() {
    let out = run_release_script("echo 'echo installer-ran'");
    assert!(out.success(), "{out:?}");
    assert!(out.stdout.contains("installer-ran"), "{out:?}");
    assert!(out.stdout.contains("no service installed"), "{out:?}");
}

#[test]
fn plan_needs_the_running_binary() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = env(dir.path());
    e.exe = None;
    assert_eq!(
        plan(&e).unwrap_err(),
        "cannot find the running kanbot binary"
    );
}

#[test]
fn widened_path_adds_each_missing_dir_once() {
    let home = Path::new("/h");
    assert_eq!(
        widen_path("/h/.cargo/bin:/usr/bin", Some(home)),
        "/h/.cargo/bin:/usr/bin:/opt/homebrew/bin:/usr/local/bin:/bin"
    );
    assert_eq!(
        widen_path("", None),
        "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin"
    );
}

#[test]
fn tail_keeps_the_last_lines() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("u.log");
    assert!(log_tail(&log, 3).is_empty());
    let text: String = (1..=10).map(|i| format!("line {i}\n")).collect();
    std::fs::write(&log, text).unwrap();
    assert_eq!(log_tail(&log, 3), ["line 8", "line 9", "line 10"]);
    std::fs::write(&log, "a\n\nb").unwrap();
    assert_eq!(log_tail(&log, 5), ["a", "", "b"]);
}

fn test_plan() -> Plan {
    Plan {
        method: "release",
        source: "GitHub Releases".into(),
        spec: CmdSpec::new("/bin/sh").args(["-c", "true"]),
    }
}

#[test]
fn updater_runs_one_update_at_a_time() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("logs/kanbot-update.log");
    let fake = FakeCmd::new();
    fake.hold_detached();
    let up = Updater::new("2026-12-10T08:00:00+00:00".into());
    assert_eq!(up.state(), RunState::Idle);
    let pid = up.start(&fake, &test_plan(), &log).unwrap();
    assert_eq!(up.state(), RunState::Running);
    assert_eq!(
        up.start(&fake, &test_plan(), &log).unwrap_err(),
        StartError::Busy
    );
    assert_eq!(fake.calls(), ["/bin/sh -c true"]);
    let head = std::fs::read_to_string(&log).unwrap();
    assert!(head.starts_with("update: started "), "{head}");
    assert!(head.contains("(release, GitHub Releases)"), "{head}");
    fake.release(pid, Some(2));
    up.wait();
    assert_eq!(up.state(), RunState::Failed(Some(2)));
    // A finished update does not block the next one, and the log starts afresh.
    let fresh = FakeCmd::new();
    up.start(&fresh, &test_plan(), &log).unwrap();
    up.wait();
    assert_eq!(up.state(), RunState::Done);
    let text = std::fs::read_to_string(&log).unwrap();
    assert_eq!(text.matches("update: started").count(), 1);
}

#[test]
fn updater_reports_a_spawn_failure() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeCmd::new();
    fake.missing("/bin/sh");
    let up = Updater::new(String::new());
    let err = up
        .start(&fake, &test_plan(), &dir.path().join("u.log"))
        .unwrap_err();
    assert!(matches!(err, StartError::Spawn(_)), "{err:?}");
    assert_eq!(up.state(), RunState::Idle);
}

#[test]
fn run_state_words() {
    assert_eq!(RunState::Idle.word(), "idle");
    assert_eq!(RunState::Running.word(), "running");
    assert_eq!(RunState::Done.word(), "done");
    assert_eq!(RunState::Failed(None).word(), "failed");
    assert_eq!(RunState::Failed(Some(1)).exit_code(), Some(1));
    assert_eq!(RunState::Done.exit_code(), Some(0));
    assert_eq!(RunState::Running.exit_code(), None);
}

#[test]
fn an_update_restarts_the_gap() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("logs/u.log");
    let fake = FakeCmd::new();
    fake.hold_detached();
    let up = Updater::new(String::new());
    let later = std::time::Instant::now() + std::time::Duration::from_secs(3600);
    assert!(up.since_last(later) >= std::time::Duration::from_secs(3600));
    up.start_auto(&fake, &test_plan(), &log).unwrap();
    assert!(up.since_last(std::time::Instant::now()) < std::time::Duration::from_secs(60));
}

/// `here` for [`Updater::held`], counting its calls.
fn reads(state: &'static str, n: &std::cell::Cell<u32>) -> impl FnOnce() -> Option<String> {
    move || {
        n.set(n.get() + 1);
        Some(state.into())
    }
}

#[test]
fn a_failure_holds_until_the_checkout_changes_or_an_update_starts() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("logs/u.log");
    let fake = FakeCmd::new();
    fake.hold_detached();
    let up = Updater::new(String::new());
    let n = std::cell::Cell::new(0);
    // Nothing failed: the checkout is not even read.
    assert!(!up.held(&log, reads("feature@c1", &n)));
    let pid = up.start(&fake, &test_plan(), &log).unwrap();
    assert!(!up.held(&log, reads("feature@c1", &n)));
    assert_eq!(n.get(), 0);
    // A failed update by hand is remembered with the checkout as the failure left it.
    fake.release(pid, Some(1));
    up.wait();
    assert!(up.held(&log, reads("feature@c1", &n)));
    assert!(up.held(&log, reads("feature@c1", &n)));
    // Unreadable: still held.
    assert!(up.held(&log, || None));
    // Switched to main: may try again.
    assert!(!up.held(&log, reads("main@c2", &n)));
    // A new start forgets the failure; its own failure records the checkout afresh.
    let pid = up.start_auto(&fake, &test_plan(), &log).unwrap();
    fake.release(pid, Some(1));
    up.wait();
    assert!(up.held(&log, reads("main@c2", &n)));
    assert!(!up.held(&log, reads("main@c3", &n)));
    // A finished update holds nothing.
    let pid = up.start(&fake, &test_plan(), &log).unwrap();
    fake.release(pid, Some(0));
    up.wait();
    assert!(!up.held(&log, reads("main@c3", &n)));
}

#[test]
fn an_automatic_update_never_truncates_a_log_written_by_hand() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("logs/u.log");
    let fake = FakeCmd::new();
    let up = Updater::new(String::new());
    up.start(&fake, &test_plan(), &log).unwrap();
    up.wait();
    std::fs::OpenOptions::new()
        .append(true)
        .open(&log)
        .unwrap()
        .write_all(b"update: on branch feature, not main\n")
        .unwrap();
    up.start_auto(&fake, &test_plan(), &log).unwrap();
    up.wait();
    let text = std::fs::read_to_string(&log).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 3, "{text}");
    assert!(!lines[0].ends_with(" by itself"), "{text}");
    assert_eq!(lines[1], "update: on branch feature, not main");
    assert!(
        lines[2].starts_with("update: started ") && lines[2].ends_with(" by itself"),
        "{text}"
    );
    // A log an automatic update wrote is started afresh, by either kind.
    std::fs::write(&log, "update: started x (checkout, k) by itself\nold\n").unwrap();
    up.start_auto(&fake, &test_plan(), &log).unwrap();
    up.wait();
    let text = std::fs::read_to_string(&log).unwrap();
    assert_eq!(text.lines().count(), 1, "{text}");
    up.start(&fake, &test_plan(), &log).unwrap();
    up.wait();
    let text = std::fs::read_to_string(&log).unwrap();
    assert_eq!(text.lines().count(), 1, "{text}");
    assert!(!text.trim_end().ends_with(" by itself"), "{text}");
}

#[test]
fn a_network_failure_never_holds_and_never_reads_the_checkout() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("logs/u.log");
    let fake = FakeCmd::new();
    fake.hold_detached();
    let up = Updater::new(String::new());
    let n = std::cell::Cell::new(0);
    for output in [
        "fatal: unable to access 'https://github.com/o/r/': Could not resolve host: github.com",
        "ssh: connect to host github.com port 22: Operation timed out",
        "warning: spurious network error (3 tries remaining): [28] Timeout was reached",
        "Caused by:\n  [7] Couldn't connect to server (Failed to connect to index.crates.io port 443)",
    ] {
        let pid = up.start_auto(&fake, &test_plan(), &log).unwrap();
        let mut f = std::fs::OpenOptions::new().append(true).open(&log).unwrap();
        writeln!(f, "{output}").unwrap();
        fake.release(pid, Some(1));
        up.wait();
        assert!(!up.held(&log, reads("main@c1", &n)), "{output}");
    }
    assert_eq!(n.get(), 0);
    // Stopped by a signal: held, whatever the log says.
    let pid = up.start_auto(&fake, &test_plan(), &log).unwrap();
    fake.release(pid, None);
    up.wait();
    assert!(up.held(&log, reads("main@c1", &n)));
}
