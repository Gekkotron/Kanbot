use std::path::PathBuf;

use serde_json::{Value, json};
use tempfile::TempDir;

use super::*;
use crate::store::projects::NewProject;

struct Setup {
    root: TempDir,
    db: PathBuf,
    env: ConnectEnv,
}

fn dir_in(root: &TempDir, name: &str) -> PathBuf {
    let d = root.path().join(name);
    std::fs::create_dir_all(&d).unwrap();
    d.canonicalize().unwrap()
}

fn setup() -> Setup {
    let root = tempfile::tempdir().unwrap();
    let db = root.path().join("tasks.db");
    let store = Store::open(&db, OpenMode::Create).unwrap();
    let (a, b) = (dir_in(&root, "a"), dir_in(&root, "b"));
    let ghost = root.path().join("ghost");
    store
        .write(|tx| {
            for (id, path) in [
                ("alpha", Some(&a)),
                ("beta", Some(&b)),
                ("nopath", None),
                ("gone", Some(&ghost)),
            ] {
                let mut n = NewProject::new(id, id);
                n.path = path.map(|p| p.to_string_lossy().into_owned());
                projects::create(tx, &n)?;
            }
            projects::create(tx, &{
                let mut n = NewProject::new("old", "old");
                n.path = Some(dir_in(&root, "old").to_string_lossy().into_owned());
                n
            })?;
            projects::archive(tx, "old", true)?;
            Ok(())
        })
        .unwrap();
    let home = dir_in(&root, "home");
    let env = ConnectEnv {
        command: "/opt/kanbot/bin/kanbot".into(),
        board_url: "http://board.test".into(),
        home: Some(home),
    };
    let db = db.canonicalize().unwrap();
    Setup { root, db, env }
}

impl Setup {
    fn run(&self, tweak: impl FnOnce(&mut RunOptions)) -> RunOutput {
        let mut opts = RunOptions::default();
        tweak(&mut opts);
        run(&opts, &self.db, &self.env)
    }

    fn home(&self) -> PathBuf {
        self.env.home.clone().unwrap()
    }
}

fn json_out(out: &RunOutput) -> Value {
    serde_json::from_str(&out.stdout).unwrap_or_else(|e| panic!("{e}: {out:?}"))
}

fn claude_json() -> Value {
    json!({
        "numStartups": 12,
        "mcpServers": {
            "agent-kanban": {
                "type": "stdio",
                "command": "/old/repo/.venv/bin/python",
                "args": ["-m", "kanban_mcp"],
                "cwd": "/old/repo",
                "env": {"PYTHONPATH": "/old/repo", "KANBAN_DB": "/old/repo/tasks.db", "KANBAN_PROJECT_ID": "x"}
            },
            "github": {"command": "gh-mcp"}
        },
        "projects": {"/somewhere": {"mcpServers": {}}}
    })
}

#[test]
fn single_directory_writes_and_tells_the_next_step() {
    let s = setup();
    let dir = dir_in(&s.root, "a");
    let out = s.run(|o| {
        o.dir = Some(dir.clone());
        o.project = Some("alpha".into());
    });
    assert_eq!(out.code, 0, "{out:?}");
    let v = json_out(&out);
    assert_eq!(v["project_id"], "alpha");
    assert_eq!(v["dry_run"], false);
    assert!(dir.join(".mcp.json").exists() && dir.join("CLAUDE.md").exists());
    assert!(out.stdout.starts_with("{\n  \"mcp_json\": "));
    assert!(
        out.stderr.starts_with("\nNext: restart Claude Code in "),
        "{}",
        out.stderr
    );
    assert!(
        out.stderr
            .contains("approve the 'agent-kanban' server when asked.")
    );
}

#[test]
fn single_directory_dry_run_writes_nothing() {
    let s = setup();
    let dir = dir_in(&s.root, "a");
    let out = s.run(|o| {
        o.dir = Some(dir.clone());
        o.project = Some("alpha".into());
        o.dry_run = true;
    });
    assert_eq!(out.code, 0);
    assert_eq!(json_out(&out)["dry_run"], true);
    assert!(!dir.join(".mcp.json").exists());
    assert_eq!(out.stderr, "");
}

#[test]
fn single_directory_errors_exit_2_with_the_message_on_stderr() {
    let s = setup();
    let dir = dir_in(&s.root, "a");
    let out = s.run(|o| {
        o.dir = Some(dir.clone());
        o.project = Some("zzz".into());
    });
    assert_eq!((out.code, out.stdout.as_str()), (2, ""));
    assert_eq!(
        out.stderr,
        "error: unknown project: zzz (known: default, alpha, beta, nopath, gone, old)\n"
    );
    let out = s.run(|o| o.dir = Some(dir.clone()));
    assert_eq!(out.code, 2);
    assert!(out.stderr.starts_with("error: usage: kanbot connect"));
    let out = s.run(|o| {
        o.all = true;
        o.dir = Some(dir.clone());
    });
    assert_eq!(out.code, 2);
}

#[test]
fn all_is_a_dry_run_until_apply() {
    let s = setup();
    let out = s.run(|o| o.all = true);
    let v = json_out(&out);
    assert_eq!(v["dry_run"], true);
    assert!(
        out.stderr
            .contains("Dry run: nothing was written. Add --apply")
    );
    let items = v["projects"].as_array().unwrap();
    let ids: Vec<_> = items
        .iter()
        .map(|i| i["project_id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        ["alpha", "beta", "gone"],
        "projects without a path and archived ones are skipped"
    );
    assert_eq!(items[0]["changed"], true);
    assert!(
        items[2]["error"]
            .as_str()
            .unwrap()
            .starts_with("not a directory: ")
    );
    assert_eq!(out.code, 2, "one project failed");
    assert!(!dir_in(&s.root, "a").join(".mcp.json").exists());
}

#[test]
fn all_with_apply_writes_every_reachable_project() {
    let s = setup();
    let out = s.run(|o| {
        o.all = true;
        o.apply = true;
    });
    let v = json_out(&out);
    assert_eq!(v["dry_run"], false);
    assert!(
        out.stderr
            .starts_with("Next: restart Claude Code in each connected project")
    );
    for (name, id) in [("a", "alpha"), ("b", "beta")] {
        let mcp: Value = serde_json::from_str(
            &std::fs::read_to_string(dir_in(&s.root, name).join(".mcp.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            mcp["mcpServers"]["agent-kanban"]["env"]["KANBAN_PROJECT_ID"],
            id
        );
        assert!(dir_in(&s.root, name).join("CLAUDE.md").exists());
    }
    assert!(!dir_in(&s.root, "old").join(".mcp.json").exists());
    let again = json_out(&s.run(|o| {
        o.all = true;
    }));
    assert_eq!(again["projects"][0]["changed"], false);
}

#[test]
fn all_with_apply_and_dry_run_still_writes_nothing() {
    let s = setup();
    s.run(|o| {
        o.all = true;
        o.apply = true;
        o.dry_run = true;
    });
    assert!(!dir_in(&s.root, "a").join(".mcp.json").exists());
}

#[test]
fn user_config_dry_run_reports_and_apply_rewrites_only_the_agent_kanban_entry() {
    let s = setup();
    let file = s.home().join(".claude.json");
    std::fs::write(&file, serde_json::to_string_pretty(&claude_json()).unwrap()).unwrap();
    let before = std::fs::read_to_string(&file).unwrap();
    let dry = s.run(|o| o.user_config = true);
    let v = json_out(&dry);
    assert_eq!(dry.code, 0);
    assert_eq!(v["user_config"]["changed"], true);
    assert_eq!(v["user_config"]["rewritten"], json!(["agent-kanban"]));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), before);

    let out = s.run(|o| {
        o.user_config = true;
        o.apply = true;
    });
    assert_eq!(out.code, 0, "{out:?}");
    let data: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    let entry = &data["mcpServers"]["agent-kanban"];
    assert_eq!(entry["command"], "/opt/kanbot/bin/kanbot");
    assert_eq!(entry["args"], json!(["mcp"]));
    assert!(entry.get("cwd").is_none());
    assert!(entry["env"].get("PYTHONPATH").is_none());
    assert_eq!(
        entry["env"]["KANBAN_DB"], "/old/repo/tasks.db",
        "its env is kept"
    );
    assert_eq!(data["numStartups"], 12);
    assert_eq!(data["mcpServers"]["github"], json!({"command": "gh-mcp"}));
    assert_eq!(data["projects"], claude_json()["projects"]);
    assert!(std::fs::read_to_string(&file).unwrap().ends_with("}\n"));
    assert_eq!(
        std::fs::read_to_string(s.home().join(".claude.json.kanbot-backup")).unwrap(),
        before
    );
    assert!(!s.home().join(".claude.json.kanbot-tmp").exists());

    let again = json_out(&s.run(|o| {
        o.user_config = true;
        o.apply = true;
    }));
    assert_eq!(again["user_config"]["changed"], false);
}

#[test]
fn user_config_without_a_file_or_an_entry_changes_nothing() {
    let s = setup();
    let v = json_out(&s.run(|o| {
        o.user_config = true;
        o.apply = true;
    }));
    assert_eq!(v["user_config"]["changed"], false);
    assert!(!s.home().join(".claude.json").exists());
    std::fs::write(
        s.home().join(".claude.json"),
        r#"{"mcpServers": {"agent-kanban": {"type": "http", "url": "http://x"}}}"#,
    )
    .unwrap();
    let v = json_out(&s.run(|o| {
        o.user_config = true;
        o.apply = true;
    }));
    assert_eq!(
        v["user_config"]["changed"], false,
        "an entry that is not a kanban server is left alone"
    );
}

#[test]
fn user_config_with_a_broken_file_reports_the_error() {
    let s = setup();
    std::fs::write(s.home().join(".claude.json"), "{nope").unwrap();
    let out = s.run(|o| {
        o.user_config = true;
        o.apply = true;
    });
    assert_eq!(out.code, 2);
    assert!(
        json_out(&out)["user_config"]["error"]
            .as_str()
            .unwrap()
            .contains(".claude.json: ")
    );
}

#[test]
fn all_and_user_config_run_together() {
    let s = setup();
    std::fs::write(
        s.home().join(".claude.json"),
        serde_json::to_string(&claude_json()).unwrap(),
    )
    .unwrap();
    let v = json_out(&s.run(|o| {
        o.all = true;
        o.user_config = true;
        o.apply = true;
    }));
    assert!(v["projects"].is_array() && v["user_config"]["changed"] == true);
}
