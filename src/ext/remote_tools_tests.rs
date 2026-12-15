use super::*;
use crate::ext::{CmdOutput, FakeCmd};

fn env_of(vars: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
    let vars: Vec<(String, String)> = vars
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    move |key| vars.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
}

fn unset(fake: &FakeCmd) {
    fake.on("git config", CmdOutput::fail(1, ""));
}

#[test]
fn nothing_configured_gives_plain_ssh_and_no_prompt() {
    let fake = FakeCmd::new();
    unset(&fake);
    assert_eq!(
        RemoteTools::resolve(&fake, env_of(&[])),
        RemoteTools::default()
    );
    assert_eq!(RemoteTools::default().ssh_command, "ssh");
    assert_eq!(RemoteTools::default().ask_pass, "");
}

#[test]
fn only_the_user_and_system_config_are_read_never_the_repos() {
    let fake = FakeCmd::new();
    unset(&fake);
    RemoteTools::resolve(&fake, env_of(&[]));
    assert_eq!(
        fake.calls(),
        [
            "git config --global --includes --get core.sshCommand",
            "git config --system --includes --get core.sshCommand",
            "git config --global --includes --get core.askPass",
            "git config --system --includes --get core.askPass",
        ]
    );
    assert!(fake.specs().iter().all(|s| s.cwd.is_none()));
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
    let env = env_of(&[("GIT_SSH", "/opt/ssh"), ("SSH_ASKPASS", "/opt/askpass")]);
    let tools = RemoteTools::resolve(&fake, env);
    // git reads `core.sshCommand` / `core.askPass` before `GIT_SSH` / `SSH_ASKPASS`.
    assert_eq!(tools.ssh_command, "ssh -i ~/.ssh/work_key");
    assert_eq!(tools.ask_pass, "/usr/libexec/askpass");
}

#[test]
fn git_ssh_and_ssh_askpass_are_kept_when_no_config_sets_them() {
    let fake = FakeCmd::new();
    unset(&fake);
    let env = env_of(&[
        ("GIT_SSH", "/opt/my ssh/it's"),
        ("SSH_ASKPASS", "/opt/askpass"),
    ]);
    let tools = RemoteTools::resolve(&fake, env);
    // `core.sshCommand` runs through the shell; `GIT_SSH` is one program path.
    assert_eq!(tools.ssh_command, r"'/opt/my ssh/it'\''s'");
    assert_eq!(tools.ask_pass, "/opt/askpass");
}

#[test]
fn empty_values_and_a_missing_git_count_as_unset() {
    let fake = FakeCmd::new();
    fake.on("git config --global", CmdOutput::ok("\n"));
    fake.missing("git config --system");
    let tools = RemoteTools::resolve(&fake, env_of(&[("GIT_SSH", ""), ("SSH_ASKPASS", "")]));
    assert_eq!(tools, RemoteTools::default());
}
