use super::*;
use crate::ext::FakeCmd;
use crate::ext::cmd::CmdOutput;

const URL: &str = "https://github.com/o/r/pull/7";

fn gh(fake: &FakeCmd) -> Gh<'_> {
    Gh::new(fake, "/bin".into(), Some("bot".into()))
}

const PR_JSON: &str = r#"{"number":7,"state":"OPEN","isDraft":false,"headRefName":"feat/x","headRefOid":"abc1234def","baseRefName":"main","mergeable":"MERGEABLE","url":"u","files":[{"path":"a.rs"},{"path":"b/c.rs"}],"changedFiles":2}"#;

#[test]
fn the_token_comes_from_gh_auth_token_dash_u_and_is_reused() {
    let fake = FakeCmd::new();
    fake.once("gh auth token -u bot", CmdOutput::ok("tok\n"));
    fake.on("gh pr view", CmdOutput::ok(PR_JSON));
    let g = gh(&fake);
    assert_eq!(g.review_token().unwrap(), "tok");
    g.pr(URL).unwrap();
    let specs = fake.specs();
    assert_eq!(specs[0].line(), "gh auth token -u bot");
    let token_env = specs[1].env.iter().find(|(k, _)| k == "GH_TOKEN").unwrap();
    assert_eq!(token_env.1, "tok");
    assert_eq!(fake.calls().len(), 2);
}

#[test]
fn a_missing_token_is_an_error_naming_the_user() {
    let fake = FakeCmd::new();
    fake.once("gh auth token -u bot", CmdOutput::fail(1, "not logged in"));
    assert_eq!(
        gh(&fake).review_token().unwrap_err(),
        "no gh token for bot: not logged in"
    );
    let fake = FakeCmd::new();
    fake.once("gh auth token -u bot", CmdOutput::ok("  \n"));
    assert!(
        gh(&fake)
            .review_token()
            .unwrap_err()
            .starts_with("no gh token for bot")
    );
    let none = Gh::new(&fake, "/bin".into(), None);
    assert!(none.review_token().is_err());
}

#[test]
fn pr_view_reads_the_fields_the_review_needs() {
    let fake = FakeCmd::new();
    fake.on("gh pr view", CmdOutput::ok(PR_JSON));
    let pr = gh(&fake).pr(URL).unwrap();
    assert_eq!(
        fake.calls()[0],
        format!(
            "gh pr view {URL} --json number,state,isDraft,headRefName,headRefOid,baseRefName,mergeable,url,files,changedFiles"
        )
    );
    assert_eq!(
        (pr.number, pr.state.as_str(), pr.is_draft),
        (7, "OPEN", false)
    );
    assert_eq!(
        (pr.head_ref_name.as_str(), pr.head_ref_oid.as_str()),
        ("feat/x", "abc1234def")
    );
    assert_eq!(pr.files, ["a.rs", "b/c.rs"]);
    assert_eq!(pr.changed_files, 2);
}

#[test]
fn changed_files_falls_back_to_the_listed_count() {
    let fake = FakeCmd::new();
    fake.on(
        "gh pr view",
        CmdOutput::ok(r#"{"number":1,"state":"OPEN","files":[{"path":"a"}],"changedFiles":null}"#),
    );
    assert_eq!(gh(&fake).pr(URL).unwrap().changed_files, 1);
}

#[test]
fn view_errors_carry_the_command_and_stderr() {
    let fake = FakeCmd::new();
    fake.on("gh pr view", CmdOutput::fail(1, "not found"));
    assert_eq!(
        gh(&fake).pr(URL).unwrap_err(),
        "gh pr view failed: not found"
    );
}

#[test]
fn checks_are_read_even_on_a_failing_exit_code() {
    let fake = FakeCmd::new();
    fake.once(
        "gh pr checks",
        CmdOutput {
            code: Some(8),
            stdout: r#"[{"name":"ci","state":"PENDING","bucket":"pending"}]"#.into(),
            ..Default::default()
        },
    );
    fake.once(
        "gh pr checks",
        CmdOutput::fail(1, "no checks reported on the 'x' branch"),
    );
    fake.once(
        "gh pr checks",
        CmdOutput::fail(1, "HTTP 401: Bad credentials"),
    );
    let g = gh(&fake);
    assert_eq!(g.checks(URL).unwrap().len(), 1);
    assert_eq!(
        fake.calls()[0],
        format!("gh pr checks {URL} --json name,state,bucket,link")
    );
    assert!(g.checks(URL).unwrap().is_empty());
    assert_eq!(
        g.checks(URL).unwrap_err(),
        "gh pr checks failed (rc=1): HTTP 401: Bad credentials"
    );
}

#[test]
fn a_pending_check_github_left_in_progress_takes_its_rollup_conclusion() {
    let fake = FakeCmd::new();
    let link = "https://github.com/o/r/actions/runs/5/job/6";
    let checks = format!(
        r#"[{{"name":"browser","state":"IN_PROGRESS","bucket":"pending","link":"{link}"}},
            {{"name":"live","state":"IN_PROGRESS","bucket":"pending","link":"l2"}}]"#
    );
    fake.on(
        "gh pr checks",
        CmdOutput {
            code: Some(8),
            stdout: checks,
            ..Default::default()
        },
    );
    let rollup = format!(
        r#"{{"statusCheckRollup":[
            {{"name":"browser","status":"IN_PROGRESS","conclusion":"SUCCESS","completedAt":"2026-12-10T08:46:38Z","detailsUrl":"{link}"}},
            {{"name":"live","status":"IN_PROGRESS","conclusion":"","completedAt":"0001-01-01T00:00:00Z","detailsUrl":"l2"}}]}}"#
    );
    fake.on("gh pr view", CmdOutput::ok(&rollup));
    let got = gh(&fake).checks(URL).unwrap();
    assert_eq!(got[0]["bucket"], "pass");
    assert_eq!(got[1]["bucket"], "pending");
    assert_eq!(
        fake.calls()[1],
        format!("gh pr view {URL} --json statusCheckRollup")
    );
}

#[test]
fn the_rollup_is_read_only_for_pending_checks_and_its_failure_is_ignored() {
    let fake = FakeCmd::new();
    fake.once(
        "gh pr checks",
        CmdOutput::ok(r#"[{"name":"ci","state":"SUCCESS","bucket":"pass"}]"#),
    );
    fake.on(
        "gh pr checks",
        CmdOutput::ok(r#"[{"name":"ci","state":"PENDING","bucket":"pending"}]"#),
    );
    fake.once("gh pr view", CmdOutput::fail(1, "HTTP 500"));
    fake.on("gh pr view", CmdOutput::ok("not json"));
    let g = gh(&fake);
    g.checks(URL).unwrap();
    assert_eq!(fake.calls().len(), 1);
    assert_eq!(g.checks(URL).unwrap()[0]["bucket"], "pending");
    assert_eq!(g.checks(URL).unwrap()[0]["bucket"], "pending");
}

#[test]
fn a_job_is_read_from_the_actions_api_of_the_pr_repo() {
    let fake = FakeCmd::new();
    fake.on(
        "gh api repos/o/r/actions/jobs/55",
        CmdOutput::ok(r#"{"id":55,"runner_name":null,"steps":[]}"#),
    );
    fake.on(
        "gh api repos/o/r/actions/jobs/56",
        CmdOutput::fail(1, "HTTP 404"),
    );
    let g = gh(&fake);
    assert_eq!(g.job(URL, 55).unwrap()["id"], 55);
    assert_eq!(
        g.job(URL, 56).unwrap_err(),
        "gh api repos/o/r/actions/jobs/56 failed: HTTP 404"
    );
}

#[test]
fn one_run_is_rerun_or_cancelled_by_id() {
    let fake = FakeCmd::new();
    fake.on("gh run rerun", CmdOutput::ok(""));
    gh(&fake).rerun_run(URL, 48340145591).unwrap();
    assert_eq!(
        fake.calls(),
        ["gh run rerun 48340145591 --failed -R o/r".to_string()]
    );
    let fake = FakeCmd::new();
    fake.on(
        "gh run rerun",
        CmdOutput::fail(1, "run is still in progress"),
    );
    assert!(gh(&fake).rerun_run(URL, 1).is_err());
    let fake = FakeCmd::new();
    fake.on("gh run cancel", CmdOutput::ok(""));
    gh(&fake).cancel_run(URL, 48629362742).unwrap();
    assert_eq!(
        fake.calls(),
        ["gh run cancel 48629362742 -R o/r".to_string()]
    );
}

#[test]
fn reruns_target_bad_runs_of_the_head_commit_only() {
    let fake = FakeCmd::new();
    fake.on("gh pr view", CmdOutput::ok(PR_JSON));
    fake.on(
        "gh run list",
        CmdOutput::ok(
            r#"[{"databaseId":1,"conclusion":"failure","headSha":"abc1234def"},
                {"databaseId":2,"conclusion":"success","headSha":"abc1234def"},
                {"databaseId":3,"conclusion":"cancelled","headSha":"abc1234def"},
                {"databaseId":4,"conclusion":"failure","headSha":"old"}]"#,
        ),
    );
    fake.on("gh run rerun", CmdOutput::ok(""));
    gh(&fake).rerun_failed(URL).unwrap();
    let calls = fake.calls();
    assert!(calls.contains(
        &"gh run list -R o/r --branch feat/x --json databaseId,conclusion,headSha".to_string()
    ));
    assert!(calls.contains(&"gh run rerun 1 --failed -R o/r".to_string()));
    assert!(calls.contains(&"gh run rerun 3 --failed -R o/r".to_string()));
    assert_eq!(
        calls
            .iter()
            .filter(|c| c.starts_with("gh run rerun"))
            .count(),
        2
    );
}

#[test]
fn failed_logs_keep_the_last_1500_chars_of_each_run() {
    let fake = FakeCmd::new();
    fake.on("gh pr view", CmdOutput::ok(PR_JSON));
    fake.on(
        "gh run list",
        CmdOutput::ok(r#"[{"databaseId":9,"conclusion":"failure","headSha":"abc1234def"}]"#),
    );
    fake.on(
        "gh run view 9 --log-failed -R o/r",
        CmdOutput::ok(format!("{}END", "x".repeat(3000))),
    );
    let logs = gh(&fake).failed_logs(URL).unwrap();
    assert_eq!(logs.chars().count(), 1500);
    assert!(logs.ends_with("END"));
}

#[test]
fn failed_logs_are_plain_text() {
    let fake = FakeCmd::new();
    fake.on("gh pr view", CmdOutput::ok(PR_JSON));
    fake.on(
        "gh run list",
        CmdOutput::ok(r#"[{"databaseId":9,"conclusion":"failure","headSha":"abc1234def"}]"#),
    );
    fake.on(
        "gh run view 9 --log-failed -R o/r",
        CmdOutput::ok("test\tstep\t\u{1b}[31mFAIL\u{1b}[0m test_x\r\n"),
    );
    assert_eq!(
        gh(&fake).failed_logs(URL).unwrap(),
        "test\tstep\tFAIL test_x"
    );
}

#[test]
fn merge_methods_follow_the_repository_flags() {
    let fake = FakeCmd::new();
    fake.once(
        "gh api repos/o/r",
        CmdOutput::ok(r#"{"allow_merge_commit":false,"allow_squash_merge":true}"#),
    );
    fake.once("gh api repos/o/r", CmdOutput::ok(r#"{"name":"r"}"#));
    fake.once(
        "gh api repos/o/r",
        CmdOutput::ok(
            r#"{"allow_merge_commit":false,"allow_squash_merge":false,"allow_rebase_merge":true}"#,
        ),
    );
    let g = gh(&fake);
    assert_eq!(g.merge_methods(URL).unwrap(), ["squash"]);
    assert_eq!(g.merge_methods(URL).unwrap(), ["merge", "squash"]);
    assert!(g.merge_methods(URL).unwrap().is_empty());
}

#[test]
fn merge_pins_the_reviewed_commit_and_classifies_failures() {
    let fake = FakeCmd::new();
    fake.once("gh pr merge", CmdOutput::ok("merged"));
    fake.once(
        "gh pr merge",
        CmdOutput::fail(
            1,
            "Head branch was modified. Review and try the merge again.",
        ),
    );
    fake.once("gh pr merge", CmdOutput::fail(1, "not mergeable"));
    let g = gh(&fake);
    assert_eq!(g.merge(URL, "squash", "abc").unwrap(), MergeOutcome::Merged);
    assert_eq!(
        fake.calls()[0],
        format!("gh pr merge {URL} --squash --match-head-commit abc")
    );
    assert!(matches!(
        g.merge(URL, "merge", "abc").unwrap(),
        MergeOutcome::HeadMoved(_)
    ));
    assert_eq!(
        g.merge(URL, "merge", "abc").unwrap(),
        MergeOutcome::Refused("not mergeable".into())
    );
    assert!(matches!(
        g.merge(URL, "rebase", "abc").unwrap(),
        MergeOutcome::Refused(_)
    ));
    assert_eq!(fake.calls().len(), 3);
}

const TLS: &str = r#"Post "https://api.github.com/graphql": net/http: TLS handshake timeout"#;

fn quick(fake: &FakeCmd) -> Gh<'_> {
    gh(fake).with_net_pauses(vec![std::time::Duration::ZERO; 2])
}

#[test]
fn a_network_error_is_tried_again_and_the_answer_used() {
    let fake = FakeCmd::new();
    fake.once("gh pr view", CmdOutput::fail(1, TLS));
    fake.on("gh pr view", CmdOutput::ok(PR_JSON));
    fake.once("gh pr checks", CmdOutput::fail(1, "HTTP 502: Bad Gateway"));
    fake.on("gh pr checks", CmdOutput::ok("[]"));
    let g = quick(&fake);
    assert_eq!(g.pr(URL).unwrap().number, 7);
    assert!(g.checks(URL).unwrap().is_empty());
    assert_eq!(fake.calls().len(), 4);
}

#[test]
fn a_network_error_that_lasts_fails_after_two_retries() {
    let fake = FakeCmd::new();
    fake.on("gh pr view", CmdOutput::fail(1, TLS));
    let err = quick(&fake).pr(URL).unwrap_err();
    assert_eq!(err, format!("gh pr view failed: {TLS}"));
    assert_eq!(fake.calls().len(), 3);
}

#[test]
fn other_failures_and_pending_checks_are_not_tried_again() {
    let fake = FakeCmd::new();
    fake.on(
        "gh pr view",
        CmdOutput::fail(1, "GraphQL: Could not resolve"),
    );
    let pending = r#"[{"name":"t","state":"PENDING","bucket":"pending","link":""}]"#;
    fake.on(
        "gh pr checks",
        CmdOutput {
            code: Some(8),
            stdout: pending.into(),
            ..Default::default()
        },
    );
    let g = quick(&fake);
    assert!(g.pr(URL).is_err());
    assert_eq!(g.checks(URL).unwrap().len(), 1);
    // the pending check reads the rollup once, which fails the same way
    assert_eq!(fake.calls().len(), 3);
}

#[test]
fn a_merge_is_never_sent_twice() {
    let fake = FakeCmd::new();
    fake.on("gh pr merge", CmdOutput::fail(1, TLS));
    let out = quick(&fake).merge(URL, "merge", "abc").unwrap();
    assert_eq!(out, MergeOutcome::Refused(TLS.into()));
    assert_eq!(fake.calls().len(), 1);
}

#[test]
fn the_board_sweeps_do_not_retry_a_network_error() {
    let fake = FakeCmd::new();
    fake.on("gh pr checks", CmdOutput::fail(1, TLS));
    assert!(gh(&fake).checks(URL).is_err());
    assert_eq!(fake.calls().len(), 1);
}
