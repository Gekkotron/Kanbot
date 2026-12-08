//! A scripted [`Cmd`] for tests: answers by command-line prefix and records every call.

use std::io;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use super::cmd::{Cmd, CmdOutput, CmdSpec, Detached};

#[derive(Debug, Clone)]
enum Reply {
    Output(CmdOutput),
    /// The program cannot be started.
    Missing,
}

#[derive(Debug)]
struct Rule {
    prefix: String,
    reply: Reply,
    once: bool,
}

/// Rules are tried in the order they were added; the first whose prefix starts the
/// command line ([`CmdSpec::line`]) answers. A call no rule matches fails as if the
/// program did not exist, and is still recorded.
#[derive(Debug)]
pub struct FakeCmd {
    rules: Mutex<Vec<Rule>>,
    calls: Mutex<Vec<CmdSpec>>,
    next_pid: AtomicU32,
    detached_exit: Mutex<Option<i32>>,
}

impl Default for FakeCmd {
    fn default() -> Self {
        FakeCmd {
            rules: Mutex::default(),
            calls: Mutex::default(),
            next_pid: AtomicU32::new(4000),
            detached_exit: Mutex::new(Some(0)),
        }
    }
}

impl FakeCmd {
    pub fn new() -> Self {
        Self::default()
    }

    /// Answer every call starting with `prefix`.
    pub fn on(&self, prefix: &str, out: CmdOutput) -> &Self {
        self.push(prefix, Reply::Output(out), false)
    }

    /// Answer the next call starting with `prefix`, once.
    pub fn once(&self, prefix: &str, out: CmdOutput) -> &Self {
        self.push(prefix, Reply::Output(out), true)
    }

    /// Calls starting with `prefix` fail to start.
    pub fn missing(&self, prefix: &str) -> &Self {
        self.push(prefix, Reply::Missing, false)
    }

    /// Exit code reported by commands started with `spawn_detached` (default 0).
    pub fn detached_exit(&self, code: Option<i32>) -> &Self {
        *lock(&self.detached_exit) = code;
        self
    }

    /// Every command line run so far, in order.
    pub fn calls(&self) -> Vec<String> {
        lock(&self.calls).iter().map(CmdSpec::line).collect()
    }

    /// Every spec run so far, in order.
    pub fn specs(&self) -> Vec<CmdSpec> {
        lock(&self.calls).clone()
    }

    fn push(&self, prefix: &str, reply: Reply, once: bool) -> &Self {
        lock(&self.rules).push(Rule {
            prefix: prefix.to_string(),
            reply,
            once,
        });
        self
    }

    fn answer(&self, spec: &CmdSpec) -> io::Result<CmdOutput> {
        lock(&self.calls).push(spec.clone());
        let line = spec.line();
        let mut rules = lock(&self.rules);
        let Some(i) = rules.iter().position(|r| line.starts_with(&r.prefix)) else {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("FakeCmd: no reply for `{line}`"),
            ));
        };
        let reply = if rules[i].once {
            rules.remove(i).reply
        } else {
            rules[i].reply.clone()
        };
        match reply {
            Reply::Output(out) => Ok(out),
            Reply::Missing => Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("FakeCmd: `{line}` cannot be started"),
            )),
        }
    }
}

impl Cmd for FakeCmd {
    fn run(&self, spec: &CmdSpec) -> io::Result<CmdOutput> {
        self.answer(spec)
    }

    fn spawn_detached(&self, spec: &CmdSpec, _log: &Path) -> io::Result<Detached> {
        lock(&self.calls).push(spec.clone());
        let line = spec.line();
        let rules = lock(&self.rules);
        if rules
            .iter()
            .any(|r| line.starts_with(&r.prefix) && matches!(r.reply, Reply::Missing))
        {
            return Err(io::Error::new(io::ErrorKind::NotFound, line));
        }
        let pid = self.next_pid.fetch_add(1, Ordering::Relaxed);
        Ok(Detached::exited(pid, *lock(&self.detached_exit)))
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_by_prefix_in_order_and_records_calls() {
        let fake = FakeCmd::new();
        fake.once("gh pr view", CmdOutput::ok("first"))
            .on("gh pr", CmdOutput::ok("any"))
            .missing("claude");
        let view = CmdSpec::new("gh").args(["pr", "view", "u"]);
        assert_eq!(fake.run(&view).unwrap().stdout, "first");
        assert_eq!(fake.run(&view).unwrap().stdout, "any");
        assert!(fake.run(&CmdSpec::new("claude").arg("-p")).is_err());
        let err = fake.run(&CmdSpec::new("git").arg("status")).unwrap_err();
        assert!(err.to_string().contains("no reply for `git status`"));
        assert_eq!(
            fake.calls(),
            ["gh pr view u", "gh pr view u", "claude -p", "git status"]
        );
    }

    #[test]
    fn detached_commands_get_pids_and_the_configured_exit() {
        let fake = FakeCmd::new();
        fake.detached_exit(Some(75));
        let spec = CmdSpec::new("kanbot").args(["review", "T-001", "auto"]);
        let a = fake.spawn_detached(&spec, Path::new("/dev/null")).unwrap();
        let b = fake.spawn_detached(&spec, Path::new("/dev/null")).unwrap();
        assert_ne!(a.pid, b.pid);
        assert_eq!(a.wait(), Some(75));
        assert_eq!(fake.calls().len(), 2);
        fake.missing("kanbot");
        assert!(fake.spawn_detached(&spec, Path::new("/dev/null")).is_err());
    }
}
