//! Reading what `curl` left behind for a chat API call: the status, the headers and the
//! error classes of docs/superpowers/specs/2026-12-10-review-providers-design.md.

use serde_json::Value;

use super::agent::head;

/// The longest `retry-after` the runner waits for; a longer one is a usage limit.
pub const MAX_WAIT_SECS: f64 = 120.0;

/// The status code `curl -w %{http_code}` printed.
pub fn status(stdout: &str) -> Option<u16> {
    stdout.trim().parse().ok()
}

/// The last header block: curl `-D` writes one per redirect or `100 Continue`.
fn last_block(headers: &str) -> &str {
    headers
        .trim()
        .rsplit("\r\n\r\n")
        .next()
        .and_then(|b| b.rsplit("\n\n").next())
        .unwrap_or("")
}

/// The value of a header of the last block, name matched case-insensitively.
pub fn header<'h>(headers: &'h str, name: &str) -> Option<&'h str> {
    last_block(headers).lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.trim().eq_ignore_ascii_case(name).then(|| v.trim())
    })
}

/// `retry-after` in seconds.
pub fn retry_after(headers: &str) -> Option<f64> {
    header(headers, "retry-after")?
        .parse::<f64>()
        .ok()
        .filter(|s| s.is_finite() && *s >= 0.0)
}

/// The first `x-ratelimit-reset-*` header, as `name: value`.
pub fn reset_hint(headers: &str) -> Option<String> {
    last_block(headers).lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.trim()
            .to_ascii_lowercase()
            .starts_with("x-ratelimit-reset")
            .then(|| format!("{}: {}", k.trim(), v.trim()))
    })
}

/// The request does not fit the model: 413, or a client error whose body says so.
pub fn too_large(status: u16, body: &str) -> bool {
    if status == 413 {
        return true;
    }
    let b = body.to_ascii_lowercase();
    (400..500).contains(&status)
        && [
            "request too large",
            "context_length_exceeded",
            "maximum context length",
        ]
        .iter()
        .any(|p| b.contains(p))
}

/// Groq's 400 `json_validate_failed`: in `json_object` mode the model wrote no valid JSON,
/// which another call usually fixes. `Some(failed_generation)`, empty when the model wrote
/// nothing, when the answer is one.
pub fn json_validate_failed(status: u16, body: &str) -> Option<String> {
    if status != 400 {
        return None;
    }
    let v = serde_json::from_str::<Value>(body).ok()?;
    let e = v.get("error")?;
    (e.get("code").and_then(Value::as_str) == Some("json_validate_failed")).then(|| {
        e.get("failed_generation")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    })
}

/// The provider's own message (`error.message`), else the start of the body.
pub fn message(body: &str) -> String {
    let msg = serde_json::from_str::<Value>(body).ok().and_then(|v| {
        let e = v.get("error")?;
        e.get("message")
            .and_then(Value::as_str)
            .or_else(|| e.as_str())
            .map(String::from)
    });
    head(msg.as_deref().unwrap_or(body).trim(), 200)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_and_headers_are_read_loosely() {
        assert_eq!(status("429"), Some(429));
        assert_eq!(status(""), None);
        let h = "HTTP/1.1 100 Continue\r\n\r\nHTTP/2 429\r\nRetry-After: 7\r\nX-RateLimit-Reset-Tokens: 6m\r\n\r\n";
        assert_eq!(retry_after(h), Some(7.0));
        assert_eq!(header(h, "retry-after"), Some("7"));
        assert_eq!(
            reset_hint(h).as_deref(),
            Some("X-RateLimit-Reset-Tokens: 6m")
        );
        assert_eq!(retry_after("HTTP/2 429\n"), None);
        assert_eq!(retry_after("retry-after: soon\n"), None);
    }

    #[test]
    fn too_large_needs_a_client_error() {
        assert!(too_large(413, ""));
        assert!(too_large(
            400,
            "{\"error\":{\"code\":\"context_length_exceeded\"}}"
        ));
        assert!(too_large(429, "Request Too Large for model"));
        assert!(!too_large(500, "request too large"));
        assert!(!too_large(400, "bad json"));
    }

    #[test]
    fn json_validate_failed_reads_groq_s_code_on_a_400_only() {
        let body = r#"{"error":{"code":"json_validate_failed","failed_generation":"{\"a\":1}"}}"#;
        assert_eq!(
            json_validate_failed(400, body).as_deref(),
            Some("{\"a\":1}")
        );
        let empty = r#"{"error":{"code":"json_validate_failed"}}"#;
        assert_eq!(json_validate_failed(400, empty).as_deref(), Some(""));
        assert_eq!(json_validate_failed(500, body), None);
        assert_eq!(
            json_validate_failed(400, r#"{"error":{"code":"other"}}"#),
            None
        );
        assert_eq!(json_validate_failed(400, "not json"), None);
    }

    #[test]
    fn message_prefers_the_error_message() {
        assert_eq!(message("{\"error\":{\"message\":\"nope\"}}"), "nope");
        assert_eq!(message("plain text"), "plain text");
    }
}
