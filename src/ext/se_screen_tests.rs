use super::*;
use crate::domain::question::{extract_question, question_key};

/// A Gemini CLI screen: old output at the top, `body` as the newest message, then the input
/// box and a status footer that shows `footer`.
fn gemini(body: &str, footer: &str) -> String {
    format!(
        "API Error: an old one, long scrolled up\n\
         ✦ Earlier answer.\n\
         \n\
         ╭──────────────────────────╮\n\
         │ ✔  Shell cargo test       │\n\
         ╰──────────────────────────╯\n\
         {body}\n\
         \n\
         ╭──────────────────────────────────────────╮\n\
         │ >   Type your message or @path/to/file   │\n\
         ╰──────────────────────────────────────────╯\n\
         /wt (feat/x*)      no sandbox      gemini-2.5-pro ({footer})\n"
    )
}

#[test]
fn the_newest_message_is_the_last_bulleted_block_above_the_input_box() {
    let screen = gemini(
        "✦ QUESTION FOR HUMAN: which db?\n  Postgres or SQLite?",
        "99%",
    );
    let text = screen_message(&screen).unwrap();
    assert_eq!(text, "QUESTION FOR HUMAN: which db?\nPostgres or SQLite?");
    assert_eq!(
        extract_question(&text).as_deref(),
        Some("which db?\nPostgres or SQLite?")
    );
}

#[test]
fn a_footer_repaint_keeps_the_question_key() {
    let body = "✦ QUESTION FOR HUMAN: which db?";
    let a = screen_message(&gemini(body, "99% context left")).unwrap();
    let b = screen_message(&gemini(body, "98% context left")).unwrap();
    assert_eq!(question_key(Some(&a), ""), question_key(Some(&b), ""));
}

#[test]
fn a_stop_at_the_bottom_is_the_first_line() {
    let screen = gemini("✕ API Error: Quota exceeded for model", "99%");
    let text = screen_message(&screen).unwrap();
    assert_eq!(
        stop_error(&text),
        Some("API Error: Quota exceeded for model")
    );
    let plain = gemini("You have exhausted your daily quota on this model.", "99%");
    assert_eq!(
        stop_error(&screen_message(&plain).unwrap()),
        Some("You have exhausted your daily quota on this model.")
    );
}

#[test]
fn an_old_error_at_the_top_is_not_a_stop() {
    let screen = gemini("✦ Done: PR opened, card moved to testing.", "99%");
    let text = screen_message(&screen).unwrap();
    assert_eq!(text, "Done: PR opened, card moved to testing.");
    assert_eq!(stop_error(&text), None);
}

/// A resumed Gemini worker: the stop that paused it, the resume prompt it was sent (echoed
/// as a `>` line), then `after`.
fn resumed(after: &str) -> String {
    resumed_with("Resume work on the card.", after)
}

/// [`resumed`] with `prompt` as the resume prompt, echoed the way Gemini draws it: wrapped
/// at 50 columns, `> ` before its first line and its other lines indented under the text.
fn resumed_with(prompt: &str, after: &str) -> String {
    gemini(
        &format!(
            "✕ API Error: Quota exceeded for model\n\n{}\n\n{after}",
            echo(prompt)
        ),
        "99%",
    )
}

fn echo(prompt: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    for paragraph in prompt.split('\n') {
        let mut line = String::new();
        for word in paragraph.split_whitespace() {
            if !line.is_empty() && line.len() + 1 + word.len() > 50 {
                lines.push(std::mem::take(&mut line));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
        lines.push(line);
    }
    lines
        .iter()
        .enumerate()
        .map(|(i, l)| match (i, l.is_empty()) {
            (0, _) => format!("> {l}"),
            (_, true) => String::new(),
            _ => format!("  {l}"),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

const TOOLS: &str = "╭──────────────────────────╮\n\
                     │ ✔  Shell cargo test       │\n\
                     ╰──────────────────────────╯";

#[test]
fn a_prompt_echo_ends_the_stop_above_it() {
    let tools_only = resumed(
        "╭──────────────────────────╮\n\
         │ ✔  Shell cargo test       │\n\
         ╰──────────────────────────╯",
    );
    let text = screen_message(&tools_only).unwrap_or_default();
    assert_eq!(stop_error(&text), None, "{text}");
    assert!(!text.contains("API Error"), "{text}");
}

#[test]
fn a_message_after_the_prompt_echo_is_the_newest() {
    let answered = resumed("✦ Done: PR opened.");
    assert_eq!(
        screen_message(&answered).as_deref(),
        Some("Done: PR opened.")
    );
    let stopped = resumed("✕ API Error: Quota exceeded for model");
    assert_eq!(
        stop_error(&screen_message(&stopped).unwrap()),
        Some("API Error: Quota exceeded for model")
    );
}

#[test]
fn a_wrapped_prompt_echo_is_not_the_newest_message() {
    use crate::domain::stopped::RESUME_PROMPT;
    assert!(echo(RESUME_PROMPT).lines().count() > 2);
    for after in ["", TOOLS] {
        let screen = resumed_with(RESUME_PROMPT, after);
        let text = screen_message(&screen);
        assert!(
            text.as_deref().is_none_or(|t| !t.contains("stopped")),
            "{text:?}"
        );
        assert_eq!(text.as_deref().and_then(stop_error), None, "{text:?}");
    }
    assert_eq!(screen_message(&resumed_with(RESUME_PROMPT, "")), None);
    assert_eq!(
        screen_message(&resumed_with(RESUME_PROMPT, "✦ Done: PR opened.")).as_deref(),
        Some("Done: PR opened.")
    );
}

#[test]
fn a_relayed_message_in_the_prompt_echo_is_not_the_newest_message() {
    use crate::domain::question::MESSAGE_PREFIX;
    use crate::domain::stopped::RESUME_PROMPT;
    let prompt = format!(
        "{RESUME_PROMPT}\n\n{MESSAGE_PREFIX}the run said\n\n\
         API Error: Quota exceeded for model\n\nso retry later."
    );
    let tools_only = screen_message(&resumed_with(&prompt, TOOLS)).unwrap_or_default();
    assert!(!tools_only.contains("human"), "{tools_only}");
    assert!(!tools_only.contains("retry"), "{tools_only}");
    assert_eq!(stop_error(&tools_only), None, "{tools_only}");
    assert_eq!(
        screen_message(&resumed_with(&prompt, "✦ Done: PR opened.")).as_deref(),
        Some("Done: PR opened.")
    );
}

#[test]
fn a_quote_inside_a_message_is_not_a_prompt_echo() {
    let quoted = "✦ QUESTION FOR HUMAN: the card says\n  > use SQLite\n  Which db?";
    let text = screen_message(&gemini(quoted, "99%")).unwrap();
    assert_eq!(
        text,
        "QUESTION FOR HUMAN: the card says\n> use SQLite\nWhich db?"
    );
    assert_eq!(
        extract_question(&text).as_deref(),
        Some("the card says\n> use SQLite\nWhich db?")
    );
    let last = "✦ QUESTION FOR HUMAN: the card says\n  > use SQLite";
    assert_eq!(
        screen_message(&gemini(last, "99%")).as_deref(),
        Some("QUESTION FOR HUMAN: the card says\n> use SQLite")
    );
    let paragraph = "✦ QUESTION FOR HUMAN: the card says\n\n  > use SQLite\n\n  Which db?";
    assert_eq!(
        screen_message(&gemini(paragraph, "99%")).as_deref(),
        Some("QUESTION FOR HUMAN: the card says\n\n> use SQLite\n\nWhich db?")
    );
    let unindented = "✦ QUESTION FOR HUMAN: the card says\n> use SQLite\nWhich db?";
    assert_eq!(
        screen_message(&gemini(unindented, "99%")).as_deref(),
        Some("QUESTION FOR HUMAN: the card says\n> use SQLite\nWhich db?")
    );
}

#[test]
fn claude_and_codex_prompts_are_chrome() {
    let claude = "⏺ Done.\n\n────────────\n> \n────────────\n  ? for shortcuts\n";
    assert_eq!(screen_message(claude).as_deref(), Some("Done."));
    let draft = "⏺ Done.\n\n────────────\n> half typed\n────────────\n  ? for shortcuts\n";
    assert_eq!(screen_message(draft).as_deref(), Some("Done."));
    let codex = "• Done.\n\n▌ Ask Codex to do anything\n⏎ send   ⌃J newline   ⌃C quit\n";
    assert_eq!(screen_message(codex).as_deref(), Some("Done."));
    let codex_new = "• Done.\n\n› Implement {feature}\n\n  100% context left\n";
    assert_eq!(screen_message(codex_new).as_deref(), Some("Done."));
}

#[test]
fn without_a_bullet_the_last_paragraph_is_the_message() {
    assert_eq!(
        screen_message("old\n\nsome text\non screen").as_deref(),
        Some("some text\non screen")
    );
    assert_eq!(screen_message("on screen").as_deref(), Some("on screen"));
    assert_eq!(
        screen_message("...\nQUESTION FOR HUMAN:\nWhich one?").as_deref(),
        Some("QUESTION FOR HUMAN:\nWhich one?")
    );
}

#[test]
fn a_box_far_above_the_bottom_is_not_chrome() {
    let mut screen = String::from("╭────╮\n│ a  │\n╰────╯\n✦ Answer\n");
    for i in 0..12 {
        screen.push_str(&format!("line {i}\n"));
    }
    let text = screen_message(&screen).unwrap();
    assert!(text.starts_with("Answer\nline 0"), "{text}");
    assert!(text.ends_with("line 11"), "{text}");
}

#[test]
fn an_empty_screen_has_no_message() {
    assert_eq!(screen_message(""), None);
    assert_eq!(screen_message("\n╭──╮\n│ > │\n╰──╯\n"), None);
}
