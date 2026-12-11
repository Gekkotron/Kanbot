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
            r"(?i)spurious network error|timeout was reached|couldn't resolve host|couldn't connect to server|failed to connect to \S|ssl connect error|temporary failure in name resolution|nodename nor servname",
        )
        .expect("static regex")
    })
}

/// `true` when one of `lines` (a failed update's output) says the network failed.
pub fn is_transient(lines: &[String]) -> bool {
    lines
        .iter()
        .any(|l| is_network_error(l) || git_cargo_network().is_match(l))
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
        ] {
            assert!(!is_transient(&lines(text)), "{text}");
        }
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
