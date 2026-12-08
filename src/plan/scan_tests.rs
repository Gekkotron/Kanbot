use std::fs;
use std::time::{Duration, SystemTime};

use super::*;

fn touch(root: &Path, rel: &str, body: &str, age_secs: u64) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, body).unwrap();
    let when = SystemTime::now() - Duration::from_secs(age_secs);
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(when)
        .unwrap();
}

fn names(c: &[Candidate]) -> Vec<&str> {
    c.iter().map(|c| c.file.as_str()).collect()
}

#[test]
fn priorities_by_file_name() {
    for (name, prio) in [
        ("PLAN.md", 1),
        ("project-plan.md", 1),
        ("Project_Plan.md", 1),
        ("BACKLOG.md", 2),
        ("tasks.md", 3),
        ("task.md", 3),
        ("TODO.md", 3),
        ("roadmap.md", 4),
        ("my-plan-2026.md", 5),
        ("q3 backlog.md", 5),
        ("CLAUDE.md", 7),
        ("AGENTS.md", 8),
        ("agent.md", 8),
        ("README.md", 9),
        ("notes.md", 50),
        ("planning.md", 50),
    ] {
        assert_eq!(file_prio(name, true), prio, "{name}");
        assert_eq!(file_prio(name, false), prio + 30, "{name} in a subdir");
    }
}

#[test]
fn the_first_matching_pattern_wins() {
    // `^plan\b` (1) beats the "anywhere" pattern (5); `tasks-plan` only matches the latter.
    assert_eq!(file_prio("plan-tasks.md", true), 1);
    assert_eq!(file_prio("tasks-plan.md", true), 3);
    assert_eq!(file_prio("a.b.md", true), 50);
}

#[test]
fn scans_the_root_and_the_known_subdirectories_only() {
    let d = tempfile::tempdir().unwrap();
    let r = d.path();
    touch(r, "PLAN.md", "# plan", 10);
    touch(r, "docs/roadmap.md", "x", 10);
    touch(r, "notes/a.markdown", "x", 10);
    touch(r, "plans/b.md", "x", 10);
    touch(r, ".claude/c.md", "x", 10);
    touch(r, "tasks/d.md", "x", 10);
    touch(r, "other/e.md", "x", 10);
    touch(r, "docs/deep/f.md", "x", 10);
    touch(r, ".hidden.md", "x", 10);
    touch(r, "notes.txt", "x", 10);
    touch(r, "UPPER.MD", "x", 10);
    fs::create_dir_all(r.join("dir.md")).unwrap();
    let got = scan(r);
    let mut found = names(&got);
    found.sort_unstable();
    assert_eq!(
        found,
        [
            ".claude/c.md",
            "PLAN.md",
            "UPPER.MD",
            "docs/roadmap.md",
            "notes/a.markdown",
            "plans/b.md",
            "tasks/d.md"
        ]
    );
    assert_eq!(got[0].file, "PLAN.md");
    assert_eq!(got[0].size, 6);
    assert_eq!(got[0].prio, 1);
}

#[test]
fn sorts_by_priority_then_newest_first() {
    let d = tempfile::tempdir().unwrap();
    let r = d.path();
    touch(r, "README.md", "x", 5);
    touch(r, "old-plan.md", "x", 500);
    touch(r, "new-plan.md", "x", 50);
    touch(r, "PLAN.md", "x", 900);
    touch(r, "docs/PLAN.md", "x", 1);
    let got = scan(r);
    assert_eq!(
        names(&got),
        [
            "PLAN.md",
            "new-plan.md",
            "old-plan.md",
            "README.md",
            "docs/PLAN.md"
        ]
    );
    let prios: Vec<_> = got.iter().map(|c| c.prio).collect();
    assert_eq!(prios, [1, 5, 5, 9, 31]);
    assert!(got[1].modified > got[2].modified);
}

#[test]
fn caps_at_thirty() {
    let d = tempfile::tempdir().unwrap();
    for i in 0..35 {
        touch(d.path(), &format!("n{i:02}.md"), "x", 100 + i);
    }
    let got = scan(d.path());
    assert_eq!(got.len(), MAX_CANDIDATES);
    assert!(!names(&got).contains(&"n34.md"));
}

#[test]
fn a_missing_directory_yields_nothing() {
    assert!(scan(Path::new("/nonexistent-kanbot-test-dir")).is_empty());
}
