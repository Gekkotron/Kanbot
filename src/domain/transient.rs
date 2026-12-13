//! One classifier for failure text (docs/BEHAVIOR.md): a network blip, an API outage, a
//! usage limit, or something that will not change by waiting. Pure: callers decide what to
//! do with the class. Every wording the older per-module lists knew keeps its class here.

use std::sync::OnceLock;

use regex::Regex;

/// What kind of failure a text describes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    Network,
    ApiOutage,
    UsageLimit { resets_at: Option<i64> },
    Permanent,
}

impl Class {
    /// Whether waiting and trying again can help: everything but `Permanent`.
    pub fn is_recoverable(self) -> bool {
        self != Class::Permanent
    }

    pub fn name(self) -> &'static str {
        match self {
            Class::Network => "network error",
            Class::ApiOutage => "API outage",
            Class::UsageLimit { .. } => "usage limit",
            Class::Permanent => "permanent",
        }
    }

    /// The stored form of the class.
    pub fn key(self) -> &'static str {
        match self {
            Class::Network => "network",
            Class::ApiOutage => "api_outage",
            Class::UsageLimit { .. } => "usage_limit",
            Class::Permanent => "permanent",
        }
    }

    /// The class of a stored key; an unknown key is `Permanent`.
    pub fn from_key(key: &str) -> Class {
        match key {
            "network" => Class::Network,
            "api_outage" => Class::ApiOutage,
            "usage_limit" => Class::UsageLimit { resets_at: None },
            _ => Class::Permanent,
        }
    }
}

/// A class and the finer kind within it (`timeout`, `overloaded`, `auth`...).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Failure {
    pub class: Class,
    pub kind: &'static str,
}

const UNKNOWN: Failure = Failure {
    class: Class::Permanent,
    kind: "unknown",
};

fn re(pattern: &str) -> Regex {
    Regex::new(&format!("(?i){pattern}")).expect("static regex")
}

/// Texts that will not change by waiting, with their kind. Checked first.
fn permanent() -> &'static [(&'static str, Regex)] {
    static T: OnceLock<Vec<(&'static str, Regex)>> = OnceLock::new();
    T.get_or_init(|| {
        vec![
            (
                "auth",
                re("bad credentials|authentication_error|permission_error|permission denied"),
            ),
            ("missing_ref", re("couldn't find remote ref|is missing on the remote")),
            (
                "repo_denied",
                re("could not resolve to a repository|http 404\\b|repository not found"),
            ),
            (
                "bad_request",
                re(&format!("{STATUS}400\\b|invalid_request_error|prompt is too long")),
            ),
            (
                "content_filter",
                re("content filtering policy|violate our usage policy"),
            ),
            (
                "merge_conflict",
                re("merge conflict|conflict \\(content\\)|not mergeable"),
            ),
            (
                "test_failure",
                re("\\btest result: failed|\\btests? failed|could not compile|error\\[e\\d{4}\\]|compilation failed"),
            ),
        ]
    })
}

/// How a status code is introduced in machine-produced text.
const STATUS: &str = "(?:http|status code|status|api error|error):?\\s*\\(?";

/// An HTTP 401 or 403: permanent, unless the text is about a rate limit (GitHub answers
/// a rate limit with a 403).
fn auth_status() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| re(&format!("{STATUS}40[13]\\b|returned error: 40[13]")))
}

fn rate_limit_word() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| re("rate limit"))
}

/// Recoverable texts, in the order they are tried.
fn recoverable() -> &'static [(Class, &'static str, Regex)] {
    static T: OnceLock<Vec<(Class, &'static str, Regex)>> = OnceLock::new();
    T.get_or_init(|| {
        let limit = Class::UsageLimit { resets_at: None };
        vec![
            (
                limit,
                "rate_limit",
                re(&format!("{STATUS}429\\b|\\b429 too many requests|(?m:^\\s*429\\s*$)|too many requests|rate[ _]limit(ed)?[ _](error|exceeded)|rate limit exceeded")),
            ),
            (
                limit,
                "usage_limit",
                re("usage limit reached|hit your [a-z0-9 -]*limit|limit will reset|resource_exhausted|quota exceeded|exhausted your [a-z ]*quota|quota_exhausted"),
            ),
            (Class::ApiOutage, "overloaded", re(&format!("overloaded|model_capacity_exhausted|{STATUS}529\\b|\\b529 overloaded"))),
            (
                Class::ApiOutage,
                "server",
                re("http 5\\d\\d\\b|\\b5\\d\\d (bad gateway|service unavailable|gateway timeout|internal server error)|bad gateway|service unavailable|gateway timeout|internal server error"),
            ),
            // GitHub's GraphQL 5xx wording: `GraphQL: Something went wrong while executing your query on <ts>`.
            (
                Class::ApiOutage,
                "graphql",
                re("something went wrong while executing your query"),
            ),
            (Class::ApiOutage, "se", re("could not verify app instance")),
            (Class::Network, "sleep", re("went to sleep")),
            (
                Class::Network,
                "timeout",
                re("timed out|tls handshake timeout|i/o timeout"),
            ),
            // Not git's bare `fatal: unable to access` prefix: it also fronts a certificate
            // problem or an HTTP 404/407, which waiting will not fix. The cause after it decides.
            (
                Class::Network,
                "connection",
                re("connection (error|reset|refused|lost|closed)|econnreset|socket hang up|fetch failed|network error|network is unreachable|unexpected eof|broken pipe|error connecting to \\S|check your internet connection|failed to connect to \\S"),
            ),
            (Class::Network, "dns", re("could not resolve host|no such host")),
            (Class::Network, "socket", re("could not configure socket")),
        ]
    })
}

/// A bare `timeout` counts only on a line that starts with `API Error`.
fn api_error_timeout() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| re("(?m)^[ \\t]*api error[^\\n]*timeout"))
}

/// `API Error: 5xx` or `API Error (5xx`: an HTTP 5xx status right after the prefix.
fn server_status(text: &str) -> bool {
    text.lines().any(|line| {
        let low = line.trim().to_lowercase();
        let rest = low
            .strip_prefix("api error")
            .unwrap_or("")
            .trim_start_matches([':', ' ', '(']);
        let d: Vec<char> = rest.chars().take(4).collect();
        d.len() >= 3
            && d[0] == '5'
            && d[1].is_ascii_digit()
            && d[2].is_ascii_digit()
            && d.get(3).is_none_or(|c| !c.is_ascii_digit())
    })
}

/// Classify machine-produced failure text (an error from `gh`, `se`, a CLI or a worker's
/// last API error). Permanent texts win over recoverable ones.
pub fn classify(text: &str) -> Failure {
    let perm = |kind| Failure {
        class: Class::Permanent,
        kind,
    };
    for (kind, regex) in permanent() {
        if regex.is_match(text) {
            return perm(kind);
        }
    }
    if auth_status().is_match(text) && !rate_limit_word().is_match(text) {
        return perm("auth");
    }
    for (class, kind, regex) in recoverable() {
        if regex.is_match(text) {
            let class = match class {
                Class::UsageLimit { .. } => Class::UsageLimit {
                    resets_at: parse_reset(text),
                },
                other => *other,
            };
            return Failure { class, kind };
        }
        if *kind == "server" && server_status(text) {
            return Failure {
                class: *class,
                kind,
            };
        }
    }
    if api_error_timeout().is_match(text) {
        return Failure {
            class: Class::Network,
            kind: "timeout",
        };
    }
    UNKNOWN
}

/// Where an error line may start: the line start behind a markdown prefix (`- `, `> `, a
/// backtick) and a timestamp (`2026-12-11T10:00:00Z `), or right after a `: ` / `; `.
const ANCHOR: &str = "^\\s*(?:[-*>`]+\\s*)*(?:\\d{4}-\\d\\d-\\d\\d[T ]\\S*\\s+)?|[:;]\\s";

/// A tool's numeric error code between the anchor and a DNS failure: curl's `(6) `, cargo's
/// `[6] `. Only there: before the other markers it would make a numbered list in prose
/// (`two issues: (1) HTTP 503 from staging`) read as a machine line.
const CODE: &str = "(?:[(\\[]\\d+[)\\]]\\s*)?";

/// A DNS failure, after an optional tool error code. Besides an anchor, it also counts right
/// after an opening `(`, where a tool quotes curl (`[6] Couldn't resolve host name (Could not
/// resolve host: index.crates.io)`).
const DNS: &str = "could not resolve host";

fn markers() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        re(&format!("(?:{ANCHOR})\\s*(?:api error\\b|error connecting to|fatal: unable to access|{CODE}{DNS}|http 5\\d\\d\\b|{STATUS}429\\b|429 too many requests)|\\({DNS}|(?m:^\\s*429\\s*$)|could not configure socket|usage limit reached"))
    })
}

/// Like [`classify`] for a worker's prose: only the lines in a machine format count, so a
/// worker writing "tests failed after a timeout" is not taken for a failure. A marker that
/// opens an error line (`API Error`, an HTTP status, `error connecting to`, `fatal: unable
/// to access`) counts only at the start of the line or right after a `: ` / `; ` separator
/// (`error: RPC failed; HTTP 503`, `Error: API Error: 529`), so the same words inside a
/// sentence do not. Prose that opens a clause after a `: ` / `; ` with a marker
/// (`Root cause: HTTP 503 from ...`) has the same shape and counts: a known limit. A tool's
/// error code may sit before a DNS failure (`curl: (6) Could not resolve host: x`), and a
/// DNS failure also counts right after a `(`.
pub fn classify_strict(text: &str) -> Failure {
    let kept: Vec<&str> = text.lines().filter(|l| markers().is_match(l)).collect();
    if kept.is_empty() {
        return UNKNOWN;
    }
    classify(&kept.join("\n"))
}

/// The first line that classifies as something, else the first non-empty one; trimmed and
/// cut to 200 characters.
pub fn error_line(text: &str) -> String {
    let lines = || text.lines().map(str::trim).filter(|l| !l.is_empty());
    let line = lines()
        .find(|l| classify(l) != UNKNOWN)
        .or_else(|| lines().next())
        .unwrap_or("");
    line.chars().take(200).collect()
}

/// When a usage limit lifts, in unix seconds: `usage limit reached|<ts>`, or an RFC 3339
/// time after `reset(s) [at]`. Anything else (`resets 3pm`) is `None`.
pub fn parse_reset(text: &str) -> Option<i64> {
    static PIPE: OnceLock<Regex> = OnceLock::new();
    static RFC: OnceLock<Regex> = OnceLock::new();
    let pipe = PIPE.get_or_init(|| re("usage limit reached\\|(\\d{10})\\b"));
    if let Some(c) = pipe.captures(text) {
        return c[1].parse().ok();
    }
    let rfc = RFC.get_or_init(|| re("resets?(?: at)?\\s+(\\d{4}-\\d\\d-\\d\\dT\\S+)"));
    let c = rfc.captures(text)?;
    chrono::DateTime::parse_from_rfc3339(c[1].trim_end_matches(['.', ',', ')']))
        .ok()
        .map(|t| t.timestamp())
}

#[cfg(test)]
#[path = "transient_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "transient_strict_tests.rs"]
mod strict_tests;
