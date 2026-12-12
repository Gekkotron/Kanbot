use super::*;
use crate::domain::provider::Provider;
use crate::ext::FakeCmd;
use serde_json::json;

#[test]
fn workspace_walk_finds_items_and_primary_projects() {
    let data = json!({"projects": [{"items": [
        {"id": "w1", "project_id": "p1", "path": "/repo", "is_primary": true},
        {"id": "w2", "project_id": "p1", "path": "/repo-wt", "worktree": "wt"},
        {"id": "w3", "path": "/nope"}
    ]}]});
    assert_eq!(workspace_items(&data).len(), 2);
    let primaries = primary_projects(&data, |p| format!("real{p}"));
    assert_eq!(primaries.len(), 1);
    assert_eq!(primaries["real/repo"], "p1");
}

#[test]
fn created_answer_is_searched_for_path_and_target() {
    let data = json!({"response": {"worktree": {"path": "/wt/abc"},
        "agent": {"stable_target_id": "terminal:1"}}});
    assert_eq!(
        parse_created(&data),
        (Some("/wt/abc".into()), Some("terminal:1".into()))
    );
    assert_eq!(parse_created(&json!({"ok": true})), (None, None));
    let relative = json!({"path": "rel"});
    assert_eq!(parse_created(&relative).0, None);
}

#[test]
fn agent_call_builds_the_a4_command_line() {
    let fake = FakeCmd::new();
    fake.on(
        "/bin/se agents list",
        CmdOutput::ok(r#"{"response":{"agents":[{"state":"idle","provider_key":"claude","stable_target_id":"t:1"}]}}"#),
    );
    let se = Se::new(&fake, Path::new("/bin/se"));
    let a = se
        .agent("/wt", Some("t:1"), None, Provider::Claude)
        .unwrap()
        .unwrap();
    assert_eq!(a.state, "idle");
    assert_eq!(
        fake.calls(),
        ["/bin/se agents list --worktree /wt --output json"]
    );
    let spec = &fake.specs()[0];
    assert!(
        spec.env
            .iter()
            .any(|(k, v)| k == "PATH" && v.to_string_lossy().starts_with("/bin:"))
    );
}

#[test]
fn not_found_means_no_agent_other_failures_are_errors() {
    let fake = FakeCmd::new();
    fake.once(
        "/bin/se agents list",
        CmdOutput {
            code: Some(1),
            stdout: r#"{"error":{"code":"not_found","message":"no workspace"}}"#.into(),
            ..Default::default()
        },
    );
    fake.once("/bin/se agents list", CmdOutput::fail(2, "boom"));
    fake.once("/bin/se agents list", CmdOutput::ok("[1]"));
    let se = Se::new(&fake, Path::new("/bin/se"));
    assert_eq!(se.agent("/wt", None, None, Provider::Claude), Ok(None));
    assert_eq!(
        se.agent("/wt", None, None, Provider::Claude).unwrap_err(),
        "se agents list failed (2): boom"
    );
    assert_eq!(
        se.agent("/wt", None, None, Provider::Claude).unwrap_err(),
        "se returned non-JSON output"
    );
}

#[test]
fn read_send_and_probe_command_lines() {
    let fake = FakeCmd::new();
    fake.on(
        "/bin/se agent read",
        CmdOutput::ok(r#"{"response":{"targets":[{"messages":[{"text":"a"},{"text":"last"}]}]}}"#),
    );
    fake.on("/bin/se agent send", CmdOutput::ok("{}"));
    fake.on("/bin/se agents list", CmdOutput::fail(1, "x"));
    let se = Se::new(&fake, Path::new("/bin/se"));
    assert_eq!(se.last_text("/wt", "t:1").unwrap().as_deref(), Some("last"));
    assert!(se.send("/wt", "t:1", "hello there").unwrap());
    assert!(
        se.probe(Path::new("/root"))
            .unwrap_err()
            .starts_with("se gave no JSON (exit 1)")
    );
    assert_eq!(
        fake.calls(),
        [
            "/bin/se agent read --worktree /wt --to id:t:1 --last 1 --output json",
            "/bin/se agent send --worktree /wt --to id:t:1 --prompt hello there --output json",
            "/bin/se agents list --worktree /root --output json",
        ]
    );
}

#[test]
fn worktree_commands_use_json_flag_and_report_failures() {
    let fake = FakeCmd::new();
    fake.on("/bin/se worktree delete w1", CmdOutput::ok("{}"));
    fake.on(
        "/bin/se worktree close w1",
        CmdOutput {
            code: Some(3),
            stdout: r#"{"error":{"code":"dirty","message":"has changes"}}"#.into(),
            ..Default::default()
        },
    );
    fake.on(
        "/bin/se worktree create",
        CmdOutput::ok(r#"{"path":"/wt"}"#),
    );
    fake.missing("/bin/se workspace");
    let se = Se::new(&fake, Path::new("/bin/se"));
    se.worktree_delete("w1").unwrap();
    assert_eq!(
        se.worktree_close("w1").unwrap_err(),
        "se worktree close failed (3): has changes"
    );
    se.worktree_create("ws1", "p1", "T-1 Title", "kb-t-1-title")
        .unwrap();
    assert!(
        se.workspace_list(WORKTREE_TIMEOUT)
            .unwrap_err()
            .starts_with("se not runnable")
    );
    assert_eq!(
        fake.calls(),
        [
            "/bin/se worktree delete w1 --json",
            "/bin/se worktree close w1 --json",
            "/bin/se worktree create --workspace ws1 --project p1 --label T-1 Title --worktree-name kb-t-1-title --background --json",
            "/bin/se workspace list --json",
        ]
    );
}

#[test]
fn layout_run_tabs_launches_the_agent_in_an_existing_worktree() {
    let fake = FakeCmd::new();
    fake.on(
        "/bin/se layout run tabs --worktree /wt/a",
        CmdOutput::ok(r#"{"response":{"stable_target_id":"t:1"}}"#),
    );
    fake.on(
        "/bin/se layout run tabs --worktree /wt/b",
        CmdOutput::fail(2, "no such tab"),
    );
    let se = Se::new(&fake, Path::new("/bin/se"));
    let ok = se
        .layout_run_tabs("/wt/a", Provider::Claude, None, "T-1 Title", "Do the thing")
        .unwrap();
    assert_eq!(parse_created(&ok).1.as_deref(), Some("t:1"));
    assert_eq!(
        se.layout_run_tabs("/wt/b", Provider::Claude, None, "T-1 Title", "Do the thing")
            .unwrap_err(),
        "se layout run failed (2): no such tab"
    );
    assert_eq!(
        fake.calls()[0],
        "/bin/se layout run tabs --worktree /wt/a --provider claude --label T-1 Title \
         --prompt Do the thing --output json"
    );
}

#[test]
fn layout_run_tabs_passes_the_model_when_there_is_one() {
    let fake = FakeCmd::new();
    fake.on(
        "/bin/se layout run tabs",
        CmdOutput::ok(r#"{"response":{"stable_target_id":"t:1"}}"#),
    );
    let se = Se::new(&fake, Path::new("/bin/se"));
    se.layout_run_tabs(
        "/wt/a",
        Provider::Claude,
        Some("haiku"),
        "T-1 Title",
        "Do it",
    )
    .unwrap();
    assert_eq!(
        fake.calls(),
        [
            "/bin/se chat providers --json",
            "/bin/se layout run tabs --worktree /wt/a --provider claude --model haiku \
             --label T-1 Title --prompt Do it --output json"
        ],
        "a catalog that cannot be read passes the model through"
    );
}

const PROVIDERS: &str = r#"{"kind":"providers","providers":[{"provider_key":"claude",
    "models":[{"id":"claude-opus-5-5"},{"id":"claude-haiku-5-5"},{"id":"claude-haiku-4-5"}]}]}"#;

fn launch_on(model: &str) -> String {
    let fake = FakeCmd::new();
    fake.on("/bin/se chat providers", CmdOutput::ok(PROVIDERS));
    fake.on(
        "/bin/se layout run tabs",
        CmdOutput::ok(r#"{"response":{"stable_target_id":"t:1"}}"#),
    );
    let se = Se::new(&fake, Path::new("/bin/se"));
    se.layout_run_tabs("/wt/a", Provider::Claude, Some(model), "T-1 Title", "Do it")
        .unwrap();
    fake.calls().pop().unwrap()
}

#[test]
fn layout_run_tabs_maps_an_alias_to_the_newest_catalog_id() {
    assert_eq!(
        launch_on("haiku"),
        "/bin/se layout run tabs --worktree /wt/a --provider claude \
         --model claude-haiku-5-5 --label T-1 Title --prompt Do it --output json"
    );
    assert!(launch_on("claude-haiku-4-5").contains(" --model claude-haiku-4-5 "));
}

#[test]
fn layout_run_tabs_drops_a_model_the_catalog_does_not_list() {
    assert_eq!(
        launch_on("sonnet"),
        "/bin/se layout run tabs --worktree /wt/a --provider claude \
         --label T-1 Title --prompt Do it --output json"
    );
}

#[test]
fn layout_run_tabs_without_a_model_does_not_read_the_catalog() {
    let fake = FakeCmd::new();
    fake.on(
        "/bin/se layout run tabs",
        CmdOutput::ok(r#"{"response":{"stable_target_id":"t:1"}}"#),
    );
    let se = Se::new(&fake, Path::new("/bin/se"));
    se.layout_run_tabs("/wt/a", Provider::Claude, None, "T-1 Title", "Do it")
        .unwrap();
    assert_eq!(fake.calls().len(), 1);
}

#[test]
fn refusals_are_forbidden_permission_unavailable_not_exit_3() {
    assert!(is_refusal(
        "se worktree create failed (3): se worktree create must run from a verified \
         super.engineering-launched agent session (forbidden)"
    ));
    assert!(!is_refusal(
        "se worktree create failed (3): worktree name 'kb-t-1-x' already exists; open the \
         existing worktree with `se worktree open PATH` instead of creating another one (conflict)"
    ));
    assert!(is_refusal(
        "se x failed (1): must run from a session (Forbidden)"
    ));
    assert!(is_refusal("se x failed (1): permission denied"));
    assert!(is_refusal("se x failed (1): service unavailable"));
    assert!(!is_refusal("se worktree create failed (1): name taken"));
    assert!(!is_refusal("se worktree create failed (30): x"));
}

#[test]
fn socket_and_connection_errors_are_transient() {
    assert!(is_transient(
        "se workspace list failed (4): could not configure socket: Invalid argument (os error 22)"
    ));
    assert!(is_transient(
        "se worktree delete failed (4): could not verify app instance"
    ));
    assert!(is_transient(
        "se worktree close failed (1): Connection refused"
    ));
    assert!(is_transient("se workspace list failed (signal): timed out"));
    assert!(!is_transient(
        "se worktree delete failed (2): worktree has uncommitted changes"
    ));
    assert!(!is_transient("se not runnable (No such file or directory)"));
}

#[test]
fn transport_errors_of_se_mean_it_is_unreachable() {
    assert!(is_unreachable(
        "se agents list failed (4): could not verify app instance PID 1: could not read response headers"
    ));
    assert!(is_unreachable(
        "se agent read failed (4): could not configure socket: Invalid argument (os error 22)"
    ));
    assert!(is_unreachable("se agents list failed (signal): timed out"));
    assert!(is_unreachable(
        "se not runnable (No such file or directory)"
    ));
    assert!(!is_unreachable("se agents list failed (2): unknown agent"));
    assert!(!is_unreachable("gh pr view failed: timed out"));
}

#[test]
fn se_is_still_down_only_when_the_probe_fails_with_a_transport_error() {
    let root = Path::new("/root");
    let down = |out: Option<CmdOutput>| {
        let fake = FakeCmd::new();
        match out {
            Some(o) => fake.on("/bin/se agents list --worktree /root", o),
            None => fake.missing("/bin/se"),
        };
        Se::new(&fake, Path::new("/bin/se")).still_down(root)
    };
    // answers: the failure was about one card
    assert!(!down(Some(CmdOutput::ok("{}"))));
    assert!(!down(Some(CmdOutput {
        code: Some(2),
        stdout: r#"{"error":{"code":"not_found","message":"no workspace"}}"#.into(),
        ..Default::default()
    })));
    // the app's instance check fails, the probe times out, or `se` does not run
    assert!(down(Some(CmdOutput {
        code: Some(4),
        stdout: r#"{"error":{"code":"transport","message":"could not verify app instance PID 7"}}"#
            .into(),
        ..Default::default()
    })));
    assert!(down(Some(CmdOutput {
        code: None,
        timed_out: true,
        ..Default::default()
    })));
    assert!(down(None));
}

#[test]
fn only_a_call_that_ran_out_of_time_is_a_timeout() {
    assert!(is_timeout("se layout run failed (signal): timed out"));
    // `se` itself saying something timed out did not start anything: transient, retried.
    for own in [
        "se layout run failed (1): Operation Timed Out",
        "se layout run failed (4): connection timed out",
        "se layout run failed (4): timed out",
    ] {
        assert!(!is_timeout(own), "{own}");
        assert!(is_transient(own), "{own}");
    }
    assert!(!is_timeout(
        "se layout run failed (4): could not configure socket: Invalid argument (os error 22)"
    ));
    assert!(!is_timeout("se layout run failed (1): connection reset"));
}

#[test]
fn kanbots_own_kill_reads_as_a_timeout_whatever_the_exit_code() {
    for code in [None, Some(143)] {
        let fake = FakeCmd::new();
        fake.on(
            "/bin/se layout run",
            CmdOutput {
                code,
                stderr: "connection refused".into(),
                timed_out: true,
                ..Default::default()
            },
        );
        let se = Se::new(&fake, Path::new("/bin/se"));
        let err = se
            .layout_run_tabs("/wt", Provider::Claude, None, "T-1 x", "go")
            .unwrap_err();
        assert_eq!(err, "se layout run failed (signal): timed out", "{code:?}");
        assert!(is_timeout(&err));
    }
}

#[test]
fn agents_lists_every_agent_of_a_worktree() {
    let fake = FakeCmd::new();
    fake.on(
        "/bin/se agents list",
        CmdOutput::ok(r#"{"response":{"agents":[{"state":"exited","provider_key":"claude"},{"state":"idle","provider_key":"claude"}]}}"#),
    );
    let se = Se::new(&fake, Path::new("/bin/se"));
    let all = se.agents("/wt").unwrap().unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].state, "exited");
    let gone = FakeCmd::new();
    gone.on(
        "/bin/se agents list",
        CmdOutput {
            code: Some(1),
            stdout: r#"{"error":{"code":"not_found"}}"#.into(),
            ..Default::default()
        },
    );
    assert_eq!(Se::new(&gone, Path::new("/bin/se")).agents("/wt"), Ok(None));
}

fn launch_argv(provider: Provider, model: Option<&str>, catalog: &str) -> Vec<String> {
    let fake = FakeCmd::new();
    fake.on("/bin/se chat providers", CmdOutput::ok(catalog));
    fake.on(
        "/bin/se layout run tabs",
        CmdOutput::ok(r#"{"response":{"stable_target_id":"t:1"}}"#),
    );
    let se = Se::new(&fake, Path::new("/bin/se"));
    se.layout_run_tabs("/wt/a", provider, model, "T-1 x", "brief")
        .unwrap();
    fake.calls()
}

#[test]
fn launch_passes_the_provider() {
    let calls = launch_argv(Provider::Codex, None, PROVIDERS);
    let line = calls.last().unwrap();
    assert!(line.contains("--provider codex"), "{line}");
    assert!(!line.contains("--model"), "{line}");
}

#[test]
fn gemini_model_passes_through_without_catalog() {
    let calls = launch_argv(Provider::Gemini, Some("gemini-2.5-pro"), PROVIDERS);
    let line = calls.last().unwrap();
    assert!(line.contains("--provider gemini"), "{line}");
    assert!(line.contains("--model gemini-2.5-pro"), "{line}");
}

#[test]
fn last_text_reads_the_screen_fallback() {
    let fixture = include_str!("fixtures/se_read_screen.json");
    let fake = FakeCmd::new();
    fake.on("/bin/se agent read", CmdOutput::ok(fixture));
    let se = Se::new(&fake, Path::new("/bin/se"));
    let text = se.last_text("/wt", "t1").unwrap().unwrap();
    assert!(text.contains("QUESTION FOR HUMAN:\nWhich one?"), "{text}");
    let object = r#"{"response":{"targets":[{"screen":{"text":"on screen"}}]}}"#;
    let fake = FakeCmd::new();
    fake.on("/bin/se agent read", CmdOutput::ok(object));
    let se = Se::new(&fake, Path::new("/bin/se"));
    assert_eq!(
        se.last_text("/wt", "t1").unwrap().as_deref(),
        Some("on screen")
    );
}

#[test]
fn agent_lookup_filters_on_the_provider() {
    let list = r#"{"response":{"agents":[
        {"state":"idle","provider_key":"claude","stable_target_id":"c","label":"T-1 a"},
        {"state":"idle","provider_key":"codex","stable_target_id":"x","label":"T-1 a"}]}}"#;
    let fake = FakeCmd::new();
    fake.on("/bin/se agents list", CmdOutput::ok(list));
    let se = Se::new(&fake, Path::new("/bin/se"));
    let found = se
        .agent("/wt", None, Some("T-1 a"), Provider::Codex)
        .unwrap()
        .unwrap();
    assert_eq!(found.stable_target_id.as_deref(), Some("x"));
}

#[test]
fn provider_refusals_are_not_enabled_or_not_installed() {
    assert!(provider_refusal(
        "se layout run tabs failed (3): provider 'gemini' is not enabled for this workspace (validation_failed)"
    ));
    assert!(provider_refusal(
        "se layout run tabs failed (3): provider 'codex' is not installed"
    ));
    // Other tools' words are not a provider refusal.
    assert!(!provider_refusal("git: command is not installed"));
    assert!(!provider_refusal(
        "hook 'x' is not enabled for this workspace"
    ));
    assert!(!provider_refusal("codex is not installed"));
    assert!(!provider_refusal(
        "se layout run tabs failed (1): no capacity"
    ));
    assert!(!provider_refusal("forbidden"));
}
