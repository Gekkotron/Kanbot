//! No child of `kanbot review` sees a secret it does not need (docs/BEHAVIOR.md, A.2.11):
//! git, the dependency install and the fixer run the PR's own code.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use super::run_in;
use crate::domain::provider::{Provider, Secret};
use crate::ext::cmd::{CmdOutput, CmdSpec};
use crate::ext::no_secrets::SECRET_ENV;
use crate::review::Mode;
use crate::review::testutil::Harness;

const KEY: &str = "gsk_secret";

/// The path after `flag` in a curl command line.
fn arg_after(spec: &CmdSpec, flag: &str) -> PathBuf {
    let i = spec.args.iter().position(|a| a == flag).expect(flag);
    PathBuf::from(&spec.args[i + 1])
}

/// A chat API reply carrying `verdict` (the reviewer's JSON) as the message content.
fn chat_reply(verdict: &str) -> String {
    serde_json::json!({"choices": [{"message": {"content": verdict}}]}).to_string()
}

#[test]
fn only_the_chat_api_call_authenticates_and_no_child_inherits_a_secret() {
    let mut h = Harness::new();
    h.cfg.reviewer = Provider::Groq;
    h.cfg.groq_key = Some(Secret::new(KEY));
    h.cfg.fixer = Provider::Claude;
    h.cfg.claude_bin = Some("/fake/claude".into());
    // The checkout has a lockfile, so the runner installs the PR's dependencies.
    let wt = h.run_dir().join("wt");
    std::fs::create_dir_all(&wt).unwrap();
    std::fs::write(wt.join("package.json"), "{}").unwrap();
    std::fs::write(wt.join("package-lock.json"), "{}").unwrap();
    h.fake.on("npm ci", CmdOutput::ok(""));
    // Groq finds a bug, then the re-review finds the fix clean.
    let verdicts = Arc::new(Mutex::new(vec![
        r#"{"findings":[]}"#.to_string(),
        r#"{"findings":[{"severity":"important","file":"a.rs","line":3,"summary":"boom"}]}"#
            .to_string(),
    ]));
    let auth = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&auth);
    h.fake.on_fn("curl", move |spec| {
        let cfg = std::fs::read_to_string(arg_after(spec, "-K")).unwrap_or_default();
        seen.lock().unwrap().push(cfg);
        let mut v = verdicts.lock().unwrap();
        let verdict = if v.len() > 1 {
            v.pop()
        } else {
            v.last().cloned()
        };
        std::fs::write(arg_after(spec, "-o"), chat_reply(&verdict.unwrap())).unwrap();
        CmdOutput::ok("200")
    });

    let code = run_in(
        &h.cfg,
        &*h.fake,
        &h.board,
        "T-001",
        Mode::Button,
        &h.run_dir(),
        &h.clock,
    );
    assert_eq!(code, 0, "{:?}", h.comments());

    // The flow ran what the threat model is about: install, fixer, git, chat API.
    assert_eq!(h.called("npm ci"), 1);
    assert!(h.called("git -C") > 0);
    let fixes = h
        .fake
        .specs()
        .into_iter()
        .filter(|s| s.program == "/fake/claude")
        .count();
    assert_eq!(fixes, 1, "{:?}", h.calls());

    // The key reached the API, through the curl config only.
    let auth = auth.lock().unwrap();
    assert_eq!(auth.len(), 2);
    assert!(
        auth.iter()
            .all(|c| c.contains(&format!("Authorization: Bearer {KEY}")))
    );
    for spec in h.fake.specs() {
        let line = spec.line();
        assert!(!line.contains(KEY), "key on a command line: {line}");
        assert!(
            spec.env.iter().all(|(_, v)| v != KEY),
            "key in the env of {line}"
        );
        // `gh` and git's fetch and push (they authenticate to `origin` as the configured
        // user) are the children handed the token on purpose.
        let remote = spec.program == "git"
            && (line.contains(" fetch origin ") || line.contains(" push --no-verify origin "));
        let allowed: &[&str] = if spec.program == "gh" || remote {
            &["GH_TOKEN"]
        } else {
            &[]
        };
        if remote {
            assert!(
                spec.env.iter().any(|(k, v)| k == "GH_TOKEN" && v == "tok"),
                "`{line}` must authenticate as the configured user"
            );
        }
        for name in SECRET_ENV {
            if !allowed.contains(&name) {
                assert!(!spec.may_pass(name), "{name} reaches `{line}`");
            }
        }
    }
    assert!(
        !h.run_dir().join("curl-1.cfg").exists(),
        "the config outlived the call"
    );
}
