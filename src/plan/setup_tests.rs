use super::*;

fn project() -> BlockProject<'static> {
    BlockProject {
        id: "app",
        name: "My App",
        board_url: "http://board.test/",
    }
}

#[test]
fn the_template_names_the_project_and_board() {
    let text = render_template("My App", "app", "http://board.test/");
    assert!(text.starts_with("# My App — Plan\n\n> Imported once into the kanban board"));
    assert!(text.contains("http://board.test/p/app\n"));
    assert!(text.contains("## Backlog\n\n<!-- one card per line: - [ ] Title -->\n"));
    assert!(text.ends_with("## In progress\n\n## Done\n"));
    assert!(!text.contains("{project"));
    // The template is itself a valid plan with no cards.
    assert!(crate::plan::parse::parse_plan_md(&text).is_empty());
}

#[test]
fn init_creates_the_file_once() {
    let d = tempfile::tempdir().unwrap();
    let path = init_plan_md(d.path(), "My App", "app", "http://board.test").unwrap();
    assert_eq!(path, d.path().join("PLAN.md"));
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .starts_with("# My App")
    );
    std::fs::write(&path, "mine").unwrap();
    init_plan_md(d.path(), "My App", "app", "http://board.test").unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "mine");
}

#[test]
fn the_alias_comes_from_an_existing_kanban_entry() {
    let d = tempfile::tempdir().unwrap();
    assert_eq!(alias_for(d.path()), "agent-kanban");
    std::fs::write(d.path().join(".mcp.json"), "not json").unwrap();
    assert_eq!(alias_for(d.path()), "agent-kanban");
    std::fs::write(
        d.path().join(".mcp.json"),
        r#"{"mcpServers": {"other": {"command": "x"}, "board": {"command": "/bin/kanbot", "args": ["mcp"]}}}"#,
    )
    .unwrap();
    assert_eq!(alias_for(d.path()), "board");
}

#[test]
fn the_block_lists_plan_files_and_goes_to_agents_md_too() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("AGENTS.md"), "# Agents\n").unwrap();
    std::fs::write(
        d.path().join(".mcp.json"),
        r#"{"mcpServers": {"board": {"command": "/bin/kanbot"}}}"#,
    )
    .unwrap();
    let path = update_claude_md(d.path(), &project(), &["PLAN.md".into()]).unwrap();
    assert_eq!(path, d.path().join("CLAUDE.md"));
    let claude = std::fs::read_to_string(&path).unwrap();
    assert!(claude.contains("## Kanban board (My App)"));
    assert!(claude.contains("MCP server `board`"));
    assert!(claude.contains("`PLAN.md` was imported into the board once"));
    let agents = std::fs::read_to_string(d.path().join("AGENTS.md")).unwrap();
    assert!(agents.starts_with("# Agents\n\n<!-- KANBAN-BOARD-BLOCK -->"));
}

#[test]
fn a_second_write_replaces_the_block() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("CLAUDE.md"), "# Mine\n").unwrap();
    update_claude_md(d.path(), &project(), &["A.md".into()]).unwrap();
    update_claude_md(d.path(), &project(), &["B.md".into(), "C.md".into()]).unwrap();
    let claude = std::fs::read_to_string(d.path().join("CLAUDE.md")).unwrap();
    assert!(claude.starts_with("# Mine\n"));
    assert_eq!(claude.matches("<!-- KANBAN-BOARD-BLOCK -->\n").count(), 1);
    assert!(claude.contains("`B.md`, `C.md` were imported"));
    assert!(!claude.contains("`A.md`"));
}
