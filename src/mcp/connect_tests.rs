use std::path::PathBuf;

use serde_json::{Value, json};
use tempfile::TempDir;

use super::*;
use crate::store::projects::NewProject;

struct Setup {
    _root: TempDir,
    dir: PathBuf,
    db: PathBuf,
    env: ConnectEnv,
}

fn setup() -> Setup {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("app");
    std::fs::create_dir(&dir).unwrap();
    let db = root.path().join("tasks.db");
    let store = Store::open(&db, OpenMode::Create).unwrap();
    store
        .write(|tx| projects::create(tx, &NewProject::new("app", "My App")).map(|_| ()))
        .unwrap();
    let env = ConnectEnv {
        command: "/opt/kanbot/bin/kanbot".into(),
        board_url: "http://board.test".into(),
        home: None,
    };
    Setup {
        dir: dir.canonicalize().unwrap(),
        db: db.canonicalize().unwrap(),
        _root: root,
        env,
    }
}

impl Setup {
    fn run(&self, tweak: impl FnOnce(&mut Request)) -> Result<Outcome, ConnectError> {
        let mut req = Request {
            dir: self.dir.clone(),
            project_id: "app".into(),
            db: self.db.clone(),
            ..Request::default()
        };
        tweak(&mut req);
        connect(&req, &self.env)
    }

    fn mcp(&self) -> Value {
        serde_json::from_str(&std::fs::read_to_string(self.dir.join(".mcp.json")).unwrap()).unwrap()
    }

    fn write_mcp(&self, v: Value) {
        std::fs::write(
            self.dir.join(".mcp.json"),
            serde_json::to_string_pretty(&v).unwrap(),
        )
        .unwrap();
    }
}

fn old_entry() -> Value {
    json!({
        "type": "stdio",
        "command": "/old/repo/.venv/bin/python",
        "args": ["-m", "kanban_mcp"],
        "cwd": "/old/repo",
        "env": {
            "PYTHONPATH": "/old/repo",
            "KANBAN_DB": "/old/repo/tasks.db",
            "KANBAN_PROJECT_ID": "elsewhere",
            "KANBAN_ACTOR": "agent:custom",
            "KANBAN_MCP_HUMAN_ONLY": "done,uat",
            "KANBAN_URL": "http://old.test"
        }
    })
}

#[test]
fn a_fresh_directory_gets_the_entry_and_the_block() {
    let s = setup();
    let out = s.run(|_| {}).unwrap();
    assert_eq!(
        s.mcp(),
        json!({"mcpServers": {"agent-kanban": {
            "type": "stdio",
            "command": "/opt/kanbot/bin/kanbot",
            "args": ["mcp"],
            "env": {
                "KANBAN_DB": s.db.to_string_lossy(),
                "KANBAN_PROJECT_ID": "app",
                "KANBAN_ACTOR": "claude"
            }
        }}})
    );
    assert_eq!(out.json["alias"], "agent-kanban");
    assert_eq!(out.json["project_id"], "app");
    assert_eq!(out.json["dry_run"], false);
    assert_eq!(out.json["db"], s.db.to_string_lossy().as_ref());
    assert_eq!(
        out.json["mcp_json"],
        s.dir.join(".mcp.json").to_string_lossy().as_ref()
    );
    assert_eq!(
        out.json["claude_md"],
        json!([s.dir.join("CLAUDE.md").to_string_lossy()])
    );
    assert!(out.changed);
    let claude = std::fs::read_to_string(s.dir.join("CLAUDE.md")).unwrap();
    assert!(claude.contains("## Kanban board (My App)"));
    assert!(claude.contains("Board: http://board.test/p/app · MCP server `agent-kanban`"));
}

#[test]
fn the_file_is_indented_by_two_with_a_newline_and_keeps_non_ascii() {
    let s = setup();
    s.write_mcp(json!({"mcpServers": {"café": {"command": "x"}}}));
    s.run(|_| {}).unwrap();
    let text = std::fs::read_to_string(s.dir.join(".mcp.json")).unwrap();
    assert!(
        text.starts_with("{\n  \"mcpServers\": {\n    \"café\": {"),
        "{text}"
    );
    assert!(text.ends_with("}\n") && !text.ends_with("\n\n"));
}

#[test]
fn other_servers_and_top_level_keys_are_untouched() {
    let s = setup();
    s.write_mcp(json!({
        "other": 1,
        "mcpServers": {"github": {"command": "gh-mcp", "args": ["x"]}}
    }));
    s.run(|_| {}).unwrap();
    let data = s.mcp();
    assert_eq!(data["other"], 1);
    assert_eq!(
        data["mcpServers"]["github"],
        json!({"command": "gh-mcp", "args": ["x"]})
    );
    assert_eq!(data["mcpServers"]["agent-kanban"]["args"], json!(["mcp"]));
    let keys: Vec<_> = data["mcpServers"].as_object().unwrap().keys().collect();
    assert_eq!(keys, ["github", "agent-kanban"]);
}

#[test]
fn an_old_agent_kanban_entry_is_rewritten_keeping_its_own_settings() {
    let s = setup();
    s.write_mcp(json!({"mcpServers": {"team-kanban": old_entry(), "x": {"command": "y"}}}));
    let out = s.run(|_| {}).unwrap();
    assert_eq!(
        out.json["alias"], "team-kanban",
        "the existing name is kept"
    );
    let entry = &s.mcp()["mcpServers"]["team-kanban"];
    assert_eq!(entry["command"], "/opt/kanbot/bin/kanbot");
    assert_eq!(entry["args"], json!(["mcp"]));
    assert!(entry.get("cwd").is_none());
    let env = entry["env"].as_object().unwrap();
    assert!(!env.contains_key("PYTHONPATH"));
    assert_eq!(env["KANBAN_DB"], s.db.to_string_lossy().as_ref());
    assert_eq!(env["KANBAN_PROJECT_ID"], "app");
    assert_eq!(env["KANBAN_ACTOR"], "agent:custom", "kept without --actor");
    assert_eq!(env["KANBAN_MCP_HUMAN_ONLY"], "done,uat");
    assert_eq!(env["KANBAN_URL"], "http://old.test");
    assert_eq!(s.mcp()["mcpServers"]["x"], json!({"command": "y"}));
    let claude = std::fs::read_to_string(s.dir.join("CLAUDE.md")).unwrap();
    assert!(claude.contains("MCP server `team-kanban` (tools\n`mcp__team-kanban__kanban_*`"));
}

#[test]
fn key_order_of_a_rewritten_entry_is_stable() {
    let s = setup();
    s.write_mcp(json!({"mcpServers": {"agent-kanban": old_entry()}}));
    s.run(|_| {}).unwrap();
    let entry = &s.mcp()["mcpServers"]["agent-kanban"];
    let keys: Vec<_> = entry.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["type", "command", "args", "env"]);
    let env: Vec<_> = entry["env"].as_object().unwrap().keys().collect();
    assert_eq!(
        env,
        [
            "KANBAN_DB",
            "KANBAN_PROJECT_ID",
            "KANBAN_ACTOR",
            "KANBAN_MCP_HUMAN_ONLY",
            "KANBAN_URL"
        ]
    );
}

#[test]
fn a_kanbot_entry_under_any_name_is_found_and_keeps_a_user_cwd() {
    let s = setup();
    s.write_mcp(json!({"mcpServers": {"board": {
        "command": "/somewhere/kanbot", "args": ["mcp"], "cwd": "/mine",
        "env": {"KANBAN_DB": "/other.db"}
    }}}));
    let out = s.run(|_| {}).unwrap();
    assert_eq!(out.json["alias"], "board");
    let entry = &s.mcp()["mcpServers"]["board"];
    assert_eq!(entry["cwd"], "/mine");
    assert_eq!(entry["command"], "/opt/kanbot/bin/kanbot");
    assert_eq!(entry["type"], "stdio", "a missing type is added");
    assert_eq!(entry["env"]["KANBAN_ACTOR"], "claude", "added when absent");
}

#[test]
fn alias_and_actor_flags_win() {
    let s = setup();
    s.write_mcp(json!({"mcpServers": {"team-kanban": old_entry()}}));
    let out = s
        .run(|r| {
            r.alias = Some("mine".into());
            r.actor = Some("agent:dev".into());
        })
        .unwrap();
    assert_eq!(out.json["alias"], "mine");
    let data = s.mcp();
    assert!(
        data["mcpServers"]["team-kanban"]["env"]
            .get("PYTHONPATH")
            .is_some(),
        "untouched"
    );
    assert_eq!(
        data["mcpServers"]["mine"]["env"]["KANBAN_ACTOR"],
        "agent:dev"
    );
    let again = s
        .run(|r| {
            r.actor = Some("agent:two".into());
        })
        .unwrap();
    assert_eq!(again.json["alias"], "team-kanban");
    assert_eq!(
        s.mcp()["mcpServers"]["team-kanban"]["env"]["KANBAN_ACTOR"],
        "agent:two"
    );
}

#[test]
fn a_dry_run_writes_nothing_and_says_what_it_would_touch() {
    let s = setup();
    let out = s.run(|r| r.dry_run = true).unwrap();
    assert_eq!(out.json["dry_run"], true);
    assert_eq!(
        out.json["claude_md"],
        json!([s.dir.join("CLAUDE.md").to_string_lossy()])
    );
    assert!(out.changed);
    assert!(!s.dir.join(".mcp.json").exists());
    assert!(!s.dir.join("CLAUDE.md").exists());
}

#[test]
fn running_twice_changes_nothing_the_second_time() {
    let s = setup();
    s.run(|_| {}).unwrap();
    let first = std::fs::read_to_string(s.dir.join("CLAUDE.md")).unwrap();
    let again = s.run(|r| r.dry_run = true).unwrap();
    assert!(!again.changed);
    s.run(|_| {}).unwrap();
    assert_eq!(
        std::fs::read_to_string(s.dir.join("CLAUDE.md")).unwrap(),
        first
    );
}

#[test]
fn no_claude_md_leaves_the_file_and_the_result_key_out() {
    let s = setup();
    let out = s.run(|r| r.no_claude_md = true).unwrap();
    assert!(out.json.get("claude_md").is_none());
    assert!(!s.dir.join("CLAUDE.md").exists());
}

#[test]
fn claude_md_is_replaced_or_appended_and_agents_md_follows() {
    let s = setup();
    std::fs::write(s.dir.join("CLAUDE.md"), "# Mine\n").unwrap();
    std::fs::write(s.dir.join("AGENTS.md"), "agents\n").unwrap();
    let out = s.run(|_| {}).unwrap();
    assert_eq!(out.json["claude_md"].as_array().unwrap().len(), 2);
    let claude = std::fs::read_to_string(s.dir.join("CLAUDE.md")).unwrap();
    assert!(claude.starts_with("# Mine\n\n<!-- KANBAN-BOARD-BLOCK -->"));
    s.run(|r| r.alias = Some("renamed".into())).unwrap();
    let claude = std::fs::read_to_string(s.dir.join("CLAUDE.md")).unwrap();
    assert_eq!(
        claude.matches("KANBAN-BOARD-BLOCK -->\n").count()
            + claude.matches("-BLOCK --> end").count(),
        2
    );
    assert!(claude.contains("`mcp__renamed__kanban_*`") && !claude.contains("mcp__agent-kanban__"));
    let agents = std::fs::read_to_string(s.dir.join("AGENTS.md")).unwrap();
    assert!(agents.contains("`mcp__renamed__kanban_*`"));
}

#[test]
fn imported_plan_files_are_mentioned() {
    let s = setup();
    Store::open(&s.db, OpenMode::Existing)
        .unwrap()
        .write(|tx| {
            tx.execute(
                "INSERT INTO project_sources (project_id, type, config, created_at) \
                 VALUES ('app', 'plan_md', '{\"file\": \"PLAN.md\"}', '2026-01-01T00:00:00+00:00')",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    s.run(|_| {}).unwrap();
    let claude = std::fs::read_to_string(s.dir.join("CLAUDE.md")).unwrap();
    assert!(claude.contains("`PLAN.md` was imported into the board once"));
}

#[test]
fn errors_have_the_contract_texts() {
    let s = setup();
    let gone = s.dir.join("nope");
    let e = s.run(|r| r.dir = gone.clone()).unwrap_err();
    assert_eq!(
        e.to_string(),
        format!("not a directory: {}", gone.display())
    );
    assert!(matches!(e, ConnectError::Invalid(_)));
    let e = s.run(|r| r.project_id = "zzz".into()).unwrap_err();
    assert_eq!(e.to_string(), "unknown project: zzz (known: default, app)");
    assert!(matches!(e, ConnectError::UnknownProject(_)));
    let nodb = s.dir.join("missing.db");
    let e = s.run(|r| r.db = nodb.clone()).unwrap_err();
    assert!(
        e.to_string().starts_with("kanban database not found: "),
        "{e}"
    );
    assert!(!nodb.exists());
    std::fs::write(s.dir.join(".mcp.json"), "{oops").unwrap();
    let e = s.run(|_| {}).unwrap_err();
    assert!(
        e.to_string()
            .starts_with(&format!("{}: ", s.dir.join(".mcp.json").display())),
        "{e}"
    );
    std::fs::write(s.dir.join(".mcp.json"), "[]").unwrap();
    let e = s.run(|_| {}).unwrap_err();
    assert!(
        e.to_string().ends_with("top level must be an object"),
        "{e}"
    );
    s.write_mcp(json!({"mcpServers": []}));
    let e = s.run(|_| {}).unwrap_err();
    assert!(
        e.to_string().ends_with("\"mcpServers\" must be an object"),
        "{e}"
    );
}

#[test]
fn detection_reads_args_and_command() {
    let servers = json!({
        "a": {"command": "x", "args": ["-m", "other"]},
        "b": {"command": "x", "args": ["-m", "kanban_mcp"]},
        "c": "not an object"
    });
    assert_eq!(
        detect_alias(servers.as_object().unwrap()).as_deref(),
        Some("b")
    );
    assert!(is_kanban_entry(
        &json!({"command": "/usr/local/bin/kanbot"})
    ));
    assert!(!is_kanban_entry(
        &json!({"command": "/usr/local/bin/other"})
    ));
}
