use std::path::Path;

use super::*;
use crate::ext::FakeCmd;

fn ctx(platform: Platform, home: &Path) -> ServiceCtx {
    ServiceCtx {
        platform,
        home: home.to_path_buf(),
        os_data_dir: home.join("data"),
        exe: PathBuf::from("/opt/bin/kanbot"),
        uid: 501,
        path_env: Some("/usr/bin:/bin".into()),
    }
}

fn env() -> Vec<String> {
    vec!["KANBAN_DB=/srv/example/tasks.db".into()]
}

#[test]
fn service_files_live_in_the_user_dirs() {
    let home = Path::new("/h");
    assert_eq!(
        ctx(Platform::Launchd, home).service_file(),
        Path::new("/h/Library/LaunchAgents/dev.kanbot.serve.plist")
    );
    assert_eq!(
        ctx(Platform::Systemd, home).service_file(),
        Path::new("/h/.config/systemd/user/kanbot.service")
    );
}

#[test]
fn launchd_install_writes_the_plist_and_bootstraps() {
    let home = tempfile::tempdir().unwrap();
    let c = ctx(Platform::Launchd, home.path());
    let fake = FakeCmd::new();
    fake.on("launchctl", CmdOutput::ok(""));
    let msg = install(&c, &env(), &fake).unwrap();
    assert!(msg.contains("installed"));
    let plist = fs::read_to_string(c.service_file()).unwrap();
    assert!(plist.contains("<string>/opt/bin/kanbot</string>"));
    assert!(plist.contains("<key>KANBAN_DB</key>"));
    assert!(plist.contains("<key>PATH</key>"));
    assert!(plist.contains("/data/kanbot/logs/kanbot.log"));
    assert!(home.path().join("data/kanbot/logs").is_dir());
    let calls = fake.calls();
    assert_eq!(calls[0], "launchctl bootout gui/501/dev.kanbot.serve");
    assert_eq!(
        calls[1],
        format!("launchctl bootstrap gui/501 {}", c.service_file().display())
    );
}

#[test]
fn install_puts_logs_under_a_custom_data_dir() {
    let home = tempfile::tempdir().unwrap();
    let c = ctx(Platform::Systemd, home.path());
    let fake = FakeCmd::new();
    fake.on("systemctl", CmdOutput::ok(""));
    let dd = home.path().join("kb");
    let vars = vec![
        format!("KANBAN_DATA_DIR={}", dd.display()),
        "PATH=/x".into(),
    ];
    install(&c, &vars, &fake).unwrap();
    assert!(dd.join("logs").is_dir());
    let unit = fs::read_to_string(c.service_file()).unwrap();
    assert!(unit.contains(&format!("append:{}/logs/kanbot.log", dd.display())));
    assert!(!unit.contains("/usr/bin:/bin"), "explicit PATH wins");
}

#[test]
fn systemd_install_writes_the_unit_and_enables_it() {
    let home = tempfile::tempdir().unwrap();
    let c = ctx(Platform::Systemd, home.path());
    let fake = FakeCmd::new();
    fake.on("systemctl", CmdOutput::ok(""));
    install(&c, &env(), &fake).unwrap();
    let unit = fs::read_to_string(c.service_file()).unwrap();
    assert!(unit.contains("ExecStart=\"/opt/bin/kanbot\" serve"));
    assert_eq!(
        fake.calls(),
        [
            "systemctl --user daemon-reload",
            "systemctl --user enable --now kanbot.service"
        ]
    );
}

#[test]
fn install_rejects_a_bad_env_before_touching_anything() {
    let home = tempfile::tempdir().unwrap();
    let c = ctx(Platform::Systemd, home.path());
    let fake = FakeCmd::new();
    let err = install(&c, &["oops".into()], &fake).unwrap_err();
    assert_eq!(err, ServiceError::BadEnv("oops".into()));
    assert!(!c.service_file().exists());
    assert!(fake.calls().is_empty());
}

#[test]
fn a_failing_manager_command_is_reported() {
    let home = tempfile::tempdir().unwrap();
    let c = ctx(Platform::Systemd, home.path());
    let fake = FakeCmd::new();
    fake.on("systemctl", CmdOutput::fail(1, "no bus"));
    let err = install(&c, &env(), &fake).unwrap_err();
    assert!(err.to_string().contains("no bus"), "{err}");
}

#[test]
fn a_missing_manager_is_reported() {
    let home = tempfile::tempdir().unwrap();
    let c = ctx(Platform::Systemd, home.path());
    let err = install(&c, &env(), &FakeCmd::new()).unwrap_err();
    assert!(err.to_string().contains("cannot run"), "{err}");
}

#[test]
fn uninstall_stops_and_removes_the_file() {
    for platform in [Platform::Launchd, Platform::Systemd] {
        let home = tempfile::tempdir().unwrap();
        let c = ctx(platform, home.path());
        let fake = FakeCmd::new();
        fake.on("launchctl", CmdOutput::ok(""))
            .on("systemctl", CmdOutput::ok(""));
        install(&c, &env(), &fake).unwrap();
        let before = fake.calls().len();
        let msg = uninstall(&c, &fake).unwrap();
        assert!(msg.contains("removed"), "{msg}");
        assert!(!c.service_file().exists());
        let calls = fake.calls();
        let first = &calls[before];
        match platform {
            Platform::Launchd => assert_eq!(first, "launchctl bootout gui/501/dev.kanbot.serve"),
            Platform::Systemd => {
                assert_eq!(first, "systemctl --user disable --now kanbot.service");
                assert_eq!(calls.last().unwrap(), "systemctl --user daemon-reload");
            }
        }
    }
}

#[test]
fn uninstall_without_an_install_runs_nothing() {
    let home = tempfile::tempdir().unwrap();
    let fake = FakeCmd::new();
    let msg = uninstall(&ctx(Platform::Systemd, home.path()), &fake).unwrap();
    assert!(msg.contains("not installed"));
    assert!(fake.calls().is_empty());
}

#[test]
fn status_reads_the_manager() {
    let home = tempfile::tempdir().unwrap();
    let c = ctx(Platform::Systemd, home.path());
    let fake = FakeCmd::new();
    fake.on("systemctl --user is-active", CmdOutput::ok("active\n"))
        .on("systemctl", CmdOutput::ok(""));
    let s = status(&c, &fake).unwrap();
    assert!(!s.installed && !s.running);
    assert!(s.describe().starts_with("not installed"));
    install(&c, &env(), &fake).unwrap();
    let s = status(&c, &fake).unwrap();
    assert!(s.installed && s.running);
    assert!(s.describe().starts_with("installed, running"));
}

#[test]
fn launchd_status_needs_a_running_state() {
    let home = tempfile::tempdir().unwrap();
    let c = ctx(Platform::Launchd, home.path());
    let fake = FakeCmd::new();
    fake.on("launchctl print", CmdOutput::ok("\tstate = waiting\n"))
        .on("launchctl", CmdOutput::ok(""));
    install(&c, &env(), &fake).unwrap();
    assert!(!status(&c, &fake).unwrap().running);
    let fake = FakeCmd::new();
    fake.on("launchctl print", CmdOutput::ok("\tstate = running\n"));
    let s = status(&c, &fake).unwrap();
    assert!(s.running);
    let fake = FakeCmd::new();
    fake.on("launchctl print", CmdOutput::fail(113, "not found"));
    assert!(!status(&c, &fake).unwrap().running);
}
