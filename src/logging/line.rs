//! The format of a log line: `<ISO-8601 UTC time> <tag> <message>`, where the tag is the
//! level in `kanbot.log` and the card id in `review.log`. A message of several lines gets
//! the prefix on each of them, so every line can be grepped by time and card. Tokens are
//! masked before anything is written.

use std::sync::LazyLock;

use chrono::{DateTime, Utc};
use regex::Regex;
use tracing::Level;

const MASK: &str = "***";

/// `2026-12-09T08:05:03Z`.
pub fn stamp(t: DateTime<Utc>) -> String {
    t.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// A `kanbot.log` entry: `<time> <LEVEL> <message>`, one line per line of the message.
pub fn service_line(t: DateTime<Utc>, level: Level, msg: &str) -> String {
    prefixed(&format!("{} {level}", stamp(t)), msg)
}

/// A `review.log` entry: `<time> <card> <message>`, one line per line of the message.
pub fn review_line(t: DateTime<Utc>, card: &str, msg: &str) -> String {
    prefixed(&format!("{} {card}", stamp(t)), msg)
}

fn prefixed(prefix: &str, msg: &str) -> String {
    let msg = redact(msg);
    let mut out = String::with_capacity(msg.len() + prefix.len() + 2);
    for line in msg.trim_end_matches(['\n', '\r']).split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        out.push_str(prefix);
        if !line.is_empty() {
            out.push(' ');
            out.push_str(line);
        }
        out.push('\n');
    }
    out
}

static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\b(?:gh[pousr]_[A-Za-z0-9]{16,}|github_pat_[A-Za-z0-9_]{16,}|sk-ant-[A-Za-z0-9_\-]+)",
    )
    .expect("token pattern")
});
static URL_CREDENTIALS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"://[^/\s:@]+:[^/\s@]+@").expect("url credentials pattern"));
static PARAM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"\b((?:token|kb_phone)=)[^\s&;"'#]+"#).expect("token parameter pattern")
});
static BEARER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(bearer\s+)[A-Za-z0-9._~+/=\-]+").expect("bearer pattern"));

/// The text with GitHub and Anthropic tokens, bearer tokens, the credentials of a URL and
/// `token=` / `kb_phone=` values (the phone-access pairing code) replaced by `***`.
pub fn redact(text: &str) -> String {
    let text = TOKEN.replace_all(text, MASK);
    let text = URL_CREDENTIALS.replace_all(&text, format!("://{MASK}@"));
    let text = PARAM.replace_all(&text, format!("${{1}}{MASK}"));
    BEARER
        .replace_all(&text, format!("${{1}}{MASK}"))
        .into_owned()
}
