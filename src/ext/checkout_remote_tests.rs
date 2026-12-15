//! The calls that reach `origin` (fetch, push): their token and pinned command-line config.

use super::tests::git;
use super::*;
use crate::ext::FakeCmd;

fn env_of(spec: &CmdSpec, key: &str) -> Option<String> {
    spec.env
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.to_string_lossy().into_owned())
}

/// The command-line config (`GIT_CONFIG_COUNT`, `GIT_CONFIG_KEY_<n>`, `GIT_CONFIG_VALUE_<n>`)
/// a spec carries, in order.
fn command_line_config(spec: &CmdSpec) -> Vec<(String, String)> {
    let count: usize = env_of(spec, "GIT_CONFIG_COUNT").map_or(0, |c| c.parse().unwrap());
    (0..count)
        .map(|i| {
            let key = env_of(spec, &format!("GIT_CONFIG_KEY_{i}")).unwrap();
            (key, env_of(spec, &format!("GIT_CONFIG_VALUE_{i}")).unwrap())
        })
        .collect()
}

#[test]
fn fetch_and_push_pin_every_command_the_repo_config_could_run_with_the_token() {
    let fake = FakeCmd::new();
    fake.on("", CmdOutput::ok(""));
    let g = git(&fake).with_token("tok");
    let (repo, wt) = (Path::new("/repo"), Path::new("/wt"));
    g.checkout(repo, "feat/x").unwrap();
    g.refresh(wt, "feat/x").unwrap();
    g.start_merge(wt, "main").unwrap();
    let (ok, _) = g.push(wt, "feat/x");
    assert!(ok);
    let remote: Vec<CmdSpec> = fake
        .specs()
        .into_iter()
        .filter(|s| {
            let line = s.line();
            line.contains(" fetch origin ") || line.contains(" push --no-verify origin ")
        })
        .collect();
    assert_eq!(remote.len(), 4, "{:?}", fake.calls());
    for spec in &remote {
        let line = spec.line();
        assert_eq!(env_of(spec, "GH_TOKEN").as_deref(), Some("tok"), "{line}");
        // Command-line config is read after the repo's config, so it wins, and it reaches
        // git's own children.
        let pinned: Vec<(&str, &str)> = vec![
            // No repo hook: `reference-transaction`, `pre-auto-gc`, `pre-push`.
            ("core.hooksPath", "/dev/null"),
            // The empty value drops every helper read before it, the repo's own and the
            // URL-scoped ones included; then gh's helper is the only one asked or told.
            ("credential.helper", ""),
            ("credential.helper", "!gh auth git-credential"),
            // No repo-chosen program for a password prompt or an SSH origin: the user's
            // own (`RemoteTools`), here the defaults.
            ("core.askPass", ""),
            ("core.sshCommand", "ssh"),
            // Transports that run a local program the repo's config picks: `ext::<cmd>`,
            // a local path's `remote.<name>.uploadpack` / `receivepack` (multi-valued, the
            // repo's comes first, so it cannot be pinned), `git://`'s `core.gitProxy`.
            ("protocol.ext.allow", "never"),
            ("protocol.file.allow", "never"),
            ("protocol.git.allow", "never"),
            // Local programs a fetch runs outside the transport: the fsmonitor hook (the
            // fetch reads the index for its submodule check), the alternates' ref lister
            // (once `objects/info/alternates` is written), and no submodule fetch at all.
            ("core.fsmonitor", "false"),
            ("core.alternateRefsCommand", "true"),
            ("fetch.recurseSubmodules", "false"),
            // No auto-maintenance after a fetch: its `gc --auto` can run a cruft repack,
            // which runs every `gc.recentObjectsHook` (multi-valued, so not pinnable).
            ("maintenance.auto", "false"),
        ];
        let pinned: Vec<(String, String)> = pinned
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        assert_eq!(command_line_config(spec), pinned, "{line}");
    }
}

/// A runner environment read from `vars`.
fn runner_env(vars: &[(&str, &str)]) -> RunnerEnv {
    RunnerEnv::read(|key| {
        vars.iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v.to_string())
    })
}

#[test]
fn fetch_and_push_pin_the_users_own_ssh_command_and_password_prompt() {
    let fake = FakeCmd::new();
    fake.on(
        "git config --global --includes --get core.sshCommand",
        CmdOutput::ok("ssh -i ~/.ssh/work_key\n"),
    );
    fake.on("git config", CmdOutput::fail(1, ""));
    fake.on("", CmdOutput::ok(""));
    let env = runner_env(&[("SSH_ASKPASS", "/opt/askpass")]);
    let g = git(&fake).with_token("tok").with_runner_env(env);
    g.checkout(Path::new("/repo"), "feat/x").unwrap();
    g.push(Path::new("/wt"), "feat/x");
    let specs = fake.specs();
    // Read once, in the repo of the first call that reaches `origin` (the checkout's
    // fetch), so a global `includeIf "gitdir:..."` matches it as it does in the fetch.
    let reads: Vec<&CmdSpec> = specs
        .iter()
        .filter(|s| s.line().starts_with("git config "))
        .collect();
    // The global sshCommand is found, so only askPass reaches the system file.
    assert_eq!(reads.len(), 3, "{:?}", fake.calls());
    assert!(
        reads
            .iter()
            .all(|s| s.cwd.as_deref() == Some(Path::new("/repo")))
    );
    let remote: Vec<&CmdSpec> = specs
        .iter()
        .filter(|s| s.line().contains(" origin "))
        .collect();
    assert_eq!(remote.len(), 2, "{:?}", fake.calls());
    for spec in remote {
        let config = command_line_config(spec);
        let get = |key: &str| -> Vec<&str> {
            config
                .iter()
                .filter(|(k, _)| k == key)
                .map(|(_, v)| v.as_str())
                .collect()
        };
        assert_eq!(get("core.sshCommand"), ["ssh -i ~/.ssh/work_key"]);
        assert_eq!(get("core.askPass"), ["/opt/askpass"]);
        assert_eq!(config.len(), 12);
    }
}

#[test]
fn fetch_and_push_keep_the_runners_own_command_line_config_before_the_pinned() {
    let fake = FakeCmd::new();
    fake.on("git config", CmdOutput::fail(1, ""));
    fake.on("", CmdOutput::ok(""));
    let env = runner_env(&[
        ("GIT_CONFIG_COUNT", "2"),
        ("GIT_CONFIG_KEY_0", "http.proxy"),
        ("GIT_CONFIG_VALUE_0", "http://proxy:3128"),
        ("GIT_CONFIG_KEY_1", "core.hooksPath"),
        ("GIT_CONFIG_VALUE_1", "/opt/hooks"),
    ]);
    let g = git(&fake).with_token("tok").with_runner_env(env);
    g.checkout(Path::new("/repo"), "feat/x").unwrap();
    g.push(Path::new("/wt"), "feat/x");
    let remote: Vec<CmdSpec> = fake
        .specs()
        .into_iter()
        .filter(|s| s.line().contains(" origin "))
        .collect();
    assert_eq!(remote.len(), 2, "{:?}", fake.calls());
    for spec in &remote {
        assert_eq!(env_of(spec, "GIT_CONFIG_COUNT").as_deref(), Some("14"));
        let config = command_line_config(spec);
        // The runner's own entries first and unchanged, then the pinned ones, which git
        // reads last, so `core.hooksPath=/dev/null` still wins.
        assert_eq!(
            config[..3],
            [
                ("http.proxy".to_string(), "http://proxy:3128".to_string()),
                ("core.hooksPath".to_string(), "/opt/hooks".to_string()),
                ("core.hooksPath".to_string(), "/dev/null".to_string()),
            ]
        );
        assert_eq!(config.len(), 14);
    }
}

#[test]
fn local_git_calls_keep_the_repo_config() {
    let fake = FakeCmd::new();
    fake.on("", CmdOutput::ok(""));
    let g = git(&fake).with_token("tok");
    g.head_sha(Path::new("/wt")).unwrap();
    assert_eq!(env_of(&fake.specs()[0], "GIT_CONFIG_COUNT"), None);
}

#[test]
fn only_the_calls_that_reach_origin_carry_the_token() {
    let fake = FakeCmd::new();
    fake.on("", CmdOutput::ok(""));
    let g = git(&fake).with_token("tok");
    let (repo, wt) = (Path::new("/repo"), Path::new("/wt"));
    g.checkout(repo, "feat/x").unwrap();
    g.refresh(wt, "feat/x").unwrap();
    g.pr_diff(wt, "main").unwrap();
    g.review_diff(wt, "main").unwrap();
    g.start_merge(wt, "main").unwrap();
    g.push(wt, "feat/x");
    g.head_sha(wt).unwrap();
    g.exec("npm", ["ci"], wt, GIT_TIMEOUT).unwrap();
    for spec in fake.specs() {
        let line = spec.line();
        let remote = line.contains(" fetch origin ") || line.contains(" push --no-verify origin ");
        let token = env_of(&spec, "GH_TOKEN");
        if remote {
            assert_eq!(token.as_deref(), Some("tok"), "{line}");
        } else {
            assert_eq!(token, None, "{line}");
        }
    }
    let remotes = fake
        .calls()
        .iter()
        .filter(|c| c.contains(" fetch origin ") || c.contains(" push --no-verify origin "))
        .count();
    assert_eq!(remotes, 6, "{:?}", fake.calls());
}
