//! The last message on a terminal agent's visible screen: what `se agent read` answers for
//! an agent without a recorded transcript (a Gemini worker). The screen is the whole
//! viewport: old output at the top, the CLI's input box and status footer at the bottom. The
//! consumers of a last message (`stop_error`, `extract_question`, `question_key`) read its
//! first line and hash all of it, so the screen is cut down to the newest message first.
//! Pure.

use crate::domain::question::MARKER;
use crate::domain::stopped::stop_error;

/// How many of the screen's last non-blank lines may hold the CLI's input box and footer.
const CHROME_WINDOW: usize = 10;

/// The glyphs a CLI puts before a message or a status line (Gemini `✦`, Claude Code `⏺`,
/// an error `✕`): removed with the space after them.
const BULLETS: [char; 9] = ['✦', '⏺', '●', '•', '✕', '✗', '✖', '⚠', '◆'];

/// The newest message on `screen`: the CLI chrome at the bottom cut off, then the lines from
/// the last one that starts a message (a bulleted line, a [`MARKER`] line or a stop-error
/// line), else the last paragraph. A prompt echo (see [`echoes_prompt`] and [`echo_end`])
/// ends any message above it, and nothing in it starts one: only lines after it can be the
/// newest message. Lines are trimmed and lose their
/// bullet. `None` when nothing is left.
pub fn screen_message(screen: &str) -> Option<String> {
    let raw: Vec<&str> = screen.lines().collect();
    let lines: Vec<&str> = raw.iter().map(|l| l.trim()).collect();
    let end = without_chrome(&lines);
    let (raw, lines) = (&raw[..end], &lines[..end]);
    let start = lines
        .iter()
        .rposition(|l| starts_message(l))
        .or_else(|| lines.iter().rposition(|l| l.is_empty()).map(|i| i + 1))
        .unwrap_or(0);
    let margin = raw
        .iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| indent(l))
        .min()
        .unwrap_or(0);
    let start = match (0..lines.len()).rposition(|i| echoes_prompt(raw, lines, margin, i)) {
        Some(echo) => start.max(echo_end(raw, margin, echo)),
        None => start,
    };
    let text = lines[start..]
        .iter()
        .map(|l| unbullet(l))
        .collect::<Vec<_>>()
        .join("\n");
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// How many lines of `lines` come before the chrome: the input box (or the prompt between
/// two rules) and everything under it, when its top is among the last [`CHROME_WINDOW`]
/// non-blank lines, then any chrome line left at the end.
fn without_chrome(lines: &[&str]) -> usize {
    let window_top = lines
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, l)| !l.is_empty())
        .nth(CHROME_WINDOW - 1)
        .map_or(0, |(i, _)| i);
    let mut end = lines[window_top..]
        .iter()
        .rposition(|l| opens_chrome(l))
        .map_or(lines.len(), |i| window_top + i);
    while end > 0 && is_chrome(lines, end - 1) {
        end -= 1;
    }
    end
}

/// A box-drawing character (`─`, `│`, `╭` ...).
fn boxy(c: char) -> bool {
    ('\u{2500}'..='\u{257f}').contains(&c)
}

/// A line made only of box-drawing characters: a rule or a box edge.
fn rule(l: &str) -> bool {
    !l.is_empty() && l.chars().all(|c| boxy(c) || c.is_whitespace())
}

/// The top of the input area: a box's top edge, a rule, or Codex's `▌`/`›` prompt.
fn opens_chrome(l: &str) -> bool {
    l.starts_with(['╭', '┌', '▌', '›']) || rule(l)
}

/// Whether line `i` of `lines` is part of the input area: blank, a rule, a box line, a
/// prompt, or a `>` input line (empty, or right under a rule as Claude Code draws it). A
/// `>` line with text anywhere else is content (a quote in a message, a prompt echo).
fn is_chrome(lines: &[&str], i: usize) -> bool {
    let l = lines[i];
    l.is_empty()
        || rule(l)
        || l.starts_with(|c: char| boxy(c) || matches!(c, '▌' | '›'))
        || l.strip_prefix('>')
            .is_some_and(|rest| rest.trim().is_empty() || i > 0 && rule(lines[i - 1]))
}

/// Whether line `i` is a prompt the agent was sent, echoed on screen (Gemini shows the
/// resume prompt this way): `>` and text, at the screen's left `margin` where the bullets
/// sit, and first on the screen or after a blank line. A markdown quote inside a message is
/// none of these: the CLI indents a message's lines under its bullet, and a quote line can
/// follow a text line. `raw` holds the lines untrimmed, `lines` trimmed.
fn echoes_prompt(raw: &[&str], lines: &[&str], margin: usize, i: usize) -> bool {
    lines[i]
        .strip_prefix('>')
        .is_some_and(|rest| !rest.trim().is_empty())
        && indent(raw[i]) == margin
        && (i == 0 || lines[i - 1].is_empty())
}

/// The line after the prompt echo that starts at line `echo`: the echo goes on over the
/// lines Gemini draws under its text (the prompt wrapped, or its next paragraphs), which are
/// indented past the `margin`, and the blank lines between them. A line back at the margin
/// (a bullet, a box, a stop) is what the agent did next.
fn echo_end(raw: &[&str], margin: usize, echo: usize) -> usize {
    raw[echo + 1..]
        .iter()
        .take_while(|l| l.trim().is_empty() || indent(l) > margin)
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty())
        .last()
        .map_or(echo + 1, |(i, _)| echo + 2 + i)
}

/// How many whitespace characters `l` starts with.
fn indent(l: &str) -> usize {
    l.chars().take_while(|c| c.is_whitespace()).count()
}

/// Whether a line starts a message: a bulleted line, a question, or a stop error.
fn starts_message(l: &str) -> bool {
    l.starts_with(BULLETS) || {
        let l = unbullet(l);
        l.starts_with(MARKER) || stop_error(l).is_some()
    }
}

/// `l` without its leading bullet.
fn unbullet(l: &str) -> &str {
    l.strip_prefix(BULLETS).map_or(l, str::trim_start)
}

#[cfg(test)]
#[path = "se_screen_tests.rs"]
mod tests;
