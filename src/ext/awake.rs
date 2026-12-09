//! The sleep assertion held while workers run (docs/BEHAVIOR.md, A.1.2): `caffeinate` on
//! macOS, `systemd-inhibit` on Linux. Each waits on the board's pid, so it ends with the
//! board even after a crash. Closing a laptop's lid still sleeps it.

use std::time::Duration;

use super::cmd::{Cmd, CmdSpec};

const KILL_TIMEOUT: Duration = Duration::from_secs(5);

/// The command that keeps the machine from idle-sleeping while process `pid` lives; `None`
/// on a system without one.
pub fn assertion(os: &str, pid: u32) -> Option<CmdSpec> {
    let pid = pid.to_string();
    match os {
        "macos" => Some(CmdSpec::new("caffeinate").args(["-i", "-w", &pid])),
        "linux" => Some(CmdSpec::new("systemd-inhibit").args([
            "--what=idle:sleep",
            "--who=kanbot",
            "--why=kanbot workers running",
            "--mode=block",
            "tail",
            &format!("--pid={pid}"),
            "-f",
            "/dev/null",
        ])),
        _ => None,
    }
}

/// End the assertion started as `pid` (`kill -TERM <pid>`).
pub fn release(cmd: &dyn Cmd, pid: u32) -> Result<(), String> {
    let spec = CmdSpec::new("kill")
        .args(["-TERM", &pid.to_string()])
        .timeout(KILL_TIMEOUT);
    let out = cmd.run(&spec).map_err(|e| e.to_string())?;
    if out.success() {
        Ok(())
    } else {
        Err(format!("kill {pid}: {}", out.stderr.trim()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ext::{CmdOutput, FakeCmd};

    #[test]
    fn one_command_per_system() {
        assert_eq!(
            assertion("macos", 42).unwrap().line(),
            "caffeinate -i -w 42"
        );
        let linux = assertion("linux", 42).unwrap();
        assert_eq!(
            linux.line(),
            "systemd-inhibit --what=idle:sleep --who=kanbot --why=kanbot workers running \
             --mode=block tail --pid=42 -f /dev/null"
        );
        assert_eq!(
            linux.args[2], "--why=kanbot workers running",
            "one argument"
        );
        assert!(assertion("windows", 42).is_none());
    }

    #[test]
    fn release_sends_sigterm() {
        let fake = FakeCmd::new();
        fake.on("kill", CmdOutput::ok(""));
        assert_eq!(release(&fake, 4000), Ok(()));
        assert_eq!(fake.calls(), ["kill -TERM 4000"]);
        let gone = FakeCmd::new();
        gone.on("kill", CmdOutput::fail(1, "No such process"));
        assert_eq!(
            release(&gone, 7),
            Err("kill 7: No such process".to_string())
        );
    }
}
