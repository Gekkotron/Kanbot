//! Kanbot updating itself from the board (Settings › Update, `/api/system/update`).
//!
//! Two sources: a kanbot checkout, whose `scripts/update.sh` pulls `main`, builds, swaps
//! the binary and restarts the service; or GitHub Releases, through `install.sh` and a
//! service restart. The update runs in its own session (through [`Cmd::spawn_detached`]),
//! so it outlives the server it restarts.

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::domain::time::now_iso;
use crate::ext::{Cmd, CmdSpec, Detached};

pub mod auto;
pub mod behind;
pub mod hold;

/// The update's output, under `<data dir>/logs/`.
pub const LOG_FILE: &str = "kanbot-update.log";
/// The release installer (README, Install).
pub const INSTALL_URL: &str = "https://raw.githubusercontent.com/Gekkotron/Kanbot/main/install.sh";
const RELEASE_SCRIPT: &str = include_str!("release.sh");
const SCRIPT: &str = "scripts/update.sh";
/// Where `cargo`, `git` and `curl` usually live, for a service started with a narrow
/// `PATH` (launchd gives `/usr/bin:/bin:/usr/sbin:/sbin`).
const EXTRA_PATH: [&str; 4] = ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"];
/// How much of the log end [`log_tail`] reads.
const TAIL_BYTES: u64 = 64 * 1024;

/// Where an update comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// A kanbot checkout with `scripts/update.sh`.
    Checkout(PathBuf),
    /// The latest GitHub release.
    Release,
}

/// What the update needs to know about this process, so tests can fake it.
#[derive(Debug, Clone, Default)]
pub struct UpdateEnv {
    /// `KANBOT_SOURCE_DIR`.
    pub source_dir: Option<PathBuf>,
    /// The checkout this binary was built from (`CARGO_MANIFEST_DIR` at build time).
    pub build_dir: Option<PathBuf>,
    /// The running binary; the update installs next to it.
    pub exe: Option<PathBuf>,
    pub home: Option<PathBuf>,
    pub path: String,
    /// The commit this binary was built from (`KANBOT_BUILD_COMMIT`, set by `build.rs`).
    pub commit: Option<String>,
}

impl UpdateEnv {
    pub fn from_process() -> Self {
        UpdateEnv {
            source_dir: crate::config::env_var("KANBOT_SOURCE_DIR").map(PathBuf::from),
            build_dir: Some(PathBuf::from(env!("CARGO_MANIFEST_DIR"))),
            exe: std::env::current_exe().ok(),
            home: directories::BaseDirs::new().map(|b| b.home_dir().to_path_buf()),
            path: std::env::var("PATH").unwrap_or_default(),
            commit: option_env!("KANBOT_BUILD_COMMIT")
                .filter(|c| !c.is_empty())
                .map(String::from),
        }
    }

    /// The `PATH` git and the update run with.
    pub fn tool_path(&self) -> String {
        widen_path(&self.path, self.home.as_deref())
    }

    /// `KANBOT_SOURCE_DIR` when set; else the build checkout while it is still a git
    /// checkout with the update script; else GitHub Releases.
    pub fn source(&self) -> Source {
        if let Some(dir) = &self.source_dir {
            return Source::Checkout(dir.clone());
        }
        match &self.build_dir {
            Some(dir) if dir.join(".git").exists() && dir.join(SCRIPT).is_file() => {
                Source::Checkout(dir.clone())
            }
            _ => Source::Release,
        }
    }
}

/// The command an update runs, and how the board describes it.
#[derive(Debug, Clone)]
pub struct Plan {
    /// `checkout` or `release`.
    pub method: &'static str,
    /// The checkout path, or `GitHub Releases`.
    pub source: String,
    pub spec: CmdSpec,
}

/// How to describe the update source without building the command.
pub fn describe(source: &Source) -> (&'static str, String) {
    match source {
        Source::Checkout(dir) => ("checkout", dir.to_string_lossy().into_owned()),
        Source::Release => ("release", "GitHub Releases".into()),
    }
}

/// The update command for this process; `Err` with a message for the person.
pub fn plan(env: &UpdateEnv) -> Result<Plan, String> {
    let install = env
        .exe
        .as_deref()
        .and_then(Path::parent)
        .ok_or("cannot find the running kanbot binary")?;
    let source = env.source();
    let (method, desc) = describe(&source);
    let path = env.tool_path();
    let spec = match &source {
        Source::Checkout(dir) => {
            let script = dir.join(SCRIPT);
            if !script.is_file() {
                return Err(format!("{} has no {SCRIPT}", dir.display()));
            }
            CmdSpec::new("/bin/sh").arg(script).cwd(dir)
        }
        Source::Release => CmdSpec::new("/bin/sh")
            .args(["-c", RELEASE_SCRIPT])
            .env("KANBOT_INSTALL_URL", INSTALL_URL),
    };
    Ok(Plan {
        method,
        source: desc,
        spec: spec.env("KANBOT_INSTALL_DIR", install).env("PATH", path),
    })
}

/// `path` with `~/.cargo/bin` and the usual tool directories appended when missing.
pub fn widen_path(path: &str, home: Option<&Path>) -> String {
    let mut dirs: Vec<String> = path
        .split(':')
        .filter(|d| !d.is_empty())
        .map(String::from)
        .collect();
    let cargo = home.map(|h| h.join(".cargo/bin").to_string_lossy().into_owned());
    for extra in cargo.into_iter().chain(EXTRA_PATH.map(String::from)) {
        if !dirs.contains(&extra) {
            dirs.push(extra);
        }
    }
    dirs.join(":")
}

/// The last `n` lines of the log (empty when there is none).
pub fn log_tail(log: &Path, n: usize) -> Vec<String> {
    let Ok(mut file) = File::open(log) else {
        return Vec::new();
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    if file
        .seek(SeekFrom::Start(len.saturating_sub(TAIL_BYTES)))
        .is_err()
    {
        return Vec::new();
    }
    let mut bytes = Vec::new();
    if file.read_to_end(&mut bytes).is_err() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text.lines().collect();
    let skip = lines.len().saturating_sub(n);
    lines[skip..].iter().map(|l| l.to_string()).collect()
}

/// The update started by this server process, if any.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunState {
    /// None started since this server started.
    Idle,
    Running,
    /// Exited 0 without the server being restarted (no service to restart).
    Done,
    /// Exited with this code (`None`: a signal ended it).
    Failed(Option<i32>),
}

impl RunState {
    pub fn word(&self) -> &'static str {
        match self {
            RunState::Idle => "idle",
            RunState::Running => "running",
            RunState::Done => "done",
            RunState::Failed(_) => "failed",
        }
    }

    pub fn exit_code(&self) -> Option<i32> {
        match self {
            RunState::Done => Some(0),
            RunState::Failed(code) => *code,
            _ => None,
        }
    }
}

#[derive(Debug)]
pub enum StartError {
    /// An update started by this server is still running.
    Busy,
    /// The command could not be started.
    Spawn(io::Error),
}

impl PartialEq for StartError {
    fn eq(&self, other: &Self) -> bool {
        matches!((self, other), (StartError::Busy, StartError::Busy))
    }
}

/// One update at a time, and when this server started (the board reloads once a
/// restarted server answers with a new time).
#[derive(Debug)]
pub struct Updater {
    pub started_at: String,
    running: Mutex<Option<Detached>>,
    /// How far this build is behind `origin/main`.
    pub behind: behind::Behind,
    /// When this server started, or last started an update.
    last: Mutex<Instant>,
    /// The source checkout's state (branch and commit) when the last update was first
    /// seen failed; cleared when an update starts.
    failed_in: Mutex<Option<String>>,
}

impl Updater {
    pub fn new(started_at: String) -> Self {
        Updater {
            started_at,
            running: Mutex::new(None),
            behind: behind::Behind::default(),
            last: Mutex::new(Instant::now()),
            failed_in: Mutex::new(None),
        }
    }

    /// Time since this server started or last started an update, whichever is later.
    pub fn since_last(&self, now: Instant) -> Duration {
        now.saturating_duration_since(*self.last.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// The last update (automatic or by hand) failed for another reason than the network
    /// ([`hold::is_transient`] on the end of its `log`); an update a signal stopped counts
    /// whatever its log says.
    fn failed_for_good(&self, log: &Path) -> bool {
        match self.state() {
            RunState::Failed(Some(_)) => !hold::is_transient(&hold::last_run(log)),
            RunState::Failed(None) => true,
            _ => false,
        }
    }

    /// Record the source checkout's state (`here`) as the last failure left it, so
    /// [`held`](Self::held) compares with it however late it is first asked. The update
    /// tick calls this on every pass, before any refusal: `here` runs once per failure
    /// (again only while it returns `None`), never when nothing failed or the network did.
    pub fn note_failure(&self, log: &Path, here: impl FnOnce() -> Option<String>) {
        let seen = || self.failed_in.lock().unwrap_or_else(|e| e.into_inner());
        // Two statements: no `failed_in` guard is held while `state` locks `running`.
        let noted = seen().is_some();
        if noted || !self.failed_for_good(log) {
            return;
        }
        if let Some(now) = here() {
            seen().get_or_insert(now);
        }
    }

    /// The automatic update is held ([`hold::HELD`]): the last update failed for another
    /// reason than the network, and the source checkout is still as it was when the failure
    /// was first seen ([`note_failure`](Self::note_failure), else this first call). `here`
    /// reads the checkout's state now, only after such a failure; `None` counts as unchanged.
    pub fn held(&self, log: &Path, here: impl FnOnce() -> Option<String>) -> bool {
        if !self.failed_for_good(log) {
            return false;
        }
        let Some(now) = here() else {
            return true;
        };
        let mut seen = self.failed_in.lock().unwrap_or_else(|e| e.into_inner());
        match seen.as_deref() {
            None => {
                *seen = Some(now);
                true
            }
            Some(was) => was == now,
        }
    }

    pub fn state(&self) -> RunState {
        let slot = self.running.lock().unwrap_or_else(|e| e.into_inner());
        match slot.as_ref().map(Detached::poll) {
            None => RunState::Idle,
            Some(None) => RunState::Running,
            Some(Some(Some(0))) => RunState::Done,
            Some(Some(code)) => RunState::Failed(code),
        }
    }

    /// Start `plan` for a person, its output going to a fresh `log`; the pid.
    pub fn start(&self, cmd: &dyn Cmd, plan: &Plan, log: &Path) -> Result<u32, StartError> {
        self.start_as(cmd, plan, log, false)
    }

    /// Start `plan` by itself (the update tick). Its log header says so, and it appends to
    /// a log a person's update wrote instead of truncating it.
    pub fn start_auto(&self, cmd: &dyn Cmd, plan: &Plan, log: &Path) -> Result<u32, StartError> {
        self.start_as(cmd, plan, log, true)
    }

    fn start_as(
        &self,
        cmd: &dyn Cmd,
        plan: &Plan,
        log: &Path,
        auto: bool,
    ) -> Result<u32, StartError> {
        let mut slot = self.running.lock().unwrap_or_else(|e| e.into_inner());
        if slot.as_ref().is_some_and(|d| d.poll().is_none()) {
            return Err(StartError::Busy);
        }
        start_log(log, plan, auto).map_err(StartError::Spawn)?;
        let handle = cmd
            .spawn_detached(&plan.spec, log)
            .map_err(StartError::Spawn)?;
        let pid = handle.pid;
        *slot = Some(handle);
        *self.last.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
        *self.failed_in.lock().unwrap_or_else(|e| e.into_inner()) = None;
        Ok(pid)
    }

    /// Block until the running update exits (tests).
    pub fn wait(&self) {
        let slot = self.running.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(d) = slot.as_ref() {
            d.wait();
        }
    }
}

/// The end of an automatic update's log header.
const AUTO_MARK: &str = " by itself";

/// Start the log with one header line: truncated, except that an automatic update appends
/// to a log whose header is a person's update (its output stays readable).
fn start_log(log: &Path, plan: &Plan, auto: bool) -> io::Result<()> {
    if let Some(dir) = log.parent() {
        fs::create_dir_all(dir)?;
    }
    let keep = auto && first_line(log).is_some_and(|l| is_header(&l) && !l.ends_with(AUTO_MARK));
    let mut f = if keep {
        fs::OpenOptions::new().append(true).open(log)?
    } else {
        File::create(log)?
    };
    let mark = if auto { AUTO_MARK } else { "" };
    writeln!(
        f,
        "update: started {} ({}, {}){mark}",
        now_iso(),
        plan.method,
        plan.source
    )
}

fn is_header(line: &str) -> bool {
    line.starts_with("update: started ")
}

fn first_line(log: &Path) -> Option<String> {
    let mut head = Vec::new();
    File::open(log)
        .ok()?
        .take(4096)
        .read_to_end(&mut head)
        .ok()?;
    String::from_utf8_lossy(&head)
        .lines()
        .next()
        .map(String::from)
}

#[cfg(test)]
mod tests;
