use super::*;
use serde_json::json;

/// The `result` of a fixture under `testdata/orca`.
fn result(name: &str) -> Value {
    let path = format!(
        "{}/src/ext/testdata/orca/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let v: Value = serde_json::from_str(&text).unwrap();
    v["result"].clone()
}

#[test]
fn readiness_needs_a_reachable_ready_runtime() {
    assert_eq!(not_ready(&result("status-up.json")), None);
    assert_eq!(
        not_ready(&result("status-down.json")).as_deref(),
        Some("not_running")
    );
    let graph = json!({"runtime": {"reachable": true, "state": "graph_not_ready"}});
    assert_eq!(not_ready(&graph).as_deref(), Some("graph_not_ready"));
    assert_eq!(not_ready(&json!({})).as_deref(), Some("unknown"));
}

#[test]
fn only_git_repos_are_projects() {
    // The capture holds a folder workspace and a git repo: only the repo is a project.
    let repos = repos(&result("repo-list.json"));
    assert_eq!(
        repos,
        vec![(
            "/srv/scratch-repo".to_string(),
            "940f4c17-4a1e-415c-b3f8-cdc2dcfe250e".to_string()
        )]
    );
}

#[test]
fn the_repo_and_worktree_lists_give_the_inventory() {
    let inv = inventory(&result("repo-list.json"), &result("worktree-list.json"));
    assert_eq!(
        inv.primaries,
        vec![(
            "/srv/scratch-repo".into(),
            "940f4c17-4a1e-415c-b3f8-cdc2dcfe250e".into()
        )]
    );
    let meta = &inv.meta["940f4c17-4a1e-415c-b3f8-cdc2dcfe250e"];
    assert_eq!(
        meta.workspace_id.as_deref(),
        Some("940f4c17-4a1e-415c-b3f8-cdc2dcfe250e")
    );
    assert_eq!(meta.blank_worktree_creation.as_deref(), Some("available"));
    // The folder workspace, the repo's own checkout and the created worktree.
    assert_eq!(inv.items.len(), 3);
    assert_eq!(
        inv.items[2],
        WorktreeItem {
            id:
                "940f4c17-4a1e-415c-b3f8-cdc2dcfe250e::/srv/orca/workspaces/scratch-repo/kb-t-1-cap"
                    .into(),
            project_id: "940f4c17-4a1e-415c-b3f8-cdc2dcfe250e".into(),
            path: "/srv/orca/workspaces/scratch-repo/kb-t-1-cap".into(),
            worktree: "kb-t-1-cap".into(),
            is_primary: false,
            // `orca worktree list` has no counts and no PR state: the cleanup closes, never
            // deletes, a worktree it cannot prove clean.
            uncommitted: None,
            unpushed: None,
            pr_state: None,
        }
    );
    assert!(inv.items[1].is_primary);
    assert_eq!(inv.items[1].worktree, "");
    let found = inv
        .find_worktree("940f4c17-4a1e-415c-b3f8-cdc2dcfe250e", "kb-t-1-cap")
        .unwrap();
    assert_eq!(found.path, "/srv/orca/workspaces/scratch-repo/kb-t-1-cap");
    assert_eq!(found.branch.as_deref(), Some("kb-t-1-cap"));
    assert_eq!(
        inv.find_worktree("940f4c17-4a1e-415c-b3f8-cdc2dcfe250e", "scratch-repo"),
        None
    );
}

#[test]
fn a_detached_worktree_has_no_branch_and_a_nameless_one_its_folder() {
    // Shapes no live capture shows: built from Orca's worktree rows.
    let wts = json!({"worktrees": [
        {"id": "r::/w/detached", "repoId": "r", "path": "/w/detached", "displayName": "detached",
          "branch": ""},
        {"id": "r::/w/folder-name", "repoId": "r", "path": "/w/folder-name"}
    ]});
    let inv = inventory(&json!({}), &wts);
    assert_eq!(inv.find_worktree("r", "detached").unwrap().branch, None);
    assert!(inv.find_worktree("r", "folder-name").is_some());
}

#[test]
fn rows_without_an_id_or_an_absolute_path_are_skipped() {
    let wts = json!({"worktrees": [
        {"id": "", "repoId": "r", "path": "/a", "displayName": "a"},
        {"id": "r::rel", "repoId": "r", "path": "rel", "displayName": "rel"},
        {"id": "r::/b", "repoId": "r", "path": "/b", "isBare": true, "displayName": "b"}
    ]});
    let inv = inventory(&json!({}), &wts);
    assert!(inv.items.is_empty() && inv.named.is_empty());
}

#[test]
fn branches_lose_their_ref_prefix() {
    assert_eq!(
        branch(&json!({"branch": "refs/heads/kb-t-1"})).as_deref(),
        Some("kb-t-1")
    );
    assert_eq!(
        branch(&json!({"branch": "kb-t-1"})).as_deref(),
        Some("kb-t-1")
    );
    assert_eq!(branch(&json!({"branch": ""})), None);
    assert_eq!(branch(&json!({})), None);
}

#[test]
fn agents_carry_the_session_id_provider_title_and_surface() {
    let all = agents(&result("agent-list.json"));
    assert_eq!(all.len(), 2);
    assert_eq!(
        all[0].agent,
        Agent {
            state: "idle".into(),
            stable_target_id: Some("4cffa211-b410-4c90-ab8e-e61f3f96a453".into()),
            provider_key: Some("claude".into()),
            label: Some("Reply with the single word pong, nothing else.".into()),
        }
    );
    assert!(!all[0].terminal);
    assert_eq!(
        all[1].agent.stable_target_id.as_deref(),
        Some("b47f6063-a8f9-4db3-95de-68ea651b67c6")
    );
    assert!(all[1].terminal);
    assert_eq!(all[1].agent.label.as_deref(), Some("Pong reply"));
}

#[test]
fn an_agent_without_id_or_title_keeps_its_state() {
    // A terminal agent has no id until it reports to Orca (from Orca's code, not a capture).
    let list = json!({"agents": [
        {"kind": "terminal", "agent": "claude", "state": "working"},
        {"kind": "chat", "agent": "claude", "state": "blocked"}
    ]});
    let all = agents(&list);
    assert_eq!(all[0].agent.stable_target_id, None);
    assert_eq!(all[0].agent.state, "working");
    assert_eq!(all[1].agent.state, "waiting for approval");
    assert_eq!(all[1].agent.label, None);
}

#[test]
fn orca_states_read_as_the_board_reads_se_states() {
    assert_eq!(state("working"), "working");
    assert_eq!(state("done"), "idle");
    assert_eq!(state("blocked"), "waiting for approval");
    assert_eq!(state("waiting"), "waiting for approval");
    assert_eq!(state("sleeping"), "sleeping");
}

#[test]
fn the_last_text_is_the_newest_message_when_the_agent_wrote_it() {
    assert_eq!(
        last_text(&result("agent-read.json")).as_deref(),
        Some("pong")
    );
    // The newest message is the person's: the agent has not answered yet.
    assert_eq!(last_text(&result("agent-read-user-last.json")), None);
    assert_eq!(last_text(&json!({"entries": []})), None);
}

#[test]
fn a_created_worktree_gives_its_path() {
    let made = created_worktree(&result("worktree-create.json"));
    assert_eq!(
        made.path.as_deref(),
        Some("/srv/orca/workspaces/scratch-repo/kb-t-1-cap")
    );
    assert_eq!(made.target, None);
    assert_eq!(created_worktree(&json!({})).path, None);
}

#[test]
fn a_chat_launch_gives_its_session_a_terminal_launch_none() {
    let chat = launched(&result("agent-launch-chat.json"));
    assert_eq!(
        chat.target.as_deref(),
        Some("4cffa211-b410-4c90-ab8e-e61f3f96a453")
    );
    assert_eq!(
        chat.path.as_deref(),
        Some("/srv/orca/workspaces/scratch-repo/kb-t-1-cap")
    );
    let term = launched(&result("agent-launch-terminal.json"));
    assert_eq!(term.target, None);
    assert_eq!(
        term.path.as_deref(),
        Some("/srv/orca/workspaces/scratch-repo/kb-t-1-cap")
    );
}

#[test]
fn the_model_catalog_lists_ids() {
    let ids = models(&result("agent-models.json"));
    assert_eq!(ids.len(), 17);
    assert_eq!(ids[0], "claude-opus-5-5");
    // Aliases are listed beside the full ids.
    assert!(ids.contains(&"opus".to_string()));
}

#[test]
fn a_removal_must_say_removed() {
    assert_eq!(removed(&result("worktree-rm.json")), Ok(()));
    // The two refusals below are built from Orca's runtime code: a live run only ever
    // answered `removed: true`.
    let running = removed(&json!({"removed": false, "removing": true})).unwrap_err();
    assert!(
        running.starts_with("[worktree_removal_in_progress]"),
        "{running}"
    );
    let kept = removed(&json!({"removed": false, "warning": "A checkout is still at the path."}))
        .unwrap_err();
    assert_eq!(
        kept,
        "[worktree_not_removed] A checkout is still at the path."
    );
}

#[test]
fn a_truncated_list_is_refused() {
    assert_eq!(whole(&result("worktree-list.json"), "worktrees"), Ok(()));
    assert_eq!(whole(&result("repo-list.json"), "repos"), Ok(()));
    let cut = json!({"worktrees": [{"id": "a"}], "totalCount": 250, "truncated": true});
    assert_eq!(
        whole(&cut, "worktrees").unwrap_err(),
        "[list_truncated] Orca listed 1 of 250 worktrees"
    );
    let cut = json!({"repos": [], "truncated": true});
    assert_eq!(
        whole(&cut, "repos").unwrap_err(),
        "[list_truncated] Orca listed only the first 0 repos"
    );
}

#[test]
fn an_agent_keeps_the_leaf_of_its_pane() {
    let all = agents(&result("agent-list.json"));
    assert_eq!(
        all[1].leaf.as_deref(),
        Some("cff81553-d8ae-41e9-b275-a1bbe6607b60")
    );
    let bare = json!({"agents": [{"kind": "terminal"}, {"kind": "terminal", "paneKey": "x"}]});
    assert!(agents(&bare).iter().all(|a| a.leaf.is_none()));
}

#[test]
fn terminals_are_found_by_the_leaf_of_their_pane() {
    let list = terminals(&result("terminal-list.json"));
    let claude = "11111111-1111-4111-8111-111111111111";
    let at = |leaf: &str| -> Vec<&str> {
        list.iter()
            .filter(|t| t.at(leaf))
            .map(|t| t.handle.as_str())
            .collect()
    };
    assert_eq!(at(claude), ["term_claude"]);
    assert!(at("99999999-9999-4999-8999-999999999999").is_empty());
    assert!(terminals(&json!({})).is_empty());
}

#[test]
fn an_orphaned_terminal_is_found_by_its_recorded_pane_key() {
    let list = json!({"terminals": [
        {"handle": "term_orphan", "tabId": "pty:p-1", "leafId": "pty:p-1",
         "recordedPaneKey": "tab-1:11111111-1111-4111-8111-111111111111", "orphaned": true},
        {"leafId": "no-handle"}
    ]});
    let rows = terminals(&list);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].handle, "term_orphan");
    assert!(rows[0].at("11111111-1111-4111-8111-111111111111"));
    assert!(rows[0].at("pty:p-1"));
}
