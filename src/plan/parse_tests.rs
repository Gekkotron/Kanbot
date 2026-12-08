use super::*;

fn one(text: &str) -> ParsedTask {
    let mut tasks = parse_plan_md(text);
    assert_eq!(tasks.len(), 1, "{tasks:?}");
    tasks.remove(0)
}

#[test]
fn column_headings_map_to_statuses() {
    let text = "## Backlog\n- [ ] a\n## In progress\n- [ ] b\n## WIP\n- [ ] c\n\
                ## ✅ Done\n- [x] d\n## Canceled\n- [ ] e\n## QA\n- [ ] f\n## Acceptance\n- [ ] g\n";
    let got: Vec<_> = parse_plan_md(text)
        .into_iter()
        .map(|t| (t.title, t.status, t.section_label))
        .collect();
    let want = [
        ("a", "backlog"),
        ("b", "in_progress"),
        ("c", "in_progress"),
        ("d", "done"),
        ("e", "cancelled"),
        ("f", "testing"),
        ("g", "uat"),
    ];
    assert_eq!(got.len(), want.len());
    for ((title, status, label), (wt, ws)) in got.iter().zip(want) {
        assert_eq!((title.as_str(), *status), (wt, ws));
        assert_eq!(label, &None);
    }
}

#[test]
fn russian_and_underscore_headings() {
    let text = "## Бэклог\n- [ ] a\n## В работе\n- [ ] b\n## приёмка\n- [ ] c\n\
                ## in_progress\n- [ ] d\n## Согласовано\n- [ ] e\n## Отменено\n- [ ] f\n";
    let statuses: Vec<_> = parse_plan_md(text).into_iter().map(|t| t.status).collect();
    assert_eq!(
        statuses,
        [
            "backlog",
            "in_progress",
            "uat",
            "in_progress",
            "approved",
            "cancelled"
        ]
    );
}

#[test]
fn loose_sections_land_in_backlog_with_their_cleaned_label() {
    let t = one("## 🔴 **Tier 0**\n- [ ] x\n");
    assert_eq!(t.status, "backlog");
    assert_eq!(t.section_label.as_deref(), Some("🔴 Tier 0"));
}

#[test]
fn level_one_headings_are_ignored_and_lines_before_the_first_heading_too() {
    assert!(parse_plan_md("# Title\n- [ ] early\n").is_empty());
    let t = one("- [ ] early\n# Title\n## Done\n- [ ] late\n");
    assert_eq!(t.title, "late");
    // A `#` heading does not end a section.
    let t = one("## Done\n# Heading\n- [ ] still done\n");
    assert_eq!(t.status, "done");
}

#[test]
fn deeper_headings_count() {
    let t = one("### In progress\n- [ ] x\n");
    assert_eq!(t.status, "in_progress");
}

#[test]
fn task_lines_are_dash_bullets_with_a_box_and_may_be_nested() {
    let text = "## Backlog\n* [ ] star\n- [] none\n-[ ] tight\n  - [X] nested\n- [ ]no space\n";
    let tasks = parse_plan_md(text);
    let titles: Vec<_> = tasks.iter().map(|t| t.title.as_str()).collect();
    assert_eq!(titles, ["tight", "nested"]);
    assert!(tasks[1].done && !tasks[0].done);
}

#[test]
fn titles_are_cleaned_but_the_raw_text_is_kept() {
    let t = one("## Backlog\n- [ ] **Fix** `the`  __bug__ **\n");
    assert_eq!(t.title, "Fix the bug");
    assert_eq!(t.raw_title, "**Fix** `the`  __bug__ **");
    assert_eq!(clean_title("  _*x y*_  "), "x y");
    assert_eq!(clean_title("a\t b"), "a b");
}

#[test]
fn placeholders_and_empty_titles_are_skipped() {
    let text = "## Backlog\n- [ ] (new tasks land here)\n- [ ] (Новые задачи попадают сюда)\n\
                - [ ] ****\n- [ ] real\n";
    let titles: Vec<_> = parse_plan_md(text).into_iter().map(|t| t.title).collect();
    assert_eq!(titles, ["real"]);
}

#[test]
fn heading_normalization_drops_punctuation_and_case() {
    assert_eq!(norm_heading("  🚀 In Progress! "), "in progress");
    assert_eq!(column("DONE"), Some("done"));
    assert_eq!(column("Roadmap"), None);
}

#[test]
fn crlf_lines_parse() {
    let tasks = parse_plan_md("## Done\r\n- [x] a\r\n");
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].title, "a");
}
