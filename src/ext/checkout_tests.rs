use super::*;
use crate::ext::FakeCmd;

fn git<'a>(fake: &'a FakeCmd) -> ReviewGit<'a> {
    ReviewGit::new(
        fake,
        Path::new("/runs/T-1/review-x"),
        vec![("GIT_AUTHOR_NAME".into(), "Bot".into())],
    )
}

#[test]
fn checkout_fetches_then_adds_a_detached_worktree() {
    let fake = FakeCmd::new();
    fake.on("git -C /repo", CmdOutput::ok(""));
    let wt = git(&fake).checkout(Path::new("/repo"), "feat/x").unwrap();
    assert_eq!(wt, Path::new("/runs/T-1/review-x/wt"));
    assert_eq!(
        fake.calls(),
        [
            "git -C /repo fetch origin +refs/heads/feat/x:refs/remotes/origin/feat/x",
            "git -C /repo worktree add --detach /runs/T-1/review-x/wt origin/feat/x",
        ]
    );
    assert!(
        fake.specs()[0]
            .env
            .iter()
            .any(|(k, _)| k == "GIT_AUTHOR_NAME")
    );
}

#[test]
fn github_remotes_give_their_owner_and_repo() {
    for (remote, want) in [
        ("https://github.com/o/r.git", Some("o/r")),
        ("https://github.com/o/r", Some("o/r")),
        ("https://github.com/o/r/\n", Some("o/r")),
        ("https://user@github.com/o/r.git", Some("o/r")),
        ("git@github.com:o/r.git", Some("o/r")),
        ("git@github.com-alias:O/R.git", Some("O/R")),
        ("ssh://git@github.com/o/r.git", Some("o/r")),
        ("ssh://git@github.com:22/o/r", Some("o/r")),
        ("https://gitlab.com/o/r.git", None),
        ("git@example.com:o/r.git", None),
        ("https://github.company.dev/o/r", None),
        ("https://github.com/o", None),
        ("https://github.com/o/r/x", None),
        ("/srv/git/r.git", None),
        ("", None),
    ] {
        assert_eq!(github_repo(remote).as_deref(), want, "{remote}");
    }
}

#[test]
fn origin_repo_reads_the_origin_remote() {
    let fake = FakeCmd::new();
    fake.once(
        "git -C /repo remote get-url origin",
        CmdOutput::ok("git@github.com:o/r.git\n"),
    );
    fake.once("git -C /other", CmdOutput::fail(2, "no such remote"));
    let g = git(&fake);
    assert_eq!(g.origin_repo(Path::new("/repo")).as_deref(), Some("o/r"));
    assert_eq!(g.origin_repo(Path::new("/other")), None);
}

#[test]
fn pr_diff_fetches_the_base_and_drops_what_a_base_merge_moves() {
    let fake = FakeCmd::new();
    fake.once(
        "git -C /wt diff",
        CmdOutput::ok("diff --git a/x b/x\nindex 1..2 100644\n@@ -3,2 +9,3 @@ fn f()\n+new\n"),
    );
    fake.on("git -C /wt fetch", CmdOutput::ok(""));
    let diff = git(&fake).pr_diff(Path::new("/wt"), "main").unwrap();
    assert_eq!(diff, "diff --git a/x b/x\n@@\n+new");
    assert_eq!(
        fake.calls(),
        [
            "git -C /wt fetch origin +refs/heads/main:refs/remotes/origin/main",
            "git -C /wt diff --no-color --no-ext-diff origin/main...HEAD",
        ]
    );
}

#[test]
fn review_diff_keeps_the_hunks() {
    let fake = FakeCmd::new();
    fake.once(
        "git -C /wt diff",
        CmdOutput::ok("diff --git a/x b/x\nindex 1..2 100644\n@@ -3,2 +9,3 @@\n+new\n"),
    );
    fake.on("git -C /wt fetch", CmdOutput::ok(""));
    let diff = git(&fake).review_diff(Path::new("/wt"), "main").unwrap();
    assert!(diff.contains("@@ -3,2 +9,3 @@") && diff.contains("index 1..2"));
}

#[test]
fn commit_all_commits_only_when_something_changed() {
    let fake = FakeCmd::new();
    fake.once("git -C /wt status", CmdOutput::ok(" M a.rs\n"));
    fake.once("git -C /wt status", CmdOutput::ok(""));
    fake.on("git -C /wt rev-parse", CmdOutput::fail(1, ""));
    fake.on("git -C", CmdOutput::ok(""));
    let g = git(&fake);
    assert!(g.commit_all(Path::new("/wt"), "msg").unwrap());
    assert!(!g.commit_all(Path::new("/wt"), "msg").unwrap());
    assert_eq!(
        fake.calls(),
        [
            "git -C /wt diff --name-only --diff-filter=U",
            "git -C /wt add -A",
            "git -C /wt status --porcelain",
            "git -C /wt commit -m msg",
            "git -C /wt diff --name-only --diff-filter=U",
            "git -C /wt add -A",
            "git -C /wt status --porcelain",
            "git -C /wt rev-parse -q --verify MERGE_HEAD",
        ]
    );
}

#[test]
fn commit_all_refuses_conflict_markers_left_in_unmerged_files() {
    let fake = FakeCmd::new();
    fake.once(
        "git -C /wt diff --name-only",
        CmdOutput::ok("src/a.rs\nb.md\n"),
    );
    fake.once(
        "git -C /wt diff --no-color --check",
        CmdOutput::fail(2, "src/a.rs:2: leftover conflict marker\nsrc/a.rs:4: leftover conflict marker\nsrc/a.rs:6: leftover conflict marker\n"),
    );
    fake.on("git -C", CmdOutput::ok(""));
    let err = git(&fake).commit_all(Path::new("/wt"), "msg").unwrap_err();
    assert_eq!(err, "unresolved merge conflicts left in: src/a.rs");
    assert_eq!(
        fake.calls(),
        [
            "git -C /wt diff --name-only --diff-filter=U",
            "git -C /wt diff --no-color --check -- src/a.rs b.md",
        ]
    );
}

#[test]
fn commit_all_concludes_a_merge_whose_conflicts_were_resolved() {
    let fake = FakeCmd::new();
    fake.once("git -C /wt diff --name-only", CmdOutput::ok("a.rs\n"));
    // Whitespace errors are not conflicts.
    fake.once(
        "git -C /wt diff --no-color --check",
        CmdOutput::fail(2, "a.rs:3: trailing whitespace.\n+x \n"),
    );
    fake.on("git -C", CmdOutput::ok(""));
    assert!(git(&fake).commit_all(Path::new("/wt"), "msg").unwrap());
    assert_eq!(fake.calls().last().unwrap(), "git -C /wt commit -m msg");
}

#[test]
fn commit_all_concludes_a_merge_even_when_the_tree_is_unchanged() {
    let fake = FakeCmd::new();
    fake.on("git -C", CmdOutput::ok(""));
    assert!(git(&fake).commit_all(Path::new("/wt"), "msg").unwrap());
    assert_eq!(fake.calls().last().unwrap(), "git -C /wt commit -m msg");
}

#[test]
fn start_merge_fetches_the_base_and_leaves_conflicts_in_progress() {
    let fake = FakeCmd::new();
    fake.once(
        "git -C /wt merge",
        CmdOutput::fail(1, "CONFLICT (content): Merge conflict in a.rs\n"),
    );
    fake.on("git -C", CmdOutput::ok(""));
    git(&fake)
        .start_merge(Path::new("/wt"), "main")
        .expect("conflicts are for the agent");
    assert_eq!(
        fake.calls(),
        [
            "git -C /wt fetch origin +refs/heads/main:refs/remotes/origin/main",
            "git -C /wt merge --no-edit origin/main",
            "git -C /wt rev-parse -q --verify MERGE_HEAD",
        ]
    );
}

#[test]
fn start_merge_that_cannot_start_is_an_error() {
    let fake = FakeCmd::new();
    fake.once(
        "git -C /wt merge",
        CmdOutput::fail(128, "fatal: refusing to merge unrelated histories\n"),
    );
    fake.on("git -C /wt rev-parse", CmdOutput::fail(1, ""));
    fake.on("git -C", CmdOutput::ok(""));
    let err = git(&fake)
        .start_merge(Path::new("/wt"), "main")
        .unwrap_err();
    assert_eq!(
        err,
        "git merge failed: fatal: refusing to merge unrelated histories"
    );
}

#[test]
fn a_failed_fetch_names_the_subcommand() {
    let fake = FakeCmd::new();
    fake.on("git -C /repo", CmdOutput::fail(128, "no such remote"));
    let err = git(&fake).checkout(Path::new("/repo"), "b").unwrap_err();
    assert_eq!(err, "git fetch failed: no such remote");
}

#[test]
fn a_failed_git_call_quotes_plain_text() {
    let fake = FakeCmd::new();
    fake.on(
        "git -C /repo",
        CmdOutput::fail(
            128,
            "\u{1b}[31mfatal:\u{1b}[0m couldn't find remote ref b\n",
        ),
    );
    let err = git(&fake).checkout(Path::new("/repo"), "b").unwrap_err();
    assert_eq!(err, "git fetch failed: fatal: couldn't find remote ref b");
}

#[test]
fn head_subjects_push_refresh_and_remove() {
    let fake = FakeCmd::new();
    fake.once("git -C /wt rev-parse HEAD", CmdOutput::ok("abc123\n"));
    fake.once("git -C /wt log", CmdOutput::ok("one\n\ntwo\n"));
    fake.once("git -C /wt push", CmdOutput::fail(1, " ! [rejected] x\n"));
    fake.on("git -C", CmdOutput::ok(""));
    let g = git(&fake);
    assert_eq!(g.head_sha(Path::new("/wt")).unwrap(), "abc123");
    assert_eq!(g.subjects(Path::new("/wt"), "old").unwrap(), ["one", "two"]);
    let (ok, text) = g.push(Path::new("/wt"), "feat/x");
    assert!(!ok && text == "! [rejected] x");
    g.refresh(Path::new("/wt"), "feat/x").unwrap();
    g.remove(Path::new("/repo"), Path::new("/wt"));
    let calls = fake.calls();
    assert!(calls.contains(&"git -C /wt log --first-parent --format=%s old..HEAD".to_string()));
    assert!(calls.contains(&"git -C /wt push --no-verify origin HEAD:feat/x".to_string()));
    assert!(calls.contains(&"git -C /wt checkout --detach origin/feat/x".to_string()));
    assert!(calls.contains(&"git -C /repo worktree remove --force /wt".to_string()));
    assert_eq!(calls.last().unwrap(), "git -C /repo worktree prune");
}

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
