//! Network-class failures of `gh` (docs/BEHAVIOR.md, A.4): a short GitHub or network blip
//! (TLS or connect timeout, a reset connection, an HTTP 5xx, gh's own offline message) that
//! is worth trying again, as opposed to an answer that will not change.

use std::sync::OnceLock;
use std::time::Duration;

use regex::Regex;

/// The pauses between the tries of a review `gh` call that failed with a network error:
/// two retries.
pub const NET_RETRY_PAUSES: [Duration; 2] = [Duration::from_secs(2), Duration::from_secs(5)];

fn network() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)tls handshake timeout|i/o timeout|operation timed out|connection timed out|connection reset|connection refused|could not resolve host|no such host|network is unreachable|unexpected eof|http 5\d\d|\b5\d\d (bad gateway|service unavailable|gateway timeout|internal server error)|bad gateway|service unavailable|gateway timeout|error connecting to \S|check your internet connection",
        )
        .expect("static regex")
    })
}

/// `true` when `text` (a `gh` error) says the network or GitHub failed for a moment.
pub fn is_network_error(text: &str) -> bool {
    network().is_match(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_blips_are_recognised() {
        for text in [
            r#"Post "https://api.github.com/graphql": net/http: TLS handshake timeout"#,
            "dial tcp 140.82.121.6:443: connect: operation timed out",
            "read tcp 10.0.0.2:5000->140.82.121.6:443: read: connection reset by peer",
            "dial tcp: lookup api.github.com: no such host",
            "dial tcp 140.82.121.6:443: i/o timeout",
            "HTTP 502: Bad Gateway (https://api.github.com/graphql)",
            "non-200 OK status code: 503 Service Unavailable body: \"\"",
            "HTTP 504: Gateway Timeout",
            "fatal: unable to access 'https://github.com/o/r/': Could not resolve host: github.com",
            "Post \"https://api.github.com/graphql\": unexpected EOF",
            "error connecting to api.github.com",
            "check your internet connection or https://githubstatus.com",
        ] {
            assert!(is_network_error(text), "{text}");
        }
    }

    #[test]
    fn real_answers_are_not_network_errors() {
        for text in [
            "",
            "GraphQL: Could not resolve to a PullRequest with the number of 7. (repository.pullRequest)",
            "HTTP 404: Not Found (https://api.github.com/repos/o/r/actions/jobs/1)",
            "HTTP 401: Bad credentials",
            "Pull request is not mergeable",
            "no checks reported on the 'feat/x' branch",
        ] {
            assert!(!is_network_error(text), "{text}");
        }
    }
}
