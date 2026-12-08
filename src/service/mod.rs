//! `kanbot service install|uninstall|status`: run the board in the background under
//! launchd (macOS) or a systemd user unit (Linux). `launchctl` and `systemctl` are only
//! run through [`Cmd`].

pub mod render;
#[cfg(test)]
mod render_tests;
#[cfg(test)]
mod tests;

use std::fs;
use std::io;
use std::path::PathBuf;

use crate::config::Config;
use crate::ext::{Cmd, CmdOutput, CmdSpec};

use render::{LAUNCHD_LABEL, SYSTEMD_UNIT};

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ServiceError {
    #[error("bad --env `{0}`: expected KEY=VALUE with a valid variable name")]
    BadEnv(String),
    #[error("{0}")]
    Io(String),
    #[error("{0}")]
    Command(String),
    #[error("cannot find the data directory; set KANBAN_DATA_DIR with --env")]
    NoDataDir,
}

impl From<io::Error> for ServiceError {
    fn from(e: io::Error) -> Self {
        ServiceError::Io(e.to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Launchd,
    Systemd,
}

impl Platform {
    /// The service manager of this OS; `None` where Kanbot has no service support.
    pub fn current() -> Option<Platform> {
        if cfg!(target_os = "macos") {
            Some(Platform::Launchd)
        } else if cfg!(target_os = "linux") {
            Some(Platform::Systemd)
        } else {
            None
        }
    }
}

/// Everything about the machine the service commands need, so tests can fake it.
#[derive(Debug, Clone)]
pub struct ServiceCtx {
    pub platform: Platform,
    pub home: PathBuf,
    /// The OS data dir (`~/Library/Application Support`, `$XDG_DATA_HOME`).
    pub os_data_dir: PathBuf,
    /// Absolute path of the running binary.
    pub exe: PathBuf,
    /// Numeric user id, for `launchctl gui/<uid>`.
    pub uid: u32,
    /// `PATH` of the installing shell, recorded so the service finds `git`, `gh`, `se`.
    pub path_env: Option<String>,
}

impl ServiceCtx {
    /// The running process: its binary, user, home and `PATH`. `None` on an OS without
    /// service support, or when the home directory is unknown.
    pub fn from_process() -> Result<ServiceCtx, ServiceError> {
        let platform = Platform::current().ok_or_else(|| {
            ServiceError::Io("services are supported on macOS (launchd) and Linux (systemd)".into())
        })?;
        let base = directories::BaseDirs::new()
            .ok_or_else(|| ServiceError::Io("cannot find the home directory".into()))?;
        Ok(ServiceCtx {
            platform,
            home: base.home_dir().to_path_buf(),
            os_data_dir: base.data_dir().to_path_buf(),
            exe: std::env::current_exe()?,
            // SAFETY: getuid has no preconditions and cannot fail.
            uid: unsafe { libc::getuid() },
            path_env: crate::config::env_var("PATH"),
        })
    }

    /// The service file of this platform.
    pub fn service_file(&self) -> PathBuf {
        match self.platform {
            Platform::Launchd => self
                .home
                .join("Library/LaunchAgents")
                .join(format!("{LAUNCHD_LABEL}.plist")),
            Platform::Systemd => self.home.join(".config/systemd/user").join(SYSTEMD_UNIT),
        }
    }

    fn domain(&self) -> String {
        format!("gui/{}", self.uid)
    }

    fn target(&self) -> String {
        format!("{}/{LAUNCHD_LABEL}", self.domain())
    }
}

/// What `status` found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub installed: bool,
    pub running: bool,
    pub file: PathBuf,
}

impl Status {
    pub fn describe(&self) -> String {
        let state = match (self.installed, self.running) {
            (false, _) => "not installed",
            (true, true) => "installed, running",
            (true, false) => "installed, not running",
        };
        format!("{state} ({})", self.file.display())
    }
}

fn run(cmd: &dyn Cmd, spec: CmdSpec) -> Result<CmdOutput, ServiceError> {
    let line = spec.line();
    cmd.run(&spec)
        .map_err(|e| ServiceError::Command(format!("cannot run `{line}`: {e}")))
}

fn run_ok(cmd: &dyn Cmd, spec: CmdSpec) -> Result<(), ServiceError> {
    let line = spec.line();
    let out = run(cmd, spec)?;
    if out.success() {
        Ok(())
    } else {
        Err(ServiceError::Command(format!(
            "`{line}` failed: {}",
            out.stderr.trim()
        )))
    }
}

/// Write the service file and start the service. Returns a one-line report.
pub fn install(
    ctx: &ServiceCtx,
    raw_env: &[String],
    cmd: &dyn Cmd,
) -> Result<String, ServiceError> {
    let mut env = raw_env
        .iter()
        .map(|r| render::parse_env(r))
        .collect::<Result<Vec<_>, _>>()?;
    if let Some(path) = &ctx.path_env
        && !env.iter().any(|(k, _)| k == "PATH")
    {
        env.push(("PATH".into(), path.clone()));
    }
    let lookup = |k: &str| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    let config = Config::resolve(lookup, Some(&ctx.home), Some(&ctx.os_data_dir))
        .map_err(|_| ServiceError::NoDataDir)?;
    let logs = config.data_dir.join("logs");
    fs::create_dir_all(&logs)?;
    let log = logs.join("kanbot.log");

    let file = ctx.service_file();
    let text = match ctx.platform {
        Platform::Launchd => render::plist(&ctx.exe, &env, &log),
        Platform::Systemd => render::unit(&ctx.exe, &env, &log),
    };
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(&file, text)?;

    match ctx.platform {
        Platform::Launchd => {
            // A previous load must go first, or bootstrap fails; its failure is fine.
            let _ = run(
                cmd,
                CmdSpec::new("launchctl").args(["bootout", &ctx.target()]),
            );
            run_ok(
                cmd,
                CmdSpec::new("launchctl")
                    .args(["bootstrap", &ctx.domain()])
                    .arg(&file),
            )?;
        }
        Platform::Systemd => {
            run_ok(cmd, systemctl(["daemon-reload"]))?;
            run_ok(cmd, systemctl(["enable", "--now", SYSTEMD_UNIT]))?;
        }
    }
    Ok(format!(
        "service installed and started ({}); logs in {}",
        file.display(),
        logs.display()
    ))
}

/// Stop the service and delete its file. Safe to run when nothing is installed.
pub fn uninstall(ctx: &ServiceCtx, cmd: &dyn Cmd) -> Result<String, ServiceError> {
    let file = ctx.service_file();
    if !file.exists() {
        return Ok(format!("service not installed ({})", file.display()));
    }
    match ctx.platform {
        Platform::Launchd => {
            run(
                cmd,
                CmdSpec::new("launchctl").args(["bootout", &ctx.target()]),
            )?;
        }
        Platform::Systemd => {
            run(cmd, systemctl(["disable", "--now", SYSTEMD_UNIT]))?;
        }
    }
    fs::remove_file(&file)?;
    if ctx.platform == Platform::Systemd {
        run(cmd, systemctl(["daemon-reload"]))?;
    }
    Ok(format!("service removed ({})", file.display()))
}

/// Whether the service file exists and the service manager reports it running.
pub fn status(ctx: &ServiceCtx, cmd: &dyn Cmd) -> Result<Status, ServiceError> {
    let file = ctx.service_file();
    let installed = file.exists();
    let running = installed
        && match ctx.platform {
            Platform::Launchd => {
                let out = run(
                    cmd,
                    CmdSpec::new("launchctl").args(["print", &ctx.target()]),
                )?;
                out.success() && out.stdout.contains("state = running")
            }
            Platform::Systemd => {
                let out = run(cmd, systemctl(["is-active", SYSTEMD_UNIT]))?;
                out.stdout.trim() == "active"
            }
        };
    Ok(Status {
        installed,
        running,
        file,
    })
}

fn systemctl<const N: usize>(args: [&str; N]) -> CmdSpec {
    CmdSpec::new("systemctl").arg("--user").args(args)
}
