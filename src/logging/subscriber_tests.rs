use std::sync::{Arc, Mutex};

use regex::Regex;

use super::subscriber::{LineSubscriber, Tag};

/// Run `f` with a subscriber of this tag; the lines it wrote.
fn capture(tag: Tag, f: impl FnOnce()) -> Vec<String> {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&lines);
    let sub = LineSubscriber::new(tag, move |l: &str| sink.lock().unwrap().push(l.to_string()));
    tracing::subscriber::with_default(sub, f);
    Arc::try_unwrap(lines).unwrap().into_inner().unwrap()
}

fn matches(line: &str, rest: &str) -> bool {
    let re = Regex::new(&format!(
        r"^\d{{4}}-\d\d-\d\dT\d\d:\d\d:\d\dZ {}\n$",
        regex::escape(rest)
    ))
    .unwrap();
    re.is_match(line)
}

#[test]
fn an_info_event_is_one_line_with_time_and_level() {
    let lines = capture(Tag::Level, || {
        tracing::info!("dispatch: {}: worker started", "T-1");
    });
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        matches(&lines[0], "INFO dispatch: T-1: worker started"),
        "{lines:?}"
    );
}

#[test]
fn debug_and_trace_are_dropped() {
    let lines = capture(Tag::Level, || {
        tracing::debug!("noise");
        tracing::trace!("more noise");
        tracing::error!("kept");
    });
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(matches(&lines[0], "ERROR kept"), "{lines:?}");
}

#[test]
fn other_crates_only_log_warnings_and_errors() {
    let lines = capture(Tag::Level, || {
        tracing::info!(target: "hyper::proto", "chatter");
        tracing::warn!(target: "axum::serve", "accept failed");
    });
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(matches(&lines[0], "WARN accept failed"), "{lines:?}");
}

#[test]
fn fields_follow_the_message() {
    let lines = capture(Tag::Level, || {
        tracing::warn!(pid = 42, card = "T-3", "worker gone");
    });
    assert!(
        matches(&lines[0], "WARN worker gone pid=42 card=T-3"),
        "{lines:?}"
    );
}

#[test]
fn the_card_tag_replaces_the_level() {
    let lines = capture(Tag::Card("T-447".into()), || {
        tracing::warn!("review: could not comment on T-447: refused");
    });
    assert!(
        matches(
            &lines[0],
            "T-447 review: could not comment on T-447: refused"
        ),
        "{lines:?}"
    );
}

#[test]
fn a_multi_line_event_is_prefixed_on_every_line() {
    let lines = capture(Tag::Card("T-2".into()), || {
        tracing::info!("hook output:\nline one\nline two");
    });
    let text = &lines[0];
    let parts: Vec<&str> = text.split_inclusive('\n').collect();
    assert_eq!(parts.len(), 3, "{text}");
    assert!(matches(parts[0], "T-2 hook output:"));
    assert!(matches(parts[1], "T-2 line one"));
    assert!(matches(parts[2], "T-2 line two"));
}
