//! The sync pass when `se` fails: an outage stops the pass, a one-card error does not (T-552).

use super::*;
use crate::autopilot::sync_fixture::*;
use crate::domain::worker::WorkerState;
use crate::ext::cmd::CmdOutput;

/// A second in-progress card with a running worker in `wt`; its id.
fn second_card(s: &Setup, title: &str, wt: &str) -> String {
    let card = s.f.card_in("demo", title, "in_progress", "normal");
    s.f.worker(&card, "demo", WorkerState::Running, Some(wt));
    card
}

fn worktree_lists(s: &Setup) -> usize {
    s.f.fake
        .calls()
        .iter()
        .filter(|c| {
            c.contains("se agents list --worktree /work/")
                || c.contains(&format!("se agents list --worktree {}", s.wt))
        })
        .count()
}

#[test]
fn an_unreachable_se_stops_the_pass_at_the_first_card() {
    let s = setup();
    let b = second_card(&s, "b", "/work/wt-2");
    // a closed card whose pushed status still has to go: it needs no `se` call
    let c = second_card(&s, "c", "/work/wt-3");
    s.f.ctx
        .store
        .write(|tx| {
            task_ops::move_to(tx, &c, "cancelled", "user", None, None, None)?;
            worker_sync::put(
                tx,
                &SyncMemo {
                    task_id: c.clone(),
                    pushed: Some("abc".into()),
                    ..Default::default()
                },
            )
        })
        .unwrap();
    // the preflight gets an answer, then `se` goes down: the probe after the first failure
    // confirms it
    s.f.fake
        .once("/fake/bin/se agents list", CmdOutput::ok("{}"));
    s.f.fake.on(
        "/fake/bin/se agents list",
        CmdOutput {
            code: Some(4),
            stdout: r#"{"error":{"code":"transport","message":"could not verify app instance PID 7: could not read response headers"}}"#.into(),
            ..Default::default()
        },
    );
    let msg = run_sync(&s.f.ctx);
    assert_eq!(
        worktree_lists(&s),
        1,
        "one call, then the pass stops asking"
    );
    assert!(
        msg.starts_with("skip: super.engineering not reachable mid-pass (se agents list failed (4): could not verify app instance"),
        "{msg}"
    );
    assert!(
        msg.contains(&format!("; skipped {}, {b}; synced 1 card(s)", s.card)),
        "{msg}"
    );
    assert_eq!(memo(&s), None, "the first card is left as it was");
    assert_eq!(
        s.f.ctx
            .store
            .read(|c2| worker_sync::get(c2, &c))
            .unwrap()
            .unwrap()
            .pushed,
        None,
        "the closed card still synced"
    );
    assert!(
        !s.f.fake
            .calls()
            .iter()
            .any(|c| c.contains("workspace list")),
        "no worktree cleanup while se is down"
    );
    assert_eq!(
        crate::autopilot::PassResult::classify(msg.clone()).error,
        Some(msg),
        "the status line's last_error shows it"
    );
}

#[test]
fn a_se_error_about_one_card_lets_the_others_sync() {
    let s = setup();
    let b = second_card(&s, "b", "/work/wt-2");
    s.f.fake.on(
        &format!("/fake/bin/se agents list --worktree {}", s.wt),
        CmdOutput::fail(2, "unknown agent"),
    );
    s.f.fake.on(
        "/fake/bin/se agents list --worktree /work/wt-2",
        agents("working", "t:2"),
    );
    s.f.fake.on(
        "/fake/bin/se agent read --worktree /work/wt-2",
        read("busy"),
    );
    s.f.fake.on("/fake/bin/se agents list", CmdOutput::ok("{}"));
    s.f.fake.missing("gh");
    let msg = run_sync(&s.f.ctx);
    assert_eq!(worktree_lists(&s), 2);
    assert!(
        msg.starts_with(&format!(
            "synced 1 card(s); 1 failed (first: {}: se agents list failed (2): unknown agent)",
            s.card
        )),
        "{msg}"
    );
    let st =
        s.f.ctx
            .store
            .read(|c| agent_status::get(c, &b))
            .unwrap()
            .unwrap();
    assert_eq!(st.state, "working");
}

#[test]
fn a_timeout_on_one_card_lets_the_others_sync_while_se_still_answers() {
    let s = setup();
    let b = second_card(&s, "b", "/work/wt-2");
    // one hung agent: its call runs out of time, but `se` keeps answering for the rest
    s.f.fake.on(
        &format!("/fake/bin/se agents list --worktree {}", s.wt),
        CmdOutput {
            code: None,
            timed_out: true,
            ..Default::default()
        },
    );
    s.f.fake.on(
        "/fake/bin/se agents list --worktree /work/wt-2",
        agents("working", "t:2"),
    );
    s.f.fake.on(
        "/fake/bin/se agent read --worktree /work/wt-2",
        read("busy"),
    );
    s.f.fake.on("/fake/bin/se agents list", CmdOutput::ok("{}"));
    s.f.fake.missing("gh");
    let msg = run_sync(&s.f.ctx);
    assert_eq!(worktree_lists(&s), 2, "the later card is still asked");
    assert!(
        msg.starts_with(&format!(
            "synced 1 card(s); 1 failed (first: {}: se agents list failed (signal): timed out)",
            s.card
        )),
        "{msg}"
    );
    let st =
        s.f.ctx
            .store
            .read(|c| agent_status::get(c, &b))
            .unwrap()
            .unwrap();
    assert_eq!(st.state, "working");
}
