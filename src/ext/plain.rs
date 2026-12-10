//! Command output made fit for a card comment: a pre-push hook or a CI log prints colour
//! codes, progress lines and box art that turn a comment into noise and push the failing
//! test out of the quoted tail. Every place that quotes command output goes through
//! [`plain`], [`tail`] or [`head`], and the commands whose output is quoted run with
//! [`NO_COLOR_ENV`].

use std::sync::OnceLock;

use regex::Regex;

/// Set on commands whose output is quoted, so tools that honour it print no colour.
pub const NO_COLOR_ENV: [(&str, &str); 2] = [("NO_COLOR", "1"), ("FORCE_COLOR", "0")];

/// A box-drawing rule longer than this is shortened to it.
const MAX_RULE: usize = 3;

/// Terminal escape sequences: CSI (colours, cursor moves), OSC (titles, hyperlinks) ended
/// by BEL or ST or left open, charset selections such as `ESC ( B`, other two-char escapes,
/// and a lone ESC.
fn escapes() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"\x1b(?:\[[0-?]*[ -/]*[@-~]|\][^\x07\x1b]*(?:\x07|\x1b\\)?|[ -/]+[0-~]|[@-Z\\-_])?",
        )
        .expect("static regex")
    })
}

/// Box drawing, block elements and the horizontal line extension vitest draws rules with.
fn is_rule(c: char) -> bool {
    matches!(c, '\u{2500}'..='\u{259f}' | '\u{23af}')
}

/// One line as a terminal would show it: what follows the last carriage return, without
/// control chars (tabs kept), long rules shortened, trailing blanks dropped.
fn clean_line(line: &str) -> String {
    let line = line.strip_suffix('\r').unwrap_or(line);
    let shown = line.rsplit('\r').next().unwrap_or(line);
    let mut out = String::with_capacity(shown.len());
    let mut run: Option<(char, usize)> = None;
    for c in shown.chars().filter(|c| *c == '\t' || !c.is_control()) {
        let n = match run {
            Some((r, n)) if r == c => n + 1,
            _ => 1,
        };
        run = is_rule(c).then_some((c, n));
        if run.is_none() || n <= MAX_RULE {
            out.push(c);
        }
    }
    out.truncate(out.trim_end().len());
    out
}

/// `s` without terminal escapes and control chars, one blank line at most in a row, trimmed.
pub fn plain(s: &str) -> String {
    let stripped = escapes().replace_all(s, "");
    let mut lines: Vec<String> = Vec::new();
    for line in stripped.split('\n').map(clean_line) {
        let blank_run = line.is_empty() && lines.last().is_some_and(String::is_empty);
        if !blank_run {
            lines.push(line);
        }
    }
    lines.join("\n").trim().to_string()
}

/// The end of [`plain`] `s`, at most `limit` chars, marked with an ellipsis when cut: a
/// hook or a test run prints its failure last.
pub fn tail(s: &str, limit: usize) -> String {
    let s = plain(s);
    let count = s.chars().count();
    if count <= limit {
        return s;
    }
    let kept: String = s.chars().skip(count - limit).collect();
    format!("…{kept}")
}

/// The start of [`plain`] `s`, at most `limit` chars.
pub fn head(s: &str, limit: usize) -> String {
    plain(s).chars().take(limit).collect()
}

#[cfg(test)]
#[path = "plain_tests.rs"]
mod tests;
