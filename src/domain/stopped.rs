//! A worker whose turn ended on an API error (docs/BEHAVIOR.md, A.1.4): its tab is idle,
//! but it stopped instead of finishing, and nothing restarts it. Pure: the sync decides
//! with these functions whether to resume it.

/// What the sync sends to a worker stopped by a transient error.
pub const RESUME_PROMPT: &str = "Your last turn ended on a transient API error. Continue from \
where you stopped: check git status first, then carry on with the task.";

/// The error line of a worker whose turn ended on an API error: its first non-empty line,
/// when it starts with `API Error`.
pub fn api_error(text: &str) -> Option<&str> {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
    line.starts_with("API Error").then_some(line)
}

/// The kind of a transient API error, the ones worth a resume: `sleep` (the computer went
/// to sleep mid-response), `overloaded`, `connection`, `timeout` or `server` (a 5xx).
/// `None` for anything else (a content filter, a bad request, a usage limit...): those
/// stay stopped until a person looks. The kind, not the whole line, keys the resume, since
/// a request id in the message would make every error look new.
pub fn transient_kind(error: &str) -> Option<&'static str> {
    let low = error.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| low.contains(w));
    if has(&["went to sleep"]) {
        Some("sleep")
    } else if has(&["overloaded", "api error: 529"]) {
        Some("overloaded")
    } else if has(&["timed out", "timeout"]) {
        Some("timeout")
    } else if has(&[
        "connection error",
        "connection reset",
        "connection refused",
        "connection lost",
        "connection closed",
        "econnreset",
        "socket hang up",
        "fetch failed",
        "network error",
    ]) {
        Some("connection")
    } else if server_status(&low)
        || has(&[
            "internal server error",
            "bad gateway",
            "service unavailable",
            "gateway timeout",
        ])
    {
        Some("server")
    } else {
        None
    }
}

/// `api error: 5xx` or `api error (5xx`: the HTTP status right after the prefix.
fn server_status(low: &str) -> bool {
    let rest = low
        .strip_prefix("api error")
        .unwrap_or("")
        .trim_start_matches([':', ' ', '(']);
    let digits: Vec<char> = rest.chars().take(4).collect();
    digits.len() >= 3
        && digits[0] == '5'
        && digits[1].is_ascii_digit()
        && digits[2].is_ascii_digit()
        && digits.get(3).is_none_or(|c| !c.is_ascii_digit())
}

/// The card comment after a resume.
pub fn resumed_comment(error: &str) -> String {
    format!("↻ resumed after: {error}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_error_is_the_first_line_only() {
        assert_eq!(
            api_error("\n API Error: Connection error.\nmore"),
            Some("API Error: Connection error.")
        );
        assert_eq!(api_error("see the API Error below"), None);
        assert_eq!(api_error(""), None);
    }

    #[test]
    fn transient_errors_have_a_kind() {
        let cases = [
            (
                "API Error: Your computer went to sleep mid-response",
                "sleep",
            ),
            (
                r#"API Error: 529 {"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#,
                "overloaded",
            ),
            ("API Error: Connection error.", "connection"),
            (
                "API Error: Connection lost mid-response. The response above may be incomplete.",
                "connection",
            ),
            ("API Error: connection closed by peer", "connection"),
            ("API Error: Request timed out.", "timeout"),
            (
                r#"API Error: 500 {"type":"error","error":{"type":"api_error","message":"Internal server error"}}"#,
                "server",
            ),
            ("API Error: 503 upstream", "server"),
            ("API Error (502 Bad Gateway)", "server"),
        ];
        for (line, kind) in cases {
            assert_eq!(transient_kind(line), Some(kind), "{line}");
        }
    }

    #[test]
    fn other_errors_are_not_transient() {
        for line in [
            "API Error: Output blocked by content filtering policy",
            "API Error: Claude Code is unable to respond to this request, which appears to violate our Usage Policy",
            r#"API Error: 400 {"error":{"message":"prompt is too long: 5000 tokens"}}"#,
            "API Error: 401 authentication_error",
            "API Error: 5000 is not a status",
        ] {
            assert_eq!(transient_kind(line), None, "{line}");
        }
    }

    #[test]
    fn the_resume_comment_names_the_error() {
        assert_eq!(
            resumed_comment("API Error: Connection error."),
            "↻ resumed after: API Error: Connection error."
        );
    }
}
