//! Whether a failed update holds the automatic update (docs/BEHAVIOR.md, B.2.3). A failure
//! the network caused (git or cargo could not reach its server for a moment) holds nothing:
//! the update tick tries again when it next may. Any other failure holds until the source
//! checkout changes or a person clicks Update.

use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;

use super::{is_header, log_tail};
use crate::ext::gh_net::is_network_error;

/// Why the update tick does not try a failed update again by itself.
pub const HELD: &str = "the last update failed and the checkout has not changed since";

/// How many of the last run's final lines are read to classify its failure.
const LAST_LINES: usize = 20;

/// What git (over curl or ssh) and cargo print when the network fails, beyond the `gh`
/// patterns of [`is_network_error`].
fn git_cargo_network() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)spurious network error|timeout was reached|couldn't resolve host|couldn't connect to server|failed to connect to \S|connection closed by \S|ssl connect error|temporary failure in name resolution|nodename nor servname",
        )
        .expect("static regex")
    })
}

/// How the lines git, ssh, curl and cargo print about a failure start (leading blanks
/// aside): never a compiler's source snippet (`  |`, `NNN |`), a note or a test's output,
/// which may quote any text. OpenSSH prints some without its `ssh:` prefix
/// (`kex_exchange_identification: …`, `Connection reset by <host> port 22`).
fn failure_line() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"^\s*(fatal:|error:|warning: spurious|ssh:|curl:|\[\d+\] |kex_exchange_identification:|ssh_exchange_identification:|Connection (reset|closed|timed out) by )",
        )
        .expect("static regex")
    })
}

/// The failure lines among `lines` ([`failure_line`]), and the line after each cargo
/// `Caused by:`, which holds its cause.
fn failure_lines(lines: &[String]) -> impl Iterator<Item = &str> {
    let mut caused = false;
    lines.iter().filter_map(move |l| {
        let line = l.trim();
        if line.is_empty() {
            return None;
        }
        let cause = std::mem::replace(&mut caused, line == "Caused by:");
        (cause || failure_line().is_match(l)).then_some(line)
    })
}

/// `true` when one of the failure lines of `lines` (a failed update's output) says the
/// network failed.
pub fn is_transient(lines: &[String]) -> bool {
    failure_lines(lines).any(|l| is_network_error(l) || git_cargo_network().is_match(l))
}

/// The last run's final lines in `log`: those after its last `update: started` header, at
/// most [`LAST_LINES`].
pub fn last_run(log: &Path) -> Vec<String> {
    let lines = log_tail(log, usize::MAX);
    let start = lines
        .iter()
        .rposition(|l| is_header(l))
        .map_or(0, |i| i + 1);
    let run = &lines[start..];
    run[run.len().saturating_sub(LAST_LINES)..].to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str) -> Vec<String> {
        text.lines().map(String::from).collect()
    }

    #[test]
    fn network_failures_of_git_and_cargo_are_transient() {
        for text in [
            "fatal: unable to access 'https://github.com/o/r/': Could not resolve host: github.com",
            "ssh: Could not resolve hostname github.com: nodename nor servname provided, or not known",
            "fatal: unable to access 'https://github.com/o/r/': Failed to connect to github.com port 443 after 75001 ms: Couldn't connect to server",
            "warning: spurious network error (2 tries remaining): [28] Timeout was reached",
            "  [6] Couldn't resolve host name (Could not resolve host: index.crates.io)",
            "fatal: unable to access 'https://github.com/o/r/': Recv failure: Connection reset by peer",
            "  [35] SSL connect error",
            "ssh: Could not resolve hostname github.com: Temporary failure in name resolution",
        ] {
            assert!(is_transient(&lines(text)), "{text}");
        }
    }

    #[test]
    fn other_failures_are_not_transient() {
        for text in [
            "",
            "error[E0308]: mismatched types\nerror: could not compile `kanbot`",
            "update: on branch feature, not main",
            "error: Your local changes to the following files would be overwritten by merge",
            "fatal: Not possible to fast-forward, aborting.",
            "test store::tests::x ... FAILED",
            // git prints this prefix before every HTTPS fetch failure, not only network ones.
            "fatal: unable to access 'https://github.com/o/r/': SSL certificate problem: self signed certificate in certificate chain",
            "fatal: unable to access 'https://github.com/o/r/': The requested URL returned error: 404",
            "fatal: unable to access 'https://github.com/o/r/': The requested URL returned error: 407",
        ] {
            assert!(!is_transient(&lines(text)), "{text}");
        }
    }

    #[test]
    fn a_compile_error_quoting_a_network_message_is_not_transient() {
        let text = r#"error[E0308]: mismatched types
  --> src/ext/gh_net.rs:19:13
   |
19 |             r"(?i)connection refused|could not resolve host|timeout was reached",
   |             ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^ expected `u32`
   |
   = note: Couldn't connect to server
    |
120 |     let e = "fatal: unable to access: Connection refused";
    |             ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^ unused
error: could not compile `kanbot` (lib) due to 1 previous error"#;
        assert!(!is_transient(&lines(text)));
        // Nor a failed test whose output says so.
        let text = "thread 'x' panicked at src/a.rs:3:5:\nconnection refused\ntest x ... FAILED";
        assert!(!is_transient(&lines(text)));
    }

    #[test]
    fn the_failure_lines_of_git_and_cargo_are_read_in_their_context() {
        let git = "Updating 7bfd62a..e9c1b91\nfatal: unable to access \
'https://github.com/o/r/': Failed to connect to github.com port 443: Connection refused";
        assert!(is_transient(&lines(git)));
        let ssh = "ssh: connect to host github.com port 22: Connection refused\n\
fatal: Could not read from remote repository.";
        assert!(is_transient(&lines(ssh)));
        // OpenSSH does not prefix these with `ssh:`.
        for ssh in [
            "kex_exchange_identification: read: Connection reset by peer\n\
Connection reset by 140.82.121.4 port 22\n\
fatal: Could not read from remote repository.",
            "kex_exchange_identification: Connection closed by remote host\n\
Connection closed by 140.82.121.4 port 22\n\
fatal: Could not read from remote repository.",
            "ssh_exchange_identification: read: Connection reset by peer\n\
fatal: Could not read from remote repository.",
            "Connection timed out by 140.82.121.4 port 22\n\
fatal: Could not read from remote repository.",
        ] {
            assert!(is_transient(&lines(ssh)), "{ssh}");
        }
        let cargo = "    Updating crates.io index
error: failed to get `regex` as a dependency of package `kanbot v0.1.0`

Caused by:
  failed to load source for dependency `regex`

Caused by:
  Unable to update registry `crates-io`

Caused by:
  download of config.json failed

Caused by:
  failed to download from `https://index.crates.io/config.json`

Caused by:
  [7] Couldn't connect to server (Failed to connect to index.crates.io port 443)";
        assert!(is_transient(&lines(cargo)));
        let curl = "curl: (6) Could not resolve host: raw.githubusercontent.com";
        assert!(is_transient(&lines(curl)));
        // A network message that is not on a failure line is not read.
        assert!(!is_transient(&lines("  Connection refused")));
        assert!(!is_transient(&lines("note: could not resolve host x")));
    }

    #[test]
    fn only_the_last_run_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("u.log");
        assert!(last_run(&log).is_empty());
        let mut text = String::from("update: started a (checkout, k)\nCould not resolve host: x\n");
        text.push_str("update: started b (checkout, k) by itself\n");
        for i in 0..30 {
            text.push_str(&format!("line {i}\n"));
        }
        std::fs::write(&log, &text).unwrap();
        let run = last_run(&log);
        assert_eq!(run.len(), LAST_LINES);
        assert_eq!(run[0], "line 10");
        assert_eq!(run[LAST_LINES - 1], "line 29");
        assert!(!is_transient(&run));
        // A log without a header is read from its start.
        std::fs::write(&log, "a\nb\n").unwrap();
        assert_eq!(last_run(&log), ["a", "b"]);
    }
}
