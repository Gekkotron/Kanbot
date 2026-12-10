//! A [`Cmd`] whose children never inherit a secret (docs/BEHAVIOR.md, A.2.11). The review
//! runner spawns git, dependency installs and agents in the PR under review: its lifecycle
//! scripts, hooks and checks run there, so the GitHub token and the chat API keys stay out
//! of their environment. A call that needs one sets it explicitly (`gh` gets `GH_TOKEN`);
//! a chat API key never travels in an environment, only in curl's 0600 config file.

use std::io;
use std::path::Path;

use super::cmd::{Cmd, CmdOutput, CmdSpec, Detached};

/// What no child inherits.
pub const SECRET_ENV: [&str; 3] = ["GH_TOKEN", "GROQ_API_KEY", "NVIDIA_API_KEY"];

/// Runs everything through `inner`, with [`SECRET_ENV`] removed from the inherited
/// environment.
pub struct NoSecrets<'a>(pub &'a dyn Cmd);

fn scrubbed(spec: &CmdSpec) -> CmdSpec {
    SECRET_ENV
        .iter()
        .fold(spec.clone(), |s, name| s.env_remove(*name))
}

impl Cmd for NoSecrets<'_> {
    fn run(&self, spec: &CmdSpec) -> io::Result<CmdOutput> {
        self.0.run(&scrubbed(spec))
    }

    fn spawn_detached(&self, spec: &CmdSpec, log: &Path) -> io::Result<Detached> {
        self.0.spawn_detached(&scrubbed(spec), log)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ext::FakeCmd;

    #[test]
    fn every_call_drops_the_secrets_and_keeps_what_it_sets() {
        let fake = FakeCmd::new();
        fake.on("", CmdOutput::ok(""));
        let cmd = NoSecrets(&fake);
        cmd.run(&CmdSpec::new("npm").arg("ci").env("PATH", "/bin"))
            .unwrap();
        cmd.run(&CmdSpec::new("gh").env("GH_TOKEN", "tok")).unwrap();
        cmd.spawn_detached(&CmdSpec::new("agent"), Path::new("/dev/null"))
            .unwrap();
        let specs = fake.specs();
        for spec in [&specs[0], &specs[2]] {
            assert!(SECRET_ENV.iter().all(|k| !spec.may_pass(k)), "{spec:?}");
        }
        assert_eq!(specs[0].env, [("PATH".into(), "/bin".into())]);
        assert!(specs[1].may_pass("GH_TOKEN"), "an explicit value wins");
        assert!(!specs[1].may_pass("GROQ_API_KEY"));
    }
}
