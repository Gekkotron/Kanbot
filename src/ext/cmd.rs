//! The one way Kanbot runs external programs (`se`, `gh`, `git`, `claude`, `ps`).
//!
//! Everything that spawns a process takes a `&dyn Cmd`, so tests swap in
//! [`FakeCmd`](super::fake::FakeCmd). The trait is frozen from phase 2: later phases
//! build on [`CmdSpec`], [`CmdOutput`] and these two methods.

use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io::{self, Read};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

/// How long a timed-out command gets between SIGTERM and SIGKILL.
pub const KILL_GRACE: Duration = Duration::from_secs(15);

/// A command line to run. Stdin is always `/dev/null`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CmdSpec {
    pub program: OsString,
    pub args: Vec<OsString>,
    pub cwd: Option<PathBuf>,
    /// Variables set on top of the inherited environment.
    pub env: Vec<(OsString, OsString)>,
    /// Kill the command (SIGTERM, then SIGKILL after [`KILL_GRACE`]) when it runs longer.
    pub timeout: Option<Duration>,
}

impl CmdSpec {
    pub fn new(program: impl Into<OsString>) -> Self {
        CmdSpec {
            program: program.into(),
            ..Default::default()
        }
    }

    pub fn arg(mut self, a: impl Into<OsString>) -> Self {
        self.args.push(a.into());
        self
    }

    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        self.args.extend(args.into_iter().map(Into::into));
        self
    }

    pub fn cwd(mut self, dir: impl Into<PathBuf>) -> Self {
        self.cwd = Some(dir.into());
        self
    }

    pub fn env(mut self, k: impl Into<OsString>, v: impl Into<OsString>) -> Self {
        self.env.push((k.into(), v.into()));
        self
    }

    pub fn timeout(mut self, t: Duration) -> Self {
        self.timeout = Some(t);
        self
    }

    /// `program arg1 arg2 ...`, for logs and fake matching.
    pub fn line(&self) -> String {
        std::iter::once(&self.program)
            .chain(&self.args)
            .map(|s| s.to_string_lossy())
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// What a finished command produced.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CmdOutput {
    /// Exit code; `None` when a signal ended it.
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    /// The timeout fired and the command was killed.
    pub timed_out: bool,
}

impl CmdOutput {
    /// A successful result with this stdout (handy in fakes).
    pub fn ok(stdout: impl Into<String>) -> Self {
        CmdOutput {
            code: Some(0),
            stdout: stdout.into(),
            ..Default::default()
        }
    }

    /// A failed result with this exit code and stderr.
    pub fn fail(code: i32, stderr: impl Into<String>) -> Self {
        CmdOutput {
            code: Some(code),
            stderr: stderr.into(),
            ..Default::default()
        }
    }

    pub fn success(&self) -> bool {
        self.code == Some(0) && !self.timed_out
    }
}

/// Runs external programs.
pub trait Cmd: Send + Sync {
    /// Run to completion and capture stdout and stderr (lossy UTF-8). `Err` only when the
    /// program could not be started (not found, not executable).
    fn run(&self, spec: &CmdSpec) -> io::Result<CmdOutput>;

    /// Start the command in its own session, so it outlives this process, with stdout and
    /// stderr appended to `log`. The timeout is ignored.
    fn spawn_detached(&self, spec: &CmdSpec, log: &Path) -> io::Result<Detached>;
}

/// A command started by [`Cmd::spawn_detached`]. This process reaps it when it exits,
/// so its pid never lingers as a zombie, and keeps the exit code.
#[derive(Debug)]
pub struct Detached {
    pub pid: u32,
    rx: Mutex<Receiver<Option<i32>>>,
    exit: OnceLock<Option<i32>>,
}

impl Detached {
    /// A handle whose exit is reported through the returned sender (used by fakes and by
    /// the reaper thread).
    pub fn pending(pid: u32) -> (Detached, Sender<Option<i32>>) {
        let (tx, rx) = mpsc::channel();
        let d = Detached {
            pid,
            rx: Mutex::new(rx),
            exit: OnceLock::new(),
        };
        (d, tx)
    }

    /// A handle for a command that already exited with `code`.
    pub fn exited(pid: u32, code: Option<i32>) -> Detached {
        let (d, tx) = Self::pending(pid);
        let _ = tx.send(code);
        d
    }

    /// `None` while the command runs; `Some(code)` once it exited (`code` is `None` when
    /// a signal ended it, or when its exit could not be observed).
    pub fn poll(&self) -> Option<Option<i32>> {
        if let Some(code) = self.exit.get() {
            return Some(*code);
        }
        let rx = self.rx.lock().unwrap_or_else(|e| e.into_inner());
        match rx.try_recv() {
            Ok(code) => Some(*self.exit.get_or_init(|| code)),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(*self.exit.get_or_init(|| None)),
        }
    }

    /// Block until the command exits; its exit code.
    pub fn wait(&self) -> Option<i32> {
        if let Some(code) = self.exit.get() {
            return *code;
        }
        let rx = self.rx.lock().unwrap_or_else(|e| e.into_inner());
        let code = rx.recv().unwrap_or(None);
        *self.exit.get_or_init(|| code)
    }
}

/// The real thing.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemCmd;

impl Cmd for SystemCmd {
    fn run(&self, spec: &CmdSpec) -> io::Result<CmdOutput> {
        let mut cmd = command(spec);
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        // Its own process group, so a timeout kills the whole tree.
        cmd.process_group(0);
        let mut child = cmd.spawn()?;
        let out = pipe_reader(child.stdout.take());
        let err = pipe_reader(child.stderr.take());
        let (code, timed_out) = wait(&mut child, spec.timeout)?;
        Ok(CmdOutput {
            code,
            stdout: out.join().unwrap_or_default(),
            stderr: err.join().unwrap_or_default(),
            timed_out,
        })
    }

    fn spawn_detached(&self, spec: &CmdSpec, log: &Path) -> io::Result<Detached> {
        if let Some(dir) = log.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let file = OpenOptions::new().create(true).append(true).open(log)?;
        let mut cmd = command(spec);
        cmd.stdout(file.try_clone()?).stderr(file);
        // SAFETY: setsid is async-signal-safe and touches no memory of this process.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = cmd.spawn()?;
        let (handle, tx) = Detached::pending(child.id());
        thread::spawn(move || {
            let code = child.wait().ok().and_then(|s| s.code());
            let _ = tx.send(code);
        });
        Ok(handle)
    }
}

fn command(spec: &CmdSpec) -> Command {
    let mut cmd = Command::new(&spec.program);
    cmd.args(&spec.args).stdin(Stdio::null());
    cmd.envs(spec.env.iter().map(|(k, v)| (k, v)));
    if let Some(dir) = &spec.cwd {
        cmd.current_dir(dir);
    }
    cmd
}

fn pipe_reader(pipe: Option<impl Read + Send + 'static>) -> thread::JoinHandle<String> {
    thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut p) = pipe {
            let _ = p.read_to_end(&mut buf);
        }
        String::from_utf8_lossy(&buf).into_owned()
    })
}

/// Wait for the child; on timeout SIGTERM its group, then SIGKILL after the grace.
fn wait(child: &mut Child, timeout: Option<Duration>) -> io::Result<(Option<i32>, bool)> {
    let Some(limit) = timeout else {
        return Ok((child.wait()?.code(), false));
    };
    let start = Instant::now();
    let mut kill_at: Option<Instant> = None;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok((status.code(), kill_at.is_some()));
        }
        let now = Instant::now();
        match kill_at {
            None if now.duration_since(start) >= limit => {
                signal_group(child.id(), libc::SIGTERM);
                kill_at = Some(now + KILL_GRACE);
            }
            Some(at) if now >= at => {
                signal_group(child.id(), libc::SIGKILL);
                return Ok((child.wait()?.code(), true));
            }
            _ => {}
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn signal_group(pid: u32, sig: libc::c_int) {
    if let Ok(pid) = libc::pid_t::try_from(pid) {
        // SAFETY: kill only sends a signal; a stale group id is harmless (ESRCH).
        unsafe {
            libc::kill(-pid, sig);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(script: &str) -> CmdSpec {
        CmdSpec::new("/bin/sh").args(["-c", script])
    }

    #[test]
    fn captures_output_and_exit_code() {
        let out = SystemCmd
            .run(&sh("echo out; echo err >&2; exit 3"))
            .unwrap();
        assert_eq!(out.code, Some(3));
        assert_eq!(out.stdout, "out\n");
        assert_eq!(out.stderr, "err\n");
        assert!(!out.success());
        assert!(SystemCmd.run(&sh("true")).unwrap().success());
    }

    #[test]
    fn cwd_env_and_null_stdin() {
        let dir = tempfile::tempdir().unwrap();
        let spec = sh("pwd -P; echo $KANBOT_T; cat")
            .cwd(dir.path())
            .env("KANBOT_T", "yes");
        let out = SystemCmd.run(&spec).unwrap();
        let real = dir.path().canonicalize().unwrap();
        assert_eq!(out.stdout, format!("{}\nyes\n", real.display()));
    }

    #[test]
    fn missing_program_is_an_error() {
        assert!(SystemCmd.run(&CmdSpec::new("/no/such/kanbot-bin")).is_err());
    }

    #[test]
    fn timeout_terminates_the_command() {
        let start = Instant::now();
        let out = SystemCmd
            .run(&sh("sleep 30").timeout(Duration::from_millis(200)))
            .unwrap();
        assert!(out.timed_out);
        assert!(!out.success());
        assert!(start.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn detached_command_writes_to_its_log() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("logs/job.log");
        let job = SystemCmd
            .spawn_detached(&sh("echo started; echo oops >&2; exit 75"), &log)
            .unwrap();
        assert!(job.pid > 0);
        assert_eq!(job.wait(), Some(75));
        assert_eq!(job.poll(), Some(Some(75)));
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let text = std::fs::read_to_string(&log).unwrap_or_default();
            if text.contains("started") && text.contains("oops") {
                break;
            }
            assert!(Instant::now() < deadline, "log never filled: {text:?}");
            thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn detached_handle_reports_running_then_exit() {
        let (job, tx) = Detached::pending(7);
        assert_eq!(job.poll(), None);
        tx.send(Some(0)).unwrap();
        assert_eq!(job.poll(), Some(Some(0)));
        assert_eq!(job.wait(), Some(0));
        assert_eq!(Detached::exited(8, None).poll(), Some(None));
    }

    #[test]
    fn line_joins_program_and_args() {
        assert_eq!(
            CmdSpec::new("gh").args(["pr", "view"]).arg("u").line(),
            "gh pr view u"
        );
    }
}
