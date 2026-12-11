//! Tests for [`SystemCmd`](super::SystemCmd) and the `Cmd` value types.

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
fn env_remove_hides_an_inherited_variable_but_an_explicit_value_wins() {
    // The test process always has HOME; the shell does not set it on its own.
    let gone = sh("echo ${HOME-unset}").env_remove("HOME");
    assert_eq!(SystemCmd.run(&gone).unwrap().stdout, "unset\n");
    assert!(!gone.may_pass("HOME"));
    let set = sh("echo $HOME").env("HOME", "/x").env_remove("HOME");
    assert_eq!(SystemCmd.run(&set).unwrap().stdout, "/x\n");
    assert!(set.may_pass("HOME"));
    assert!(sh("true").may_pass("HOME"), "inherited unless removed");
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

/// Long enough for the script's background child to start (and ignore SIGTERM or leave
/// the group) before the timeout fires, even on a busy machine.
const SETTLE: Duration = Duration::from_millis(1500);

/// A descendant that ignores SIGTERM keeps the pipes open after the group leader dies;
/// the group must still be SIGKILLed so `run` returns.
#[test]
fn timeout_kills_descendants_that_ignore_sigterm() {
    let start = Instant::now();
    let spec = sh("(trap '' TERM; sleep 20) & sleep 30").timeout(SETTLE);
    let out = SystemCmd.run(&spec).unwrap();
    assert!(out.timed_out);
    assert!(
        start.elapsed() < Duration::from_secs(4),
        "{:?}",
        start.elapsed()
    );
}

/// A descendant that left the process group cannot be killed; `run` must not wait for
/// it to close the pipes, and keeps what was read so far.
#[test]
fn timeout_does_not_wait_for_descendants_outside_the_group() {
    let start = Instant::now();
    let spec = sh("echo early; perl -e 'setpgrp(0,0); sleep 20' & sleep 30").timeout(SETTLE);
    let out = SystemCmd.run(&spec).unwrap();
    assert!(out.timed_out);
    assert_eq!(out.stdout, "early\n");
    assert!(
        start.elapsed() < Duration::from_secs(4),
        "{:?}",
        start.elapsed()
    );
}

/// The command itself finished in time, but a background child still holds the pipes.
#[test]
fn timeout_bounds_the_wait_for_output_after_a_clean_exit() {
    let start = Instant::now();
    let spec = sh("sleep 20 & echo hi").timeout(SETTLE);
    let out = SystemCmd.run(&spec).unwrap();
    assert!(out.success());
    assert_eq!(out.stdout, "hi\n");
    assert!(
        start.elapsed() < Duration::from_secs(4),
        "{:?}",
        start.elapsed()
    );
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
