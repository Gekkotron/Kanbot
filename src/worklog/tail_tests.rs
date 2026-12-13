use std::io::Cursor;

use super::*;

fn lines(body: &[u8], chunk: usize, max_line: usize) -> Vec<String> {
    let mut t = Tail::new(Cursor::new(body.to_vec()), chunk, max_line).unwrap();
    let mut out = Vec::new();
    while let Some(l) = t.next_line().unwrap() {
        out.push(String::from_utf8(l).unwrap());
    }
    assert!(t.at_start());
    out
}

#[test]
fn lines_come_newest_first_whatever_the_chunk_size() {
    let body = b"one\ntwo\n\nthree\nfour\n";
    for chunk in [1, 2, 3, 5, 64] {
        assert_eq!(
            lines(body, chunk, 100),
            ["four", "three", "two", "one"],
            "chunk {chunk}"
        );
    }
}

#[test]
fn a_last_line_without_a_newline_and_an_empty_file_are_read() {
    assert_eq!(lines(b"a\nb", 2, 100), ["b", "a"]);
    assert!(lines(b"", 4, 100).is_empty());
    assert_eq!(lines(b"\r\nx\r\n", 3, 100), ["x\r", "\r"]);
}

#[test]
fn a_line_over_the_cap_is_skipped_without_being_kept() {
    let long = "x".repeat(50);
    let body = format!("first\n{long}\nlast\n{long}");
    for chunk in [1, 4, 7, 64] {
        assert_eq!(
            lines(body.as_bytes(), chunk, 10),
            ["last", "first"],
            "chunk {chunk}"
        );
    }
    let mut t = Tail::new(Cursor::new(body.into_bytes()), 4, 10).unwrap();
    while t.next_line().unwrap().is_some() {
        assert!(t.carry.len() <= 10 + 4);
    }
}

#[test]
fn only_the_bytes_needed_for_the_lines_taken_are_read() {
    let mut body = Vec::new();
    for i in 0..10_000 {
        body.extend_from_slice(format!("line {i}\n").as_bytes());
    }
    let len = body.len() as u64;
    let mut t = Tail::new(Cursor::new(body), 64, 1000).unwrap();
    assert_eq!(t.next_line().unwrap().unwrap(), b"line 9999");
    assert_eq!(t.next_line().unwrap().unwrap(), b"line 9998");
    assert!(t.bytes_read() <= 64, "{} of {len}", t.bytes_read());
    assert!(!t.at_start());
}

#[test]
fn a_file_that_shrinks_while_it_is_read_gives_what_is_left_not_an_error() {
    // T-586: truncated between two chunk reads, the read ends with the lines it has.
    let mut body = Vec::new();
    for i in 0..100 {
        body.extend_from_slice(format!("line {i}\n").as_bytes());
    }
    let mut t = Tail::new(Cursor::new(body), 64, 1000).unwrap();
    assert_eq!(t.next_line().unwrap().unwrap(), b"line 99");
    t.src.get_mut().truncate(40);
    let mut rest = Vec::new();
    while let Some(line) = t.next_line().unwrap() {
        rest.push(line);
    }
    assert!(rest.len() < 99, "{} lines after the shrink", rest.len());
    assert!(rest.iter().all(|l| l.starts_with(b"line ")));
    assert!(t.at_start());
}
