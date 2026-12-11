//! The update tick (`auto_tick`): when it updates by itself, and when it waits.

use std::time::Instant;

use axum::http::StatusCode;
use serde_json::json;

use super::super::auto_tick;
use super::{auto_update_on, board, checkout_board, later, updates};
use crate::selfupdate::auto::MIN_GAP;
use crate::store::command_ops;

#[tokio::test]
async fn the_tick_fetches_and_counts_but_does_not_update_while_off() {
    let (h, fake, repo, _) = checkout_board();
    let why = auto_tick(&h.state, later()).unwrap_err();
    assert_eq!(why, "automatic updates are off");
    assert_eq!(
        fake.calls()[0],
        format!("git -C {repo} fetch --quiet origin main")
    );
    let (_, body) = h.get("/api/system/update").await;
    assert_eq!(body["behind"], 30);
    assert!(body["behind_checked_at"].is_string());
    assert!(!fake.calls().iter().any(|c| c.contains("update.sh")));
}

#[tokio::test]
async fn the_tick_refuses_while_a_review_job_runs_then_updates_once_idle() {
    let (h, fake, repo, _) = checkout_board();
    auto_update_on(&h).await;
    let id = h.card("a card", "testing");
    h.state
        .store
        .write(|tx| command_ops::insert_running(tx, "review", &id, "review", "{}"))
        .unwrap();
    assert_eq!(
        auto_tick(&h.state, later()).unwrap_err(),
        "a review is running"
    );
    // Not 30 min since this server started.
    h.state
        .store
        .write(|tx| command_ops::delete_job(tx, "review", &id))
        .unwrap();
    assert_eq!(
        auto_tick(&h.state, Instant::now()).unwrap_err(),
        "the last update was less than 30 min ago"
    );
    let pid = auto_tick(&h.state, later()).unwrap();
    assert!(
        fake.calls()
            .iter()
            .any(|c| c == &format!("/bin/sh {repo}/scripts/update.sh")),
        "{:?}",
        fake.calls()
    );
    assert_eq!(
        auto_tick(&h.state, later()).unwrap_err(),
        "an update is running"
    );
    // A failed update is not tried again by itself while the checkout is unchanged,
    // however long ago it was.
    fake.release(pid, Some(1));
    h.state.updater.wait();
    let held = "the last update failed and the checkout has not changed since";
    assert_eq!(auto_tick(&h.state, later() + MIN_GAP).unwrap_err(), held);
    assert_eq!(
        auto_tick(&h.state, later() + 4 * MIN_GAP).unwrap_err(),
        held
    );
    assert_eq!(updates(&fake, &repo), 1);
}
#[tokio::test]
async fn the_tick_does_nothing_for_a_release_install() {
    let (h, fake) = board(|_| {});
    auto_update_on(&h).await;
    assert_eq!(
        auto_tick(&h.state, later()).unwrap_err(),
        "updates come from GitHub Releases"
    );
    assert!(fake.calls().is_empty());
}

#[tokio::test]
async fn the_tick_never_updates_while_automation_is_paused() {
    let (h, fake, repo, _) = checkout_board();
    auto_update_on(&h).await;
    let (code, _) = h
        .post("/api/automation/pause", json!({"paused": true}))
        .await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(
        auto_tick(&h.state, later()).unwrap_err(),
        "automation is paused"
    );
    assert_eq!(updates(&fake, &repo), 0);
    h.post("/api/automation/pause", json!({"paused": false}))
        .await;
    auto_tick(&h.state, later()).unwrap();
    assert_eq!(updates(&fake, &repo), 1);
}

#[tokio::test]
async fn a_failing_update_by_hand_waits_for_the_checkout_or_a_click() {
    let (h, fake, repo, branch) = checkout_board();
    auto_update_on(&h).await;
    *branch.lock().unwrap() = "feature".into();
    // The script stops at once: the checkout is not on main.
    let (code, body) = h.post("/api/system/update", json!({})).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    let pid = u32::try_from(body["pid"].as_u64().unwrap()).unwrap();
    let log = h.state.cfg.data_dir.join("logs/kanbot-update.log");
    let mut f = std::fs::OpenOptions::new().append(true).open(&log).unwrap();
    std::io::Write::write_all(&mut f, b"update: on branch feature, not main\n").unwrap();
    fake.release(pid, Some(1));
    h.state.updater.wait();
    let held = "the last update failed and the checkout has not changed since";
    assert_eq!(auto_tick(&h.state, later()).unwrap_err(), held);
    // Merges move origin/main; the checkout is still on its branch: still held.
    assert_eq!(auto_tick(&h.state, later() + MIN_GAP).unwrap_err(), held);
    assert_eq!(updates(&fake, &repo), 1);

    // A click on Update always runs.
    let (code, body) = h.post("/api/system/update", json!({})).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    let pid = u32::try_from(body["pid"].as_u64().unwrap()).unwrap();
    let mut f = std::fs::OpenOptions::new().append(true).open(&log).unwrap();
    std::io::Write::write_all(&mut f, b"update: on branch feature, not main\n").unwrap();
    fake.release(pid, Some(1));
    h.state.updater.wait();
    assert_eq!(auto_tick(&h.state, later() + MIN_GAP).unwrap_err(), held);
    assert_eq!(updates(&fake, &repo), 2);

    // Back on main: the tick tries again, keeping the log of the update by hand.
    *branch.lock().unwrap() = "main".into();
    auto_tick(&h.state, later() + MIN_GAP).unwrap();
    assert_eq!(updates(&fake, &repo), 3);
    let (_, status) = h.get("/api/system/update").await;
    let tail: Vec<&str> = status["log_tail"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l.as_str().unwrap())
        .collect();
    assert_eq!(tail.len(), 3, "{tail:?}");
    assert!(!tail[0].ends_with(" by itself"), "{tail:?}");
    assert_eq!(tail[1], "update: on branch feature, not main");
    assert!(tail[2].ends_with(" by itself"), "{tail:?}");
}

/// An update by hand that fails with `output` in its log.
async fn fail_by_hand(h: &super::Harness, fake: &crate::ext::FakeCmd, output: &str) {
    let (code, body) = h.post("/api/system/update", json!({})).await;
    assert_eq!(code, StatusCode::OK, "{body}");
    let pid = u32::try_from(body["pid"].as_u64().unwrap()).unwrap();
    let log = h.state.cfg.data_dir.join("logs/kanbot-update.log");
    let mut f = std::fs::OpenOptions::new().append(true).open(&log).unwrap();
    std::io::Write::write_all(&mut f, output.as_bytes()).unwrap();
    fake.release(pid, Some(1));
    h.state.updater.wait();
}

/// How many times the source checkout's branch was read (the hold's git calls).
fn checkout_reads(fake: &crate::ext::FakeCmd, repo: &str) -> usize {
    let branch = format!("git -C {repo} rev-parse --abbrev-ref HEAD");
    fake.calls().iter().filter(|c| **c == branch).count()
}

fn read_checkout(fake: &crate::ext::FakeCmd, repo: &str) -> bool {
    checkout_reads(fake, repo) > 0
}

#[tokio::test]
async fn a_network_failure_does_not_hold_the_automatic_update() {
    let (h, fake, repo, _) = checkout_board();
    auto_update_on(&h).await;
    fail_by_hand(
        &h,
        &fake,
        "fatal: unable to access 'https://github.com/o/kanbot/': Could not resolve host: github.com\n",
    )
    .await;
    let (_, status) = h.get("/api/system/update").await;
    assert_eq!(status["state"], "failed");
    assert_eq!(status["held"], false);
    assert!(status["held_reason"].is_null());
    // Tried again at the next eligible tick: 30 min after the click.
    assert_eq!(
        auto_tick(&h.state, Instant::now()).unwrap_err(),
        "the last update was less than 30 min ago"
    );
    auto_tick(&h.state, later()).unwrap();
    assert_eq!(updates(&fake, &repo), 2);
    assert!(!read_checkout(&fake, &repo));
}

#[tokio::test]
async fn a_build_failure_holds_and_the_route_says_so() {
    let (h, fake, repo, _) = checkout_board();
    fail_by_hand(
        &h,
        &fake,
        "error[E0308]: mismatched types\nerror: could not compile `kanbot` due to 1 previous error\n",
    )
    .await;
    // Automatic updates off: nothing is held and the route does not read the checkout; the
    // tick reads it once, to note it as the failure left it, and not at the next ticks.
    let (_, status) = h.get("/api/system/update").await;
    assert_eq!(status["held"], false);
    assert!(!read_checkout(&fake, &repo));
    assert_eq!(
        auto_tick(&h.state, later()).unwrap_err(),
        "automatic updates are off"
    );
    assert_eq!(checkout_reads(&fake, &repo), 1);
    auto_update_on(&h).await;
    // Within 30 min of the click: the cheaper refusal answers first.
    assert_eq!(
        auto_tick(&h.state, Instant::now()).unwrap_err(),
        "the last update was less than 30 min ago"
    );
    assert_eq!(checkout_reads(&fake, &repo), 1);

    let held = "the last update failed and the checkout has not changed since";
    let (_, status) = h.get("/api/system/update").await;
    assert_eq!(status["state"], "failed");
    assert_eq!(status["held"], true);
    assert_eq!(status["held_reason"], held);
    assert_eq!(auto_tick(&h.state, later()).unwrap_err(), held);
    assert_eq!(updates(&fake, &repo), 1);
}

#[tokio::test]
async fn a_checkout_fixed_within_the_gap_is_not_held() {
    let (h, fake, repo, branch) = checkout_board();
    auto_update_on(&h).await;
    *branch.lock().unwrap() = "feature".into();
    fail_by_hand(&h, &fake, "update: on branch feature, not main\n").await;
    // The first tick after the failure notes the checkout, though it refuses for the gap.
    assert_eq!(
        auto_tick(&h.state, Instant::now()).unwrap_err(),
        "the last update was less than 30 min ago"
    );
    // The person switches back to main within the 30 min: the tick then tries again.
    *branch.lock().unwrap() = "main".into();
    auto_tick(&h.state, later()).unwrap();
    assert_eq!(updates(&fake, &repo), 2);
}

#[tokio::test]
async fn a_checkout_fixed_while_automatic_updates_were_off_is_not_held() {
    let (h, fake, repo, branch) = checkout_board();
    *branch.lock().unwrap() = "feature".into();
    fail_by_hand(&h, &fake, "update: on branch feature, not main\n").await;
    assert_eq!(
        auto_tick(&h.state, later()).unwrap_err(),
        "automatic updates are off"
    );
    *branch.lock().unwrap() = "main".into();
    auto_update_on(&h).await;
    let (_, status) = h.get("/api/system/update").await;
    assert_eq!(status["held"], false);
    auto_tick(&h.state, later()).unwrap();
    assert_eq!(updates(&fake, &repo), 2);
}
