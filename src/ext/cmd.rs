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
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

/// How long a timed-out command gets between SIGTERM and SIGKILL.
pub const KILL_GRACE: Duration = Duration::from_secs(15);

/// How long a command with a timeout waits, once it is over, for output still held back
/// by a descendant that keeps its pipes open.
pub const PIPE_DRAIN: Duration = Duration::from_secs(1);

/// A command line to run. Stdin is always `/dev/null`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CmdSpec {
    pub program: OsString,
    pub args: Vec<OsString>,
    pub cwd: Option<PathBuf>,
    /// Variables set on top of the inherited environment.
    pub env: Vec<(OsString, OsString)>,
    /// Variables dropped from the inherited environment. A name also in `env` keeps the
    /// value set there.
    pub env_remove: Vec<OsString>,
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

    /// Do not let the command inherit `k` (an explicit [`Self::env`] still sets it).
    pub fn env_remove(mut self, k: impl Into<OsString>) -> Self {
        self.env_remove.push(k.into());
        self
    }

    /// Whether the command can see `k`: set in `env`, or inherited and not removed.
    pub fn may_pass(&self, k: &str) -> bool {
        self.env.iter().any(|(n, _)| n == k) || !self.env_remove.iter().any(|n| n == k)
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
        let start = Instant::now();
        let (code, timed_out) = wait(&mut child, spec.timeout)?;
        // A descendant that outlived the command (out of reach of the group kill, or left
        // behind by a command that finished in time) can hold the pipes open; a timeout
        // bounds the wait for it too.
        let drain_until = spec.timeout.map(|limit| {
            let drain = Instant::now() + PIPE_DRAIN;
            if timed_out {
                drain
            } else {
                drain.max(start + limit)
            }
        });
        Ok(CmdOutput {
            code,
            stdout: out.collect(drain_until),
            stderr: err.collect(drain_until),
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
    for k in &spec.env_remove {
        cmd.env_remove(k);
    }
    cmd.envs(spec.env.iter().map(|(k, v)| (k, v)));
    if let Some(dir) = &spec.cwd {
        cmd.current_dir(dir);
    }
    cmd
}

/// Output of one pipe, filled by a reader thread.
struct PipeReader {
    buf: Arc<Mutex<Vec<u8>>>,
    /// Disconnects when the reader thread reaches end of file.
    done: Receiver<()>,
}

impl PipeReader {
    /// What the pipe produced. Waits for end of file, but only until `until` when set:
    /// the output read so far is returned and the reader thread is left to finish alone.
    fn collect(self, until: Option<Instant>) -> String {
        match until {
            None => {
                let _ = self.done.recv();
            }
            Some(at) => {
                let left = at.saturating_duration_since(Instant::now());
                let _ = self.done.recv_timeout(left);
            }
        }
        let buf = self.buf.lock().unwrap_or_else(|e| e.into_inner());
        String::from_utf8_lossy(&buf).into_owned()
    }
}

fn pipe_reader(pipe: Option<impl Read + Send + 'static>) -> PipeReader {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let (tx, done) = mpsc::channel::<()>();
    let sink = Arc::clone(&buf);
    thread::spawn(move || {
        let _tx = tx;
        let Some(mut p) = pipe else { return };
        let mut chunk = [0u8; 8192];
        loop {
            match p.read(&mut chunk) {
                Ok(0) => return,
                Ok(n) => sink
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return,
            }
        }
    });
    PipeReader { buf, done }
}

/// Wait for the child; on timeout SIGTERM its group, then SIGKILL the group: after the
/// grace, or as soon as the child itself is gone, since whatever survived SIGTERM in the
/// group would otherwise be left running.
fn wait(child: &mut Child, timeout: Option<Duration>) -> io::Result<(Option<i32>, bool)> {
    let Some(limit) = timeout else {
        return Ok((child.wait()?.code(), false));
    };
    let start = Instant::now();
    let mut kill_at: Option<Instant> = None;
    loop {
        if let Some(status) = child.try_wait()? {
            if kill_at.is_some() {
                signal_group(child.id(), libc::SIGKILL);
            }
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
#[path = "cmd_tests.rs"]
mod tests;
