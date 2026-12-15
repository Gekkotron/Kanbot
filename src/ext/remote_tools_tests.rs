use std::path::Path;

use super::*;
use crate::ext::{CmdOutput, FakeCmd};

fn env_of(vars: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
    let vars: Vec<(String, String)> = vars
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    move |key| vars.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
}

fn resolve(fake: &FakeCmd, vars: &[(&str, &str)]) -> RemoteTools {
    RemoteTools::resolve(fake, Path::new("/repo"), &RunnerEnv::read(env_of(vars)))
}

fn unset(fake: &FakeCmd) {
    fake.on("git config", CmdOutput::fail(1, ""));
}

#[test]
fn nothing_configured_gives_plain_ssh_and_no_prompt() {
    let fake = FakeCmd::new();
    unset(&fake);
    assert_eq!(resolve(&fake, &[]), RemoteTools::default());
    assert_eq!(RemoteTools::default().ssh_command, "ssh");
    assert_eq!(RemoteTools::default().ask_pass, "");
}

#[test]
fn only_the_user_and_system_config_are_read_never_the_repos() {
    let fake = FakeCmd::new();
    unset(&fake);
    resolve(&fake, &[]);
    assert_eq!(
        fake.calls(),
        [
            "git config --global --includes --get core.sshCommand",
            "git config --system --includes --get core.sshCommand",
            "git config --global --includes --get core.askPass",
            "git config --system --includes --get core.askPass",
        ]
    );
    // Run in the repo, so a global `includeIf "gitdir:..."` matches it as it does in the
    // fetch; `--global` / `--system` still read only that file.
    assert!(
        fake.specs()
            .iter()
            .all(|s| s.cwd.as_deref() == Some(Path::new("/repo")))
    );
}

#[test]
fn the_users_global_ssh_command_and_prompt_are_kept() {
    let fake = FakeCmd::new();
    fake.on(
        "git config --global --includes --get core.sshCommand",
        CmdOutput::ok("ssh -i ~/.ssh/work_key\n"),
    );
    fake.on(
        "git config --system --includes --get core.askPass",
        CmdOutput::ok("/usr/libexec/askpass\n"),
    );
    unset(&fake);
    let tools = resolve(
        &fake,
        &[("GIT_SSH", "/opt/ssh"), ("SSH_ASKPASS", "/opt/askpass")],
    );
    // git reads `core.sshCommand` / `core.askPass` before `GIT_SSH` / `SSH_ASKPASS`.
    assert_eq!(tools.ssh_command, "ssh -i ~/.ssh/work_key");
    assert_eq!(tools.ask_pass, "/usr/libexec/askpass");
}

#[test]
fn git_ssh_and_ssh_askpass_are_kept_when_no_config_sets_them() {
    let fake = FakeCmd::new();
    unset(&fake);
    let tools = resolve(
        &fake,
        &[
            ("GIT_SSH", "/opt/my ssh/it's"),
            ("SSH_ASKPASS", "/opt/askpass"),
        ],
    );
    // `core.sshCommand` runs through the shell; `GIT_SSH` is one program path.
    assert_eq!(tools.ssh_command, r"'/opt/my ssh/it'\''s'");
    assert_eq!(tools.ask_pass, "/opt/askpass");
}

#[test]
fn empty_values_and_a_missing_git_count_as_unset() {
    let fake = FakeCmd::new();
    fake.on("git config --global", CmdOutput::ok("\n"));
    fake.missing("git config --system");
    let tools = resolve(&fake, &[("GIT_SSH", ""), ("SSH_ASKPASS", "")]);
    assert_eq!(tools, RemoteTools::default());
}

fn pairs(entries: &[(&str, &str)]) -> Vec<(String, String)> {
    entries
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

#[test]
fn the_runners_own_command_line_config_is_read_in_order() {
    let env = RunnerEnv::read(env_of(&[
        ("GIT_CONFIG_COUNT", "2"),
        ("GIT_CONFIG_KEY_0", "http.proxy"),
        ("GIT_CONFIG_VALUE_0", "http://proxy:3128"),
        ("GIT_CONFIG_KEY_1", "user.signingKey"),
        ("GIT_CONFIG_VALUE_1", ""),
    ]));
    assert_eq!(
        env.config,
        pairs(&[("http.proxy", "http://proxy:3128"), ("user.signingKey", "")])
    );
}

#[test]
fn a_broken_runner_config_count_keeps_only_whole_entries() {
    let none = RunnerEnv::read(env_of(&[("GIT_CONFIG_COUNT", "lots")]));
    assert!(none.config.is_empty());
    // A count past the last key (or a huge one) stops at the first missing key or value.
    let env = RunnerEnv::read(env_of(&[
        ("GIT_CONFIG_COUNT", "18446744073709551615"),
        ("GIT_CONFIG_KEY_0", "a.b"),
        ("GIT_CONFIG_VALUE_0", "1"),
        ("GIT_CONFIG_KEY_1", "c.d"),
    ]));
    assert_eq!(env.config, pairs(&[("a.b", "1")]));
}

#[test]
fn pinned_entries_are_numbered_after_the_runners_own() {
    let env = RunnerEnv::read(env_of(&[
        ("GIT_CONFIG_COUNT", "1"),
        ("GIT_CONFIG_KEY_0", "http.proxy"),
        ("GIT_CONFIG_VALUE_0", "p"),
    ]));
    assert_eq!(
        env.config_env(&[("core.hooksPath", "/dev/null")]),
        pairs(&[
            ("GIT_CONFIG_COUNT", "2"),
            ("GIT_CONFIG_KEY_0", "http.proxy"),
            ("GIT_CONFIG_VALUE_0", "p"),
            ("GIT_CONFIG_KEY_1", "core.hooksPath"),
            ("GIT_CONFIG_VALUE_1", "/dev/null"),
        ])
    );
    assert_eq!(
        RunnerEnv::default().config_env(&[("a.b", "1")]),
        pairs(&[
            ("GIT_CONFIG_COUNT", "1"),
            ("GIT_CONFIG_KEY_0", "a.b"),
            ("GIT_CONFIG_VALUE_0", "1"),
        ])
    );
}
