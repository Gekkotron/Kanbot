use super::*;

#[test]
fn the_real_t672_error_keeps_the_command_and_the_fatal_line() {
    let got = error_detail(T672_STDERR);
    assert!(
        got.contains("git-lfs filter-process: git-lfs: command not found"),
        "{got}"
    );
    assert!(
        got.contains("fatal: could not smudge 'app/src/main/assets/model.bin'"),
        "{got}"
    );
    assert!(!got.contains("Updating files"), "{got}");
    assert!(!got.contains('\r'), "{got:?}");
    assert!(got.chars().count() <= 200, "{got}");
}

#[test]
fn a_fatal_line_survives_a_long_noisy_text() {
    // Many long lines before the fatal one: the head would be all noise.
    let mut text = String::new();
    for i in 0..20 {
        text.push_str(&format!("hint {i}: {}\n", "x".repeat(40)));
    }
    text.push_str("fatal: '/repo/wt' is a missing but already registered worktree");
    let got = error_detail(&text);
    assert!(got.contains("fatal: '/repo/wt' is a missing"), "{got}");
    assert!(got.chars().count() <= 200, "{got}");
}

#[test]
fn progress_segments_are_dropped_and_nothing_else_is() {
    let raw = "Updating files:  10%\rUpdating files:  100% (9/9), done.\r\
Filtering content:  50% (1/2)\rFiltering content: 100% (2/2), done.\n\
Receiving objects:  40%\rremote: Counting objects: 50% (1/2)\n\
could not read the index";
    assert_eq!(error_detail(raw), "could not read the index");
}

#[test]
fn a_short_error_is_unchanged() {
    assert_eq!(
        error_detail("could not resolve host"),
        "could not resolve host"
    );
    assert_eq!(error_detail("  fatal: x  \n"), "fatal: x");
    assert_eq!(error_detail("a line\nanother line"), "a line\nanother line");
    assert_eq!(error_detail(""), "");
}

#[test]
fn a_long_single_line_is_cut_to_200_characters_from_the_head() {
    let long = "é".repeat(300);
    let got = error_detail(&long);
    assert_eq!(got.chars().count(), 200);
    assert_eq!(got, "é".repeat(200));
}

#[test]
fn the_cap_holds_when_the_priority_lines_alone_are_too_long() {
    let fatal = format!("fatal: {}", "y".repeat(250));
    let got = error_detail(&format!("error: start\n{fatal}"));
    assert!(got.chars().count() <= 200, "{}", got.chars().count());
    assert!(got.starts_with("error: start"), "{got}");
}

#[test]
fn an_all_progress_text_leaves_its_last_state_and_no_carriage_return() {
    let got = error_detail("Updating files:  10%\rUpdating files:  39%");
    assert_eq!(got, "Updating files:  39%");
    assert!(!got.contains('\r'));
}

#[test]
fn a_capitalised_error_head_line_survives_a_long_text() {
    // `se` writes plain stderr in Rust style; the classifiers read the head line's words.
    let mut text = String::from("Error: could not configure socket: permission denied\n");
    for i in 0..10 {
        text.push_str(&format!("  caused by {i}: {}\n", "z".repeat(30)));
    }
    let got = error_detail(&text);
    assert!(
        got.starts_with("Error: could not configure socket: permission denied"),
        "{got}"
    );
    assert!(got.chars().count() <= 200, "{got}");
    for head in ["FATAL: x", "Fatal: x", "ERROR: x"] {
        assert!(is_priority(head), "{head}");
    }
    assert!(!is_priority("errors: x"));
    assert!(!is_priority("é"));
}

#[test]
fn a_priority_prefix_ending_inside_a_multibyte_char_is_not_priority_and_does_not_panic() {
    // "é" is two bytes at 5..7, so the 6-byte `fatal:`/`error:` slice ends inside it.
    for line in ["erroré: x", "fatalé: x", "ERRORé: x"] {
        assert!(!line.is_char_boundary(6), "{line}");
        assert!(!is_priority(line), "{line}");
    }
    // Through error_detail: the `\r` progress segment skips the short-text early return, so
    // every kept segment goes through is_priority (T-708).
    assert_eq!(error_detail("Updating files:  1%\rerroré: x"), "erroré: x");
    // Not priority, so it is dropped to fit the cap; a priority line would have been kept.
    let last = "y".repeat(195);
    assert_eq!(
        error_detail(&format!("erroré: x\nUpdating files:  1%\r{last}")),
        last
    );
}
