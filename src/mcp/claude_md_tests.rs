use super::*;

fn info<'a>(plan: &'a [String]) -> BlockInfo<'a> {
    BlockInfo {
        project_id: "app",
        project_name: "My App",
        alias: "agent-kanban",
        board_url: "http://board.test/",
        plan_files: plan,
    }
}

#[test]
fn the_block_names_the_project_board_and_server() {
    let block = render(&info(&[]));
    assert!(block.starts_with("<!-- KANBAN-BOARD-BLOCK -->\n"));
    assert!(block.contains("## Kanban board (My App)\n"));
    assert!(block.contains(
        "Board: http://board.test/p/app · MCP server `agent-kanban` (tools\n\
         `mcp__agent-kanban__kanban_*`, configured in `.mcp.json`; project `app`)."
    ));
    assert!(block.contains("### Agent workflow rules (strict)"));
    assert!(block.contains("**Never move a task to `done` yourself**"));
    assert!(block.ends_with(
        "actually claimed vs. just described in chat.\n<!-- KANBAN-BOARD-BLOCK --> end\n"
    ));
    assert!(!block.contains('{'));
}

#[test]
fn plan_files_add_a_note() {
    let one = render(&info(&["PLAN.md".into()]));
    assert!(one.contains(
        "chat.\n\n`PLAN.md` was imported into the board once, when connected. Editing it does \
         not update the board — create cards with `kanban_create`.\n<!-- KANBAN-BOARD-BLOCK --> end"
    ));
    let two = render(&info(&["A.md".into(), "B.md".into()]));
    assert!(two.contains("`A.md`, `B.md` were imported"));
}

#[test]
fn placeholders_in_values_are_not_expanded() {
    let mut i = info(&[]);
    i.project_name = "{alias} {plan_note}";
    let block = render(&i);
    assert!(block.contains("## Kanban board ({alias} {plan_note})"));
}

#[test]
fn a_missing_file_is_created() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("CLAUDE.md");
    write_block(&f, "BLOCK\n").unwrap();
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "BLOCK\n");
}

#[test]
fn an_existing_file_gets_the_block_appended_after_a_blank_line() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("CLAUDE.md");
    std::fs::write(&f, "# Notes\n").unwrap();
    write_block(&f, "BLOCK\n").unwrap();
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "# Notes\n\nBLOCK\n");
    std::fs::write(&f, "no newline").unwrap();
    write_block(&f, "BLOCK\n").unwrap();
    assert_eq!(
        std::fs::read_to_string(&f).unwrap(),
        "no newline\n\nBLOCK\n"
    );
}

#[test]
fn an_existing_block_is_replaced_in_place() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("CLAUDE.md");
    let old = format!("before\n\n{}\nold text\n{} end\nafter\n", MARKER, MARKER);
    std::fs::write(&f, old).unwrap();
    let block = render(&info(&[]));
    write_block(&f, &block).unwrap();
    let text = std::fs::read_to_string(&f).unwrap();
    assert_eq!(text, format!("before\n\n{block}after\n"));
    write_block(&f, &block).unwrap();
    assert_eq!(std::fs::read_to_string(&f).unwrap(), text, "idempotent");
}

#[test]
fn a_start_marker_without_an_end_marker_is_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("CLAUDE.md");
    let broken = format!("keep\n{MARKER}\nmy own words\n");
    std::fs::write(&f, &broken).unwrap();
    write_block(&f, "BLOCK\n").unwrap();
    assert_eq!(std::fs::read_to_string(&f).unwrap(), broken);
}

#[test]
fn a_sibling_agents_md_is_updated_only_when_it_exists() {
    let dir = tempfile::tempdir().unwrap();
    let claude = dir.path().join("CLAUDE.md");
    let written = update(&claude, &info(&[])).unwrap();
    assert_eq!(written, vec![claude.clone()]);
    assert!(!dir.path().join("AGENTS.md").exists());
    std::fs::write(dir.path().join("AGENTS.md"), "agents\n").unwrap();
    let written = update(&claude, &info(&[])).unwrap();
    assert_eq!(written.len(), 2);
    let agents = std::fs::read_to_string(dir.path().join("AGENTS.md")).unwrap();
    assert!(agents.starts_with("agents\n\n<!-- KANBAN-BOARD-BLOCK -->"));
}
