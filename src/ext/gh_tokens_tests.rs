//! One `gh` per pass, many accounts: [`Gh::as_user`] shares the token cache
//! (docs/BEHAVIOR.md, A.1.1 and B.1.9).

use super::*;
use crate::ext::FakeCmd;
use crate::ext::cmd::CmdOutput;

fn gh<'a>(fake: &'a FakeCmd, user: Option<&str>) -> Gh<'a> {
    Gh::new(fake, "/bin".into(), user.map(String::from))
}

#[test]
fn as_user_reads_each_account_token_once_and_shares_the_cache() {
    let fake = FakeCmd::new();
    fake.once("gh auth token --user bot", CmdOutput::ok("tok\n"));
    fake.once("gh auth token --user alt", CmdOutput::ok("alt-tok\n"));
    fake.on("gh pr view", CmdOutput::ok(r#"{"state":"OPEN"}"#));
    let base = gh(&fake, Some("bot"));
    let alt = base.as_user(Some("alt"));
    assert_eq!(
        (alt.user(), base.as_user(None).user()),
        (Some("alt"), Some("bot"))
    );
    alt.pr_state("u").unwrap();
    base.pr_state("u").unwrap();
    base.as_user(Some("alt")).pr_state("u").unwrap();
    base.as_user(None).pr_state("u").unwrap();
    let tokens: Vec<String> = fake
        .specs()
        .iter()
        .filter(|s| s.line().starts_with("gh pr view"))
        .map(|s| {
            s.env
                .iter()
                .find(|(k, _)| k == "GH_TOKEN")
                .map(|(_, v)| v.to_string_lossy().into_owned())
                .unwrap_or_default()
        })
        .collect();
    assert_eq!(tokens, ["alt-tok", "tok", "alt-tok", "tok"]);
    let reads = fake
        .calls()
        .iter()
        .filter(|c| c.contains("auth token"))
        .count();
    assert_eq!(reads, 2, "one token read per account: {:?}", fake.calls());
}
