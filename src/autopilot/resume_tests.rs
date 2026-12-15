use chrono::{Duration, Utc};

use super::*;
use crate::autopilot::reconcile::block_dead;
use crate::autopilot::testutil::Fixture;
use crate::domain::actor::SYNC_ACTOR;
use crate::domain::launcher::SE;
use crate::domain::provider::Provider;
use crate::domain::question::{RELAY_PREFIX, SENT, SENT_ON_RESUME, asked_comment};
use crate::domain::time::format_iso;
use crate::domain::worker::WorkerState;
use crate::ext::cmd::CmdOutput;
use crate::store::worker_ops;

const MIN: i64 = 60;

fn ago(secs: i64) -> String {
    format_iso(Utc::now() - Duration::seconds(secs))
}

#[test]
fn the_first_resume_waits_the_usual_fifteen_minutes() {
    assert_eq!(gone_step(14 * MIN, 0, true), GoneStep::Wait);
    assert_eq!(gone_step(15 * MIN, 0, true), GoneStep::Resume(1));
}

#[test]
fn later_resumes_wait_longer_each_time() {
    // 15, 15, 20, 40, 60 minutes
    assert_eq!(gone_step(15 * MIN, 1, true), GoneStep::Resume(2));
    assert_eq!(gone_step(19 * MIN, 2, true), GoneStep::Wait);
    assert_eq!(gone_step(20 * MIN, 2, true), GoneStep::Resume(3));
    assert_eq!(gone_step(39 * MIN, 3, true), GoneStep::Wait);
    assert_eq!(gone_step(40 * MIN, 3, true), GoneStep::Resume(4));
    assert_eq!(gone_step(59 * MIN, 4, true), GoneStep::Wait);
    assert_eq!(gone_step(60 * MIN, 4, true), GoneStep::Resume(5));
}

#[test]
fn after_five_resumes_or_without_a_worktree_the_card_is_blocked() {
    assert_eq!(gone_step(14 * MIN, 5, true), GoneStep::Wait);
    assert_eq!(gone_step(15 * MIN, 5, true), GoneStep::Block);
    assert_eq!(gone_step(15 * MIN, 0, false), GoneStep::Block);
    assert_eq!(gone_step(5 * MIN, 0, false), GoneStep::Wait);
}

struct Gone {
    f: Fixture,
    card: String,
    row: i64,
    wt: String,
}

/// A running worker of an `in_progress` card, gone for `secs`, whose worktree exists.
fn gone(secs: i64) -> Gone {
    let f = Fixture::new();
    let dir = f.dir.path().join("wt-1");
    std::fs::create_dir_all(&dir).unwrap();
    let wt = dir.to_string_lossy().into_owned();
    let card = f.card("x", "in_progress");
    let row = f.worker(&card, "default", WorkerState::Running, Some(&wt));
    let since = ago(secs);
    f.ctx
        .store
        .write(|tx| {
            worker_ops::set_gone_since(tx, row, Some(&since))?;
            tx.execute(
                "UPDATE workers SET target='terminal:old' WHERE id=?1",
                [row],
            )?;
            Ok(())
        })
        .unwrap();
    Gone { f, card, row, wt }
}

fn launches(g: &Gone) -> Vec<String> {
    g.f.fake
        .calls()
        .into_iter()
        .filter(|c| c.starts_with("/fake/bin/se layout run tabs"))
        .collect()
}

fn answer_launch(g: &Gone) {
    g.f.fake.on(
        "/fake/bin/se layout run",
        CmdOutput::ok(r#"{"response":{"stable_target_id":"terminal:new"}}"#),
    );
}

#[test]
fn a_gone_worker_is_resumed_in_its_worktree() {
    let g = gone(16 * MIN);
    answer_launch(&g);
    std::fs::create_dir_all(g.f.dir.path().join("briefs")).unwrap();
    std::fs::write(
        g.f.dir.path().join(format!("briefs/{}.md", g.card)),
        "THE BRIEF",
    )
    .unwrap();
    assert_eq!(resume_gone(&g.f.ctx, &[SE]), std::slice::from_ref(&g.card));
    let calls = launches(&g);
    assert_eq!(calls.len(), 1);
    assert!(
        calls[0].starts_with(&format!(
            "/fake/bin/se layout run tabs --worktree {} --provider claude --label {}",
            g.wt, g.card
        )),
        "{}",
        calls[0]
    );
    let spec = g.f.fake.specs().pop().unwrap();
    let at = spec.args.iter().position(|a| a == "--prompt").unwrap();
    let prompt = spec.args[at + 1].to_string_lossy().into_owned();
    assert!(prompt.contains("was lost"), "{prompt}");
    assert!(
        prompt.contains(&format!("/api/tasks/{}", g.card)),
        "{prompt}"
    );
    assert!(prompt.ends_with("THE BRIEF"), "{prompt}");
    let row = g.f.worker_row(g.row);
    assert_eq!(row.state, WorkerState::Running);
    assert_eq!(row.target.as_deref(), Some("terminal:new"));
    let gone_since = row.gone_since.expect("the gone clock restarts");
    assert!(gone_since >= ago(5), "{gone_since}");
    assert_eq!(g.f.status(&g.card), "in_progress");
    let last = g.f.comments(&g.card).pop().unwrap();
    assert_eq!(last.0, "autopilot");
    assert_eq!(
        last.1,
        format!(
            "autopilot: the worker was gone, resumed it in {} (attempt 1 of 5)",
            g.wt
        )
    );
    assert!(block_dead(&g.f.ctx).unwrap().is_empty(), "not blocked");
}

#[test]
fn a_worker_is_resumed_on_the_model_it_was_started_with() {
    let g = gone(16 * MIN);
    answer_launch(&g);
    g.f.ctx
        .store
        .write(|tx| worker_ops::set_agent(tx, g.row, Provider::Claude, Some("haiku")))
        .unwrap();
    assert_eq!(resume_gone(&g.f.ctx, &[SE]), std::slice::from_ref(&g.card));
    let calls = launches(&g);
    assert!(
        calls[0].starts_with(&format!(
            "/fake/bin/se layout run tabs --worktree {} --provider claude --model haiku \
             --label {}",
            g.wt, g.card
        )),
        "{}",
        calls[0]
    );
}

#[test]
fn a_worker_is_resumed_on_the_cli_it_was_started_with() {
    let g = gone(16 * MIN);
    answer_launch(&g);
    g.f.ctx
        .store
        .write(|tx| worker_ops::set_agent(tx, g.row, Provider::Codex, None))
        .unwrap();
    assert_eq!(resume_gone(&g.f.ctx, &[SE]), std::slice::from_ref(&g.card));
    let calls = launches(&g);
    assert!(calls[0].contains("--provider codex"), "{}", calls[0]);
}

#[test]
fn a_worker_gone_for_a_short_while_is_left_alone() {
    let g = gone(10 * MIN);
    answer_launch(&g);
    assert!(resume_gone(&g.f.ctx, &[SE]).is_empty());
    assert!(launches(&g).is_empty());
}

#[test]
fn resumes_are_counted_per_start_and_the_sixth_time_blocks() {
    let g = gone(16 * MIN);
    answer_launch(&g);
    for n in 1..=5 {
        let since = ago(61 * MIN);
        g.f.ctx
            .store
            .write(|tx| {
                tx.execute(
                    "UPDATE workers SET gone_since=?2 WHERE id=?1",
                    rusqlite::params![g.row, since],
                )?;
                Ok(())
            })
            .unwrap();
        assert_eq!(resume_gone(&g.f.ctx, &[SE]).len(), 1, "resume {n}");
        assert!(
            g.f.comments(&g.card)
                .pop()
                .unwrap()
                .1
                .ends_with(&format!("(attempt {n} of 5)"))
        );
    }
    let since = ago(16 * MIN);
    g.f.ctx
        .store
        .write(|tx| worker_ops::set_resumed(tx, g.row, Some("terminal:x"), &since).map(|_| ()))
        .unwrap();
    assert!(resume_gone(&g.f.ctx, &[SE]).is_empty(), "no sixth resume");
    assert_eq!(block_dead(&g.f.ctx).unwrap(), std::slice::from_ref(&g.card));
    assert_eq!(g.f.status(&g.card), "blocked");
    assert_eq!(launches(&g).len(), 5);
}

#[test]
fn a_worktree_missing_on_disk_is_blocked_without_a_resume() {
    let g = gone(16 * MIN);
    answer_launch(&g);
    std::fs::remove_dir_all(&g.wt).unwrap();
    assert!(resume_gone(&g.f.ctx, &[SE]).is_empty());
    assert_eq!(block_dead(&g.f.ctx).unwrap(), std::slice::from_ref(&g.card));
    assert!(launches(&g).is_empty());
}

#[test]
fn cards_no_longer_being_worked_on_are_not_resumed() {
    let g = gone(16 * MIN);
    answer_launch(&g);
    g.f.ctx
        .store
        .write(|tx| {
            tx.execute("UPDATE tasks SET status='testing' WHERE id=?1", [&g.card])
                .map(|_| ())
                .map_err(Into::into)
        })
        .unwrap();
    assert!(resume_gone(&g.f.ctx, &[SE]).is_empty());
    assert!(launches(&g).is_empty());
}

#[test]
fn a_failed_resume_blocks_the_card() {
    let g = gone(16 * MIN);
    g.f.fake.on(
        "/fake/bin/se layout run",
        CmdOutput::fail(1, "no such worktree"),
    );
    assert!(resume_gone(&g.f.ctx, &[SE]).is_empty());
    assert_eq!(g.f.status(&g.card), "blocked");
    let last = g.f.comments(&g.card).pop().unwrap().1;
    assert!(
        last.starts_with(&format!(
            "autopilot: the worker is gone (no agent in {} for 15 min) and could not be resumed: ",
            g.wt
        )),
        "{last}"
    );
    assert!(last.contains("no such worktree"), "{last}");
    assert_eq!(g.f.worker_row(g.row).state, WorkerState::Blocked);
}

#[test]
fn a_refusing_super_engineering_leaves_the_card_for_the_next_pass() {
    let g = gone(16 * MIN);
    g.f.fake
        .on("/fake/bin/se layout run", CmdOutput::fail(3, "forbidden"));
    assert!(resume_gone(&g.f.ctx, &[SE]).is_empty());
    assert_eq!(g.f.status(&g.card), "in_progress");
    assert_eq!(g.f.worker_row(g.row).state, WorkerState::Running);
    assert!(block_dead(&g.f.ctx).unwrap().is_empty(), "still resumable");
}

/// A comment by `actor`, `secs` ago, on the card of a worker that started an hour ago.
fn say(g: &Gone, actor: &str, text: &str, secs: i64) {
    let (ts, started) = (ago(secs), ago(60 * MIN));
    g.f.ctx
        .store
        .write(|tx| {
            crate::store::task_ops::comment(tx, &g.card, text, actor)?;
            tx.execute(
                "UPDATE task_history SET ts=?1 WHERE id=last_insert_rowid()",
                [&ts],
            )?;
            tx.execute(
                "UPDATE workers SET started=?2 WHERE id=?1",
                rusqlite::params![g.row, started],
            )?;
            Ok(())
        })
        .unwrap();
}

fn resume_prompt(g: &Gone) -> String {
    let spec = g.f.fake.specs().pop().unwrap();
    let at = spec.args.iter().position(|a| a == "--prompt").unwrap();
    spec.args[at + 1].to_string_lossy().into_owned()
}

#[test]
fn the_answer_to_a_question_asked_before_the_restart_goes_in_the_resume_prompt() {
    let g = gone(16 * MIN);
    answer_launch(&g);
    say(&g, SYNC_ACTOR, &asked_comment("which db?"), 30 * MIN);
    say(&g, "user", "sqlite", 20 * MIN);
    assert_eq!(resume_gone(&g.f.ctx, &[SE]).len(), 1);
    let prompt = resume_prompt(&g);
    assert!(
        prompt.contains("Before the restart you asked the human: which db?"),
        "{prompt}"
    );
    assert!(
        prompt.ends_with(&format!("{RELAY_PREFIX}sqlite")),
        "the answer comes last: {prompt}"
    );
    let comments = g.f.comments(&g.card);
    let n = comments.len();
    assert!(comments[n - 2].1.starts_with(RESUMED), "{comments:?}");
    assert_eq!(
        comments[n - 1],
        ("autopilot".to_string(), SENT_ON_RESUME.to_string())
    );
}

#[test]
fn an_unanswered_question_is_to_be_asked_again() {
    let g = gone(16 * MIN);
    answer_launch(&g);
    say(&g, SYNC_ACTOR, &asked_comment("which db?"), 30 * MIN);
    assert_eq!(resume_gone(&g.f.ctx, &[SE]).len(), 1);
    let prompt = resume_prompt(&g);
    assert!(prompt.contains("which db?"), "{prompt}");
    assert!(prompt.contains("no answer yet"), "{prompt}");
    assert!(prompt.contains("QUESTION FOR HUMAN:"), "{prompt}");
    assert!(g.f.comments(&g.card).pop().unwrap().1.starts_with(RESUMED));
}

#[test]
fn a_question_already_handed_to_the_worker_is_left_out() {
    let g = gone(16 * MIN);
    answer_launch(&g);
    say(&g, SYNC_ACTOR, &asked_comment("which db?"), 30 * MIN);
    say(&g, "user", "sqlite", 25 * MIN);
    say(&g, SYNC_ACTOR, SENT, 24 * MIN);
    assert_eq!(resume_gone(&g.f.ctx, &[SE]).len(), 1);
    assert!(!resume_prompt(&g).contains("which db?"));
    assert!(g.f.comments(&g.card).pop().unwrap().1.starts_with(RESUMED));
}

#[test]
fn an_answer_sent_in_the_resume_prompt_is_not_relayed_again() {
    let g = gone(16 * MIN);
    answer_launch(&g);
    say(&g, SYNC_ACTOR, &asked_comment("which db?"), 30 * MIN);
    say(&g, "user", "sqlite", 20 * MIN);
    let (answer, other) = g
        .f
        .ctx
        .store
        .write(|tx| {
            let answer: i64 = tx.query_row(
                "SELECT MAX(id) FROM task_history WHERE actor='user'",
                [],
                |r| r.get(0),
            )?;
            // The intake queued the answer for the relay; an unrelated id stays queued.
            crate::store::worker_sync::update(tx, &g.card, |m| m.waiting = vec![answer, 999_999])?;
            Ok((answer, 999_999))
        })
        .unwrap();
    assert_eq!(resume_gone(&g.f.ctx, &[SE]).len(), 1);
    let memo =
        g.f.ctx
            .store
            .read(|c| crate::store::worker_sync::get(c, &g.card))
            .unwrap()
            .unwrap();
    assert_eq!(memo.waiting, vec![other], "the answer left the queue");
    assert!(memo.relayed.contains(&answer), "{memo:?}");
}
