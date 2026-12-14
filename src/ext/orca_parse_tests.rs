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
    let repos = repos(&result("repo-list.json"));
    assert_eq!(repos, vec![("/srv/repo".to_string(), "repo-1".to_string())]);
}

#[test]
fn the_repo_and_worktree_lists_give_the_inventory() {
    let inv = inventory(&result("repo-list.json"), &result("worktree-list.json"));
    assert_eq!(inv.primaries, vec![("/srv/repo".into(), "repo-1".into())]);
    let meta = &inv.meta["repo-1"];
    assert_eq!(meta.workspace_id.as_deref(), Some("repo-1"));
    assert_eq!(meta.blank_worktree_creation.as_deref(), Some("available"));
    assert_eq!(inv.items.len(), 3);
    assert_eq!(
        inv.items[1],
        WorktreeItem {
            id: "repo-1::/srv/wt/kb-t-1-x".into(),
            project_id: "repo-1".into(),
            path: "/srv/wt/kb-t-1-x".into(),
            worktree: "kb-t-1-x".into(),
            is_primary: false,
            // `orca worktree list` has no counts and no PR state: the cleanup closes, never
            // deletes, a worktree it cannot prove clean.
            uncommitted: None,
            unpushed: None,
            pr_state: None,
        }
    );
    assert!(inv.items[0].is_primary);
    assert_eq!(inv.items[0].worktree, "");
    let found = inv.find_worktree("repo-1", "kb-t-1-x").unwrap();
    assert_eq!(found.path, "/srv/wt/kb-t-1-x");
    assert_eq!(found.branch.as_deref(), Some("kb-t-1-x"));
    // No display name: the folder's name; no branch (detached): none.
    let detached = inv.find_worktree("repo-1", "detached").unwrap();
    assert_eq!(detached.branch, None);
    assert_eq!(inv.find_worktree("repo-1", "repo"), None);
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
    assert_eq!(all.len(), 4);
    assert_eq!(
        all[0].agent,
        Agent {
            state: "idle".into(),
            stable_target_id: Some("3540ecf3-47c3-4876-b825-81bf5d6b3595".into()),
            provider_key: Some("claude".into()),
            label: Some("T-1 x".into()),
        }
    );
    assert!(all[0].terminal);
    // A terminal agent has no id until it reports to Orca.
    assert_eq!(all[1].agent.stable_target_id, None);
    assert_eq!(all[1].agent.state, "working");
    assert!(!all[2].terminal);
    assert_eq!(all[2].agent.state, "waiting for approval");
    assert_eq!(all[3].agent.state, "waiting for approval");
    assert_eq!(all[3].agent.label, None);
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
        Some("QUESTION FOR HUMAN: A or B?")
    );
    // The newest message is the person's: the agent has not answered yet.
    assert_eq!(last_text(&result("agent-read-user-last.json")), None);
    assert_eq!(last_text(&json!({"entries": []})), None);
}

#[test]
fn a_created_worktree_gives_its_path() {
    let made = created_worktree(&result("worktree-create.json"));
    assert_eq!(made.path.as_deref(), Some("/srv/wt/kb-t-2-y"));
    assert_eq!(made.target, None);
    assert_eq!(created_worktree(&json!({})).path, None);
}

#[test]
fn a_chat_launch_gives_its_session_a_terminal_launch_none() {
    let chat = launched(&result("agent-launch-chat.json"));
    assert_eq!(chat.target.as_deref(), Some("chat-0003"));
    assert_eq!(chat.path.as_deref(), Some("/srv/wt/kb-t-1-x"));
    let term = launched(&result("agent-launch-terminal.json"));
    assert_eq!(term.target, None);
    assert_eq!(term.path.as_deref(), Some("/srv/wt/kb-t-1-x"));
}

#[test]
fn the_model_catalog_lists_ids() {
    let ids = models(&result("agent-models.json"));
    assert_eq!(ids.len(), 4);
    assert_eq!(ids[1], "claude-opus-5-5");
}

#[test]
fn a_removal_must_say_removed() {
    assert_eq!(removed(&result("worktree-rm.json")), Ok(()));
    let running = removed(&result("worktree-rm-removing.json")).unwrap_err();
    assert!(
        running.starts_with("[worktree_removal_in_progress]"),
        "{running}"
    );
    let kept = removed(&result("worktree-rm-kept.json")).unwrap_err();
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
        all[0].leaf.as_deref(),
        Some("11111111-1111-4111-8111-111111111111")
    );
    let bare = json!({"agents": [{"kind": "terminal"}, {"kind": "terminal", "paneKey": "x"}]});
    assert!(agents(&bare).iter().all(|a| a.leaf.is_none()));
}

#[test]
fn terminals_are_found_by_the_leaf_of_their_pane() {
    let list = result("terminal-list.json");
    let claude = "11111111-1111-4111-8111-111111111111";
    assert_eq!(terminals_at(&list, &[claude]), ["term_claude"]);
    let none: [&str; 0] = [];
    assert_eq!(
        terminals_at(&list, &["99999999-9999-4999-8999-999999999999"]),
        none
    );
    assert_eq!(terminals_at(&json!({}), &[claude]), none);
}
