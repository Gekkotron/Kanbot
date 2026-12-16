//! Doc comments (`///`, `//!`) under `src/` stay within 100 characters, whatever their
//! indent: rustfmt does not rewrap comments, so this test is the only guard.

use std::fs;
use std::path::{Path, PathBuf};

const MAX: usize = 100;

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("read src dir") {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// Every doc-comment line of `text` over [`MAX`] characters, as `(line number, length)`.
fn long_doc_lines(text: &str) -> Vec<(usize, usize)> {
    text.lines()
        .enumerate()
        .filter_map(|(i, line)| {
            let body = line.trim_start();
            let is_doc = body.starts_with("///") || body.starts_with("//!");
            let len = line.chars().count();
            (is_doc && len > MAX).then_some((i + 1, len))
        })
        .collect()
}

#[test]
fn indented_doc_lines_are_measured_from_column_zero() {
    let long = format!("    /// {}", "x".repeat(MAX - 8 + 1));
    let fits = format!("    //! {}", "é".repeat(MAX - 8));
    let plain = format!("    // {}", "x".repeat(MAX));
    let text = [long.as_str(), fits.as_str(), plain.as_str()].join("\n");
    assert_eq!(long_doc_lines(&text), vec![(1, MAX + 1)]);
}

#[test]
fn no_doc_comment_line_in_src_is_over_100_characters() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    files.sort();
    let offenders: Vec<String> = files
        .iter()
        .flat_map(|path| {
            let text = fs::read_to_string(path).expect("read source file");
            let rel = path
                .strip_prefix(env!("CARGO_MANIFEST_DIR"))
                .unwrap_or(path);
            long_doc_lines(&text)
                .into_iter()
                .map(move |(n, len)| format!("{}:{n} ({len} chars)", rel.display()))
        })
        .collect();
    assert!(
        offenders.is_empty(),
        "doc-comment lines over {MAX} characters:\n{}",
        offenders.join("\n")
    );
}
