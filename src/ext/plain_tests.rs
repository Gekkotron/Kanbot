use super::*;

const ESC: char = '\u{1b}';

#[test]
fn colour_codes_are_removed() {
    let s = format!("{ESC}[31mFAIL{ESC}[39m {ESC}[1;33mtest_x{ESC}[0m");
    assert_eq!(plain(&s), "FAIL test_x");
}

#[test]
fn other_escape_sequences_are_removed() {
    // OSC hyperlink (BEL and ST ends), cursor moves, a two-char escape, a lone ESC at the end.
    let s = format!(
        "{ESC}]8;;https://x.test\u{7}link{ESC}]8;;\u{7} {ESC}]0;title{ESC}\\ok{ESC}[2K{ESC}[1A{ESC}(B done{ESC}"
    );
    assert_eq!(plain(&s), "link ok done");
}

#[test]
fn a_carriage_return_keeps_what_was_written_last() {
    assert_eq!(plain("50%\r100% done\r\nnext\n"), "100% done\nnext");
    // A line ending in `\r` keeps its text: nothing overwrote it.
    assert_eq!(plain("one\r\ntwo\r"), "one\ntwo");
}

#[test]
fn other_control_chars_go_and_tabs_stay() {
    assert_eq!(plain("a\u{7}b\u{8}c\td\u{0}"), "abc\td");
}

#[test]
fn line_ends_and_blank_runs_are_trimmed() {
    assert_eq!(plain("\n\n  a   \n\n\n\nb  \n\n"), "a\n\nb");
}

#[test]
fn long_box_rules_are_shortened() {
    let rule = "⎯".repeat(40);
    let s = format!("{rule} Failed Tests 1 {rule}\n{}\n├── x", "─".repeat(80));
    assert_eq!(plain(&s), "⎯⎯⎯ Failed Tests 1 ⎯⎯⎯\n───\n├── x");
    // Plain ASCII is left alone.
    assert_eq!(plain("-----\n====="), "-----\n=====");
}

#[test]
fn tail_cuts_after_stripping_and_marks_the_cut() {
    let s = format!("{}{ESC}[31mend{ESC}[0m", "x".repeat(10));
    assert_eq!(tail(&s, 5), "…xxend");
    assert_eq!(tail(&format!("  {ESC}[1mshort{ESC}[0m \n"), 5), "short");
}

#[test]
fn head_cuts_after_stripping() {
    let s = format!("{ESC}[33mwarn{ESC}[0m: something long");
    assert_eq!(head(&s, 6), "warn: ");
}

#[test]
fn no_colour_env_turns_colour_off() {
    assert!(NO_COLOR_ENV.contains(&("NO_COLOR", "1")));
    assert!(NO_COLOR_ENV.contains(&("FORCE_COLOR", "0")));
}
